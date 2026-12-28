//! 种子管理端点。迁移自 Go `internal/api/torrent.go`。
//!
//! 覆盖种子列表 / 详情 / 按文件或链接添加 / 批量添加 / 单条与批量操作 /
//! 全量启动暂停与重新宣告。所有路径相对 `/api` 前缀。

use std::collections::HashMap;
use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::{FromRequest, Multipart, Path, Query, State},
    http::StatusCode,
    response::Response,
};
use serde::Deserialize;
use serde_json::json;

use crate::api::Handler;
use crate::driver::{AddTorrentOptions, Backend, ErrUnsupported, TorrentFlagPatch, TorrentPatch};
use crate::models::{ERR_CODE_PATH_NOT_ALLOWED, ERR_CODE_TORRENT_TOO_LARGE};
use crate::platform::{read_file_capped, ErrFileTooLarge, MAX_TORRENT_FILE_SIZE};
use crate::rpc::{encode_id, sanitize_client_msg, valid_torrent_link};

// ---------------------------------------------------------------------------
// 路由装配
// ---------------------------------------------------------------------------

/// 合并种子相关子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new()
        .route("/torrents", axum::routing::get(list_torrents))
        .route("/torrents/sites", axum::routing::get(torrent_sites))
        .route("/torrents/{id}", axum::routing::get(get_torrent))
        .route("/torrents/add", axum::routing::post(add_torrent))
        .route("/torrents/add-batch", axum::routing::post(add_torrent_batch))
        .route("/torrents/replace-tracker", axum::routing::post(replace_tracker))
        .route("/torrents/{id}/start", axum::routing::post(start_torrent))
        .route("/torrents/{id}/start-now", axum::routing::post(start_now_torrent))
        .route("/torrents/{id}/stop", axum::routing::post(stop_torrent))
        .route("/torrents/{id}/verify", axum::routing::post(verify_torrent))
        .route("/torrents/{id}/reannounce", axum::routing::post(reannounce_torrent))
        .route("/torrents/{id}/move", axum::routing::post(move_torrent))
        .route("/torrents/{id}/rename", axum::routing::post(rename_torrent))
        .route("/torrents/{id}/queue", axum::routing::post(queue_move))
        .route("/torrents/{id}", axum::routing::put(update_torrent))
        .route("/torrents/{id}", axum::routing::delete(delete_torrent))
        .route("/torrents/start", axum::routing::post(start_torrents))
        .route("/torrents/start-now", axum::routing::post(start_now_torrents))
        .route("/torrents/stop", axum::routing::post(stop_torrents))
        .route("/torrents/move", axum::routing::post(move_torrents))
        .route("/torrents/update", axum::routing::post(update_torrents))
        .route("/torrents", axum::routing::delete(delete_torrents))
        .route("/torrents/start-all", axum::routing::post(start_all_torrents))
        .route("/torrents/pause-all", axum::routing::post(pause_all_torrents))
        .route("/torrents/reannounce-all", axum::routing::post(reannounce_all_torrents))
}

// ---------------------------------------------------------------------------
// 解析辅助
// ---------------------------------------------------------------------------

/// 解析路径中的 `:id`；非法时返回 400「无效的种子 ID」。
fn parse_id(raw: &str) -> Result<i64, Response> {
    raw.parse::<i64>()
        .map_err(|_| crate::api::util::err(StatusCode::BAD_REQUEST, "无效的种子 ID"))
}

/// 把种子写操作的上游错误映射为 HTTP 状态码：
/// 「种子不存在」与单查 GET 对齐返回 404；其余上游故障仍走 502。
fn respond_torrent_action_error(e: &impl std::fmt::Display) -> Response {
    let msg = e.to_string();
    let lower = msg.to_lowercase();
    if lower.contains("不存在") || lower.contains("not found") {
        crate::api::util::err(StatusCode::NOT_FOUND, msg)
    } else {
        crate::api::util::err(StatusCode::BAD_GATEWAY, msg)
    }
}

/// 解析逗号分隔的表单标签，去空白、丢空项。
fn parse_csv(s: &str) -> Vec<String> {
    s.split(',')
        .map(|part| part.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

/// 解析非负整数；空串或负值按 0 处理。
fn parse_form_int64(raw: &str) -> i64 {
    match raw.trim().parse::<i64>() {
        Ok(v) if v >= 0 => v,
        _ => 0,
    }
}

/// 解析可选小数：留空表示未指定。
fn parse_optional_form_float(raw: &str) -> Result<Option<f64>, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    raw.parse::<f64>().map(Some).map_err(|e| e.to_string())
}

/// 解析可选整数：留空表示未指定。
fn parse_optional_form_int(raw: &str) -> Result<Option<i64>, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    raw.parse::<i64>().map(Some).map_err(|e| e.to_string())
}

/// 内容布局归一化：前端小写令牌 → qBittorrent Web API 枚举值。
fn normalize_content_layout(v: &str) -> Option<&'static str> {
    match v.trim().to_lowercase().as_str() {
        "" => Some(""),
        "original" => Some("Original"),
        "subfolder" => Some("Subfolder"),
        "nosubfolder" => Some("NoSubfolder"),
        _ => None,
    }
}

