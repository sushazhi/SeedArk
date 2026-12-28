//! 组内总限速端点。迁移自 Go `internal/api/speedpolicy.go`。
//!
//! 分组限速规则 / 引擎开关的读写，手动执行一轮组内限速分配。路径相对 `/api` 前缀。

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

/// 合并限速策略子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new()
        .route("/speedpolicy", axum::routing::get(list_speed_policy))
        .route("/speedpolicy", axum::routing::post(save_speed_policy_rule))
        .route("/speedpolicy/{id}", axum::routing::delete(delete_speed_policy_rule))
        .route("/speedpolicy/guard", axum::routing::post(save_speed_policy_guard))
        .route("/speedpolicy/run", axum::routing::post(run_speed_policy))
}

/// 去掉空白项，避免界面输入 "a, , b" 时留下无意义条件。
fn clean_list(inp: Vec<String>) -> Vec<String> {
    inp.into_iter()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

/// 返回组内总限速规则与引擎开关。
pub async fn list_speed_policy(State(h): State<Arc<Handler>>) -> Response {
    let (rules, engine_guard) = h.state.snapshot(|st| {
        (st.speed_policy_rules.clone(), st.speed_policy_guard.clone())
    });
    crate::api::util::ok(json!({
        "rules": rules,
        "guard": engine_guard,
    }))
}

/// 新增或更新一条组内总限速规则。
pub async fn save_speed_policy_rule(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let mut rule: crate::state::SpeedPolicyRule = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return crate::api::util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    rule.sites = clean_list(rule.sites);
    rule.labels = clean_list(rule.labels);

    if let Err(e) = validate_speed_policy_rule(&mut rule) {
        return crate::api::util::err(StatusCode::BAD_REQUEST, e);
    }
    if rule.id.is_empty() {
        rule.id = crate::api::util::new_id("sl");
    }
    let warning = h.persist_state(|st| {
        let mut replaced = false;
        for r in st.speed_policy_rules.iter_mut() {
            if r.id == rule.id {
                *r = rule.clone();
                replaced = true;
                break;
            }
        }
        if !replaced {
            st.speed_policy_rules.push(rule.clone());
        }
    });
    let mut resp = json!({"id": rule.id});
    if !warning.is_empty() {
        resp["warning"] = json!(warning);
    }
    crate::api::util::ok(resp)
}

/// 校验规则可执行。
fn validate_speed_policy_rule(rule: &mut crate::state::SpeedPolicyRule) -> Result<(), String> {
    if rule.down_limit < 0 {
        rule.down_limit = 0;
    }
    if rule.up_limit < 0 {
        rule.up_limit = 0;
    }
    // 两个方向都是 0 = 该规则不限制任何方向，没有意义。
    if rule.down_limit <= 0 && rule.up_limit <= 0 {
        return Err("下载与上传上限至少设置一个（0 = 该方向不限制）".to_string());
    }
    if rule.sites.is_empty() {
        rule.sites = Vec::new();
    }
    if rule.labels.is_empty() {
        rule.labels = Vec::new();
    }
    Ok(())
}

/// 删除规则。引擎在下一轮会自动释放只属于该规则的种子。
pub async fn delete_speed_policy_rule(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Response {
    let mut deleted = false;
    let result = h.state.update(|st| {
        for i in (0..st.speed_policy_rules.len()).rev() {
            if st.speed_policy_rules[i].id == id {
                st.speed_policy_rules.remove(i);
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

/// 更新引擎开关。
pub async fn save_speed_policy_guard(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let guard: crate::state::SpeedPolicyGuard = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return crate::api::util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    let warning = h.persist_state(|st| {
        st.speed_policy_guard = guard.clone();
    });
    let mut resp = json!({"saved": true});
    if !warning.is_empty() {
        resp["warning"] = json!(warning);
    }
    crate::api::util::ok(resp)
}

/// 手动执行一轮组内限速分配（保存规则后无需等待下个 tick 生效）。
pub async fn run_speed_policy(State(h): State<Arc<Handler>>) -> Response {
    match h.speedpolicy.tick().await {
        Ok(res) => crate::api::util::ok(json!({"result": res, "at": now_unix()})),
        Err(e) => crate::api::util::err(StatusCode::BAD_GATEWAY, format!("执行失败: {e}")),
    }
}

/// 读取请求体为字节数组；读取失败时返回已写好的 400 响应。
async fn read_body(body: Body) -> Result<Vec<u8>, Response> {
    let limit = (crate::platform::MAX_TORRENT_FILE_SIZE + (1 << 20)) as usize;
    match axum::body::to_bytes(body, limit).await {
        Ok(b) => Ok(b.to_vec()),
        Err(e) => Err(crate::api::util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}"))),
    }
}
