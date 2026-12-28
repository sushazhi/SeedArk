//! 系统日志端点（迁移自 Go `internal/api/logs.go`）。

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use serde::Deserialize;

use crate::api::util;
use crate::api::Handler;
use crate::applog;

/// 日志服务是否可用；不可用时返回已写好的 503 响应。
fn logs_ready(h: &Handler) -> Option<&Arc<applog::Store>> {
    h.logs.as_ref()
}

#[derive(Debug, Default, Deserialize)]
pub struct LogsQuery {
    #[serde(default)]
    level: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    q: String,
    #[serde(default)]
    limit: Option<String>,
    #[serde(default)]
    offset: Option<String>,
}

/// GET /api/logs 系统日志查询（level/source/q 过滤，分页，最新在前）。
pub async fn list_logs(
    State(h): State<Arc<Handler>>,
    Query(q): Query<LogsQuery>,
) -> Response {
    let Some(store) = logs_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "日志服务未启用");
    };
    let res = store.query(applog::Query {
        level: q.level,
        source: q.source,
        search: q.q,
        limit: util::parse_query_i64(q.limit.as_deref(), 200) as i32,
        offset: util::parse_query_i64(q.offset.as_deref(), 0) as i32,
    });
    util::ok(res)
}

/// DELETE /api/logs 清空系统日志。
pub async fn clear_logs(State(h): State<Arc<Handler>>) -> Response {
    let Some(store) = logs_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "日志服务未启用");
    };
    store.clear();
    util::ok(serde_json::json!({ "cleared": true }))
}

/// 合并日志子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new().route("/logs", get(list_logs).delete(clear_logs))
}
