//! HTTP 中间件：请求日志 / 安全头 / CORS / 鉴权 / 跨站写防护 / 回环判定。
//! 迁移自 Go `internal/middleware`。
//!
//! 每个中间件以 `Router -> Router` 的形式挂载：服务端按需要的顺序链式调用
//! （如 `router = middleware::security_headers(router, policy)`）。
//! 需要平台策略的中间件接收 [`SecurityPolicy`]（由 `Platform::security_policy()` 构造）。

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{Request, Response, StatusCode};
use axum::middleware::{from_fn, from_fn_with_state, Next};
use axum::response::IntoResponse;
use axum::Router;

use crate::models::{ApiResponse, ERR_CODE_CROSS_SITE_BLOCKED, ERR_CODE_UNAUTHORIZED};
use crate::platform::{Platform, SecurityPolicy};

// ---------------------------------------------------------------------------
// 鉴权状态
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct AuthState {
    get_token: Arc<dyn Fn() -> String + Send + Sync + 'static>,
    allow_query: bool,
}

// ---------------------------------------------------------------------------
// 构造函数（Router -> Router）
// ---------------------------------------------------------------------------

/// 请求日志中间件；带令牌参数的请求不记录查询串，避免令牌落盘。
/// 客户端 IP 口径对齐 Go `ClientIP()`：仅当对端属于可信代理（回环）且平台策略
/// 信任转发头时，才采纳 X-Forwarded-For / X-Real-IP；否则直接用对端地址，避免伪造头污染审计日志。
pub fn logger(router: Router, policy: SecurityPolicy) -> Router {
    router.layer(from_fn_with_state(policy, logger_fn))
}

/// Panic 恢复层，语义对齐 Go `gin.Recovery()`：请求在独立任务内执行，panic 被捕获后
/// 记录错误日志并回 500，避免单个请求的 panic 拖垮 worker / 进程。
/// 注意：release profile 配置了 `panic = "abort"`，该策略下 panic 仍会中止进程；
/// 本层在 debug/无 abort 策略下生效，与 Go Recovery 同构。
pub fn recovery<S: Clone + Send + Sync + 'static>(router: Router<S>) -> Router<S> {
    router.layer(from_fn(recovery_fn))
}

async fn recovery_fn(req: Request<Body>, next: Next) -> Response<Body> {
    let task = tokio::spawn(async move { next.run(req).await });
    match task.await {
        Ok(resp) => resp,
        Err(e) => {
            tracing::error!(err = %e, "请求处理 panic 已被 Recovery 捕获");
            (StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error").into_response()
        }
    }
}

/// 安全响应头（CSP / 防嗅探 / 无 Referer / 点击劫持防护）。
pub fn security_headers(router: Router, policy: SecurityPolicy) -> Router {
    router.layer(from_fn_with_state(policy, security_headers_fn))
}

/// 安全响应头（由宿主平台直接构造策略）。
pub fn security_headers_for_platform(router: Router, platform: &dyn Platform) -> Router {
    security_headers(router, platform.security_policy())
}

/// CORS 中间件：仅放行同站来源与平台白名单中的开发前端源，且不携带凭证。
pub fn cors(router: Router, policy: SecurityPolicy) -> Router {
    router.layer(from_fn_with_state(policy, cors_fn))
}

/// CORS 中间件（由宿主平台直接构造策略）。
pub fn cors_for_platform(router: Router, platform: &dyn Platform) -> Router {
    cors(router, platform.security_policy())
}

/// 跨站写请求防护。
pub fn same_origin_write_guard<S: Clone + Send + Sync + 'static>(router: Router<S>, policy: SecurityPolicy) -> Router<S> {
    router.layer(from_fn_with_state(policy, same_origin_write_guard_fn))
}

/// 跨站写请求防护（由宿主平台直接构造策略）。
pub fn same_origin_write_guard_for_platform(router: Router, platform: &dyn Platform) -> Router {
    same_origin_write_guard(router, platform.security_policy())
}

