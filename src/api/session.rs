//! 会话配置 / 连接状态 / 磁盘余量 / 系统命令端点。
//! 迁移自 Go `internal/api/session.go`。

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::api::util;
use crate::api::{Handler, HandlerError};
use crate::driver::SessionPatch;
use crate::models::SessionStatus;
use crate::rpc::sanitize_client_msg;

// ---------------------------------------------------------------------------
// 路由
// ---------------------------------------------------------------------------

/// 合并会话相关子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new()
        .route("/session", get(get_session).put(set_session))
        .route("/session/status", get(session_status))
        .route("/session/stats", get(session_stats))
        .route("/session/port-test", get(port_test))
        .route("/session/blocklist/update", post(blocklist_update))
        .route("/session/free-space", get(free_space))
        .route("/system/{action}", post(system_command))
}

// ---------------------------------------------------------------------------
// 会话读取
// ---------------------------------------------------------------------------

/// GET /api/session 获取会话配置。
/// 附带下载器类型、能力自述与设置字段自述：界面据此显示当前连接的是
/// Transmission 还是 qBittorrent，隐藏该下载器不支持的入口，并按驱动自述渲染设置面板。
pub async fn get_session(State(h): State<Arc<Handler>>) -> Response {
    let mut sess = match h.rpc.get_session().await {
        Ok(s) => s,
        Err(e) => return util::err(StatusCode::BAD_GATEWAY, format!("获取会话信息失败: {e}")),
    };
    sess.r#type = h.rpc.kind().as_str().to_string();
    let caps = h.rpc.capabilities();
    sess.caps = Some(Box::new(caps));
    // 未提供自述的驱动（Transmission）留空，界面回退到通用会话表单。
    let schema = h.rpc.settings_schema().await;
    if !schema.is_empty() {
        sess.schema = Some(schema);
    }
    util::ok(sess)
}

/// GET /api/session/status 连接状态检测。
pub async fn session_status(State(h): State<Arc<Handler>>) -> Response {
    let caps = h.rpc.capabilities();
    let mut st = SessionStatus {
        r#type: h.rpc.kind().as_str().to_string(),
        caps: Some(Box::new(caps)),
        ..Default::default()
    };
    let errs = h.rpc.aggregate_errors();
    if !errs.is_empty() {
        // 聚合成员整体失败会让列表静默变空，必须在状态里暴露出来。
        let mut keys: Vec<i32> = errs.keys().copied().collect();
        keys.sort_unstable();
        let mut aggregate_errors = Vec::new();
        for k in keys {
            let msg = &errs[&k];
            aggregate_errors.push(format!("服务器{}：{}", k + 1, sanitize_client_msg(msg)));
        }
        st.aggregate_errors = Some(aggregate_errors);
    }
    st.aggregate = if h.rpc.aggregate_enabled() { Some(true) } else { None };
    match h.rpc.ping().await {
        Ok(version) => {
            st.connected = true;
            st.version = version;
        }
        Err(e) => {
            // 该接口以 200 返回连接状态，绕过统一脱敏，需自行抹掉错误里的凭据。
            st.connected = false;
            st.error = Some(sanitize_client_msg(&e.to_string()));
        }
    }
    util::ok(st)
}

/// GET /api/session/stats 获取会话统计（累计/当前）。
pub async fn session_stats(State(h): State<Arc<Handler>>) -> Response {
    match h.rpc.get_session_stats().await {
        Ok(stats) => util::ok(stats),
        Err(e) => util::err(StatusCode::BAD_GATEWAY, format!("获取会话统计失败: {e}")),
    }
}

/// GET /api/session/port-test 测试端口是否开放。
pub async fn port_test(State(h): State<Arc<Handler>>) -> Response {
    match h.rpc.test_port().await {
        Ok(open) => util::ok(json!({ "open": open })),
        Err(e) => util::backend_err("端口测试失败", &e),
    }
}

/// POST /api/session/blocklist/update 更新 Blocklist 规则。
pub async fn blocklist_update(State(h): State<Arc<Handler>>) -> Response {
    match h.rpc.update_blocklist().await {
        Ok(entries) => util::ok(json!({ "entries": entries })),
        Err(e) => util::backend_err("更新 Blocklist 失败", &e),
    }
}

// ---------------------------------------------------------------------------
// 磁盘余量
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
pub struct FreeSpaceQuery {
    #[serde(default)]
    path: String,
}