/// 停止条件归一化：前端小写令牌 → qBittorrent Web API 枚举值。
fn normalize_stop_condition(v: &str) -> Option<&'static str> {
    match v.trim().to_lowercase().as_str() {
        "" => Some(""),
        "none" => Some("None"),
        "metadatareceived" => Some("MetadataReceived"),
        "fileschecked" => Some("FilesChecked"),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 添加选项
// ---------------------------------------------------------------------------

/// 添加种子的选项入参（multipart 与 JSON 两种入口统一转换到它）。
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AddOptionsInput {
    #[serde(rename = "sequential")]
    sequential: bool,
    #[serde(rename = "firstLastPiece")]
    first_last_piece: bool,
    #[serde(rename = "skipHashCheck")]
    skip_hash_check: bool,
    #[serde(rename = "contentLayout")]
    content_layout: String,
    #[serde(rename = "category")]
    category: String,
    #[serde(rename = "rename")]
    rename: String,
    #[serde(rename = "autoTMM")]
    auto_tmm: bool,
    #[serde(rename = "downloadPath")]
    download_path: String,
    #[serde(rename = "stopCondition")]
    stop_condition: String,
    #[serde(rename = "addToTopOfQueue")]
    add_to_top_of_queue: bool,
    #[serde(rename = "forced")]
    forced: bool,
    #[serde(rename = "downloadLimit")]
    download_limit: i64,
    #[serde(rename = "uploadLimit")]
    upload_limit: i64,
    #[serde(rename = "ratioLimit")]
    ratio_limit: Option<f64>,
    #[serde(rename = "seedingTimeLimit")]
    seeding_time_limit: Option<i64>,
    #[serde(rename = "inactiveSeedingTimeLimit")]
    inactive_seeding_time_limit: Option<i64>,
}

/// 校验并组装添加种子选项。格式非法时返回中文错误文案。
fn build_add_options(inp: &AddOptionsInput) -> Result<AddTorrentOptions, String> {
    let layout = match normalize_content_layout(&inp.content_layout) {
        Some(v) => v,
        None => return Err("无效的内容布局".to_string()),
    };
    let stop = match normalize_stop_condition(&inp.stop_condition) {
        Some(v) => v,
        None => return Err("无效的停止条件".to_string()),
    };
    // 1 KiB/s 上限取 10 GiB/s 级别的宽裕值，防止 KiB→bytes 换算溢出。
    const MAX_LIMIT_KIB: i64 = 10_000_000;
    if inp.download_limit < 0 || inp.upload_limit < 0 {
        return Err("限速不能为负数".to_string());
    }
    if inp.download_limit > MAX_LIMIT_KIB || inp.upload_limit > MAX_LIMIT_KIB {
        return Err("限速值过大".to_string());
    }
    // 分享限制：-1 禁用、-2 跟随全局，其余须为非负数。
    if let Some(r) = inp.ratio_limit {
        if r.is_nan() || r.is_infinite() || r < -2.0 {
            return Err("无效的分享率上限".to_string());
        }
    }
    if let Some(v) = inp.seeding_time_limit {
        if v < -2 {
            return Err("无效的做种时间上限".to_string());
        }
    }
    if let Some(v) = inp.inactive_seeding_time_limit {
        if v < -2 {
            return Err("无效的闲置做种时间上限".to_string());
        }
    }
    Ok(AddTorrentOptions {
        sequential_download: inp.sequential,
        first_last_piece_prio: inp.first_last_piece,
        skip_hash_check: inp.skip_hash_check,
        content_layout: layout.to_string(),
        download_limit: inp.download_limit,
        upload_limit: inp.upload_limit,
        category: inp.category.trim().to_string(),
        rename: inp.rename.trim().to_string(),
        auto_tmm: inp.auto_tmm,
        download_path: inp.download_path.trim().to_string(),
        stop_condition: stop.to_string(),
        add_to_top_of_queue: inp.add_to_top_of_queue,
        forced: inp.forced,
        ratio_limit: inp.ratio_limit,
        seeding_time_limit: inp.seeding_time_limit,
        inactive_seeding_time_limit: inp.inactive_seeding_time_limit,
    })
}

// ---------------------------------------------------------------------------
// 目标服务器路由
// ---------------------------------------------------------------------------

/// 解析本次添加的目标下载器。
///
/// `server_index` 为空时使用当前活动连接；指定时直接落到该服务器的后端实例，
/// 不改变当前活动连接。返回的编码函数把后端返回的本地种子 ID 转成面板全局 ID：
/// 非活动服务器的种子按聚合约定编码，与列表里的 ID 保持一致。
fn add_target(
    h: &Handler,
    server_index: Option<i32>,
) -> Result<(Arc<dyn Backend>, Arc<dyn Fn(i64) -> i64 + Send + Sync>), crate::api::HandlerError> {
    match server_index {
        None => Ok((h.rpc.active_backend(), Arc::new(|id| id))),
        Some(idx) => {
            let backend = {
                let guard = h.state.lock_read();
                h.member_backend_in(idx, &guard)?
            };
            Ok((backend, Arc::new(move |id| encode_id(idx, id))))
        }
    }
}

// ---------------------------------------------------------------------------
// 列表 / 详情
// ---------------------------------------------------------------------------

/// 获取每个种子的 Tracker 站点（站点过滤维度）。
pub async fn torrent_sites(State(h): State<Arc<Handler>>) -> Response {
    match h.rpc.get_torrent_sites().await {
        Ok(sites) => crate::api::util::ok(sites),
        Err(e) => crate::api::util::err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("获取站点列表失败: {e}"),
        ),
    }
}

/// 获取种子列表。
pub async fn list_torrents(State(h): State<Arc<Handler>>) -> Response {
    match h.rpc.get_torrents().await {
        // 直接借用 Arc 快照序列化，不再深拷贝成 Vec；计数/分页/过滤逻辑不变。
        Ok(torrents) => crate::api::util::ok(torrents.as_slice()),
        Err(e) => crate::api::util::err(
            StatusCode::BAD_GATEWAY,
            format!("获取种子列表失败: {e}"),
        ),
    }
}

