//! 一次性 WebSocket 握手票据（迁移自 Go `internal/api/wsticket.go`）。
//!
//! 浏览器无法为 WS 握手设置自定义请求头，令牌只能出现在查询串里；而查询串会进入
//! 浏览器历史、网关/代理访问日志与 Referer——长期令牌一旦落进日志就等于泄露。
//! 改为「先用已鉴权的普通请求换一张一次性短时票据，再用票据握手」：
//! 票据用后即焚、过期自动作废，即使被记进日志也无法再次使用。

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::Request;
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use rand::RngCore;
use serde_json::json;

use crate::api::util;
use crate::api::Handler;

/// 一次性握手票据的有效期：只覆盖「取票 → 建连」这段极短时间窗。
const WS_TICKET_TTL: Duration = Duration::from_secs(60);
/// 票据随机熵（32 字节 = 256 位，十六进制 64 字符）。
const WS_TICKET_BYTES: usize = 32;

/// 签发一张新票据（随机源不可用时返回空串，由调用方报错）。
pub fn issue(h: &Handler) -> String {
    let mut buf = [0u8; WS_TICKET_BYTES];
    rand::thread_rng().fill_bytes(&mut buf);
    let ticket = hex::encode(buf);
    let now = std::time::Instant::now();
    let mut tickets = h.ws_tickets.lock();
    // 顺手回收过期票据：签发频率低，表规模始终很小。
    tickets.retain(|_, exp| *exp > now);
    tickets.insert(ticket.clone(), now + WS_TICKET_TTL);
    ticket
}

/// 校验并作废一张票据；无论是否有效都只判断一次（用后即焚）。
pub fn consume(h: &Handler, ticket: &str) -> bool {
    if ticket.is_empty() {
        return false;
    }
    let mut tickets = h.ws_tickets.lock();
    let Some(exp) = tickets.remove(ticket) else {
        return false;
    };
    std::time::Instant::now() < exp
}

/// POST /api/ws-ticket 用已鉴权的普通请求换一张一次性握手票据。
/// 该路由在 /api 组内，受与其它接口相同的令牌鉴权保护。
pub async fn issue_ws_ticket(State(h): State<Arc<Handler>>) -> Response {
    let ticket = issue(&h);
    if ticket.is_empty() {
        return util::err(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "生成握手票据失败",
        );
    }
    util::ok(json!({
        "ticket": ticket,
        "expiresIn": WS_TICKET_TTL.as_secs(),
    }))
}

/// WebSocket 握手鉴权中间件。
/// 令牌未启用时直接放行（保持「依赖宿主网关认证」的既有部署模型）；
/// 启用后优先接受一次性票据，并兼容仍带 ?token= 的旧客户端。
pub async fn ws_guard(
    State(h): State<Arc<Handler>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    if h.api_token.is_empty() {
        return next.run(req).await;
    }

    // 优先接受一次性票据。
    if let Some(ticket) = query_param(req.uri(), "ticket") {
        if consume(&h, &ticket) {
            return next.run(req).await;
        }
    }

    // 兼容旧客户端：?token= 或请求头令牌。
    let mut got = req
        .headers()
        .get("X-Auth-Token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if got.is_empty() {
        if let Some(auth) = req
            .headers()
            .get("Authorization")
            .and_then(|v| v.to_str().ok())
        {
            if let Some(after) = auth.strip_prefix("Bearer ") {
                got = after.trim().to_string();
            }
        }
    }
    if got.is_empty() {
        got = query_param(req.uri(), "token").unwrap_or_default();
    }

    if got != h.api_token {
        return util::err(
            axum::http::StatusCode::UNAUTHORIZED,
            "未授权：缺少或错误的访问令牌",
        );
    }
    next.run(req).await
}

fn query_param(uri: &axum::http::Uri, key: &str) -> Option<String> {
    let q = uri.query()?;
    for pair in q.split('&') {
        let mut it = pair.splitn(2, '=');
        if it.next() == Some(key) {
            return it.next().map(str::to_string);
        }
    }
    None
}

/// 合并 WS 票据相关子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new().route("/ws-ticket", post(issue_ws_ticket))
}
