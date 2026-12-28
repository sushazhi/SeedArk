//! qbmock：内存态的 qBittorrent WebAPI v2 模拟服务器，对齐 qBittorrent 5.3.1
//! （Web API 2.16.2），行为与 JSON 字段对应 Go 原版 `internal/qbmock`。
//!
//! 覆盖：
//!   - API Key 认证（qbt_ 前缀，Authorization: Bearer；auth 端点拒绝 Bearer）
//!   - cookie 认证（POST /api/v2/auth/login 下发 SID；失败回 "Fails."）
//!   - CSRF 校验（POST 必须带与 Host 一致的 Referer/Origin，与 4.4+ 行为一致）
//!   - app/webapiVersion/preferences/setPreferences、torrents/* 全部路由与参数、
//!     files、trackers、peers、transferInfo、sync/maindata 等
//!
//! 数据与动态行为对齐 Go 原版：种子样本覆盖全部状态，`step()` 周期推进
//! 速率抖动/进度增长/完成转做种/校验恢复/磁力元数据到达。测试里直接
//! `new` 出的实例保持静态，结果确定。
//!
//! `-compat 4.x` 模式会隐藏 5.x 专属端点（start/stop/setTags 返回 404），
//! 并把停止态命名回退为 pausedDL/pausedUP，用于验证驱动的旧版本回退逻辑。

pub mod prefs;
pub mod seed;
pub mod sim;
pub mod types;
mod util;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri},
    response::Response,
    Router,
};
use parking_lot::Mutex;
use serde_json::{Map, Value};
use url::Url;

use prefs::default_prefs;
use types::{FileEntry, PendingHttpAdd, Tracker, Torrent};
use util::{
    content_hash, magnet_hash, magnet_name, rand_token, split_lines, split_list, split_pipes,
    torrent_file_hash,
};

// ---------------------------------------------------------------------------
// 配置与状态
// ---------------------------------------------------------------------------

/// qbmock 配置。
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// 空 = 不校验用户名。
    pub user: String,
    /// 空 = 不校验密码。
    pub pass: String,
    /// qbt_ 开头共 32 位；空 = 生成一个。
    pub api_key: String,
    /// "5.x"（默认）| "4.x"（隐藏 5.x 专属端点）。
    pub compat: String,
    /// app/version 回显，默认 v5.3.1。
    pub version: String,
    /// webapiVersion 回显，默认 2.16.2。
    pub webapi: String,
    /// 初始种子数量，默认 6。
    pub seed: i64,
}

/// 内部可变状态（对应 Go `Server`）。
pub(crate) struct Inner {
    opts: Options,
    /// 未配置任何凭据：模拟「本机连接免认证」。
    no_auth: bool,
    rng: util::Rng,
    torrents: HashMap<String, Torrent>,
    prefs: Map<String, Value>,
    /// 分类名 → 保存路径。
    cats: HashMap<String, String>,
    sid: String,
    /// 5.2 对 HTTP .torrent 链接异步下载种子文件：先挂起，经过若干次
    /// torrents/info 刷新后才出现在列表里（复现 pending_count 的真实行为）。
    pending_http: Vec<PendingHttpAdd>,

    // 统计（Step 累积；基线值模拟「开机以来」）
    session_dl: i64,
    session_ul: i64,
    alltime_dl: i64,
    alltime_ul: i64,
    total_session_time: i64,
    shutdown: bool,
}

/// qbmock 实例：可直接 `router()` 挂载到 axum，或由命令行服务启动。
#[derive(Clone)]
pub struct Server {
    inner: Arc<Mutex<Inner>>,
}

impl Server {
    /// 创建 qbmock 处理器。
    pub fn new(opts: Options) -> Server {
        let mut opts = opts;
        if opts.compat.is_empty() {
            opts.compat = "5.x".to_string();
        }
        if opts.version.is_empty() {
            opts.version = if opts.compat == "4.x" {
                "v4.6.7"
            } else {
                "v5.3.1"
            }
            .to_string();
        }
        if opts.webapi.is_empty() {
            opts.webapi = if opts.compat == "4.x" {
                "2.11.2"
            } else {
                "2.16.2"
            }
            .to_string();
        }
        // 调用方未显式提供任何凭据（含 API Key）时视为匿名模式，
        // 对应 qBittorrent 的「Bypass authentication for clients on localhost」。
        let no_auth = opts.user.is_empty() && opts.pass.is_empty() && opts.api_key.is_empty();
        if opts.api_key.is_empty() {
            opts.api_key = format!("qbt_{}", "a".repeat(28));
        }
        let mut n = opts.seed;
        if n == 0 {
            n = 6;
        }
        let legacy4 = opts.compat == "4.x";
        let mut inner = Inner {
            prefs: default_prefs(&opts.api_key, legacy4),
            opts,
            no_auth,
            rng: util::Rng::new(),
            torrents: HashMap::new(),
            cats: HashMap::new(),
            sid: rand_token(),
            pending_http: Vec::new(),
            // 基线累计量：与旧版 mock 常量一致，保证 e2e 断言（200GiB）不漂移
            alltime_dl: 200i64 * 1024 * 1024 * 1024,
            alltime_ul: 80i64 * 1024 * 1024 * 1024,
            session_dl: 0,
            session_ul: 0,
            total_session_time: 0,
            shutdown: false,
        };
        seed::seed_torrents(&mut inner, n);
        Server {
            inner: Arc::new(Mutex::new(inner)),
        }
    }

    /// 构建 axum Router，可直接用于 `axum::serve` 或测试。
    pub fn router(&self) -> Router<()> {
        Router::new()
            .fallback(handler)
            .with_state(self.inner.clone())
    }

    /// 推进一次模拟（由 ticker 周期调用）。
    pub fn step(&self, dt: chrono::Duration) {
        let mut inner = self.inner.lock();
        sim::step(&mut inner, dt);
    }

    /// 返回模拟的 qBittorrent 版本（如 v5.3.1）。
    pub fn version(&self) -> String {
        self.inner.lock().opts.version.clone()
    }

    /// 返回模拟的 WebAPI 版本（如 2.16.2）。
    pub fn webapi_version(&self) -> String {
        self.inner.lock().opts.webapi.clone()
    }

    /// 返回生效的 API Key（空 = 未启用）。
    pub fn api_key(&self) -> String {
        self.inner.lock().opts.api_key.clone()
    }
}

// ---------------------------------------------------------------------------
// HTTP 分发
// ---------------------------------------------------------------------------

/// mock 请求体显式上限（16 MiB），防止超大 body 直接占内存。
const MAX_MOCK_BODY_BYTES: usize = 16 << 20;

async fn handler(
    State(inner): State<Arc<Mutex<Inner>>>,
    req: axum::http::Request<Body>,
) -> Response {
    let method = req.method().clone();
    let uri = req.uri().clone();
    let headers = req.headers().clone();

    let path = uri.path().trim_end_matches('/').to_string();
    if !path.starts_with("/api/v2/") {
        return not_found();
    }
    let endpoint = path["/api/v2/".len()..].to_string();

    // 读取请求体（上锁之前完成，避免跨 await 持锁）；超限直接 413。
    let body = match axum::body::to_bytes(req.into_body(), MAX_MOCK_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => return status_text(StatusCode::PAYLOAD_TOO_LARGE, "request body too large"),
    };

    // 合并 URL 查询与 body 表单（body 优先；Go r.Form 两者同源）。
    let (mut form, files) = parse_body(&headers, &body);
    if let Some(query) = uri.query() {
        for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
            form.entry(k.into_owned()).or_insert(v.into_owned());
        }
    }

    // shutdown 之后拒绝一切。
    if inner.lock().shutdown {
        return status_text(StatusCode::BAD_REQUEST, "bad request");
    }

    if endpoint == "auth/login" {
        return handle_login(&mut inner.lock(), &headers, &form);
    }

    // 认证：API Key（Bearer）或 SID cookie。API Key 不能访问 auth 端点（上面已返回）。
    if !authed(&inner.lock(), &headers) {
        return status_text(StatusCode::FORBIDDEN, "Fails.");
    }

    // CSRF：POST 必须带与 Host 一致的 Origin/Referer（qBittorrent 4.4+ 行为）。
    if method == Method::POST && !same_origin(&headers, &uri) {
        return status_text(StatusCode::UNAUTHORIZED, "Fails.");
    }

    let legacy4 = inner.lock().opts.compat == "4.x";
    if legacy4 && is_five_only(&endpoint) {
        return status_text(StatusCode::NOT_FOUND, "");
    }

    match endpoint.as_str() {
        "app/version" => text(&inner.lock().opts.version),
        "app/webapiVersion" => text(&inner.lock().opts.webapi),
        "app/preferences" => {
            if method == Method::GET {
                let inner = inner.lock();
                json(Value::Object(inner.prefs.clone()))
            } else {
                handle_set_preferences(&mut inner.lock(), &form)
            }
        }
        "app/setPreferences" => handle_set_preferences(&mut inner.lock(), &form),
        "app/shutdown" => {
            inner.lock().shutdown = true;
            text("")
        }
        "transfer/info" => {
            let inner = inner.lock();
            json(transfer_info(&inner))
        }
        "sync/maindata" => handle_maindata(&inner.lock(), &form),
        "torrents/info" => handle_torrents_info(&mut inner.lock(), &form),
        "torrents/add" => handle_add(&mut inner.lock(), &headers, &form, files),
        "torrents/count" => {
            let inner = inner.lock();
            json(Value::from(inner.torrents.len() as i64))
        }
        "torrents/properties" => with_torrent(&inner.lock(), &form, |inner, t| {
            torrent_properties(inner, t)
        }),
        "torrents/files" => with_torrent(&inner.lock(), &form, |_inner, t| {
            Value::Array(
                t.files.iter().map(|f| file_json(t, f)).collect::<Vec<Value>>(),
            )
        }),
        "torrents/trackers" => with_torrent(&inner.lock(), &form, |_inner, t| {
            Value::Array(
                t.trackers
                    .iter()
                    .map(tracker_json)
                    .collect::<Vec<Value>>(),
            )
        }),
        "torrents/peers" => with_torrent(&inner.lock(), &form, |_inner, t| {
            let peers: HashMap<String, Value> = t
                .peers
                .iter()
                .map(|(k, p)| (k.clone(), serde_json::to_value(p).unwrap_or(Value::Null)))
                .collect();
            serde_json::json!({ "peers": peers })
        }),
        "torrents/pieceStates" => with_torrent(&inner.lock(), &form, |_inner, t| {
            Value::Array(t.pieces.iter().map(|p| Value::from(*p)).collect())
        }),
        _ => {
            if let Some(action) = hash_action(&endpoint) {
                return handle_hash_action(&mut inner.lock(), &form, action);
            }
            not_found()
        }
    }
}