/// 获取单个种子详情（含文件 / Peers / Trackers）。
pub async fn get_torrent(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Response {
    let id = match parse_id(&id) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match h.rpc.get_torrent_detail(id).await {
        Ok(t) => crate::api::util::ok(t),
        Err(e) => crate::api::util::err(StatusCode::NOT_FOUND, e.to_string()),
    }
}

// ---------------------------------------------------------------------------
// 替换 Tracker
// ---------------------------------------------------------------------------

/// 批量替换 / 追加所有匹配种子的 Tracker 地址。
pub async fn replace_tracker(State(h): State<Arc<Handler>>, body: Body) -> Response {
    h.hub.bump();
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let body: ReplaceTrackerBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(_) => return crate::api::util::err(StatusCode::BAD_REQUEST, "请求体无效"),
    };
    if body.from.is_empty() || body.to.is_empty() {
        return crate::api::util::err(StatusCode::BAD_REQUEST, "查找地址与替换地址不能为空");
    }
    match h.rpc
        .replace_tracker(body.from, body.to, body.append)
        .await
    {
        Ok((affected, names)) => {
            let names = if names.is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::to_value(names).unwrap_or(serde_json::Value::Null)
            };
            crate::api::util::ok(json!({"affected": affected, "names": names}))
        }
        Err(e) => crate::api::util::err(
            StatusCode::BAD_GATEWAY,
            format!("替换 Tracker 失败: {e}"),
        ),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ReplaceTrackerBody {
    #[serde(rename = "from")]
    from: String,
    #[serde(rename = "to")]
    to: String,
    #[serde(rename = "append")]
    append: bool,
}

// ---------------------------------------------------------------------------
// 添加种子（multipart 文件上传 或 JSON url / magnet / path）
// ---------------------------------------------------------------------------

/// JSON 添加请求体（链接 / 磁力 / 路径分支共用）。
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AddTorrentBody {
    #[serde(rename = "url")]
    url: String,
    #[serde(rename = "magnet")]
    magnet: String,
    #[serde(rename = "path")]
    path: String,
    #[serde(rename = "downloadDir")]
    download_dir: String,
    #[serde(rename = "paused")]
    paused: bool,
    #[serde(rename = "verify")]
    verify: bool,
    #[serde(rename = "labels")]
    labels: Vec<String>,
    #[serde(rename = "bandwidthPriority")]
    bandwidth_priority: Option<i64>,
    #[serde(rename = "serverIndex")]
    server_index: Option<i32>,
    #[serde(flatten)]
    options: AddOptionsInput,
}

/// 添加种子（multipart 文件上传 或 JSON url / magnet / NAS 路径）。
pub async fn add_torrent(
    State(h): State<Arc<Handler>>,
    headers: axum::http::HeaderMap,
    body: Body,
) -> Response {
    h.hub.bump();
    let content_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();

    // 方式一：multipart 文件上传。
    if content_type.starts_with("multipart/form-data") {
        let mut req = axum::http::Request::new(body);
        *req.headers_mut() = headers;
        match Multipart::from_request(req, &h).await {
            Ok(mut multipart) => return add_torrent_multipart(&h, &mut multipart).await,
            Err(_) => {
                return crate::api::util::err(
                    StatusCode::BAD_REQUEST,
                    "请求体无效，需要 multipart 文件或 JSON {url|magnet|path}",
                )
            }
        }
    }

    // 方式二：JSON 提供 URL / 磁力链接 / NAS 路径。
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let body: AddTorrentBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(_) => {
            return crate::api::util::err(
                StatusCode::BAD_REQUEST,
                "请求体无效，需要 multipart 文件或 JSON {url|magnet|path}",
            )
        }
    };
    add_torrent_json(&h, &body).await
}

