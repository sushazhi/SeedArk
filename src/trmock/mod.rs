//! trmock：内存态的 Transmission RPC 模拟服务器，对齐 Go `cmd/trmock`。
//!
//! 覆盖：
//!   - 可选 HTTP Basic 鉴权（空 user 不鉴权）
//!   - 409 会话握手（`X-Transmission-Session-Id`，缺失/不匹配即下发 token）
//!   - JSON-RPC 信封 `{arguments, result, tag}`，tag 仅请求携带时回显
//!   - session-get/set/stats、torrent-get/add/start/stop/verify/reannounce/remove/set/
//!     set-location/rename-path、queue-move、free-space、group-get/set、port-test、
//!     blocklist-update
//!   - 种子生成与周期模拟推进（速率抖动、进度增长、完成转做种、校验恢复）

pub mod seed;
pub mod store;
mod util;
pub mod wire;

use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderValue, Request, StatusCode},
    response::Response,
    routing::post,
    Router,
};
use base64::Engine;
use parking_lot::Mutex;
use rand::rngs::OsRng;
use rand::RngCore;
use serde_json::{Map, Value};

use crate::trmock::store::Store;

/// 会话握手头名。
const CSRF_HEADER: &str = "X-Transmission-Session-Id";

/// trmock 配置。
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// 空 = 不校验用户名。
    pub user: String,
    /// 空 = 不校验密码。
    pub pass: String,
    /// 初始种子数量。
    pub seed: i64,
    /// 是否启用 409 会话握手。
    pub csrf: bool,
}

struct Inner {
    store: Store,
    session_id: String,
    user: String,
    pass: String,
    csrf: bool,
}

/// trmock 实例：可直接 `router()` 挂载到 axum，或由命令行服务启动。
#[derive(Clone)]
pub struct Server {
    inner: Arc<Mutex<Inner>>,
}

fn new_token() -> String {
    let mut b = [0u8; 16];
    OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

impl Server {
    /// 创建 trmock 处理器。
    pub fn new(opts: Options) -> Server {
        let store = Store::new(opts.seed);
        Server {
            inner: Arc::new(Mutex::new(Inner {
                store,
                session_id: new_token(),
                user: opts.user,
                pass: opts.pass,
                csrf: opts.csrf,
            })),
        }
    }

    /// 构建 axum Router，挂载到指定 RPC 路径。
    pub fn router(&self, rpc_path: &str) -> Router<()> {
        let path = normalize_path(rpc_path);
        Router::new()
            .route(&path, post(handler))
            .with_state(self.inner.clone())
    }

    /// 推进一次模拟（由 ticker 周期调用）。
    pub fn step(&self, dt: chrono::Duration) {
        self.inner.lock().store.step(dt);
    }

    /// 当前会话 token。
    pub fn session_id(&self) -> String {
        self.inner.lock().session_id.clone()
    }
}

fn normalize_path(path: &str) -> String {
    let p = path.trim_end_matches('/');
    if p.is_empty() {
        "/".to_string()
    } else if p.starts_with('/') {
        p.to_string()
    } else {
        format!("/{p}")
    }
}

#[derive(Debug, serde::Deserialize)]
struct RpcRequest {
    method: Option<String>,
    arguments: Option<Map<String, Value>>,
    tag: Option<i64>,
}

/// mock 请求体显式上限（16 MiB），防止超大 body 直接占内存。
const MAX_MOCK_BODY_BYTES: usize = 16 << 20;

async fn handler(
    State(inner): State<Arc<Mutex<Inner>>>,
    req: Request<Body>,
) -> Response {
    let headers = req.headers().clone();
    let body = match axum::body::to_bytes(req.into_body(), MAX_MOCK_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            let mut resp = Response::new(Body::from("request body too large"));
            *resp.status_mut() = StatusCode::PAYLOAD_TOO_LARGE;
            return resp;
        }
    };
    let inner = inner.lock();

    // 可选 Basic 鉴权
    if !inner.user.is_empty() {
        match parse_basic(&headers) {
            Some((u, p)) if u == inner.user && p == inner.pass => {}
            _ => {
                let mut resp = Response::new(Body::from("unauthorized"));
                resp.headers_mut().insert(
                    "WWW-Authenticate",
                    HeaderValue::from_static("Basic realm=\"trmock\""),
                );
                *resp.status_mut() = StatusCode::UNAUTHORIZED;
                return resp;
            }
        }
    }

    // CSRF 会话握手：缺失/不匹配即 409 并下发 token，客户端会自动重试
    if inner.csrf {
        let header = headers
            .get(CSRF_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if header != inner.session_id {
            let mut resp = Response::new(Body::from("conflict: wrong session id"));
            resp.headers_mut().insert(
                CSRF_HEADER,
                HeaderValue::from_str(&inner.session_id).unwrap_or(HeaderValue::from_static("")),
            );
            *resp.status_mut() = StatusCode::CONFLICT;
            return resp;
        }
    }

    let req: RpcRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(_) => {
            return write_envelope(None, "invalid request body", None);
        }
    };

    let method = req.method.unwrap_or_default();
    let args = req.arguments.unwrap_or_default();
    let (args_out, err) = dispatch(&inner, &method, &args);
    write_envelope(args_out, &err, req.tag)
}

