//! 带宽组端点（Transmission 4.x group-get / group-set）。
//! 迁移自 Go `internal/api/groups.go`。

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::api::util;
use crate::api::Handler;

/// GET /api/session/groups 获取带宽组列表（Transmission 4.x group-get）。
pub async fn list_groups(State(h): State<Arc<Handler>>) -> Response {
    match h.rpc.get_session_groups().await {
        Ok(groups) => util::ok(groups),
        Err(e) => util::backend_err("获取带宽组失败", &e),
    }
}

/// GET /api/servers/:index/groups 指定服务器的带宽组列表。
/// 聚合视图下「其他属性」要按种子所属服务器读组：活动连接可能是另一种下载器，
/// 用它的组列表（或把空数组写回去）会串到别的服务器语义上。
pub async fn server_groups(
    State(h): State<Arc<Handler>>,
    Path(index): Path<String>,
) -> Response {
    let idx: i32 = match index.parse() {
        Ok(i) => i,
        Err(_) => return util::err(StatusCode::BAD_REQUEST, "无效的服务器索引"),
    };
    let b = match h.member_backend(idx) {
        Ok(b) => b,
        Err(e) => return h.backend_error_response(&e),
    };
    match b.get_session_groups().await {
        Ok(groups) => util::ok(groups),
        Err(e) => util::backend_err("获取带宽组失败", &e),
    }
}

#[derive(Debug, Deserialize)]
struct SaveGroupBody {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "downKB")]
    down_kb: Option<i64>,
    #[serde(default, rename = "upKB")]
    up_kb: Option<i64>,
    #[serde(default, rename = "downEnabled")]
    down_enabled: Option<bool>,
    #[serde(default, rename = "upEnabled")]
    up_enabled: Option<bool>,
    #[serde(default, rename = "honorsSessionLimits")]
    honors_session_limits: Option<bool>,
}

/// PUT /api/session/groups 创建或更新带宽组（group-set，同名即更新）。
pub async fn save_group(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    let body: SaveGroupBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    if body.name.is_empty() {
        return util::err(StatusCode::BAD_REQUEST, "缺少组名");
    }
    let mut fields: Map<String, Value> = Map::new();
    // 负限速钳到 0，与 speedpolicy 保存口径一致：0 表示该方向不限制，
    // 负值不能原样落库并下发给下载器。
    if let Some(down) = body.down_kb {
        fields.insert("speed-limit-down".into(), json!(non_negative_limit(down)));
    }
    if let Some(up) = body.up_kb {
        fields.insert("speed-limit-up".into(), json!(non_negative_limit(up)));
    }
    if let Some(down_enabled) = body.down_enabled {
        fields.insert("speed-limit-down-enabled".into(), json!(down_enabled));
    }
    if let Some(up_enabled) = body.up_enabled {
        fields.insert("speed-limit-up-enabled".into(), json!(up_enabled));
    }
    if let Some(honors) = body.honors_session_limits {
        fields.insert("honorsSessionLimits".into(), json!(honors));
    }
    match h.rpc.set_session_group(body.name, fields).await {
        Ok(()) => util::ok(json!({ "saved": true })),
        Err(e) => util::backend_err("保存带宽组失败", &e),
    }
}

/// 负限速钳到 0：0 表示该方向不限制，与 speedpolicy 保存口径一致。
fn non_negative_limit(v: i64) -> i64 {
    if v < 0 {
        0
    } else {
        v
    }
}

/// 合并带宽组子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new()
        .route("/session/groups", get(list_groups).put(save_group))
        .route("/servers/{index}/groups", get(server_groups))
}

// 避免未使用告警：HashMap 预留给字段扩展。
#[allow(dead_code)]
type _Reserved = HashMap<String, Value>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_negative_limit_clamps_negative() {
        // 负限速钳到 0：0 表示该方向不限制，与 speedpolicy 保存口径一致。
        let cases = [(5, 5), (0, 0), (-3, 0), (-100, 0)];
        for (input, want) in cases {
            assert_eq!(non_negative_limit(input), want, "input={input}");
        }
    }
}
