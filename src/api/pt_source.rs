//! PT 数据源（MoviePilot）端点。迁移自 Go `internal/api/pt_source.go`。
//!
//! 只做单向只读拉取：本面板不登录站点，站点侧账号数值由 MoviePilot 采集后经
//! REST API 提供。这里的三条接口都不改任何种子、不向 MoviePilot 写东西。
//! 令牌只进不出：GET 只回 tokenSet。

use std::sync::Arc;

use axum::{
    Router,
    extract::State,
    http::StatusCode,
    response::Response,
    routing,
};

use crate::api::pt::{json_body, pt_ready};
use crate::api::util;
use crate::api::Handler;
use crate::pt::format_sync_error_msg;
use crate::pt::mpsource::MPSourceConfig;

/// 数据源子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new()
        .route("/pt/source", routing::get(pt_source_status))
        .route("/pt/source", routing::post(pt_save_source))
        .route("/pt/source/sync", routing::post(pt_sync_source))
}

/// GET /pt/source 数据源状态（不含令牌明文）。
async fn pt_source_status(State(h): State<Arc<Handler>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    util::ok(svc.mp_source_status())
}

/// POST /pt/source 保存数据源配置。
async fn pt_save_source(State(h): State<Arc<Handler>>, body: axum::body::Body) -> Response {
    let cfg: MPSourceConfig = match json_body(body).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.save_mp_source(cfg) {
        Ok(status) => util::ok(status),
        Err(e) => util::err(StatusCode::BAD_REQUEST, e),
    }
}

/// POST /pt/source/sync 立即同步一次。
///
/// 走 SyncMPSourceNow：不受「启用自动同步」开关限制（手动点击是明确意图）。
async fn pt_sync_source(State(h): State<Arc<Handler>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.sync_mp_source_now().await {
        Ok(result) => util::ok(result),
        Err(e) => {
            // 对齐 Go ptSyncSource：错误信息外再拼上 result.Message 明细（非空才拼括号）。
            let msg = format_sync_error_msg(&e.message, &e.result);
            util::err(StatusCode::BAD_GATEWAY, msg)
        }
    }
}