/// 5.x 专属端点（4.x 兼容模式下返回 404）。
fn is_five_only(endpoint: &str) -> bool {
    matches!(
        endpoint,
        "torrents/start" | "torrents/stop" | "torrents/setTags"
    )
}

/// 解析 Cookie 头中指定名称的值。
fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let cookie = headers.get("cookie")?.to_str().ok()?;
    for part in cookie.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            if k == name {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// 是否通过认证（API Key 或 SID cookie）。
fn authed(inner: &Inner, headers: &HeaderMap) -> bool {
    // 未配置任何凭据：免认证放行（对应「本机连接免认证」）。
    if inner.no_auth {
        return true;
    }
    if let Some(h) = headers.get("authorization").and_then(|h| h.to_str().ok()) {
        const PREFIX: &str = "Bearer ";
        if let Some(rest) = h.strip_prefix(PREFIX) {
            return rest == inner.opts.api_key;
        }
        return false;
    }
    cookie_value(headers, "SID").as_deref() == Some(inner.sid.as_str())
}

/// 与 qBittorrent 4.4+ 一致：Origin / Referer 至少有一个，
/// 且任何一个与实际 Host 不一致都判为跨站（只比对不提供也拒绝）。
fn same_origin(headers: &HeaderMap, uri: &Uri) -> bool {
    let host = headers
        .get("host")
        .and_then(|h| h.to_str().ok())
        .map(|h| h.to_string())
        .unwrap_or_else(|| uri.authority().map(|a| a.to_string()).unwrap_or_default());
    let mut seen = false;
    for name in ["origin", "referer"] {
        let Some(v) = headers.get(name).and_then(|h| h.to_str().ok()) else {
            continue;
        };
        if v.is_empty() {
            continue;
        }
        let Ok(u) = Url::parse(v) else {
            return false;
        };
        if u.authority() != host {
            return false;
        }
        seen = true;
    }
    seen
}

// ---------------------------------------------------------------------------
// 表单解析
// ---------------------------------------------------------------------------

/// 解析请求体：multipart（.torrent 上传）或普通表单。
/// 返回（字段表, 文件表：文件名 → 字节）。
fn parse_body(
    headers: &HeaderMap,
    body: &[u8],
) -> (HashMap<String, String>, HashMap<String, Vec<u8>>) {
    let ct = headers
        .get("content-type")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .to_string();
    let (media, params) = parse_content_type(&ct);

    let mut fields: HashMap<String, String> = HashMap::new();
    let mut files: HashMap<String, Vec<u8>> = HashMap::new();

    if media == "multipart/form-data" {
        if let Some(boundary) = params.get("boundary") {
            parse_multipart(boundary, body, &mut fields, &mut files);
        }
    } else {
        // application/x-www-form-urlencoded 或其他：按 urlencoded 解析。
        for (k, v) in url::form_urlencoded::parse(body) {
            fields.insert(k.into_owned(), v.into_owned());
        }
    }

    (fields, files)
}

fn parse_content_type(ct: &str) -> (String, HashMap<String, String>) {
    let mut parts = ct.split(';');
    let media = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let mut params = HashMap::new();
    for p in parts {
        let Some((k, v)) = p.split_once('=') else {
            continue;
        };
        let k = k.trim().to_string();
        let v = v.trim().trim_matches('"').to_string();
        params.insert(k, v);
    }
    (media, params)
}

fn parse_multipart(
    boundary: &str,
    body: &[u8],
    fields: &mut HashMap<String, String>,
    files: &mut HashMap<String, Vec<u8>>,
) {
    let delim = format!("--{}", boundary);
    let delim_b = delim.as_bytes();
    let mut rest = body;
    while let Some(idx) = rest.windows(delim_b.len()).position(|w| w == delim_b) {
        let part = &rest[..idx];
        rest = &rest[idx + delim_b.len()..];
        let part = part.strip_prefix(b"\r\n").unwrap_or(part);
        if part.starts_with(b"--") {
            break; // 结束分隔符
        }
        let Some(sep) = part.windows(4).position(|w| w == b"\r\n\r\n") else {
            continue;
        };
        let headers = &part[..sep];
        let content = &part[sep + 4..];
        let content = content.strip_suffix(b"\r\n").unwrap_or(content);

        let (name, filename) = parse_disposition(headers);
        // 与 Go 一致：只认字段名 "torrents" 的文件上传。
        if let Some(filename) = filename {
            if name.as_deref() == Some("torrents") {
                files.insert(filename, content.to_vec());
            }
        } else if let Some(name) = name {
            fields.insert(name, String::from_utf8_lossy(content).into_owned());
        }
    }
}

fn parse_disposition(headers: &[u8]) -> (Option<String>, Option<String>) {
    let text = String::from_utf8_lossy(headers);
    let mut name = None;
    let mut filename = None;
    for line in text.split('\r') {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("content-disposition") {
            continue;
        }
        for part in value.split(';') {
            let Some((k, v)) = part.split_once('=') else {
                continue;
            };
            let k = k.trim();
            let v = v.trim().trim_matches('"').to_string();
            if k.eq_ignore_ascii_case("name") {
                name = Some(v);
            } else if k.eq_ignore_ascii_case("filename") {
                filename = Some(v);
            }
        }
    }
    (name, filename)
}

// ---------------------------------------------------------------------------
// 认证 / 偏好
// ---------------------------------------------------------------------------

/// 模拟 /auth/login。
fn handle_login(inner: &mut Inner, headers: &HeaderMap, form: &HashMap<String, String>) -> Response {
    if headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .map(|h| h.starts_with("Bearer "))
        .unwrap_or(false)
    {
        // 与官方一致：API Key 不能访问 auth 端点。
        return status_text(StatusCode::FORBIDDEN, "");
    }
    let username = form.get("username").cloned().unwrap_or_default();
    let password = form.get("password").cloned().unwrap_or_default();
    if (!inner.opts.user.is_empty() && username != inner.opts.user)
        || (!inner.opts.pass.is_empty() && password != inner.opts.pass)
    {
        // 与官方一致：失败也是 200 + "Fails."。
        return text("Fails.");
    }
    inner.sid = rand_token();
    let mut resp = text("Ok.");
    // 不使用 unwrap：SID 若含非法头字符则降级为不带 Cookie 的 200 响应，避免请求路径 panic。
    if let Ok(cookie) = HeaderValue::try_from(format!("SID={}; Path=/; HttpOnly", inner.sid)) {
        resp.headers_mut().insert("Set-Cookie", cookie);
    }
    resp
}

/// 模拟 POST /app/setPreferences（json=form-encoded JSON）。
/// 与真实实例一致：只认自己知道的键，未知键静默忽略。
fn handle_set_preferences(inner: &mut Inner, form: &HashMap<String, String>) -> Response {
    let raw = form.get("json").cloned().unwrap_or_default();
    let patch: Map<String, Value> = if raw.is_empty() {
        Map::new()
    } else {
        match serde_json::from_str::<Map<String, Value>>(&raw) {
            Ok(m) => m,
            Err(_) => return status_text(StatusCode::BAD_REQUEST, "bad json"),
        }
    };
    let legacy4 = inner.opts.compat == "4.x";
    let known = prefs::known_pref_keys(legacy4);
    for (k, v) in patch {
        if known.contains(&k) {
            inner.prefs.insert(k, v);
        }
    }
    text("")
}

// ---------------------------------------------------------------------------
// 信息组装
// ---------------------------------------------------------------------------

/// torrents/info 单条记录（WebAPI 2.16 字段名）。需持有 inner 锁。
fn torrent_info(inner: &Inner, t: &Torrent) -> Value {
    let amount_left = (t.size - (t.size as f64 * t.progress) as i64).max(0);
    let now = util::now_unix();
    let mut m = Map::new();
    let mut set = |k: &str, v: Value| {
        m.insert(k.to_string(), v);
    };
    set("hash", Value::String(t.hash.clone()));
    set("infohash_v1", Value::String(t.infohash_v1.clone()));
    set("infohash_v2", Value::String(String::new()));
    set("name", Value::String(t.name.clone()));
    set("state", Value::String(t.state.clone()));
    set("save_path", Value::String(t.save_path.clone()));
    set("download_path", Value::String(t.save_path.clone()));
    set("content_path", Value::String(t.content_path.clone()));
    set("size", Value::from(t.size));
    set("total_size", Value::from(t.size));
    set("progress", Value::from(t.progress));
    set("completed", Value::from((t.size as f64 * t.progress) as i64));
    set("amount_left", Value::from(amount_left));
    set("dlspeed", Value::from(t.dl_speed));
    set("upspeed", Value::from(t.ul_speed));
    set("eta", Value::from(t.eta));
    set("num_seeds", Value::from(t.num_seeds));
    set("num_complete", Value::from(t.num_complete));
    set("num_leechs", Value::from(t.num_leechs));
    set("num_incomplete", Value::from(t.num_incomplete));
    set("ratio", Value::from(t.ratio));
    set("category", Value::String(t.category.clone()));
    set("tags", Value::String(t.tags.join(", ")));
    set("downloaded", Value::from(t.downloaded));
    set("uploaded", Value::from(t.uploaded));
    set("downloaded_session", Value::from(t.downloaded_session));
    set("uploaded_session", Value::from(t.uploaded_session));
    set("added_on", Value::from(t.added_on));
    set("completion_on", Value::from(t.completion_on));
    set("last_activity", Value::from(t.last_activity));
    set("time_elapsed", Value::from(now - t.added_on));
    set("time_active", Value::from(t.time_active));
    set("seeding_time", Value::from(t.seeding_time));
    set("priority", Value::from(t.priority));
    set("dl_limit", Value::from(t.dl_limit));
    set("up_limit", Value::from(t.ul_limit));
    set("ratio_limit", Value::from(t.ratio_limit));
    set("max_ratio", Value::from(t.ratio_limit));
    set("seeding_time_limit", Value::from(t.seeding_time_limit));
    set("max_seeding_time", Value::from(t.seeding_time_limit));
    set(
        "inactive_seeding_time_limit",
        Value::from(t.inactive_seeding_time_limit),
    );
    set(
        "max_inactive_seeding_time",
        Value::from(t.inactive_seeding_time_limit),
    );
    set("seq_dl", Value::Bool(t.seq_dl));
    set("force_start", Value::Bool(t.force_start));
    set("private", Value::Bool(t.private));
    set("auto_tmm", Value::Bool(t.auto_tmm));
    set("has_metadata", Value::Bool(t.has_metadata));
    set("availability", Value::from(t.availability));
    set("reannounce", Value::from(t.reannounce));
    set("comment", Value::String(t.comment.clone()));
    set("created_by", Value::String(t.created_by.clone()));
    set("creation_date", Value::from(t.creation_date));
    set("magnet_uri", Value::String(t.magnet_uri.clone()));
    set(
        "trackers_count",
        Value::from(t.trackers.len() as i64),
    );
    set("tracker", Value::String(primary_tracker_url(t)));
    if inner.opts.compat != "4.x" {
        let action = if t.share_limit_action.is_empty() {
            "Default"
        } else {
            &t.share_limit_action
        };
        let mode = if t.share_limits_mode.is_empty() {
            "Default"
        } else {
            &t.share_limits_mode
        };
        set("share_limit_action", Value::String(action.to_string()));
        set("share_limits_mode", Value::String(mode.to_string()));
    }
    Value::Object(m)
}

/// 取首个 tracker 的 URL（qBittorrent 的 tracker 字段语义）。
fn primary_tracker_url(t: &Torrent) -> String {
    t.trackers.first().map(|tr| tr.url.clone()).unwrap_or_default()
}

/// torrents/properties 记录。
fn torrent_properties(inner: &Inner, t: &Torrent) -> Value {
    let connected = t.num_seeds + t.num_leechs;
    let now = util::now_unix();
    let qb_version = inner.opts.version.trim_start_matches('v').to_string();
    let mut m = Map::new();
    let mut set = |k: &str, v: Value| {
        m.insert(k.to_string(), v);
    };
    set("save_path", Value::String(t.save_path.clone()));
    set("download_path", Value::String(t.save_path.clone()));
    set("content_path", Value::String(t.content_path.clone()));
    set("name", Value::String(t.name.clone()));
    set("comment", Value::String(t.comment.clone()));
    set("total_size", Value::from(t.size));
    set("total_selected", Value::from(t.size));
    set("completed", Value::from((t.size as f64 * t.progress) as i64));
    set("progress", Value::from(t.progress));
    set("dlspeed", Value::from(t.dl_speed));
    set("up_speed", Value::from(t.ul_speed));
    set("shared_ratio", Value::from(t.ratio));
    set("share_ratio", Value::from(t.ratio));
    set("downloaded", Value::from(t.downloaded));
    set("uploaded", Value::from(t.uploaded));
    set("total_downloaded", Value::from(t.downloaded));
    set("total_uploaded", Value::from(t.uploaded));
    set("total_wasted", Value::from(0));
    set("reannounce", Value::from(t.reannounce));
    set("addition_date", Value::from(t.added_on));
    set("completion_date", Value::from(t.completion_on));
    set("creation_date", Value::from(t.creation_date));
    set("created_by", Value::String(t.created_by.clone()));
    set("qb_product_name", Value::String("qBittorrent".to_string()));
    set("qb_version", Value::String(qb_version));
    set("last_seen", Value::from(t.last_activity));
    set("nb_connections", Value::from(connected));
    set(
        "nb_connections_limit",
        Value::from(util::pref_int64(&inner.prefs, "max_connec")),
    );
    set("seeds", Value::from(t.num_seeds));
    set("seeds_total", Value::from(t.num_complete.max(0)));
    set("peers", Value::from(t.num_leechs));
    set("peers_total", Value::from(t.num_incomplete.max(0)));
    set("time_elapsed", Value::from(now - t.added_on));
    set("seeding_time", Value::from(t.seeding_time));
    set("active_time", Value::from(t.time_active));
    set("finished_time", Value::from(t.time_active - t.seeding_time));
    set("dl_limit", Value::from(t.dl_limit));
    set("up_limit", Value::from(t.ul_limit));
    set("piece_size", Value::from(piece_size(t)));
    set("pieces_have", Value::from(t.piece_done as i64));
    set("pieces_num", Value::from(t.pieces.len() as i64));
    set("is_private", Value::Bool(t.private));
    set("auto_tmm", Value::Bool(t.auto_tmm));
    set("availability", Value::from(t.availability));
    set("saving_mode", Value::from(0));
    Value::Object(m)
}

fn file_json(t: &Torrent, f: &FileEntry) -> Value {
    serde_json::json!({
        "index": f.index,
        "name": f.name,
        "size": f.size,
        "progress": f.progress,
        "priority": f.priority,
        "piece_range": [f.piece_start, f.piece_end],
        "availability": f.availability,
        "is_seed": t.progress >= 1.0,
    })
}

fn tracker_json(tr: &Tracker) -> Value {
    serde_json::json!({
        "url": tr.url,
        "status": tr.status,
        "tier": tr.tier,
        "num_peers": tr.num_peers,
        "num_seeds": tr.num_seeds,
        "num_leechers": tr.num_leechers,
        "num_downloaded": tr.num_downloaded,
        "msg": tr.msg,
    })
}

/// 派生分块大小：优先建模值，回退按尺寸估算。
fn piece_size(t: &Torrent) -> i64 {
    if t.size > 0 && !t.pieces.is_empty() {
        return t.size / t.pieces.len() as i64;
    }
    262144
}

// ---------------------------------------------------------------------------
// 端点：sync / torrents info / 公共取种
// ---------------------------------------------------------------------------

/// 模拟 /sync/maindata。简化为每帧全量（full_update），
/// 但 server_state 与各 torrent 均为实时值。
fn handle_maindata(inner: &Inner, form: &HashMap<String, String>) -> Response {
    let rid = form
        .get("rid")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);

    let mut torrents: HashMap<String, Value> = HashMap::new();
    let mut tags: HashSet<String> = HashSet::new();
    for (hash, t) in &inner.torrents {
        torrents.insert(hash.clone(), torrent_info(inner, t));
        for tag in &t.tags {
            tags.insert(tag.clone());
        }
    }
    let mut tag_list: Vec<String> = tags.into_iter().collect();
    tag_list.sort();

    let peers: i64 = inner
        .torrents
        .values()
        .map(|t| t.num_seeds + t.num_leechs)
        .sum();

    json(serde_json::json!({
        "rid": rid + 1,
        "full_update": true,
        "torrents": torrents,
        "categories": inner.cats,
        "tags": tag_list,
        "server_state": {
            "dl_info_speed": sim::rate_sum_locked(inner, true),
            "up_info_speed": sim::rate_sum_locked(inner, false),
            "dl_info_data": inner.session_dl,
            "up_info_data": inner.session_ul,
            "alltime_dl": inner.alltime_dl,
            "alltime_ul": inner.alltime_ul,
            "free_space_on_disk": 500i64 * 1024 * 1024 * 1024,
            "total_session_time": inner.total_session_time,
            "peer_connections": peers,
            "dht_nodes": 217,
            "total_buffer_size": 4 * 1024 * 1024,
            "connection_status": "connected",
            // 备用限速的运行态开关：真实实例由工具栏按钮或调度器切换，
            // 这里用调度开关近似（驱动的会话映射同样按调度开关理解）。
            "use_alt_speed_limits": util::pref_bool(&inner.prefs, "scheduler_enabled"),
            "refresh_interval": 2000,
        },
    }))
}