/// multipart 文件上传分支。
async fn add_torrent_multipart(h: &Handler, multipart: &mut Multipart) -> Response {
    let mut file_data: Option<Vec<u8>> = None;
    let mut form: HashMap<String, String> = HashMap::new();

    while let Some(field) = multipart.next_field().await.transpose() {
        let field = match field {
            Ok(f) => f,
            Err(_) => {
                return crate::api::util::err(StatusCode::INTERNAL_SERVER_ERROR, "读取上传文件失败")
            }
        };
        let name = field.name().unwrap_or_default().to_string();
        let data = match field.bytes().await {
            Ok(b) => b,
            Err(_) => {
                return crate::api::util::err(StatusCode::INTERNAL_SERVER_ERROR, "读取上传文件失败")
            }
        };
        if name == "file" {
            file_data = Some(data.to_vec());
        } else {
            form.insert(name, String::from_utf8_lossy(&data).into_owned());
        }
    }

    let Some(data) = file_data else {
        return crate::api::util::err(
            StatusCode::BAD_REQUEST,
            "请求体无效，需要 multipart 文件或 JSON {url|magnet|path}",
        );
    };
    if data.len() as i64 > MAX_TORRENT_FILE_SIZE {
        return crate::api::util::err_code(
            StatusCode::BAD_REQUEST,
            ERR_CODE_TORRENT_TOO_LARGE,
            "种子文件过大（上限 10MB）",
        );
    }

    let get = |k: &str| form.get(k).cloned().unwrap_or_default();
    let download_dir = get("downloadDir");
    let paused = get("paused") == "true";
    let verify = get("verify") == "true";
    let labels = parse_csv(&get("labels"));
    let priority = match get("bandwidthPriority").parse::<i64>() {
        Ok(v) => Some(v),
        Err(_) => None,
    };
    let ratio_limit = match parse_optional_form_float(&get("ratioLimit")) {
        Ok(v) => v,
        Err(_) => return crate::api::util::err(StatusCode::BAD_REQUEST, "无效的分享限制"),
    };
    let seeding_limit = match parse_optional_form_int(&get("seedingTimeLimit")) {
        Ok(v) => v,
        Err(_) => return crate::api::util::err(StatusCode::BAD_REQUEST, "无效的分享限制"),
    };
    let inactive_limit = match parse_optional_form_int(&get("inactiveSeedingTimeLimit")) {
        Ok(v) => v,
        Err(_) => return crate::api::util::err(StatusCode::BAD_REQUEST, "无效的分享限制"),
    };

    let options_input = AddOptionsInput {
        sequential: get("sequential") == "true",
        first_last_piece: get("firstLastPiece") == "true",
        skip_hash_check: get("skipHashCheck") == "true",
        content_layout: get("contentLayout"),
        category: get("category"),
        rename: get("rename"),
        auto_tmm: get("autoTMM") == "true",
        download_path: get("downloadPath"),
        stop_condition: get("stopCondition"),
        add_to_top_of_queue: get("addToTopOfQueue") == "true",
        forced: get("forced") == "true",
        download_limit: parse_form_int64(&get("downloadLimit")),
        upload_limit: parse_form_int64(&get("uploadLimit")),
        ratio_limit,
        seeding_time_limit: seeding_limit,
        inactive_seeding_time_limit: inactive_limit,
    };
    let add_opts = match build_add_options(&options_input) {
        Ok(o) => o,
        Err(e) => return crate::api::util::err(StatusCode::BAD_REQUEST, e),
    };

    // 文件选择：JSON 数组索引（不传 = 全部下载）。
    let files_wanted: Vec<i64> = parse_id_list(&get("filesWanted"));
    let files_unwanted: Vec<i64> = parse_id_list(&get("filesUnwanted"));

    let server_index = match get("serverIndex").trim().parse::<i32>() {
        Ok(v) => Some(v),
        Err(_) => {
            if !get("serverIndex").trim().is_empty() {
                return crate::api::util::err(StatusCode::BAD_REQUEST, "无效的服务器索引");
            }
            None
        }
    };

    let (target, encode_id) = match add_target(h, server_index) {
        Ok(v) => v,
        Err(e) => return h.backend_error_response(&e),
    };

    let id = match target
        .add_torrent_by_file(
            data,
            download_dir,
            paused,
            labels,
            priority,
            files_wanted,
            files_unwanted,
            Some(&add_opts),
        )
        .await
    {
        Ok(v) => v,
        Err(e) => {
            return crate::api::util::err(StatusCode::BAD_GATEWAY, format!("添加种子失败: {e}"))
        }
    };

    if verify {
        if let Err(e) = target.verify_torrents(vec![id]).await {
            return crate::api::util::err(StatusCode::BAD_GATEWAY, format!("校验种子失败: {e}"));
        }
    }
    crate::api::util::ok(json!({"id": encode_id(id)}))
}

/// JSON 链接 / 路径分支。
async fn add_torrent_json(h: &Handler, body: &AddTorrentBody) -> Response {
    let add_opts = match build_add_options(&body.options) {
        Ok(o) => o,
        Err(e) => return crate::api::util::err(StatusCode::BAD_REQUEST, e),
    };

    let (target, encode_id) = match add_target(h, body.server_index) {
        Ok(v) => v,
        Err(e) => return h.backend_error_response(&e),
    };

    if !body.path.is_empty() {
        // 从 NAS 路径读取 .torrent 内容添加（飞牛文件选择器返回语义化路径）。
        let data = match read_file_capped(h.plat.file_access(), &body.path, MAX_TORRENT_FILE_SIZE) {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!(path = %body.path, err = %e, "按路径添加种子被拒");
                if e.downcast_ref::<ErrFileTooLarge>().is_some() {
                    return crate::api::util::err_code(
                        StatusCode::BAD_REQUEST,
                        ERR_CODE_TORRENT_TOO_LARGE,
                        "种子文件过大（上限 10MB）",
                    );
                }
                return crate::api::util::err_code(
                    StatusCode::FORBIDDEN,
                    ERR_CODE_PATH_NOT_ALLOWED,
                    "种子路径不可用",
                );
            }
        };
        let id = match target
            .add_torrent_by_file(
                data,
                body.download_dir.clone(),
                body.paused,
                body.labels.clone(),
                body.bandwidth_priority,
                Vec::new(),
                Vec::new(),
                Some(&add_opts),
            )
            .await
        {
            Ok(v) => v,
            Err(e) => {
                return crate::api::util::err(StatusCode::BAD_GATEWAY, format!("添加种子失败: {e}"))
            }
        };
        if body.verify {
            if let Err(e) = target.verify_torrents(vec![id]).await {
                return crate::api::util::err(StatusCode::BAD_GATEWAY, format!("校验种子失败: {e}"));
            }
        }
        return crate::api::util::ok(json!({"id": encode_id(id)}));
    }

    let link = body.url.trim().to_string();
    let link = if link.is_empty() { body.magnet.trim().to_string() } else { link };
    if link.is_empty() {
        return crate::api::util::err(StatusCode::BAD_REQUEST, "缺少 URL、磁力链接或种子路径");
    }
    if !valid_torrent_link(&link) {
        return crate::api::util::err(StatusCode::BAD_REQUEST, "URL 仅支持 http(s) 链接或磁力链接");
    }

    let id = match target
        .add_torrent_by_url(
            link,
            body.download_dir.clone(),
            body.paused,
            body.labels.clone(),
            body.bandwidth_priority,
            Some(&add_opts),
        )
        .await
    {
        Ok(v) => v,
        Err(e) => {
            return crate::api::util::err(StatusCode::BAD_GATEWAY, format!("添加种子失败: {e}"))
        }
    };

    // id == 0：qBittorrent 已接受 HTTP 链接但种子还在异步获取 / 入列，本次跳过校验。
    if body.verify && id > 0 {
        if let Err(e) = target.verify_torrents(vec![id]).await {
            return crate::api::util::err(StatusCode::BAD_GATEWAY, format!("校验种子失败: {e}"));
        }
    }
    if id <= 0 {
        return crate::api::util::ok(json!({"id": 0, "pending": true}));
    }
    crate::api::util::ok(json!({"id": encode_id(id)}))
}