/// GET /api/session/free-space 查询目录可用空间（活动连接那台）。
pub async fn free_space(
    State(h): State<Arc<Handler>>,
    Query(q): Query<FreeSpaceQuery>,
) -> Response {
    if q.path.is_empty() {
        return util::err(StatusCode::BAD_REQUEST, "缺少 path 参数");
    }
    let (free, mut total) = match h.rpc.get_free_space(q.path.clone()).await {
        Ok(v) => v,
        Err(e) => return util::backend_err("查询失败", &e),
    };
    if total <= 0 {
        let guard = h.state.lock_read();
        if guard.active_server >= 0 && (guard.active_server as usize) < guard.servers.len() {
            total = guard.disk_total(guard.active_server as usize);
        }
    }
    util::ok(json!({
        "path": q.path,
        "freeSpace": free,
        "totalSize": total,
    }))
}

/// GET /api/servers/:index/free-space 查询指定服务器的磁盘剩余空间。
/// 聚合视图下侧栏逐台显示余量，而 /session/free-space 只查活动那台；
/// 各台的下载目录可能不同，必须回读该台自己的总会话取路径。
pub async fn server_free_space(
    State(h): State<Arc<Handler>>,
    Path(index): Path<String>,
) -> Response {
    let idx: i32 = match index.parse() {
        Ok(i) => i,
        Err(_) => return util::err(StatusCode::BAD_REQUEST, "无效的服务器索引"),
    };
    // 全程用同一份状态快照：校验索引、取服务器名与磁盘总量基于同一份列表；
    // 守卫在 RPC 等待前释放，避免读锁阻塞后台写路径。
    let (b, name, disk_total) = {
        let guard = h.state.lock_read();
        let b = match h.member_backend_in(idx, &guard) {
            Ok(b) => b,
            Err(e) => return h.backend_error_response(&e),
        };
        let name = guard.servers[idx as usize].name.clone();
        let disk_total = guard.disk_total(idx as usize);
        (b, name, disk_total)
    };
    let sess = match b.get_session().await {
        Ok(s) => s,
        Err(e) => return util::backend_err("获取会话信息失败", &e),
    };
    let path = sess.download_dir;
    if path.is_empty() {
        return util::err(StatusCode::BAD_REQUEST, "该服务器未提供下载目录");
    }
    let (free, mut total) = match b.get_free_space(path.clone()).await {
        Ok(v) => v,
        Err(e) => return util::backend_err("查询失败", &e),
    };
    if total <= 0 {
        total = disk_total;
    }
    util::ok(json!({
        "index": idx,
        "name": name,
        "path": path,
        "freeSpace": free,
        "totalSize": total,
    }))
}

// ---------------------------------------------------------------------------
// 系统命令
// ---------------------------------------------------------------------------

/// POST /api/system/:action 系统命令（支持 shutdown / reboot）。
pub async fn system_command(
    State(h): State<Arc<Handler>>,
    Path(action): Path<String>,
) -> Response {
    // 破坏性操作：默认配置（无 API_TOKEN）下 Auth 为空操作，而同源写守卫只挡浏览器跨站请求，
    // 局域网内任意 curl 都能停机。因此要求部署本身具备认证边界：启用了令牌鉴权，
    // 或经宿主网关统一认证（fnOS 网关模式）。
    if h.api_token.is_empty() && !h.plat.security_policy().allow_embedding {
        return util::err(
            StatusCode::FORBIDDEN,
            "系统命令需认证：请设置 API_TOKEN 启用令牌鉴权，或经宿主网关部署",
        );
    }
    if action != "shutdown" && action != "reboot" {
        return util::err(StatusCode::BAD_REQUEST, format!("不支持的系统命令: {action}"));
    }
    if let Err(e) = h.rpc.system_command(action.clone()).await {
        return util::backend_err("执行失败", &e);
    }
    util::ok(json!({ "action": action }))
}

// ---------------------------------------------------------------------------
// 会话配置修改
// ---------------------------------------------------------------------------