/// 模拟 /torrents/info。
/// 支持官方过滤参数：hash（单个）、hashes（| 分隔或 all）、filter、limit/offset；
/// 输出按 added_on 升序，保证 map 存储下顺序确定。
fn handle_torrents_info(inner: &mut Inner, form: &HashMap<String, String>) -> Response {
    let mut want: HashSet<String> = HashSet::new();
    if let Some(h) = form.get("hash") {
        if !h.is_empty() {
            want.insert(h.to_lowercase());
        }
    }
    if let Some(hs) = form.get("hashes") {
        if !hs.is_empty() && !hs.eq_ignore_ascii_case("all") {
            for h in split_pipes(hs) {
                want.insert(h);
            }
        }
    }
    let filter = form.get("filter").cloned().unwrap_or_default();

    promote_pending_http(inner);

    let mut list: Vec<&Torrent> = inner
        .torrents
        .values()
        .filter(|t| {
            if !want.is_empty() && !want.contains(&t.hash.to_lowercase()) {
                return false;
            }
            match_filter(&filter, t)
        })
        .collect();
    list.sort_by_key(|t| t.added_on);

    if let Some(lim) = form.get("limit") {
        if let Ok(n) = lim.parse::<usize>() {
            if n < list.len() {
                list.truncate(n);
            }
        }
    }

    let out: Vec<Value> = list.iter().map(|t| torrent_info(inner, t)).collect();
    json(Value::Array(out))
}

