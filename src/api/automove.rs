//! 自动文件管理端点。迁移自 Go `internal/api/automove.go`。
//!
//! 自动归档规则的列表 / 新增更新 / 删除 / 手动执行一轮。路径相对 `/api` 前缀。

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::{Path, State},
    http::StatusCode,
    response::Response,
};
use serde_json::json;

use crate::api::Handler;
use crate::state::now_unix;

/// 合并自动文件管理子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new()
        .route("/automove", axum::routing::get(list_auto_move_rules))
        .route("/automove", axum::routing::post(save_auto_move_rule))
        .route("/automove/{id}", axum::routing::delete(delete_auto_move_rule))
        .route("/automove/run", axum::routing::post(run_auto_move))
}

/// 获取自动文件管理规则列表。
pub async fn list_auto_move_rules(State(h): State<Arc<Handler>>) -> Response {
    let rules = h.state.snapshot(|st| st.auto_move_rules.clone());
    crate::api::util::ok(json!({"rules": rules}))
}

/// 新增或更新规则。
pub async fn save_auto_move_rule(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let mut rule: crate::state::AutoMoveRule = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return crate::api::util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    if rule.target_dir.is_empty() {
        return crate::api::util::err(StatusCode::BAD_REQUEST, "目标目录不能为空");
    }
    // 清理列表中的空白项与纯空格条件，避免「 video 」这类规则永远无法命中。
    rule.sites = rule.sites.map(clean_list);
    rule.labels = rule.labels.map(clean_list);
    if rule.id.is_empty() {
        rule.id = crate::api::util::new_id("mv");
    }
    let warning = h.persist_state(|st| {
        let mut replaced = false;
        for r in st.auto_move_rules.iter_mut() {
            if r.id == rule.id {
                *r = rule.clone();
                replaced = true;
                break;
            }
        }
        if !replaced {
            st.auto_move_rules.push(rule.clone());
        }
    });
    let mut resp = json!({"id": rule.id});
    if !warning.is_empty() {
        resp["warning"] = json!(warning);
    }
    crate::api::util::ok(resp)
}

/// 删除规则。
pub async fn delete_auto_move_rule(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Response {
    let mut deleted = false;
    let result = h.state.update(|st| {
        for i in (0..st.auto_move_rules.len()).rev() {
            if st.auto_move_rules[i].id == id {
                st.auto_move_rules.remove(i);
                deleted = true;
                break;
            }
        }
    });
    if let Err(e) = &result {
        tracing::warn!(err = %e, "状态持久化失败");
    }
    if !deleted {
        return crate::api::util::err(StatusCode::BAD_REQUEST, "规则不存在");
    }
    let mut resp = json!({"deleted": true});
    if let Err(e) = result {
        resp["warning"] = json!(format!("已删除，但写入磁盘失败：{e}"));
    }
    crate::api::util::ok(resp)
}

/// 手动执行一轮自动文件管理。
pub async fn run_auto_move(State(h): State<Arc<Handler>>) -> Response {
    match h.automove.tick().await {
        Ok(()) => crate::api::util::ok(json!({"run": true, "at": now_unix()})),
        Err(e) => crate::api::util::err(StatusCode::BAD_GATEWAY, format!("执行失败: {e}")),
    }
}

/// 去掉空白项，避免界面输入 "a, , b" 时留下无意义条件（对齐 Go `cleanList`）。
fn clean_list(inp: Vec<String>) -> Vec<String> {
    inp.into_iter()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

/// 读取请求体为字节数组；读取失败时返回已写好的 400 响应。
async fn read_body(body: Body) -> Result<Vec<u8>, Response> {
    let limit = (crate::platform::MAX_TORRENT_FILE_SIZE + (1 << 20)) as usize;
    match axum::body::to_bytes(body, limit).await {
        Ok(b) => Ok(b.to_vec()),
        Err(e) => Err(crate::api::util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_list_trims_and_drops_blank() {
        let cleaned = clean_list(vec![
            " video ".to_string(),
            String::new(),
            "  ".to_string(),
            "Movie".to_string(),
        ]);
        assert_eq!(cleaned, vec!["video", "Movie"]);
    }
}