/// 会话配置修改请求体（/api/session 与 /api/servers/:index/session 共用）。
/// 全部字段用 Option：区分「未提交」与「提交为零值」，设置面板只回传改动过的键，
/// 未提交的键保持上游原值不动。
#[derive(Debug, Default, Deserialize)]
struct SessionBody {
    #[serde(default, rename = "downloadDir")]
    download_dir: Option<String>,
    #[serde(default, rename = "speedLimitDown")]
    speed_limit_down: Option<i64>,
    #[serde(default, rename = "speedLimitDownOn")]
    speed_limit_down_on: Option<bool>,
    #[serde(default, rename = "speedLimitUp")]
    speed_limit_up: Option<i64>,
    #[serde(default, rename = "speedLimitUpOn")]
    speed_limit_up_on: Option<bool>,
    #[serde(default, rename = "altSpeedDown")]
    alt_speed_down: Option<i64>,
    #[serde(default, rename = "altSpeedUp")]
    alt_speed_up: Option<i64>,
    #[serde(default, rename = "altSpeedEnabled")]
    alt_speed_enabled: Option<bool>,
    #[serde(default, rename = "startAdded")]
    start_added: Option<bool>,
    #[serde(default, rename = "peerLimitGlobal")]
    peer_limit_global: Option<i64>,
    #[serde(default, rename = "pexEnabled")]
    pex_enabled: Option<bool>,
    #[serde(default, rename = "dhtEnabled")]
    dht_enabled: Option<bool>,
    #[serde(default, rename = "lpdEnabled")]
    lpd_enabled: Option<bool>,
    #[serde(default, rename = "utpEnabled")]
    utp_enabled: Option<bool>,
    #[serde(default, rename = "seedRatioLimit")]
    seed_ratio_limit: Option<f64>,
    #[serde(default, rename = "encryption")]
    encryption: Option<String>,
    #[serde(default, rename = "downloadQueueEnabled")]
    download_queue_enabled: Option<bool>,
    #[serde(default, rename = "downloadQueueSize")]
    download_queue_size: Option<i64>,
    #[serde(default, rename = "seedQueueEnabled")]
    seed_queue_enabled: Option<bool>,
    #[serde(default, rename = "seedQueueSize")]
    seed_queue_size: Option<i64>,
    #[serde(default, rename = "queueStalledEnabled")]
    queue_stalled_enabled: Option<bool>,
    #[serde(default, rename = "queueStalledMinutes")]
    queue_stalled_minutes: Option<i64>,
    #[serde(default, rename = "blocklistEnabled")]
    blocklist_enabled: Option<bool>,
    #[serde(default, rename = "blocklistUrl")]
    blocklist_url: Option<String>,
    #[serde(default, rename = "portForwardingEnabled")]
    port_forwarding_enabled: Option<bool>,
    #[serde(default, rename = "incompleteDir")]
    incomplete_dir: Option<String>,
    #[serde(default, rename = "incompleteDirEnabled")]
    incomplete_dir_enabled: Option<bool>,
    #[serde(default, rename = "cacheSizeMB")]
    cache_size_mb: Option<i64>,
    #[serde(default, rename = "altSpeedTimeEnabled")]
    alt_speed_time_enabled: Option<bool>,
    #[serde(default, rename = "altSpeedTimeBegin")]
    alt_speed_time_begin: Option<i64>,
    #[serde(default, rename = "altSpeedTimeEnd")]
    alt_speed_time_end: Option<i64>,
    #[serde(default, rename = "altSpeedTimeDay")]
    alt_speed_time_day: Option<i64>,
    #[serde(default, rename = "scriptTorrentAddedEnabled")]
    script_torrent_added_enabled: Option<bool>,
    #[serde(default, rename = "scriptTorrentAddedFilename")]
    script_torrent_added_filename: Option<String>,
    #[serde(default, rename = "scriptTorrentDoneEnabled")]
    script_torrent_done_enabled: Option<bool>,
    #[serde(default, rename = "scriptTorrentDoneFilename")]
    script_torrent_done_filename: Option<String>,
    #[serde(default, rename = "scriptTorrentDoneSeedingEnabled")]
    script_torrent_done_seeding_enabled: Option<bool>,
    #[serde(default, rename = "scriptTorrentDoneSeedingFilename")]
    script_torrent_done_seeding_filename: Option<String>,
    #[serde(default, rename = "defaultTrackers")]
    default_trackers: Vec<String>,
    #[serde(default, rename = "renamePartialFiles")]
    rename_partial_files: Option<bool>,
    #[serde(default, rename = "trashOriginalTorrentFiles")]
    trash_original_torrent_files: Option<bool>,
    #[serde(default, rename = "idleSeedingLimitEnabled")]
    idle_seeding_limit_enabled: Option<bool>,
    #[serde(default, rename = "idleSeedingLimit")]
    idle_seeding_limit: Option<i64>,
    #[serde(default, rename = "peerPort")]
    peer_port: Option<i64>,
    #[serde(default, rename = "peerPortRandomOnStart")]
    peer_port_random_on_start: Option<bool>,
    /// 该驱动的原生偏好通道：键名即下载器自己的配置键。
    #[serde(default)]
    prefs: Option<Map<String, Value>>,
    /// 与 Prefs 同义的旧字段，保留以兼容仍在发 qb 的旧前端；两者同时提交时以 Prefs 为准。
    #[serde(default)]
    qb: Option<Map<String, Value>>,
}