/// 可选令牌鉴权（API_TOKEN 为空时整条链路保持原有「依赖宿主网关认证」的部署模型）。
/// 令牌只从请求头读取：查询参数会进入浏览器历史、代理与访问日志、Referer。
pub fn auth<S: Clone + Send + Sync + 'static>(router: Router<S>, token: &str) -> Router<S> {
    let token = token.to_string();
    router.layer(from_fn_with_state(
        AuthState {
            get_token: Arc::new(move || token.clone()),
            allow_query: false,
        },
        auth_fn,
    ))
}

/// 在 [`auth`] 基础上额外接受 ?token= 查询参数。仅供 WebSocket 握手使用——
/// 浏览器不能为 ws 请求设置自定义请求头。
pub fn auth_allow_query<S: Clone + Send + Sync + 'static>(router: Router<S>, token: &str) -> Router<S> {
    let token = token.to_string();
    router.layer(from_fn_with_state(
        AuthState {
            get_token: Arc::new(move || token.clone()),
            allow_query: true,
        },
        auth_fn,
    ))
}

/// 与 [`auth`] 相同的校验，但令牌每次请求时从 getter 取，支持运行期变更
/// （MCP 接入令牌在设置界面热更新）；返回空串表示未启用鉴权，直接放行。
pub fn dynamic_auth(
    router: Router,
    get_token: Arc<dyn Fn() -> String + Send + Sync + 'static>,
) -> Router {
    router.layer(from_fn_with_state(
        AuthState {
            get_token,
            allow_query: false,
        },
        auth_fn,
    ))
}

/// 限制请求体大小。
///
/// 注意：Go 版用 `MaxBytesReader` 在流式读取时强制限额；本实现目前仅依据
/// Content-Length 头预检（未声明长度的 body 不做流式截断），属已知简化。
pub fn body_limit<S: Clone + Send + Sync + 'static>(router: Router<S>, max: i64) -> Router<S> {
    router.layer(from_fn_with_state(max.max(0) as u64, body_limit_fn))
}

// ---------------------------------------------------------------------------
// 中间件实现
// ---------------------------------------------------------------------------

async fn logger_fn(State(policy): State<SecurityPolicy>, req: Request<Body>, next: Next) -> Response<Body> {
    let start = Instant::now();
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let ip = client_ip(&req, &policy);

    let resp = next.run(req).await;
    let status = resp.status().as_u16();
    let duration = start.elapsed();

    match status {
        s if s >= 500 => tracing::error!(method = %method, path = %path, status, duration = ?duration, ip = %ip, "request"),
        s if s >= 400 => tracing::warn!(method = %method, path = %path, status, duration = ?duration, ip = %ip, "request"),
        _ => tracing::info!(method = %method, path = %path, status, duration = ?duration, ip = %ip, "request"),
    }
    resp
}