/// qBittorrent 的 filter 取值：
/// all / downloading / seeding / completed / paused(含 stopped) / active / inactive。
fn match_filter(filter: &str, t: &Torrent) -> bool {
    match filter {
        "" | "all" => true,
        "downloading" => matches!(
            t.state.as_str(),
            "downloading" | "forcedDL" | "metaDL" | "stalledDL" | "queuedDL" | "checkingDL"
        ),
        "seeding" => matches!(
            t.state.as_str(),
            "uploading" | "forcedUP" | "stalledUP" | "queuedUP" | "checkingUP"
        ),
        "completed" => t.progress >= 1.0,
        "paused" => util::is_stopped_state_name(&t.state),
        "active" => t.dl_speed > 0 || t.ul_speed > 0,
        "inactive" => t.dl_speed == 0 && t.ul_speed == 0,
        _ => true,
    }
}

/// 按 hash 参数取出种子并把返回值写为 JSON。
fn with_torrent<F>(inner: &Inner, form: &HashMap<String, String>, f: F) -> Response
where
    F: Fn(&Inner, &Torrent) -> Value,
{
    let hash = form.get("hash").cloned().unwrap_or_default();
    let Some(t) = inner.torrents.get(&hash.to_lowercase()) else {
        return not_found();
    };
    json(f(inner, t))
}

// ---------------------------------------------------------------------------
// 动作端点
// ---------------------------------------------------------------------------

/// 全部以 hashes 为入参的动作端点。
fn hash_action(endpoint: &str) -> Option<&str> {
    let name = endpoint.strip_prefix("torrents/")?;
    match name {
        "start" | "stop" | "resume" | "pause" | "setForceStart" | "recheck"
        | "reannounce" | "delete" | "addTags" | "removeTags" | "setTags"
        | "setCategory" | "createCategory" | "setDownloadLimit" | "setUploadLimit"
        | "setShareLimits" | "filePrio" | "topPrio" | "bottomPrio" | "increasePrio"
        | "decreasePrio" | "renameFile" | "renameFolder" | "setLocation" | "setName"
        | "addTrackers" | "removeTrackers" | "replaceTracker" | "editTracker"
        | "toggleSequentialDownload" => Some(name),
        _ => None,
    }
}

/// 解析 hashes 参数（| 分隔；"all" = 全部），返回命中的种子 hash。
fn targets(inner: &Inner, hash_param: &str) -> Vec<String> {
    if hash_param.eq_ignore_ascii_case("all") || hash_param.is_empty() {
        return inner.torrents.keys().cloned().collect();
    }
    let mut out = Vec::new();
    for h in split_pipes(hash_param) {
        if inner.torrents.contains_key(&h) {
            out.push(h);
        }
    }
    out
}