impl SessionBody {
    /// 取本次提交的原生偏好通道。优先 Prefs（新名），回退 QB（旧名）。
    fn prefs(&self) -> Option<Map<String, Value>> {
        self.prefs.clone().or_else(|| self.qb.clone())
    }

    /// 是否提交了种子事件脚本钩子字段。
    fn touches_script_hooks(&self) -> bool {
        self.script_torrent_added_enabled.is_some()
            || self.script_torrent_added_filename.is_some()
            || self.script_torrent_done_enabled.is_some()
            || self.script_torrent_done_filename.is_some()
            || self.script_torrent_done_seeding_enabled.is_some()
            || self.script_torrent_done_seeding_filename.is_some()
    }

    /// 转换为驱动层补丁。
    fn patch(&self) -> SessionPatch {
        SessionPatch {
            download_dir: self.download_dir.clone(),
            speed_limit_down: self.speed_limit_down,
            speed_limit_down_on: self.speed_limit_down_on,
            speed_limit_up: self.speed_limit_up,
            speed_limit_up_on: self.speed_limit_up_on,
            alt_speed_down: self.alt_speed_down,
            alt_speed_up: self.alt_speed_up,
            alt_speed_enabled: self.alt_speed_enabled,
            start_added: self.start_added,
            peer_limit_global: self.peer_limit_global,
            pex_enabled: self.pex_enabled,
            dht_enabled: self.dht_enabled,
            lpd_enabled: self.lpd_enabled,
            utp_enabled: self.utp_enabled,
            seed_ratio_limit: self.seed_ratio_limit,
            encryption: self.encryption.clone(),
            download_queue_enabled: self.download_queue_enabled,
            download_queue_size: self.download_queue_size,
            seed_queue_enabled: self.seed_queue_enabled,
            seed_queue_size: self.seed_queue_size,
            queue_stalled_enabled: self.queue_stalled_enabled,
            queue_stalled_minutes: self.queue_stalled_minutes,
            blocklist_enabled: self.blocklist_enabled,
            blocklist_url: self.blocklist_url.clone(),
            port_forwarding_enabled: self.port_forwarding_enabled,
            incomplete_dir: self.incomplete_dir.clone(),
            incomplete_dir_enabled: self.incomplete_dir_enabled,
            cache_size_mb: self.cache_size_mb,
            alt_speed_time_enabled: self.alt_speed_time_enabled,
            alt_speed_time_begin: self.alt_speed_time_begin,
            alt_speed_time_end: self.alt_speed_time_end,
            alt_speed_time_day: self.alt_speed_time_day,
            script_torrent_added_enabled: self.script_torrent_added_enabled,
            script_torrent_added_filename: self.script_torrent_added_filename.clone(),
            script_torrent_done_enabled: self.script_torrent_done_enabled,
            script_torrent_done_filename: self.script_torrent_done_filename.clone(),
            script_torrent_done_seeding_enabled: self.script_torrent_done_seeding_enabled,
            script_torrent_done_seeding_filename: self.script_torrent_done_seeding_filename.clone(),
            default_trackers: self.default_trackers.clone(),
            rename_partial_files: self.rename_partial_files,
            trash_original_torrent_files: self.trash_original_torrent_files,
            idle_seeding_limit_enabled: self.idle_seeding_limit_enabled,
            idle_seeding_limit: self.idle_seeding_limit,
            peer_port: self.peer_port,
            peer_port_random_on_start: self.peer_port_random_on_start,
            qb: self.prefs(),
            ..Default::default()
        }
    }
}