async fn security_headers_fn(
    State(policy): State<SecurityPolicy>,
    req: Request<Body>,
    next: Next,
) -> Response<Body> {
    let host = policy.request_host(req.headers());
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers.insert(
        axum::http::header::CONTENT_SECURITY_POLICY,
        policy
            .content_security_policy(&host)
            .parse()
            .unwrap_or_else(|_| axum::http::HeaderValue::from_static("default-src 'self'")),
    );
    headers.insert(
        axum::http::header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    if !policy.allow_embedding {
        headers.insert(
            axum::http::header::X_FRAME_OPTIONS,
            axum::http::HeaderValue::from_static("DENY"),
        );
    }
    headers.insert(
        axum::http::header::REFERRER_POLICY,
        axum::http::HeaderValue::from_static("no-referrer"),
    );
    resp
}

async fn cors_fn(
    State(policy): State<SecurityPolicy>,
    req: Request<Body>,
    next: Next,
) -> Response<Body> {
    let origin = req
        .headers()
        .get("Origin")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let same_site = origin
        .as_ref()
        .map(|o| policy.is_same_site_origin(req.headers(), o))
        .unwrap_or(false);

    // 预检请求直接回 204
    if req.method() == axum::http::Method::OPTIONS {
        let mut resp = Response::new(Body::empty());
        if let Some(origin) = origin {
            if same_site {
                insert_cors(&mut resp, &origin);
            }
        }
        *resp.status_mut() = StatusCode::NO_CONTENT;
        return resp;
    }

    let mut resp = next.run(req).await;
    if let Some(origin) = origin {
        if same_site {
            insert_cors(&mut resp, &origin);
        }
    }
    resp
}

fn insert_cors(resp: &mut Response<Body>, origin: &str) {
    let headers = resp.headers_mut();
    if let Ok(v) = axum::http::HeaderValue::from_str(origin) {
        headers.insert("Access-Control-Allow-Origin", v);
    }
    headers.insert(
        "Vary",
        axum::http::HeaderValue::from_static("Origin"),
    );
    headers.insert(
        "Access-Control-Allow-Methods",
        axum::http::HeaderValue::from_static("GET, POST, PUT, DELETE, OPTIONS"),
    );
    headers.insert(
        "Access-Control-Allow-Headers",
        axum::http::HeaderValue::from_static(
            "Content-Type, Authorization, X-Requested-With, X-Auth-Token",
        ),
    );
    headers.insert(
        "Access-Control-Max-Age",
        axum::http::HeaderValue::from_static("86400"),
    );
}

async fn same_origin_write_guard_fn(
    State(policy): State<SecurityPolicy>,
    req: Request<Body>,
    next: Next,
) -> Response<Body> {
    // 只读方法直接放行
    match *req.method() {
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS => {
            return next.run(req).await;
        }
        _ => {}
    }

    let fetch_site = req
        .headers()
        .get("Sec-Fetch-Site")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    // 网关模式：宿主统一认证 + 服务仅本机 socket/回环可达，信任网关转发，
    // 只保留浏览器侧的 Sec-Fetch-Site 跨站标记校验；直连部署保持严格同源比对。
    if policy.allow_embedding {
        if fetch_site == "cross-site" {
            return forbidden(
                StatusCode::FORBIDDEN,
                ERR_CODE_CROSS_SITE_BLOCKED,
                "跨站请求已被拒绝（Sec-Fetch-Site: cross-site）",
            );
        }
        return next.run(req).await;
    }

    let origin = req
        .headers()
        .get("Origin")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    if origin.is_empty() {
        // 无 Origin 的非浏览器客户端（curl、脚本）不受影响；
        // 但若浏览器上报了跨站 Sec-Fetch-Site 则拒绝。
        match fetch_site.as_str() {
            "" | "same-origin" | "none" => next.run(req).await,
            site => forbidden(
                StatusCode::FORBIDDEN,
                ERR_CODE_CROSS_SITE_BLOCKED,
                &format!("跨站请求已被拒绝（Sec-Fetch-Site: {site}）"),
            ),
        }
    } else if !policy.is_same_site_origin(req.headers(), &origin) {
        forbidden(
            StatusCode::FORBIDDEN,
            ERR_CODE_CROSS_SITE_BLOCKED,
            "跨站请求已被拒绝（Origin 与当前服务不一致）",
        )
    } else {
        next.run(req).await
    }
}

async fn auth_fn(State(state): State<AuthState>, req: Request<Body>, next: Next) -> Response<Body> {
    let want = (state.get_token)().trim().to_string();
    if want.is_empty() {
        return next.run(req).await;
    }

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
    if got.is_empty() && state.allow_query {
        got = query_param(req.uri(), "token").unwrap_or_default();
    }

    if !constant_time_eq(got.as_bytes(), want.as_bytes()) {
        return forbidden(
            StatusCode::UNAUTHORIZED,
            ERR_CODE_UNAUTHORIZED,
            "未授权：缺少或错误的访问令牌",
        );
    }
    next.run(req).await
}

async fn body_limit_fn(State(max): State<u64>, req: Request<Body>, next: Next) -> Response<Body> {
    let len = req
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if let Some(len) = len {
        if len > max {
            let mut resp = Response::new(Body::empty());
            *resp.status_mut() = StatusCode::PAYLOAD_TOO_LARGE;
            return resp;
        }
    }
    next.run(req).await
}

// ---------------------------------------------------------------------------
// 辅助
// ---------------------------------------------------------------------------

/// 解析客户端 IP，对齐 Go `ClientIP()` + `SetTrustedProxies(["127.0.0.1","::1"])`：
/// 对端为回环（可信代理）且策略信任转发头时，才采纳 XFF 首地址 / X-Real-IP；
/// 其余情况一律返回对端地址，防止客户端伪造转发头污染审计日志。
fn client_ip(req: &Request<Body>, policy: &SecurityPolicy) -> String {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.ip());
    let peer_trusted = peer.map(|ip| ip.is_loopback()).unwrap_or(false);
    if policy.trust_forwarded_headers && peer_trusted {
        if let Some(xff) = req
            .headers()
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
        {
            return xff;
        }
        if let Some(xri) = req
            .headers()
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
        {
            return xri;
        }
    }
    peer.map(|ip| ip.to_string()).unwrap_or_default()
}