/// 解析 JSON 数组形式的 ID 列表（表单字段）。
fn parse_id_list(raw: &str) -> Vec<i64> {
    if raw.is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Vec<i64>>(raw).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 批量添加
// ---------------------------------------------------------------------------

/// 批量添加多个 URL / 磁力链接。
///
/// 单项失败不中断整批，而是收集到 failed 一并返回：前端一次调用即可拿到成败明细，
/// 无需在批量接口失败后逐条重试——那样会把已成功添加的链接重复插入。
pub async fn add_torrent_batch(State(h): State<Arc<Handler>>, body: Body) -> Response {
    h.hub.bump();
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let body: BatchAddBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(_) => return crate::api::util::err(StatusCode::BAD_REQUEST, "请求体无效"),
    };
    if body.urls.is_empty() {
        return crate::api::util::err(StatusCode::BAD_REQUEST, "urls 不能为空");
    }

    let add_opts = match build_add_options(&body.options) {
        Ok(o) => o,
        Err(e) => return crate::api::util::err(StatusCode::BAD_REQUEST, e),
    };

    let (target, encode_id) = match add_target(&h, body.server_index) {
        Ok(v) => v,
        Err(e) => return h.backend_error_response(&e),
    };

    let mut ids: Vec<i64> = Vec::with_capacity(body.urls.len());
    let mut local_ids: Vec<i64> = Vec::with_capacity(body.urls.len());
    let mut pending: i64 = 0;
    let mut failed: Vec<serde_json::Value> = Vec::new();

    for raw in &body.urls {
        let url = raw.trim().to_string();
        if !valid_torrent_link(&url) {
            failed.push(json!({"url": url, "error": "仅支持 http(s) 链接或磁力链接"}));
            continue;
        }
        let id = match target
            .add_torrent_by_url(
                url.clone(),
                body.download_dir.clone(),
                body.paused,
                body.labels.clone(),
                body.bandwidth_priority,
                Some(&add_opts),
            )
            .await
        {
            Ok(v) => v,
            Err(e) => {
                failed.push(json!({"url": url, "error": sanitize_client_msg(&e.to_string())}));
                continue;
            }
        };
        if id <= 0 {
            // 已提交但种子尚未出现在列表（qB 异步下载 HTTP 种子），计入成功。
            pending += 1;
            continue;
        }
        local_ids.push(id);
        ids.push(encode_id(id));
    }

    if body.verify && !local_ids.is_empty() {
        if let Err(e) = target.verify_torrents(local_ids).await {
            return crate::api::util::err(StatusCode::BAD_GATEWAY, format!("校验种子失败: {e}"));
        }
    }

    let mut out = json!({"ids": ids, "failed": failed});
    if pending > 0 {
        out["pending"] = json!(pending);
    }
    if !failed.is_empty() {
        out["warning"] = json!(format!("{} 个链接添加失败", failed.len()));
    }
    crate::api::util::ok(out)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct BatchAddBody {
    #[serde(rename = "urls")]
    urls: Vec<String>,
    #[serde(rename = "downloadDir")]
    download_dir: String,
    #[serde(rename = "paused")]
    paused: bool,
    #[serde(rename = "verify")]
    verify: bool,
    #[serde(rename = "labels")]
    labels: Vec<String>,
    #[serde(rename = "bandwidthPriority")]
    bandwidth_priority: Option<i64>,
    #[serde(rename = "serverIndex")]
    server_index: Option<i32>,
    #[serde(flatten)]
    options: AddOptionsInput,
}

// ---------------------------------------------------------------------------
// 单条操作
// ---------------------------------------------------------------------------

/// 启动单个种子。
pub async fn start_torrent(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Response {
    h.hub.bump();
    let id = match parse_id(&id) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match h.rpc.start_torrents(vec![id]).await {
        Ok(()) => crate::api::util::ok(json!({"id": id})),
        Err(e) => respond_torrent_action_error(&e),
    }
}

/// 强制立即开始单个种子。
pub async fn start_now_torrent(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Response {
    h.hub.bump();
    let id = match parse_id(&id) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match h.rpc.start_torrents_now(vec![id]).await {
        Ok(()) => crate::api::util::ok(json!({"id": id})),
        Err(e) => respond_torrent_action_error(&e),
    }
}

/// 暂停单个种子。
pub async fn stop_torrent(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Response {
    h.hub.bump();
    let id = match parse_id(&id) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match h.rpc.stop_torrents(vec![id]).await {
        Ok(()) => crate::api::util::ok(json!({"id": id})),
        Err(e) => respond_torrent_action_error(&e),
    }
}

/// 校验单个种子。
pub async fn verify_torrent(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Response {
    h.hub.bump();
    let id = match parse_id(&id) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match h.rpc.verify_torrents(vec![id]).await {
        Ok(()) => crate::api::util::ok(json!({"id": id})),
        Err(e) => respond_torrent_action_error(&e),
    }
}

/// 重新宣告 Tracker。
pub async fn reannounce_torrent(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Response {
    h.hub.bump();
    let id = match parse_id(&id) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match h.rpc.reannounce_torrents(vec![id]).await {
        Ok(()) => crate::api::util::ok(json!({"id": id})),
        Err(e) => respond_torrent_action_error(&e),
    }
}

/// 重命名种子文件或目录。
pub async fn rename_torrent(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    h.hub.bump();
    let id = match parse_id(&id) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let body: RenameBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(_) => return crate::api::util::err(StatusCode::BAD_REQUEST, "请求体无效"),
    };
    if body.name.is_empty() {
        return crate::api::util::err(StatusCode::BAD_REQUEST, "缺少新的名称");
    }
    match h.rpc.rename_file(id, body.path, body.name).await {
        Ok(()) => crate::api::util::ok(json!({"id": id})),
        Err(e) => respond_torrent_action_error(&e),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RenameBody {
    #[serde(rename = "path")]
    path: String,
    #[serde(rename = "name")]
    name: String,
}

/// 移动种子下载位置。
pub async fn move_torrent(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    h.hub.bump();
    let id = match parse_id(&id) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let body: MoveBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(_) => return crate::api::util::err(StatusCode::BAD_REQUEST, "请求体无效"),
    };
    let location = body.location.trim().to_string();
    if location.is_empty() {
        return crate::api::util::err(StatusCode::BAD_REQUEST, "缺少 location");
    }
    let r#move = body.r#move.unwrap_or(true);
    match h.rpc.set_torrent_location(id, location, r#move).await {
        Ok(()) => crate::api::util::ok(json!({"id": id})),
        Err(e) => respond_torrent_action_error(&e),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct MoveBody {
    #[serde(rename = "location")]
    location: String,
    #[serde(rename = "move")]
    r#move: Option<bool>,
}

/// 调整队列位置。
pub async fn queue_move(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    h.hub.bump();
    let id = match parse_id(&id) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let body: QueueBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(_) => return crate::api::util::err(StatusCode::BAD_REQUEST, "请求体无效"),
    };
    match h.rpc.queue_move(vec![id], body.direction).await {
        Ok(()) => crate::api::util::ok(json!({"id": id})),
        Err(e) => respond_torrent_action_error(&e),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct QueueBody {
    #[serde(rename = "direction")]
    direction: String,
}

// ---------------------------------------------------------------------------
// 属性修改（单条 / 批量共用）
// ---------------------------------------------------------------------------

/// 种子属性修改请求体（单条 / 批量共用）。
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct TorrentUpdateBody {
    #[serde(rename = "location")]
    location: Option<String>,
    #[serde(rename = "move")]
    r#move: Option<bool>,
    #[serde(rename = "sequentialDownload")]
    sequential_download: Option<bool>,
    #[serde(rename = "groups")]
    groups: Option<Vec<String>>,
    #[serde(rename = "labels")]
    labels: Vec<String>,
    #[serde(rename = "bandwidthPriority")]
    bandwidth_priority: Option<i64>,
    #[serde(rename = "trackerList")]
    tracker_list: Vec<String>,
    #[serde(rename = "downloadLimit")]
    download_limit: Option<i64>,
    #[serde(rename = "downloadLimited")]
    download_limited: Option<bool>,
    #[serde(rename = "uploadLimit")]
    upload_limit: Option<i64>,
    #[serde(rename = "uploadLimited")]
    upload_limited: Option<bool>,
    #[serde(rename = "honorsSessionLimits")]
    honors_session_limits: Option<bool>,
    #[serde(rename = "peerLimit")]
    peer_limit: Option<i64>,
    #[serde(rename = "seedRatioLimit")]
    seed_ratio_limit: Option<f64>,
    #[serde(rename = "seedRatioMode")]
    seed_ratio_mode: Option<i64>,
    #[serde(rename = "queuePosition")]
    queue_position: Option<i64>,
    #[serde(rename = "filesWanted")]
    files_wanted: Vec<i64>,
    #[serde(rename = "filesUnwanted")]
    files_unwanted: Vec<i64>,
    #[serde(rename = "priorityHigh")]
    priority_high: Vec<i64>,
    #[serde(rename = "priorityLow")]
    priority_low: Vec<i64>,
    #[serde(rename = "priorityNormal")]
    priority_normal: Vec<i64>,
    #[serde(rename = "seedIdleMode")]
    seed_idle_mode: Option<i64>,
    #[serde(rename = "seedIdleLimit")]
    seed_idle_limit: Option<i64>,
}

/// 校验做种空闲上限（分钟）：0–1,000,000。
fn valid_seed_idle_limit(limit: &Option<i64>) -> bool {
    match limit {
        None => true,
        Some(v) => *v >= 0 && *v <= 1_000_000,
    }
}

/// 将请求体转换为下载器无关的修改请求。
fn build_torrent_set_payload(body: &TorrentUpdateBody) -> TorrentPatch {
    let mut payload = TorrentPatch {
        labels: body.labels.clone(),
        tracker_list: body.tracker_list.clone(),
        bandwidth_priority: body.bandwidth_priority,
        download_limited: body.download_limited,
        download_limit: body.download_limit,
        upload_limited: body.upload_limited,
        upload_limit: body.upload_limit,
        honors_session_limits: body.honors_session_limits,
        peer_limit: body.peer_limit,
        seed_ratio_limit: body.seed_ratio_limit,
        queue_position: body.queue_position,
        files_wanted: body.files_wanted.clone(),
        files_unwanted: body.files_unwanted.clone(),
        priority_high: body.priority_high.clone(),
        priority_low: body.priority_low.clone(),
        priority_normal: body.priority_normal.clone(),
        seed_idle_mode: body.seed_idle_mode,
        ..Default::default()
    };
    if body.seed_idle_limit.is_some() {
        payload.seed_idle_limit_min = body.seed_idle_limit;
    }
    if body.seed_ratio_mode.is_some() {
        payload.seed_ratio_mode = body.seed_ratio_mode;
    }
    payload
}

/// 应用语义通用、但 Transmission RPC 库未封装的开关（sequentialDownload / groups）。
///
/// qBittorrent 驱动会把 groups 映射为分类。旧版下载器不识别时告警降级而非整体失败。
async fn apply_raw_fields(
    h: &Handler,
    ids: &[i64],
    body: &TorrentUpdateBody,
) -> Result<(), Response> {
    let mut flags = TorrentFlagPatch {
        sequential_download: body.sequential_download,
        groups: Vec::new(),
    };
    if let Some(groups) = &body.groups {
        flags.groups = groups.clone();
    }
    if flags.empty() {
        return Ok(());
    }
    if let Err(e) = h.rpc.set_torrent_flags(ids.to_vec(), flags).await {
        // 顺序下载 / 带宽组为 Transmission 4.x 字段，旧版本不识别：告警降级而非整体失败。
        let msg = e.to_string().to_lowercase();
        if msg.contains("unrecognized")
            || msg.contains("unknown key")
            || e.downcast_ref::<ErrUnsupported>().is_some()
        {
            tracing::warn!(err = %e, "当前下载器不支持的种子字段已跳过");
            return Ok(());
        }
        return Err(respond_torrent_action_error(&e));
    }
    Ok(())
}

/// 修改单个种子属性（路径 / 标签 / 优先级 / Tracker / 限速等）。
pub async fn update_torrent(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    body: Body,
) -> Response {
    h.hub.bump();
    let id = match parse_id(&id) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let body: TorrentUpdateBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return crate::api::util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    if !valid_seed_idle_limit(&body.seed_idle_limit) {
        return crate::api::util::err(
            StatusCode::BAD_REQUEST,
            "做种空闲上限超出合理范围（0-1000000 分钟）",
        );
    }
    // 若同时提供 location 且未单独走 move 接口，则移动位置。
    // 空白目录与 /move 接口一致判为 400，不把空路径透传给下载器。
    if let Some(location) = &body.location {
        let location = location.trim().to_string();
        if location.is_empty() {
            return crate::api::util::err(StatusCode::BAD_REQUEST, "缺少 location");
        }
        let r#move = body.r#move.unwrap_or(true);
        if let Err(e) = h.rpc.set_torrent_location(id, location, r#move).await {
            return respond_torrent_action_error(&e);
        }
    }
    if let Err(e) = h.rpc.set_torrent(vec![id], build_torrent_set_payload(&body)).await {
        return respond_torrent_action_error(&e);
    }
    if let Err(r) = apply_raw_fields(&h, &[id], &body).await {
        return r;
    }
    crate::api::util::ok(json!({"id": id}))
}

/// 批量修改种子属性。
pub async fn update_torrents(State(h): State<Arc<Handler>>, body: Body) -> Response {
    h.hub.bump();
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let body: BatchUpdateBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return crate::api::util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    if body.ids.is_empty() {
        return crate::api::util::err(StatusCode::BAD_REQUEST, "缺少 ids");
    }
    if !valid_seed_idle_limit(&body.inner.seed_idle_limit) {
        return crate::api::util::err(
            StatusCode::BAD_REQUEST,
            "做种空闲上限超出合理范围（0-1000000 分钟）",
        );
    }
    if let Some(location) = &body.inner.location {
        let location = location.trim().to_string();
        if location.is_empty() {
            return crate::api::util::err(StatusCode::BAD_REQUEST, "缺少 location");
        }
        let r#move = body.inner.r#move.unwrap_or(true);
        for &id in &body.ids {
            if let Err(e) = h.rpc.set_torrent_location(id, location.clone(), r#move).await {
                return respond_torrent_action_error(&e);
            }
        }
    }
    if let Err(e) = h.rpc.set_torrent(body.ids.clone(), build_torrent_set_payload(&body.inner)).await {
        return respond_torrent_action_error(&e);
    }
    if let Err(r) = apply_raw_fields(&h, &body.ids, &body.inner).await {
        return r;
    }
    crate::api::util::ok(json!({"ids": body.ids}))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct BatchUpdateBody {
    #[serde(rename = "ids")]
    ids: Vec<i64>,
    #[serde(flatten)]
    inner: TorrentUpdateBody,
}

/// 批量移动种子下载位置。
pub async fn move_torrents(State(h): State<Arc<Handler>>, body: Body) -> Response {
    h.hub.bump();
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let body: BatchMoveBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(_) => return crate::api::util::err(StatusCode::BAD_REQUEST, "请求体无效"),
    };
    if body.ids.is_empty() {
        return crate::api::util::err(StatusCode::BAD_REQUEST, "缺少 ids");
    }
    let location = body.location.trim().to_string();
    if location.is_empty() {
        return crate::api::util::err(StatusCode::BAD_REQUEST, "缺少 location");
    }
    let r#move = body.r#move.unwrap_or(true);
    for &id in &body.ids {
        if let Err(e) = h.rpc.set_torrent_location(id, location.clone(), r#move).await {
            return respond_torrent_action_error(&e);
        }
    }
    crate::api::util::ok(json!({"ids": body.ids}))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct BatchMoveBody {
    #[serde(rename = "ids")]
    ids: Vec<i64>,
    #[serde(rename = "location")]
    location: String,
    #[serde(rename = "move")]
    r#move: Option<bool>,
}

// ---------------------------------------------------------------------------
// 删除
// ---------------------------------------------------------------------------

/// 删除单个种子（query: deleteData=true 同时删除本地数据）。
pub async fn delete_torrent(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    h.hub.bump();
    let id = match parse_id(&id) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let delete_data = q.get("deleteData").map(|v| v == "true").unwrap_or(false);

    // 删除前先留档（元数据 + 磁力）；失败只记日志，不阻断删除。
    if let Some(pt) = &h.pt_svc {
        if let Err(e) = pt.capture(id).await {
            tracing::warn!(id, err = %e, "PT 档案留档失败");
        }
    }
    match h.rpc.remove_torrents(vec![id], delete_data).await {
        Ok(()) => crate::api::util::ok(json!({"id": id})),
        Err(e) => respond_torrent_action_error(&e),
    }
}

/// 批量删除（可同时删除本地数据）。
pub async fn delete_torrents(State(h): State<Arc<Handler>>, body: Body) -> Response {
    h.hub.bump();
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let body: BatchDeleteBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(_) => return crate::api::util::err(StatusCode::BAD_REQUEST, "请求体无效"),
    };
    if body.ids.is_empty() {
        return crate::api::util::err(StatusCode::BAD_REQUEST, "缺少 ids");
    }

    // 批量删除前逐颗留档。大批量时限制在 200 颗，避免一次请求拖太久；
    // 留档失败只记日志，绝不阻断删除本身。
    if let Some(pt) = &h.pt_svc {
        let limit = body.ids.len().min(200);
        for &id in &body.ids[..limit] {
            if let Err(e) = pt.capture(id).await {
                tracing::warn!(id, err = %e, "PT 档案留档失败");
            }
        }
    }
    match h.rpc.remove_torrents(body.ids.clone(), body.delete_data).await {
        Ok(()) => crate::api::util::ok(json!({"ids": body.ids})),
        Err(e) => respond_torrent_action_error(&e),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct BatchDeleteBody {
    #[serde(rename = "ids")]
    ids: Vec<i64>,
    #[serde(rename = "deleteData")]
    delete_data: bool,
}

// ---------------------------------------------------------------------------
// 批量操作
// ---------------------------------------------------------------------------

/// 解析批量操作的 ids 请求体。
fn parse_ids_body(bytes: &[u8]) -> Result<Vec<i64>, Response> {
    let body: BatchIdsBody = match serde_json::from_slice(bytes) {
        Ok(b) => b,
        Err(e) => {
            return Err(crate::api::util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")))
        }
    };
    if body.ids.is_empty() {
        return Err(crate::api::util::err(StatusCode::BAD_REQUEST, "缺少 ids"));
    }
    Ok(body.ids)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct BatchIdsBody {
    #[serde(rename = "ids")]
    ids: Vec<i64>,
}

/// 批量启动。
pub async fn start_torrents(State(h): State<Arc<Handler>>, body: Body) -> Response {
    h.hub.bump();
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let ids = match parse_ids_body(&bytes) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match h.rpc.start_torrents(ids.clone()).await {
        Ok(()) => crate::api::util::ok(json!({"ids": ids})),
        Err(e) => respond_torrent_action_error(&e),
    }
}

/// 批量强制立即开始。
pub async fn start_now_torrents(State(h): State<Arc<Handler>>, body: Body) -> Response {
    h.hub.bump();
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let ids = match parse_ids_body(&bytes) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match h.rpc.start_torrents_now(ids.clone()).await {
        Ok(()) => crate::api::util::ok(json!({"ids": ids})),
        Err(e) => respond_torrent_action_error(&e),
    }
}

/// 批量暂停。
pub async fn stop_torrents(State(h): State<Arc<Handler>>, body: Body) -> Response {
    h.hub.bump();
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let ids = match parse_ids_body(&bytes) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match h.rpc.stop_torrents(ids.clone()).await {
        Ok(()) => crate::api::util::ok(json!({"ids": ids})),
        Err(e) => respond_torrent_action_error(&e),
    }
}

// ---------------------------------------------------------------------------
// 全量操作
// ---------------------------------------------------------------------------

/// 批量启动所有种子（传入空 ids 表示全部）。
pub async fn start_all_torrents(State(h): State<Arc<Handler>>) -> Response {
    h.hub.bump();
    match h.rpc.start_torrents(Vec::new()).await {
        Ok(()) => crate::api::util::ok(json!({})),
        Err(e) => crate::api::util::err(StatusCode::BAD_GATEWAY, format!("启动失败: {e}")),
    }
}

/// 批量暂停所有种子（传入空 ids 表示全部）。
pub async fn pause_all_torrents(State(h): State<Arc<Handler>>) -> Response {
    h.hub.bump();
    match h.rpc.stop_torrents(Vec::new()).await {
        Ok(()) => crate::api::util::ok(json!({})),
        Err(e) => crate::api::util::err(StatusCode::BAD_GATEWAY, format!("暂停失败: {e}")),
    }
}

/// 对所有种子重新宣告 Tracker。
pub async fn reannounce_all_torrents(State(h): State<Arc<Handler>>) -> Response {
    h.hub.bump();
    match h.rpc.reannounce_torrents(Vec::new()).await {
        Ok(()) => crate::api::util::ok(json!({})),
        Err(e) => crate::api::util::err(StatusCode::BAD_GATEWAY, format!("重新宣告失败: {e}")),
    }
}

// ---------------------------------------------------------------------------
// 公共小工具
// ---------------------------------------------------------------------------

/// 读取请求体为字节数组；超限或读取失败时返回已写好的 400 响应。
async fn read_body(body: Body) -> Result<Vec<u8>, Response> {
    let limit = (MAX_TORRENT_FILE_SIZE + (1 << 20)) as usize;
    match axum::body::to_bytes(body, limit).await {
        Ok(b) => Ok(b.to_vec()),
        Err(e) => Err(crate::api::util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 列表接口直接借用 Arc 快照序列化：响应 `data` 仍为种子数组，不要求先深拷贝成 Vec。
    #[tokio::test]
    async fn list_serializes_arc_snapshot_as_array() {
        let torrents: Arc<Vec<crate::models::Torrent>> =
            Arc::new(vec![crate::models::Torrent::default()]);
        let resp = crate::api::util::ok(torrents.as_slice());
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("响应体可读");
        let value: serde_json::Value = serde_json::from_slice(&bytes).expect("响应为 JSON");
        let data = value["data"].as_array().expect("data 为数组");
        assert_eq!(data.len(), 1);
    }

    #[test]
    fn action_error_maps_not_found_to_404() {
        // 「种子不存在」与单查 GET 对齐返回 404；其余上游故障仍走 502。
        let resp = respond_torrent_action_error(&"种子 999 不存在".to_string());
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let resp = respond_torrent_action_error(&"torrent not found".to_string());
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let resp = respond_torrent_action_error(&"连接下载器失败".to_string());
        assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    }
}