/// 解析会话配置请求体并执行安全门槛检查。
/// 返回 Err 时已写出错误响应，调用方直接返回。
async fn bind_session(h: &Handler, body: Body) -> Result<SessionBody, Response> {
    let bytes = axum::body::to_bytes(body, usize::MAX)
        .await
        .map_err(|e| util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")))?;
    let body: SessionBody = serde_json::from_slice(&bytes)
        .map_err(|e| util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")))?;
    // Transmission 会在种子事件时以 Transmission 服务账号权限执行脚本钩子：
    // 任意设置 script-torrent-done-filename 等字段，配合添加种子把恶意可执行文件
    // 下载到磁盘再指定为钩子，可形成「下载即执行」的 RCE 链。与 systemCommand
    // 一致，要求部署具备认证边界（令牌鉴权或宿主网关统一认证）才允许修改脚本字段。
    // 按服务器索引的写入口径必须与这里一致，否则前端换一条路径就能绕过门槛。
    if body.touches_script_hooks() && h.api_token.is_empty() && !h.plat.security_policy().allow_embedding {
        return Err(util::err(
            StatusCode::FORBIDDEN,
            "脚本钩子设置需认证：请设置 API_TOKEN 启用令牌鉴权，或经宿主网关部署",
        ));
    }
    Ok(body)
}

/// PUT /api/session 更新会话配置（当前活动服务器）。
pub async fn set_session(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let body = match bind_session(&h, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Err(e) = h.rpc.set_session(body.patch()).await {
        return util::backend_err("更新会话失败", &e);
    }
    util::ok(json!({ "updated": true }))
}

/// GET /api/servers/:index/session 读取指定服务器的会话配置。
/// 聚合视图下设置面板用顶部标签在服务器之间切换，每台各读各的。
pub async fn get_server_session(
    State(h): State<Arc<Handler>>,
    Path(index): Path<String>,
) -> Response {
    let idx: i32 = match index.parse() {
        Ok(i) => i,
        Err(_) => return util::err(StatusCode::BAD_REQUEST, "无效的服务器索引"),
    };
    let (b, name, active) = {
        let guard = h.state.lock_read();
        let b = match h.member_backend_in(idx, &guard) {
            Ok(b) => b,
            Err(e) => return h.backend_error_response(&e),
        };
        let name = guard.servers[idx as usize].name.clone();
        let active = idx == h.active_server_index_in(&guard);
        (b, name, active)
    };
    let mut sess = match b.get_session().await {
        Ok(s) => s,
        Err(e) => return util::backend_err("获取会话信息失败", &e),
    };
    sess.r#type = b.kind().as_str().to_string();
    let caps = b.capabilities();
    sess.caps = Some(Box::new(caps));
    let schema = b.settings_schema().await;
    if !schema.is_empty() {
        sess.schema = Some(schema);
    }
    util::ok(json!({
        "index": idx,
        "name": name,
        "active": active,
        "session": sess,
    }))
}

/// PUT /api/servers/:index/session 更新指定服务器的会话配置。
pub async fn set_server_session(
    State(h): State<Arc<Handler>>,
    Path(index): Path<String>,
    body: Body,
) -> Response {
    let idx: i32 = match index.parse() {
        Ok(i) => i,
        Err(_) => return util::err(StatusCode::BAD_REQUEST, "无效的服务器索引"),
    };
    let b = match h.member_backend(idx) {
        Ok(b) => b,
        Err(e) => return h.backend_error_response(&e),
    };
    let body = match bind_session(&h, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Err(e) = b.set_session(body.patch()).await {
        return util::backend_err("更新会话失败", &e);
    }
    util::ok(json!({ "updated": true }))
}

// 引用保留：HandlerError 供错误映射使用。
#[allow(dead_code)]
type _ErrRef = HandlerError;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_maps_utp_lpd_pex() {
        let body: SessionBody =
            serde_json::from_str(r#"{"utpEnabled":false,"lpdEnabled":false,"pexEnabled":false}"#)
                .unwrap();
        let p = body.patch();
        assert_eq!(p.utp_enabled, Some(false));
        assert_eq!(p.lpd_enabled, Some(false));
        assert_eq!(p.pex_enabled, Some(false));
    }

    #[test]
    fn omitted_switches_stay_none() {
        let body: SessionBody = serde_json::from_str(r#"{"downloadDir":"/tmp"}"#).unwrap();
        let p = body.patch();
        assert_eq!(p.utp_enabled, None);
        assert_eq!(p.lpd_enabled, None);
    }
}