fn forbidden(status: StatusCode, code: &str, msg: &str) -> Response<Body> {
    crate::api::util::json_api(status, &ApiResponse::error_with_code(code, msg))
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

/// 常量时间比较，避免令牌比对侧信道泄漏。
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// 判断监听地址是否为回环（用于启动时的暴露面告警）。
pub fn is_loopback(host: &str) -> bool {
    if host.is_empty() {
        return true;
    }
    if host == "localhost" {
        return true;
    }
    if host == "*" {
        return false;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_detection() {
        assert!(is_loopback(""));
        assert!(is_loopback("localhost"));
        assert!(is_loopback("127.0.0.1"));
        assert!(is_loopback("::1"));
        assert!(!is_loopback("0.0.0.0"));
        assert!(!is_loopback("*"));
        assert!(!is_loopback("192.168.1.1"));
    }

    #[test]
    fn constant_time_compare() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
    }

    #[test]
    fn client_ip_trusted_proxy_uses_xff_first() {
        // MW-001：对端为回环（可信代理）且策略信任转发头时，采纳 XFF 首地址。
        let policy = SecurityPolicy {
            trust_forwarded_headers: true,
            ..Default::default()
        };
        let mut req = Request::new(Body::empty());
        req.headers_mut()
            .insert("x-forwarded-for", "203.0.113.7, 10.0.0.1".parse().unwrap());
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8080))));
        assert_eq!(client_ip(&req, &policy), "203.0.113.7");
    }

    #[test]
    fn client_ip_trusted_proxy_falls_back_xrealip() {
        let policy = SecurityPolicy {
            trust_forwarded_headers: true,
            ..Default::default()
        };
        let mut req = Request::new(Body::empty());
        req.headers_mut()
            .insert("x-real-ip", "203.0.113.9".parse().unwrap());
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 8080))));
        assert_eq!(client_ip(&req, &policy), "203.0.113.9");
    }

    #[test]
    fn client_ip_untrusted_peer_ignores_forged_xff() {
        // 对端非回环（不在可信代理列表）：即便策略标记信任转发头，也忽略伪造的 XFF，
        // 直接返回对端地址，对齐 Go ClientIP 对不可信 peer 的行为。
        let policy = SecurityPolicy {
            trust_forwarded_headers: true,
            ..Default::default()
        };
        let mut req = Request::new(Body::empty());
        req.headers_mut()
            .insert("x-forwarded-for", "203.0.113.7".parse().unwrap());
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([192, 168, 1, 1], 8080))));
        assert_eq!(client_ip(&req, &policy), "192.168.1.1");
    }

    #[test]
    fn client_ip_distrust_policy_uses_peer() {
        let policy = SecurityPolicy {
            trust_forwarded_headers: false,
            ..Default::default()
        };
        let mut req = Request::new(Body::empty());
        req.headers_mut()
            .insert("x-forwarded-for", "203.0.113.7".parse().unwrap());
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8080))));
        assert_eq!(client_ip(&req, &policy), "127.0.0.1");
    }
}