/// 解析 `Authorization: Basic <base64>`，返回 (用户名, 密码)。
fn parse_basic(headers: &HeaderMap) -> Option<(String, String)> {
    let auth = headers.get("Authorization")?.to_str().ok()?;
    let scheme = auth.split_whitespace().next().unwrap_or("");
    if scheme != "Basic" {
        return None;
    }
    let b64 = auth[scheme.len()..].trim();
    let decoded = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let text = String::from_utf8(decoded).ok()?;
    let (u, p) = text.split_once(':')?;
    Some((u.to_string(), p.to_string()))
}

/// 输出 `{arguments, result, tag}`；tag 仅在请求携带时回显。
fn write_envelope(
    args: Option<Map<String, Value>>,
    err: &str,
    tag: Option<i64>,
) -> Response {
    let mut resp: Map<String, Value> = Map::new();
    if let Some(args) = args {
        resp.insert("arguments".to_string(), Value::Object(args));
    }
    let result = if err.is_empty() {
        "success"
    } else {
        err
    };
    resp.insert("result".to_string(), Value::String(result.to_string()));
    if let Some(tag) = tag {
        resp.insert("tag".to_string(), Value::from(tag));
    }
    let body = serde_json::to_string(&Value::Object(resp)).unwrap_or_else(|_| "{}".to_string());
    let mut out = Response::new(Body::from(body));
    out.headers_mut().insert(
        "Content-Type",
        HeaderValue::from_static("application/json"),
    );
    out
}

/// 把 RPC 方法映射到 Store 操作，返回 arguments 或错误文案。
fn dispatch(
    inner: &Inner,
    method: &str,
    args: &Map<String, Value>,
) -> (Option<Map<String, Value>>, String) {
    let empty = || Some(Map::new());
    match method {
        "session-get" => (
            Some(into_map(inner.store.session_wire(&inner.session_id))),
            String::new(),
        ),
        "session-set" => {
            inner.store.set_session(args);
            (empty(), String::new())
        }
        "session-stats" => (
            Some(into_map(inner.store.stats_wire())),
            String::new(),
        ),
        "session-close" => (empty(), String::new()),
        "torrent-get" => {
            let fields = util::parse_fields(args.get("fields").unwrap_or(&Value::Null));
            let ids = util::parse_ids(args.get("ids").unwrap_or(&Value::Null));
            let mut out = Map::new();
            out.insert("torrents".to_string(), inner.store.torrents_wire(&ids, &fields));
            (Some(out), String::new())
        }
        "torrent-add" => add_torrent(inner, args),
        "torrent-start" | "torrent-start-now" => {
            let ids = util::parse_ids(args.get("ids").unwrap_or(&Value::Null));
            inner.store.start(&ids, method == "torrent-start-now");
            (empty(), String::new())
        }
        "torrent-stop" => {
            let ids = util::parse_ids(args.get("ids").unwrap_or(&Value::Null));
            inner.store.stop(&ids);
            (empty(), String::new())
        }
        "torrent-verify" => {
            let ids = util::parse_ids(args.get("ids").unwrap_or(&Value::Null));
            inner.store.verify(&ids);
            (empty(), String::new())
        }
        "torrent-reannounce" => {
            let ids = util::parse_ids(args.get("ids").unwrap_or(&Value::Null));
            inner.store.reannounce(&ids);
            (empty(), String::new())
        }
        "torrent-remove" => {
            let ids = util::parse_ids(args.get("ids").unwrap_or(&Value::Null));
            inner.store.remove(&ids);
            (empty(), String::new())
        }
        "torrent-set" => {
            let ids = util::parse_ids(args.get("ids").unwrap_or(&Value::Null));
            inner.store.set(&ids, args);
            (empty(), String::new())
        }
        "torrent-set-location" => {
            let loc = util::str_field(args, "location").0;
            let ids = util::parse_ids(args.get("ids").unwrap_or(&Value::Null));
            inner.store.set_location(&ids, loc);
            (empty(), String::new())
        }
        "torrent-rename-path" => {
            let path = util::str_field(args, "path").0;
            let name = util::str_field(args, "name").0;
            let ids = util::parse_ids(args.get("ids").unwrap_or(&Value::Null));
            inner.store.rename_path(&ids, path, name);
            (empty(), String::new())
        }
        "queue-move-top" | "queue-move-up" | "queue-move-down" | "queue-move-bottom" => {
            let dir = method.strip_prefix("queue-move-").unwrap_or("");
            let ids = util::parse_ids(args.get("ids").unwrap_or(&Value::Null));
            inner.store.queue_move(&ids, dir);
            (empty(), String::new())
        }
        "free-space" => {
            let path = util::str_field(args, "path").0;
            (Some(into_map(wire::free_space_wire(&path))), String::new())
        }
        "group-get" => {
            let name = util::str_field(args, "name").0;
            let mut out = Map::new();
            out.insert("group".to_string(), inner.store.groups_wire(&name));
            (Some(out), String::new())
        }
        "group-set" => {
            let name = util::str_field(args, "name").0;
            if name.trim().is_empty() {
                (None, "No group name given".to_string())
            } else {
                inner.store.set_group(&name, args);
                (empty(), String::new())
            }
        }
        "port-test" => {
            let mut out = Map::new();
            out.insert("port-is-open".to_string(), Value::Bool(true));
            (Some(out), String::new())
        }
        "blocklist-update" => {
            let mut out = Map::new();
            out.insert(
                "blocklist-size".to_string(),
                Value::from(inner.store.blocklist_update()),
            );
            (Some(out), String::new())
        }
        _ => (None, format!("method {:?} not recognized", method)),
    }
}

