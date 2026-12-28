//! 远端→本地路径映射端点（迁移自 Go `internal/api/paths.go`）。

use std::sync::Arc;

use axum::extract::State;
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use serde_json::json;

use crate::api::util;
use crate::api::Handler;

/// GET /api/paths/map 返回「远端路径 → 本地路径」映射配置。
/// 前端用于「打开所在文件夹」与「复制路径」时的展示转换（Transmission 与宿主
/// 路径不一致的场景，如 Transmission 跑在容器内）。
pub async fn list_path_mappings(State(h): State<Arc<Handler>>) -> Response {
    // Go 里未配置时切片为 nil，序列化为 null；空数组合并成 null 保持兼容。
    let mappings = if h.path_mappings.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::to_value(&h.path_mappings).unwrap_or(serde_json::Value::Null)
    };
    util::ok(json!({ "mappings": mappings }))
}

/// 合并路径映射子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new().route("/paths/map", get(list_path_mappings))
}