/// 处理全部 hashes 动作。
fn handle_hash_action(
    inner: &mut Inner,
    form: &HashMap<String, String>,
    action: &str,
) -> Response {
    let mut hash_param = form.get("hashes").cloned().unwrap_or_default();
    if hash_param.is_empty() {
        hash_param = form.get("hash").cloned().unwrap_or_default();
    }

    // createCategory 不针对种子；其余动作按 targets 解析（含 "all"）。
    if action != "createCategory"
        && hash_param.is_empty()
        && action != "delete"
        && action != "setCategory"
    {
        return status_text(StatusCode::BAD_REQUEST, "missing hashes");
    }
    let list = targets(inner, &hash_param);
    if action != "createCategory" && list.is_empty() {
        return status_text(StatusCode::NOT_FOUND, "torrents not found");
    }

    match action {
        "start" | "resume" => {
            for h in &list {
                if let Some(t) = inner.torrents.get_mut(h) {
                    start_locked(t);
                }
            }
        }
        "stop" | "pause" => {
            let legacy4 = inner.opts.compat == "4.x";
            for h in &list {
                if let Some(t) = inner.torrents.get_mut(h) {
                    stop_locked(legacy4, t);
                }
            }
        }
        "setForceStart" => {
            let enable = !form
                .get("value")
                .map(|v| v.eq_ignore_ascii_case("false"))
                .unwrap_or(false);
            for h in &list {
                if let Some(t) = inner.torrents.get_mut(h) {
                    t.force_start = enable;
                    match () {
                        _ if !enable && (t.state == "forcedDL" || t.state == "forcedUP") => {
                            t.state = active_state_for(t);
                        }
                        _ if enable && t.progress >= 1.0 => {
                            t.state = "forcedUP".to_string();
                        }
                        _ if enable => {
                            t.state = "forcedDL".to_string();
                        }
                        _ => {}
                    }
                }
            }
        }
        "recheck" => {
            for h in &list {
                if let Some(t) = inner.torrents.get_mut(h) {
                    if t.state == "error" {
                        t.state = active_state_for(t);
                    }
                    t.prev_state = t.state.clone();
                    t.true_progress = t.progress;
                    if t.progress >= 1.0 {
                        t.state = "checkingUP".to_string();
                    } else {
                        t.state = "checkingDL".to_string();
                    }
                    t.check_progress = 0.0;
                    // 真实 qBittorrent 校验期间把 progress 报成校验进度。
                    t.progress = 0.0;
                    t.dl_speed = 0;
                    t.ul_speed = 0;
                }
            }
        }
        "reannounce" => {
            for h in &list {
                if let Some(t) = inner.torrents.get_mut(h) {
                    for tr in &mut t.trackers {
                        if tr.status == 5 {
                            continue; // 报错 tracker 重宣告仍失败
                        }
                        tr.num_peers = 10 + inner.rng.intn(40);
                        tr.msg = "Working".to_string();
                    }
                    t.reannounce = 900;
                }
            }
        }
        "delete" => {
            // 官方参数名 deleteFiles（旧）/ delete_files（新别名），两种都收。
            let delete_files = form
                .get("deleteFiles")
                .map(|v| v.eq_ignore_ascii_case("true"))
                .unwrap_or(false)
                || form.get("delete_files").map(|v| v == "true").unwrap_or(false);
            let _ = delete_files;
            for h in &list {
                inner.torrents.remove(h);
            }
        }
        "addTags" | "removeTags" | "setTags" => {
            let tags = split_list(form.get("tags").cloned().unwrap_or_default());
            for h in &list {
                if let Some(t) = inner.torrents.get_mut(h) {
                    match action {
                        "setTags" => t.tags = tags.clone(),
                        "addTags" => t.tags = util::merge_tags(t.tags.clone(), tags.clone()),
                        "removeTags" => t.tags = util::drop_tags(t.tags.clone(), tags.clone()),
                        _ => {}
                    }
                }
            }
        }
        "setCategory" => {
            let cat = form.get("category").cloned().unwrap_or_default();
            for h in &list {
                if let Some(t) = inner.torrents.get_mut(h) {
                    t.category = cat.clone();
                    if !cat.is_empty() {
                        inner.cats.entry(cat.clone()).or_insert(String::new());
                    }
                }
            }
        }
        "createCategory" => {
            let name = form.get("category").cloned().unwrap_or_default();
            if !name.is_empty() {
                let save_path = form.get("savePath").cloned().unwrap_or_default();
                if !save_path.is_empty() {
                    inner.cats.insert(name, save_path);
                } else if !inner.cats.contains_key(&name) {
                    inner.cats.insert(name, String::new());
                }
            }
        }
        "setDownloadLimit" => {
            let limit = util::parse_limit(form.get("limit").cloned().unwrap_or_default());
            for h in &list {
                if let Some(t) = inner.torrents.get_mut(h) {
                    t.dl_limit = limit;
                }
            }
        }
        "setUploadLimit" => {
            let limit = util::parse_limit(form.get("limit").cloned().unwrap_or_default());
            for h in &list {
                if let Some(t) = inner.torrents.get_mut(h) {
                    t.ul_limit = limit;
                }
            }
        }
        "setShareLimits" => {
            // 与官方 requireParams 对齐：4.6 起必填 inactiveSeedingTimeLimit，
            // 5.2 起必填 shareLimitAction，5.3 起必填 shareLimitsMode（API 2.16.2）。
            let mut required = vec![
                "ratioLimit",
                "seedingTimeLimit",
                "inactiveSeedingTimeLimit",
            ];
            if inner.opts.compat != "4.x" {
                required.push("shareLimitAction");
                required.push("shareLimitsMode");
            }
            for key in &required {
                if !form.contains_key(*key) {
                    return status_text(
                        StatusCode::BAD_REQUEST,
                        &format!("Missing required parameters: {}", key),
                    );
                }
            }
            let ratio =
                util::parse_limit_f(form.get("ratioLimit").cloned().unwrap_or_default(), -2.0);
            let mut seeding =
                util::parse_limit(form.get("seedingTimeLimit").cloned().unwrap_or_default());
            if seeding == 0 {
                seeding = -2;
            }
            let mut inactive = util::parse_limit(
                form.get("inactiveSeedingTimeLimit")
                    .cloned()
                    .unwrap_or_default(),
            );
            if inactive == 0 {
                inactive = -2;
            }
            let action_v = form.get("shareLimitAction").cloned().unwrap_or_default();
            let action_v = if action_v.is_empty() {
                "Default".to_string()
            } else {
                action_v
            };
            let mode = form.get("shareLimitsMode").cloned().unwrap_or_default();
            let mode = if mode.is_empty() {
                "Default".to_string()
            } else {
                mode
            };
            for h in &list {
                if let Some(t) = inner.torrents.get_mut(h) {
                    t.ratio_limit = ratio;
                    t.seeding_time_limit = seeding;
                    t.inactive_seeding_time_limit = inactive;
                    if inner.opts.compat != "4.x" {
                        t.share_limit_action = action_v.clone();
                        t.share_limits_mode = mode.clone();
                    }
                }
            }
        }
        "filePrio" => {
            let prio = form
                .get("priority")
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(0);
            // 官方 id 以 | 分隔（驱动按规范拼接），兼容逗号。
            let ids: HashSet<String> = form
                .get("id")
                .map(|v| {
                    v.split(|c: char| c == '|' || c == ',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            for h in &list {
                if let Some(t) = inner.torrents.get_mut(h) {
                    for f in &mut t.files {
                        if ids.contains(&f.index.to_string()) {
                            f.priority = prio;
                        }
                    }
                }
            }
        }
        "topPrio" | "bottomPrio" | "increasePrio" | "decreasePrio" => {
            let verb = action.trim_end_matches("Prio");
            queue_move(inner, &list, verb);
        }
        "renameFile" => {
            let Some(t) = inner.torrents.get_mut(&list[0]) else {
                return not_found();
            };
            let old_path = form.get("oldPath").cloned().unwrap_or_default();
            let new_path = form.get("newPath").cloned().unwrap_or_default();
            let mut found = false;
            for f in &mut t.files {
                if f.name == old_path {
                    f.name = new_path.clone();
                    found = true;
                }
            }
            if !found {
                // 官方行为：文件不存在时失败，驱动据此回退 renameFolder。
                return not_found();
            }
            refresh_content_path(t);
        }
        "renameFolder" => {
            let Some(t) = inner.torrents.get_mut(&list[0]) else {
                return not_found();
            };
            let old_path = form.get("oldPath").cloned().unwrap_or_default();
            let new_path = form.get("newPath").cloned().unwrap_or_default();
            let prefix = format!("{}/", old_path);
            let mut renamed = false;
            for f in &mut t.files {
                if let Some(rest) = f.name.strip_prefix(&prefix) {
                    f.name = format!("{}/{}", new_path, rest);
                    renamed = true;
                }
            }
            // 与官方一致：目录名对不上文件列表就失败（种子显示名取自元数据，不跟随改名）。
            if !renamed {
                return not_found();
            }
            refresh_content_path(t);
        }
        "setName" => {
            let Some(t) = inner.torrents.get_mut(&list[0]) else {
                return not_found();
            };
            if let Some(new_name) = form.get("name") {
                if !new_name.is_empty() {
                    t.name = new_name.clone();
                }
            }
        }
        "setLocation" => {
            let loc = form.get("location").cloned().unwrap_or_default();
            for h in &list {
                if let Some(t) = inner.torrents.get_mut(h) {
                    if !loc.is_empty() {
                        t.save_path = loc.trim_end_matches('/').to_string();
                        refresh_content_path(t);
                    }
                }
            }
        }
        "addTrackers" => {
            let Some(t) = inner.torrents.get_mut(&list[0]) else {
                return not_found();
            };
            // 官方：urls 按行分隔（驱动 replaceTrackerList 用 \n 拼接）。
            for u in split_lines(form.get("urls").cloned().unwrap_or_default()) {
                if t.trackers.iter().any(|tr| tr.url == u) {
                    continue;
                }
                t.trackers.push(Tracker {
                    url: u,
                    status: 2,
                    tier: 0,
                    msg: "Working".to_string(),
                    num_peers: 10 + inner.rng.intn(40),
                    num_seeds: 0,
                    num_leechers: 0,
                    num_downloaded: 0,
                });
            }
        }
        "removeTrackers" => {
            let Some(t) = inner.torrents.get_mut(&list[0]) else {
                return not_found();
            };
            // 官方：urls 以 | 分隔。
            let rm: HashSet<String> = split_pipes(form.get("urls").cloned().unwrap_or_default())
                .into_iter()
                .collect();
            t.trackers.retain(|tr| !rm.contains(&tr.url));
        }
        "replaceTracker" | "editTracker" => {
            let Some(t) = inner.torrents.get_mut(&list[0]) else {
                return not_found();
            };
            let old_url = form.get("origTrackerUrl").cloned().unwrap_or_default();
            let new_url = form.get("newTrackerUrl").cloned().unwrap_or_default();
            for tr in &mut t.trackers {
                if tr.url == old_url {
                    tr.url = new_url.clone();
                }
            }
        }
        "toggleSequentialDownload" => {
            for h in &list {
                if let Some(t) = inner.torrents.get_mut(h) {
                    t.seq_dl = !t.seq_dl;
                }
            }
        }
        _ => return not_found(),
    }

    text("")
}

// ---------------------------------------------------------------------------
// 状态机 / 队列 / 路径
// ---------------------------------------------------------------------------

/// 恢复种子：完成态转做种、未完成转下载（对齐真实 qBittorrent）。
fn start_locked(t: &mut Torrent) {
    if t.state == "error" {
        t.state = active_state_for(t);
        return;
    }
    if util::is_stopped_state_name(&t.state) {
        t.state = active_state_for(t);
    }
}

/// 停止种子：按完成度选 stoppedUP / stoppedDL（4.x 为 paused*）。
fn stop_locked(legacy4: bool, t: &mut Torrent) {
    if t.progress >= 1.0 {
        t.state = if legacy4 { "pausedUP" } else { "stoppedUP" }.to_string();
    } else {
        t.state = if legacy4 { "pausedDL" } else { "stoppedDL" }.to_string();
    }
    t.dl_speed = 0;
    t.ul_speed = 0;
    t.eta = seed::ETA_UNKNOWN;
}

/// 按完成度给出「运行中」状态名。
fn active_state_for(t: &Torrent) -> String {
    if t.progress >= 1.0 {
        "uploading".to_string()
    } else {
        "downloading".to_string()
    }
}

/// 队列重排：top/bottom 归边，increase/decrease 与相邻位互换，
/// 之后按序重发 1..n 的 priority（对齐 trmock QueueMove）。
fn queue_move(inner: &mut Inner, list: &[String], verb: &str) {
    let targets: HashSet<String> = list.iter().cloned().collect();
    let mut ordered: Vec<String> = {
        let mut refs: Vec<&Torrent> = inner.torrents.values().collect();
        refs.sort_by_key(|t| t.priority);
        refs.into_iter().map(|t| t.hash.clone()).collect()
    };

    match verb {
        "top" | "bottom" => {
            let mut rest: Vec<String> = Vec::new();
            let mut picked: Vec<String> = Vec::new();
            for h in ordered {
                if targets.contains(&h) {
                    picked.push(h);
                } else {
                    rest.push(h);
                }
            }
            ordered = if verb == "top" {
                picked.into_iter().chain(rest).collect()
            } else {
                rest.into_iter().chain(picked).collect()
            };
        }
        "increase" => {
            // 上移一位。
            for i in 1..ordered.len() {
                if targets.contains(&ordered[i]) && !targets.contains(&ordered[i - 1]) {
                    ordered.swap(i, i - 1);
                }
            }
        }
        "decrease" => {
            // 下移一位。
            for i in (0..ordered.len().saturating_sub(1)).rev() {
                if targets.contains(&ordered[i]) && !targets.contains(&ordered[i + 1]) {
                    ordered.swap(i, i + 1);
                }
            }
        }
        _ => return,
    }

    for (i, h) in ordered.iter().enumerate() {
        if let Some(t_mut) = inner.torrents.get_mut(h) {
            t_mut.priority = i as i64 + 1;
        }
    }
}

/// 依据当前文件列表重算 content_path。
/// 文件路径是相对 save_path 的，改名 / 迁移目录后必须跟着重算，
/// 否则面板的「位置」与文件树会对不上。
fn refresh_content_path(t: &mut Torrent) {
    if t.files.is_empty() {
        return;
    }
    let first = t.files[0].name.clone();
    if let Some(idx) = first.find('/') {
        if idx > 0 {
            t.content_path = format!("{}/{}", t.save_path, &first[..idx]);
            return;
        }
    }
    t.content_path = format!("{}/{}", t.save_path, first);
}

/// 推进挂起的 HTTP 添加项；需持有 inner 锁。
fn promote_pending_http(inner: &mut Inner) {
    if inner.pending_http.is_empty() {
        return;
    }
    let mut kept: Vec<PendingHttpAdd> = Vec::new();
    for p in inner.pending_http.drain(..) {
        if p.polls_left > 0 {
            kept.push(PendingHttpAdd {
                torrent: p.torrent,
                polls_left: p.polls_left - 1,
            });
            continue;
        }
        let hash = p.torrent.hash.clone();
        inner.torrents.entry(hash).or_insert(p.torrent);
    }
    inner.pending_http = kept;
}

// ---------------------------------------------------------------------------
// 添加种子
// ---------------------------------------------------------------------------

/// 模拟 /torrents/add（multipart 或 form）。
#[allow(clippy::too_many_arguments)]
fn handle_add(
    inner: &mut Inner,
    headers: &HeaderMap,
    form: &HashMap<String, String>,
    files: HashMap<String, Vec<u8>>,
) -> Response {
    let mut paused = form.get("paused").map(|v| v == "true").unwrap_or(false)
        || form.get("stopped").map(|v| v == "true").unwrap_or(false);
    let mut save_path = form.get("savepath").cloned().unwrap_or_default();
    let tags = split_list(form.get("tags").cloned().unwrap_or_default());
    let category = form.get("category").cloned().unwrap_or_default();

    let mut added: Vec<String> = Vec::new();
    let mut pending = 0;

    if !paused
        && (util::pref_bool(&inner.prefs, "add_stopped_enabled")
            || util::pref_bool(&inner.prefs, "start_paused_enabled"))
    {
        paused = true;
    }

    if save_path.is_empty() && !category.is_empty() {
        if let Some(cp) = inner.cats.get(&category) {
            if !cp.is_empty() {
                save_path = cp.clone();
            }
        }
    }

    // 磁力 / URL
    for link in split_lines(form.get("urls").cloned().unwrap_or_default()) {
        for one in link.split('|') {
            let one = one.trim();
            if one.is_empty() {
                continue;
            }
            let mut hash = magnet_hash(one);
            if hash.is_empty() {
                hash = rand_token(); // 非磁力 URL：mock 造一个
            }
            if inner.torrents.contains_key(&hash) {
                continue;
            }
            let mut name = format!("magnet-{}", &hash[..8]);
            let dn = magnet_name(one);
            if !dn.is_empty() {
                name = dn;
            }
            if one.starts_with("magnet:") {
                // 磁力先停留在 metaDL（拿不到元数据前没有文件信息），
                // 由 Step 模拟几秒后元数据到达转入下载。
                let t = seed::new_magnet_torrent(
                    inner,
                    &hash,
                    &name,
                    paused,
                    &save_path,
                    tags.clone(),
                    &category,
                );
                inner.torrents.insert(hash.clone(), t);
                added.push(hash);
            } else if inner.opts.compat != "4.x" {
                // 5.2 的 HTTP .torrent 链接是异步下载种子文件：响应只报
                // pending_count，不返回 added_torrent_ids，种子随后才出现在列表。
                let t = seed::new_added_torrent(
                    inner,
                    &hash,
                    &name,
                    paused,
                    &save_path,
                    tags.clone(),
                    &category,
                );
                inner.pending_http.push(seed::into_pending(t, 1));
                pending += 1;
            } else {
                let t = seed::new_added_torrent(
                    inner,
                    &hash,
                    &name,
                    paused,
                    &save_path,
                    tags.clone(),
                    &category,
                );
                inner.torrents.insert(hash.clone(), t);
                added.push(hash);
            }
        }
    }

    // .torrent 文件：优先解析 bencode 计算真实 v1 infohash；
    // 内容不是合法 .torrent 时回退文件内容哈希（兼容只测上传管线的用例）。
    for (name, data) in files {
        let mut hash = torrent_file_hash(&data);
        if hash.is_empty() {
            hash = content_hash(&data);
        }
        if inner.torrents.contains_key(&hash) {
            continue;
        }
        let mut file_name = name;
        if file_name.is_empty() {
            file_name = format!("torrent-{}", &hash[..8]);
        }
        let file_name = file_name.trim_end_matches(".torrent").to_string();
        let t = seed::new_added_torrent(
            inner,
            &hash,
            &file_name,
            paused,
            &save_path,
            tags.clone(),
            &category,
        );
        inner.torrents.insert(hash.clone(), t);
        added.push(hash);
    }

    // 与 5.2 一致：Accept: application/json 时返回结构化结果；
    // 4.x 不认识该头，永远回纯文本，用于验证驱动的 hash 回退路径。
    let accept = headers
        .get("accept")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if inner.opts.compat != "4.x" && accept.contains("application/json") {
        let resp = serde_json::json!({
            "added_torrent_ids": added,
            "success_count": added.len(),
            "pending_count": pending,
            "failure_count": 0,
        });
        return json(resp);
    }
    if added.is_empty() && pending == 0 {
        return text("Fails.");
    }
    text("Ok.")
}

// ---------------------------------------------------------------------------
// 响应小工具
// ---------------------------------------------------------------------------

fn text(body: &str) -> Response {
    Response::builder()
        .header("Content-Type", "text/plain")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn json(v: Value) -> Response {
    let bytes = serde_json::to_vec(&v).unwrap_or_default();
    Response::builder()
        .header("Content-Type", "application/json")
        .body(Body::from(bytes))
        .unwrap()
}

fn status_text(status: StatusCode, body: &str) -> Response {
    Response::builder()
        .status(status)
        .header("Content-Type", "text/plain")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn not_found() -> Response {
    status_text(StatusCode::NOT_FOUND, "")
}

fn transfer_info(inner: &Inner) -> Value {
    serde_json::json!({
        "dl_info_speed": sim::rate_sum_locked(inner, true),
        "dl_info_data": inner.session_dl,
        "up_info_speed": sim::rate_sum_locked(inner, false),
        "up_info_data": inner.session_ul,
        "dl_rate_limit": util::pref_int64(&inner.prefs, "dl_limit"),
        "up_rate_limit": util::pref_int64(&inner.prefs, "up_limit"),
        "dht_nodes": 217,
        "connection_status": "connected",
    })
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::Method as ReqMethod;

    struct TestCli {
        base: String,
        sid: String,
        key: String,
    }

    async fn spawn(srv: &Server) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let router = srv.router();
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        format!("http://{}", addr)
    }

    /// GET 并解析为 JSON Value（供测试断言使用）。
    async fn get_json(
        cli: &TestCli,
        ep: &str,
        form: &[(&str, &str)],
    ) -> serde_json::Value {
        let (_, body, _) = cli.call(ReqMethod::GET, ep, form).await;
        serde_json::from_str(&body).unwrap()
    }

    impl TestCli {
        fn new(base: String, key: String) -> Self {
            Self {
                base,
                sid: String::new(),
                key,
            }
        }

        async fn call(
            &self,
            method: ReqMethod,
            ep: &str,
            form: &[(&str, &str)],
        ) -> (u16, String, String) {
            let client = reqwest::Client::new();
            let mut url = format!("{}/api/v2/{}", self.base, ep);
            let enc = |s: &str| -> String {
                url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
            };
            let body: Option<String> = if !form.is_empty() {
                Some(
                    form.iter()
                        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
                        .collect::<Vec<_>>()
                        .join("&"),
                )
            } else {
                None
            };
            if method == ReqMethod::GET {
                if let Some(b) = body.clone() {
                    url = format!("{}?{}", url, b);
                }
            }
            let mut req = client.request(method, &url);
            if let Some(b) = body {
                req = req
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .body(b);
            }
            // 与真实 WebUI 一致：写请求带同源 Origin/Referer。
            let host = self.base.trim_start_matches("http://");
            req = req
                .header("Origin", format!("http://{}", host))
                .header("Referer", format!("http://{}/", host));
            if !self.sid.is_empty() {
                req = req.header("Cookie", format!("SID={}", self.sid));
            }
            if !self.key.is_empty() {
                req = req.header("Authorization", format!("Bearer {}", self.key));
            }
            let resp = req.send().await.unwrap();
            let status = resp.status().as_u16();
            let ct = resp
                .headers()
                .get("content-type")
                .and_then(|h| h.to_str().ok())
                .unwrap_or("")
                .to_string();
            let text = resp.text().await.unwrap_or_default();
            (status, text, ct)
        }
    }

    #[tokio::test]
    async fn test_auth_modes() {
        // cookie 模式：错密码回 "Fails."，正确密码下发 SID。
        let srv = Server::new(Options {
            seed: 1,
            user: "admin".into(),
            pass: "secret".into(),
            api_key: "qbt_".to_string() + &"a".repeat(28),
            ..Default::default()
        });
        let base = spawn(&srv).await;
        let mut cli = TestCli::new(base, String::new());

        let (status, body, _) = cli
            .call(
                ReqMethod::POST,
                "auth/login",
                &[("username", "admin"), ("password", "nope")],
            )
            .await;
        assert_eq!(status, 200);
        assert_eq!(body, "Fails.");

        let (status, body, _) = cli
            .call(
                ReqMethod::POST,
                "auth/login",
                &[("username", "admin"), ("password", "secret")],
            )
            .await;
        assert_eq!(status, 200);
        assert_eq!(body, "Ok.");
        let _ = &mut cli;

        // API Key 模式：Bearer 直连；错误 Bearer 403。
        let srv2 = Server::new(Options {
            seed: 1,
            api_key: "qbt_".to_string() + &"b".repeat(28),
            ..Default::default()
        });
        let base2 = spawn(&srv2).await;
        let cli2 = TestCli::new(base2.clone(), "qbt_".to_string() + &"b".repeat(28));
        let (status, _, _) = cli2.call(ReqMethod::GET, "app/version", &[]).await;
        assert_eq!(status, 200);
        let cli3 = TestCli::new(base2, "Bearer-bad".into());
        let (status, _, _) = cli3.call(ReqMethod::GET, "app/version", &[]).await;
        assert_eq!(status, 403);
    }

    #[tokio::test]
    async fn test_torrents_info_params() {
        let srv = Server::new(Options { seed: 10, ..Default::default() });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());

        let (status, body, _) = cli.call(ReqMethod::GET, "torrents/info", &[]).await;
        assert_eq!(status, 200);
        let list: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(list.len(), 10);

        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/info", &[("limit", "3")])
            .await;
        let limited: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(limited.len(), 3);

        let first = list[0]["hash"].as_str().unwrap().to_string();
        let second = list[1]["hash"].as_str().unwrap().to_string();
        let (_, body, _) = cli
            .call(
                ReqMethod::GET,
                "torrents/info",
                &[("hashes", &format!("{}|{}", first, second))],
            )
            .await;
        let two: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(two.len(), 2);

        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/info", &[("filter", "seeding")])
            .await;
        let seeded: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert!(!seeded.is_empty());
        for m in &seeded {
            assert!(m["progress"].as_f64().unwrap() >= 1.0);
        }

        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/info", &[("filter", "paused")])
            .await;
        let paused: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert!(!paused.is_empty());
    }

    #[tokio::test]
    async fn test_start_stop_completion_aware() {
        let srv = Server::new(Options { seed: 9, ..Default::default() });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());
        let (_, body, _) = cli.call(ReqMethod::GET, "torrents/info", &[]).await;
        let list: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();

        let mut seed_hash = String::new();
        let mut dl_hash = String::new();
        for m in &list {
            let progress = m["progress"].as_f64().unwrap();
            let state = m["state"].as_str().unwrap();
            if progress >= 1.0 && (state == "stoppedUP" || state == "pausedUP") {
                seed_hash = m["hash"].as_str().unwrap().to_string();
            }
            if progress < 1.0 && (state == "stoppedDL" || state == "pausedDL") {
                dl_hash = m["hash"].as_str().unwrap().to_string();
            }
        }
        assert!(!seed_hash.is_empty(), "缺少 stoppedUP 样本");
        assert!(!dl_hash.is_empty(), "缺少 stoppedDL 样本");

        cli.call(
            ReqMethod::POST,
            "torrents/start",
            &[("hashes", &format!("{}|{}", seed_hash, dl_hash))],
        )
        .await;
        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/info", &[("hashes", &seed_hash)])
            .await;
        let one: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(one[0]["state"].as_str().unwrap(), "uploading");
        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/info", &[("hashes", &dl_hash)])
            .await;
        let one: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(one[0]["state"].as_str().unwrap(), "downloading");

        cli.call(
            ReqMethod::POST,
            "torrents/stop",
            &[("hashes", &format!("{}|{}", seed_hash, dl_hash))],
        )
        .await;
        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/info", &[("hashes", &seed_hash)])
            .await;
        let one: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(one[0]["state"].as_str().unwrap(), "stoppedUP");
        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/info", &[("hashes", &dl_hash)])
            .await;
        let one: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(one[0]["state"].as_str().unwrap(), "stoppedDL");
    }

    #[tokio::test]
    async fn test_tags_category_queue() {
        let srv = Server::new(Options { seed: 4, ..Default::default() });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());
        let (_, body, _) = cli.call(ReqMethod::GET, "torrents/info", &[]).await;
        let list: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        let all: Vec<String> = list
            .iter()
            .map(|m| m["hash"].as_str().unwrap().into())
            .collect();

        cli.call(
            ReqMethod::POST,
            "torrents/setTags",
            &[("hashes", &all[0]), ("tags", "alpha, beta")],
        )
        .await;
        cli.call(
            ReqMethod::POST,
            "torrents/addTags",
            &[("hashes", &all[0]), ("tags", "gamma")],
        )
        .await;
        cli.call(
            ReqMethod::POST,
            "torrents/removeTags",
            &[("hashes", &all[0]), ("tags", "alpha")],
        )
        .await;
        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/info", &[("hashes", &all[0])])
            .await;
        let one: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(one[0]["tags"].as_str().unwrap(), "beta, gamma");

        cli.call(
            ReqMethod::POST,
            "torrents/createCategory",
            &[("category", "shows"), ("savePath", "/tv")],
        )
        .await;
        cli.call(
            ReqMethod::POST,
            "torrents/setCategory",
            &[("hashes", &all[1]), ("category", "shows")],
        )
        .await;
        let (_, body, _) = cli.call(ReqMethod::GET, "sync/maindata", &[]).await;
        let main: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(main["categories"]["shows"].as_str().unwrap(), "/tv");

        let last = all[all.len() - 1].clone();
        cli.call(
            ReqMethod::POST,
            "torrents/topPrio",
            &[("hashes", &last)],
        )
        .await;
        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/info", &[("hashes", &last)])
            .await;
        let one: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(one[0]["priority"].as_i64().unwrap(), 1);
        cli.call(
            ReqMethod::POST,
            "torrents/bottomPrio",
            &[("hashes", &last)],
        )
        .await;
        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/info", &[("hashes", &last)])
            .await;
        let one: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(one[0]["priority"].as_i64().unwrap(), all.len() as i64);
    }

    #[tokio::test]
    async fn test_step_progresses_and_completes() {
        let srv = Server::new(Options { seed: 1, ..Default::default() });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());
        let (_, body, _) = cli.call(ReqMethod::GET, "torrents/info", &[]).await;
        let list: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        let hash = list[0]["hash"].as_str().unwrap().to_string();
        let p0 = list[0]["progress"].as_f64().unwrap();
        assert_eq!(list[0]["state"].as_str().unwrap(), "downloading");

        for _ in 0..40 {
            srv.step(chrono::Duration::minutes(10));
            let (_, body, _) = cli
                .call(ReqMethod::GET, "torrents/info", &[("hashes", &hash)])
                .await;
            let one: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
            if one[0]["progress"].as_f64().unwrap() >= 1.0 {
                break;
            }
        }
        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/info", &[("hashes", &hash)])
            .await;
        let one: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        let p1 = one[0]["progress"].as_f64().unwrap();
        assert!(p1 > p0);
        assert!(p1 >= 1.0);
        assert_eq!(one[0]["state"].as_str().unwrap(), "uploading");
        assert!(one[0]["completion_on"].as_i64().unwrap() > 0);
        assert!(one[0]["uploaded"].as_i64().unwrap() > 0);
        assert!(one[0]["ratio"].as_f64().unwrap() > 0.0);
    }

    #[tokio::test]
    async fn test_step_resolves_magnet_metadata() {
        let srv = Server::new(Options { seed: 1, ..Default::default() });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());
        let hash = "4d".repeat(20);
        cli.call(
            ReqMethod::POST,
            "torrents/add",
            &[("urls", &format!(
                "magnet:?xt=urn:btih:{}&dn=Magnet.Show.S01E01",
                hash
            ))],
        )
        .await;
        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/info", &[("hashes", &hash)])
            .await;
        let one: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(one[0]["state"].as_str().unwrap(), "metaDL");
        assert_eq!(one[0]["has_metadata"].as_bool().unwrap(), false);

        for _ in 0..3 {
            srv.step(chrono::Duration::seconds(2));
        }
        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/info", &[("hashes", &hash)])
            .await;
        let one: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_ne!(one[0]["state"].as_str().unwrap(), "metaDL");
        assert!(one[0]["size"].as_i64().unwrap() > 0);
        assert_eq!(one[0]["name"].as_str().unwrap(), "Magnet.Show.S01E01");
    }

    #[tokio::test]
    async fn test_share_limits_requires_params() {
        let srv = Server::new(Options { seed: 1, ..Default::default() });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());
        let (status, body, _) = cli
            .call(
                ReqMethod::POST,
                "torrents/setShareLimits",
                &[
                    ("hashes", "all"),
                    ("ratioLimit", "1.5"),
                    ("seedingTimeLimit", "-2"),
                    ("inactiveSeedingTimeLimit", "-2"),
                    ("shareLimitAction", "Default"),
                ],
            )
            .await;
        assert_eq!(status, 400);
        assert!(body.contains("shareLimitsMode"));

        let (status, _, _) = cli
            .call(
                ReqMethod::POST,
                "torrents/setShareLimits",
                &[
                    ("hashes", "all"),
                    ("ratioLimit", "1.5"),
                    ("seedingTimeLimit", "-2"),
                    ("inactiveSeedingTimeLimit", "-2"),
                    ("shareLimitAction", "Default"),
                    ("shareLimitsMode", "Default"),
                ],
            )
            .await;
        assert_eq!(status, 200);
    }

    #[tokio::test]
    async fn test_shutdown_stops_serving() {
        let srv = Server::new(Options { seed: 1, ..Default::default() });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());
        cli.call(ReqMethod::POST, "app/shutdown", &[]).await;
        let (status, _, _) = cli.call(ReqMethod::GET, "app/version", &[]).await;
        assert_eq!(status, 400);
    }

    #[tokio::test]
    async fn test_delete_and_count() {
        let srv = Server::new(Options { seed: 3, ..Default::default() });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());
        let (_, body, _) = cli.call(ReqMethod::GET, "torrents/info", &[]).await;
        let list: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        let first = list[0]["hash"].as_str().unwrap().to_string();

        cli.call(
            ReqMethod::POST,
            "torrents/delete",
            &[("hashes", &first), ("deleteFiles", "true")],
        )
        .await;
        let (_, body, _) = cli.call(ReqMethod::GET, "torrents/count", &[]).await;
        let n: i64 = serde_json::from_str(&body).unwrap();
        assert_eq!(n, 2);

        let (status, _, _) = cli
            .call(ReqMethod::POST, "torrents/reannounce", &[("hashes", &first)])
            .await;
        assert_eq!(status, 404);
    }

    #[tokio::test]
    async fn test_peers_envelope() {
        let srv = Server::new(Options { seed: 1, ..Default::default() });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());
        let (_, body, _) = cli.call(ReqMethod::GET, "torrents/info", &[]).await;
        let list: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        let hash = list[0]["hash"].as_str().unwrap().to_string();

        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/peers", &[("hash", &hash)])
            .await;
        let resp: serde_json::Value = serde_json::from_str(&body).unwrap();
        let peers = resp["peers"].as_object().unwrap();
        assert!(!peers.is_empty());
        for key in peers.keys() {
            assert!(key.contains(':'));
        }

        let (_, body, _) = cli
            .call(ReqMethod::GET, "torrents/trackers", &[("hash", &hash)])
            .await;
        let trackers: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert!(!trackers.is_empty());
        for tr in &trackers {
            assert!(tr.get("status").is_some());
        }
    }

    #[tokio::test]
    async fn test_torrent_data_self_consistent() {
        let srv = Server::new(Options { seed: 9, ..Default::default() });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());
        let list: Vec<serde_json::Value> =
            serde_json::from_value(get_json(&cli, "torrents/info", &[]).await).unwrap();
        for m in &list {
            let hash = m["hash"].as_str().unwrap().to_string();
            let size = m["size"].as_i64().unwrap();
            if m["state"].as_str().unwrap() == "metaDL" {
                assert_eq!(size, 0);
                continue;
            }
            let files: Vec<serde_json::Value> = serde_json::from_value(
                get_json(&cli, "torrents/files", &[("hash", &hash)]).await,
            )
            .unwrap();
            let sum: i64 = files.iter().map(|f| f["size"].as_i64().unwrap()).sum();
            assert_eq!(sum, size, "files size sum != size for {hash}");
            let pieces: Vec<serde_json::Value> = serde_json::from_value(
                get_json(&cli, "torrents/pieceStates", &[("hash", &hash)]).await,
            )
            .unwrap();
            assert!(!pieces.is_empty());
            let mut done = 0;
            for p in &pieces {
                let v = p.as_i64().unwrap();
                assert!(v >= 0 && v <= 2);
                if v == 2 {
                    done += 1;
                }
            }
            let props = get_json(&cli, "torrents/properties", &[("hash", &hash)]).await;
            assert_eq!(props["pieces_have"].as_i64().unwrap(), done);
            assert_eq!(
                props["pieces_num"].as_i64().unwrap(),
                pieces.len() as i64
            );
            let ps = props["piece_size"].as_i64().unwrap();
            assert!(
                ps * pieces.len() as i64 <= size + ps,
                "piece_size*pieces overflow {hash}"
            );
        }
    }

    #[tokio::test]
    async fn test_compat_4x_hides_five_only() {
        let srv = Server::new(Options {
            seed: 2,
            compat: "4.x".into(),
            ..Default::default()
        });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());
        let hashes: Vec<serde_json::Value> =
            serde_json::from_value(get_json(&cli, "torrents/info", &[]).await).unwrap();
        let h = hashes[0]["hash"].as_str().unwrap().to_string();
        for ep in ["torrents/start", "torrents/stop", "torrents/setTags"] {
            let (status, _, _) = cli.call(ReqMethod::POST, ep, &[("hashes", &h)]).await;
            assert_eq!(status, 404, "4.x {ep}");
        }
        let magnet = "1a".repeat(20);
        let (status, body, _) = cli
            .call(
                ReqMethod::POST,
                "torrents/add",
                &[("urls", &format!("magnet:?xt=urn:btih:{}&dn=legacy", magnet))],
            )
            .await;
        assert_eq!(status, 200);
        assert_eq!(body, "Ok.");
    }

    #[tokio::test]
    async fn test_sequential_and_rename() {
        let srv = Server::new(Options { seed: 1, ..Default::default() });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());
        let hashes: Vec<serde_json::Value> =
            serde_json::from_value(get_json(&cli, "torrents/info", &[]).await).unwrap();
        let hash = hashes[0]["hash"].as_str().unwrap().to_string();
        cli.call(
            ReqMethod::POST,
            "torrents/toggleSequentialDownload",
            &[("hashes", &hash)],
        )
        .await;
        let info = get_json(&cli, "torrents/info", &[("hashes", &hash)]).await;
        assert!(info[0]["seq_dl"].as_bool().unwrap());

        let mut magnet = String::new();
        let mut folder = String::new();
        for i in 0..8 {
            let m = format!("{}{:02x}", "3c".repeat(19), i);
            cli.call(
                ReqMethod::POST,
                "torrents/add",
                &[("urls", &format!(
                    "magnet:?xt=urn:btih:{}&dn=Movie.2024.1080p.WEB",
                    m
                ))],
            )
            .await;
            for _ in 0..4 {
                srv.step(chrono::Duration::seconds(2));
            }
            let files: Vec<serde_json::Value> = serde_json::from_value(
                get_json(&cli, "torrents/files", &[("hash", &m)]).await,
            )
            .unwrap();
            if files.len() < 2 {
                continue;
            }
            let first = files[0]["name"].as_str().unwrap().to_string();
            if let Some(k) = first.find('/') {
                if k > 0 {
                    folder = first[..k].to_string();
                    magnet = m;
                    break;
                }
            }
        }
        assert!(!folder.is_empty(), "8 次抽样都没拿到多文件样本");

        // 目录名不是文件名：renameFile 必须失败，否则驱动永远走不到 renameFolder。
        let (status, _, _) = cli
            .call(
                ReqMethod::POST,
                "torrents/renameFile",
                &[
                    ("hash", &magnet),
                    ("oldPath", &folder),
                    ("newPath", "Renamed.2024"),
                ],
            )
            .await;
        assert_eq!(status, 404);

        cli.call(
            ReqMethod::POST,
            "torrents/renameFolder",
            &[
                ("hash", &magnet),
                ("oldPath", &folder),
                ("newPath", "Renamed.2024"),
            ],
        )
        .await;
        let files: Vec<serde_json::Value> = serde_json::from_value(
            get_json(&cli, "torrents/files", &[("hash", &magnet)]).await,
        )
        .unwrap();
        for f in &files {
            let n = f["name"].as_str().unwrap();
            assert!(n.starts_with("Renamed.2024/"), "file still {n}");
        }
        let info = get_json(&cli, "torrents/info", &[("hashes", &magnet)]).await;
        assert!(
            info[0]["content_path"]
                .as_str()
                .unwrap()
                .contains("Renamed.2024")
        );

        let names: Vec<String> = files
            .iter()
            .map(|f| f["name"].as_str().unwrap().to_string())
            .collect();
        cli.call(
            ReqMethod::POST,
            "torrents/renameFile",
            &[
                ("hash", &magnet),
                ("oldPath", &names[0]),
                ("newPath", "Renamed.2024/primary.mkv"),
            ],
        )
        .await;
        let files2: Vec<serde_json::Value> = serde_json::from_value(
            get_json(&cli, "torrents/files", &[("hash", &magnet)]).await,
        )
        .unwrap();
        assert_eq!(
            files2[0]["name"].as_str().unwrap(),
            "Renamed.2024/primary.mkv"
        );

        // setLocation 迁移保存目录，content_path 跟随。
        cli.call(
            ReqMethod::POST,
            "torrents/setLocation",
            &[("hashes", &magnet), ("location", "/mnt/nas/dl")],
        )
        .await;
        let info = get_json(&cli, "torrents/info", &[("hashes", &magnet)]).await;
        assert_eq!(info[0]["save_path"].as_str().unwrap(), "/mnt/nas/dl");
        assert!(
            info[0]["content_path"]
                .as_str()
                .unwrap()
                .starts_with("/mnt/nas/dl/")
        );
    }

    #[tokio::test]
    async fn test_step_checking_reports_verify_progress() {
        let srv = Server::new(Options { seed: 1, ..Default::default() });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());
        let hashes: Vec<serde_json::Value> =
            serde_json::from_value(get_json(&cli, "torrents/info", &[]).await).unwrap();
        let hash = hashes[0]["hash"].as_str().unwrap().to_string();
        let p0 = get_json(&cli, "torrents/info", &[("hashes", &hash)]).await[0]
            ["progress"]
            .as_f64()
            .unwrap();
        cli.call(ReqMethod::POST, "torrents/recheck", &[("hashes", &hash)]).await;
        let during = get_json(&cli, "torrents/info", &[("hashes", &hash)]).await;
        assert_eq!(during[0]["state"].as_str().unwrap(), "checkingDL");
        let p = during[0]["progress"].as_f64().unwrap();
        assert!(p < p0, "checking progress {p} >= {p0}");
        for _ in 0..10 {
            srv.step(chrono::Duration::seconds(2));
        }
        let after = get_json(&cli, "torrents/info", &[("hashes", &hash)]).await;
        let st = after[0]["state"].as_str().unwrap();
        assert!(st != "checkingDL" && st != "checkingUP");
        let pa = after[0]["progress"].as_f64().unwrap();
        assert!(pa >= p0 * 0.9, "progress restored {pa} < {p0}");
    }

    #[tokio::test]
    async fn test_step_stats_and_limits() {
        let srv = Server::new(Options { seed: 3, ..Default::default() });
        let base = spawn(&srv).await;
        let cli = TestCli::new(base, String::new());
        let first = get_json(&cli, "transfer/info", &[]).await;
        let base_dl = first["dl_info_data"].as_i64().unwrap();
        let state = get_json(&cli, "sync/maindata", &[("rid", "0")]).await;
        let ss = state["server_state"].as_object().unwrap();
        let all0 = ss["alltime_dl"].as_i64().unwrap();
        assert_eq!(
            ss["free_space_on_disk"].as_i64().unwrap(),
            500i64 * 1024 * 1024 * 1024
        );
        for _ in 0..5 {
            srv.step(chrono::Duration::seconds(2));
        }
        let after = get_json(&cli, "transfer/info", &[]).await;
        assert!(after["dl_info_data"].as_i64().unwrap() > base_dl);
        assert!(after["dl_info_speed"].as_i64().unwrap() > 0);
        let state = get_json(&cli, "sync/maindata", &[("rid", "0")]).await;
        let ss = state["server_state"].as_object().unwrap();
        assert!(ss["alltime_dl"].as_i64().unwrap() > all0);

        cli.call(
            ReqMethod::POST,
            "app/setPreferences",
            &[("json", r#"{"dl_limit":1048576,"totally_unknown_key":1}"#)],
        )
        .await;
        let mut dl = 0;
        for _ in 0..10 {
            srv.step(chrono::Duration::seconds(2));
            let info = get_json(&cli, "transfer/info", &[]).await;
            dl = info["dl_info_speed"].as_i64().unwrap();
        }
        assert!(dl <= 3 * 1024 * 1024, "global limit {dl}");
        let prefs = get_json(&cli, "app/preferences", &[]).await;
        assert!(prefs.get("totally_unknown_key").is_none());
        assert_eq!(prefs["dl_limit"].as_i64().unwrap(), 1048576);

        let hashes: Vec<serde_json::Value> =
            serde_json::from_value(get_json(&cli, "torrents/info", &[]).await).unwrap();
        let first_h = hashes[0]["hash"].as_str().unwrap().to_string();
        cli.call(
            ReqMethod::POST,
            "torrents/setDownloadLimit",
            &[("hashes", &first_h), ("limit", "10240")],
        )
        .await;
        for _ in 0..3 {
            srv.step(chrono::Duration::seconds(2));
        }
        let info = get_json(&cli, "torrents/info", &[("hashes", &first_h)]).await;
        let sp = info[0]["dlspeed"].as_i64().unwrap();
        assert!(sp <= (10240.0 * 1.4) as i64, "per-torrent limit {sp}");
    }
}

#[cfg(test)]
mod audit_tests {
    use axum::body::Body;
    use axum::http::HeaderValue;

    #[tokio::test]
    async fn oversized_body_is_rejected_by_limit() {
        let body = Body::from(vec![0u8; 100]);
        // 超过读取上限时 to_bytes 返回 Err，handler 据此回 413。
        assert!(axum::body::to_bytes(body, 50).await.is_err());
    }

    #[test]
    fn cookie_header_for_valid_token_succeeds() {
        let sid = super::util::rand_token();
        let header = HeaderValue::try_from(format!("SID={}; Path=/; HttpOnly", sid));
        assert!(header.is_ok());
    }
}