fn into_map(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        other => {
            let mut m = Map::new();
            m.insert("value".to_string(), other);
            m
        }
    }
}

/// 处理 torrent-add：优先从 filename 派生名称，metainfo（base64 的 .torrent）
/// 做轻量 bencode 扫描提取 info.name，让新增行显示真实名称。
fn add_torrent(
    inner: &Inner,
    args: &Map<String, Value>,
) -> (Option<Map<String, Value>>, String) {
    let mut name = String::new();
    if let Some(fn_) = args.get("filename").and_then(|v| v.as_str()) {
        if !fn_.is_empty() {
            name = clean_name(fn_);
        }
    }
    if name.is_empty() {
        if let Some(mi) = args.get("metainfo").and_then(|v| v.as_str()) {
            name = name_from_meta_info(mi);
        }
    }
    if name.is_empty() {
        name = format!("Added-{}", chrono::Utc::now().timestamp());
    }
    let dir = util::str_field(args, "download-dir").0;
    let paused = util::bool_field(args, "paused").0;
    let labels = args
        .get("labels")
        .map(util::to_string_slice)
        .unwrap_or_default();
    let wire = inner.store.add_wire(name, dir, paused, labels);
    let mut out = Map::new();
    out.insert("torrent-added".to_string(), wire);
    (Some(out), String::new())
}

fn clean_name(fn_: &str) -> String {
    let mut fn_ = fn_.to_string();
    if let Some(i) = fn_.find('?') {
        fn_.truncate(i);
    }
    if fn_.starts_with("magnet:") {
        return format!("Magnet-{}", short_hash(&fn_));
    }
    let base = std::path::Path::new(&fn_)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if base.is_empty() {
        String::new()
    } else {
        base.to_string()
    }
}

fn short_hash(s: &str) -> String {
    let mut h: Vec<char> = Vec::new();
    for c in s.chars() {
        if h.len() >= 8 {
            break;
        }
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            h.push(c);
        }
    }
    if h.is_empty() {
        "torrent".to_string()
    } else {
        h.into_iter().collect()
    }
}

/// 对 base64 编码的 .torrent 做轻量 bencode 扫描，取 info 字典里 "4:name" 键
/// 对应的字符串；任何异常都返回空串走兜底命名。
fn name_from_meta_info(b64: &str) -> String {
    let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) else {
        return String::new();
    };
    let needle = b"4:name";
    let Some(idx) = raw.windows(needle.len()).position(|w| w == needle) else {
        return String::new();
    };
    let rest = &raw[idx + needle.len()..];
    let Some(colon) = rest.iter().position(|c| *c == b':') else {
        return String::new();
    };
    if colon == 0 || colon > 10 {
        return String::new();
    }
    let mut n: i64 = 0;
    for c in &rest[..colon] {
        if !c.is_ascii_digit() {
            return String::new();
        }
        n = n * 10 + (c - b'0') as i64;
    }
    if n <= 0 || n > 512 || (colon + 1 + n as usize) > rest.len() {
        return String::new();
    }
    String::from_utf8_lossy(&rest[colon + 1..colon + 1 + n as usize]).into_owned()
}

#[cfg(test)]
mod audit_tests {
    use axum::body::Body;

    #[tokio::test]
    async fn oversized_body_is_rejected_by_limit() {
        let body = Body::from(vec![0u8; 100]);
        assert!(axum::body::to_bytes(body, 50).await.is_err());
    }
}
