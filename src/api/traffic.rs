//! 历史流量端点。迁移自 Go `internal/api/traffic.go`。
//!
//! 历史流量折线图查询：`range=24h|7d|30d`，缺省 24h。路径相对 `/api` 前缀。

use std::collections::HashMap;
use std::sync::Arc;

use axum::{
    Router,
    extract::{Query, State},
    http::StatusCode,
    response::Response,
};

use crate::api::Handler;

/// 合并流量历史子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new().route("/traffic/history", axum::routing::get(traffic_history))
}

/// 流量历史服务是否可用；不可用时返回已写好的 503 响应。
fn traffic_ready(h: &Handler) -> Result<&Arc<crate::traffic::Service>, Response> {
    match &h.traffic_svc {
        Some(svc) => Ok(svc),
        None => Err(crate::api::util::err(
            StatusCode::SERVICE_UNAVAILABLE,
            "流量历史服务未启用",
        )),
    }
}

/// 历史流量折线图。
pub async fn traffic_history(State(h): State<Arc<Handler>>, Query(q): Query<HashMap<String, String>>) -> Response {
    let svc = match traffic_ready(&h) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let range = q.get("range").map(|s| s.trim()).unwrap_or_default();
    match svc.history(&range) {
        Ok(snap) => crate::api::util::ok(snap),
        Err(e) => crate::api::util::err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}
