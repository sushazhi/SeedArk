//! 做种策略端点。迁移自 Go `internal/api/seedpolicy.go`。
//!
//! 做种策略规则 / 全局保护栏 / 执行记录的读写，手动执行一轮、重置已处理标记、
//! 清空执行记录。路径相对 `/api` 前缀。

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::{Path, Query, State},
    http::StatusCode,
    response::Response,
};
use serde_json::json;

use crate::api::Handler;
use crate::state::{now_unix, POLICY_ACTION_DELETE, POLICY_ACTION_DELETE_DATA, POLICY_ACTION_PAUSE};

/// 合并做种策略子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new()
        .route("/seedpolicy", axum::routing::get(list_seed_policy))
        .route("/seedpolicy", axum::routing::post(save_seed_policy_rule))
        .route("/seedpolicy/{id}", axum::routing::delete(delete_seed_policy_rule))
        .route("/seedpolicy/guard", axum::routing::post(save_seed_policy_guard))
        .route("/seedpolicy/run", axum::routing::post(run_seed_policy))
        .route("/seedpolicy/reset", axum::routing::post(reset_seed_policy))
        .route("/seedpolicy/clear-logs", axum::routing::post(clear_seed_policy_logs))
}

/// 去掉空白项，避免界面输入 "a, , b" 时留下无意义条件。
fn clean_list(inp: Vec<String>) -> Vec<String> {
    inp.into_iter()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

/// 返回做种策略规则、全局保护栏与执行记录。
pub async fn list_seed_policy(State(h): State<Arc<Handler>>) -> Response {
    // 规则、保护栏与执行记录取自同一份快照，避免并发增删规则时拼出不一致视图。
    let (rules, policy_guard, logs) = h.state.snapshot(|st| {
        let logs = if st.seed_policy_logs.is_empty() {
            Vec::new()
        } else {
            st.seed_policy_logs.clone()
        };
        (st.seed_policy_rules.clone(), st.seed_policy_guard.clone(), logs)
    });
    crate::api::util::ok(json!({
        "rules": rules,
        "guard": policy_guard,
        "logs": logs,
    }))
}

/// 新增或更新一条做种策略规则。
pub async fn save_seed_policy_rule(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let mut rule: crate::state::SeedPolicyRule = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return crate::api::util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    if rule.action.is_empty() {
        rule.action = POLICY_ACTION_PAUSE.to_string();
    }
    if rule.min_ratio < 0.0 {
        rule.min_ratio = 0.0;
    }
    if rule.min_seed_days < 0.0 {
        rule.min_seed_days = 0.0;
    }
    if rule.min_upload_gb < 0.0 {
        rule.min_upload_gb = 0.0;
    }
    rule.sites = rule.sites.map(clean_list);
    rule.labels = rule.labels.map(clean_list);

    if let Err(e) = validate_seed_policy_rule(&rule) {
        return crate::api::util::err(StatusCode::BAD_REQUEST, e);
    }
    if rule.id.is_empty() {
        rule.id = crate::api::util::new_id("sp");
    }
    let warning = h.persist_state(|st| {
        let mut replaced = false;
        for r in st.seed_policy_rules.iter_mut() {
            if r.id == rule.id {
                *r = rule.clone();
                replaced = true;
                break;
            }
        }
        if !replaced {
            st.seed_policy_rules.push(rule.clone());
        }
    });
    let mut resp = json!({"id": rule.id});
    if !warning.is_empty() {
        resp["warning"] = json!(warning);
    }
    crate::api::util::ok(resp)
}

/// 校验规则可执行，避免误配成「无条件全站删除」。
fn validate_seed_policy_rule(rule: &crate::state::SeedPolicyRule) -> Result<(), String> {
    match rule.action.as_str() {
        POLICY_ACTION_PAUSE | POLICY_ACTION_DELETE | POLICY_ACTION_DELETE_DATA => {}
        _ => return Err("动作无效，仅支持 pause / delete / deleteData".to_string()),
    }
    // 无任何达标条件时，规则会命中范围内所有已完成种子，删除动作尤其危险。
    // 纯继承规则（inheritSite=true）自身阈值留 0 是既定语义：运行时由
    // effectiveRule 按匹配站点的 SiteProfile 补齐阈值，未匹配站点则不命中，
    // 因此豁免本次「至少一个达标条件」校验。
    if !rule.inherit_site
        && rule.min_ratio <= 0.0
        && rule.min_seed_days <= 0.0
        && rule.min_upload_gb <= 0.0
    {
        return Err("至少设置一个达标条件（分享率 / 做种天数 / 上传量）".to_string());
    }
    Ok(())
}

/// 删除规则，并清理其已处理标记。
pub async fn delete_seed_policy_rule(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Response {
    let mut deleted = false;
    let result = h.state.update(|st| {
        for i in (0..st.seed_policy_rules.len()).rev() {
            if st.seed_policy_rules[i].id == id {
                st.seed_policy_rules.remove(i);
                deleted = true;
                break;
            }
        }
        let prefix = format!("{id}\x00");
        st.processed_policy
            .retain(|k, _| !k.starts_with(&prefix));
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

/// 更新全局保护栏。
pub async fn save_seed_policy_guard(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let mut guard: crate::state::SeedPolicyGuard = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return crate::api::util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    if guard.min_seed_hours < 0.0 {
        guard.min_seed_hours = 0.0;
    }
    guard.exclude_sites = guard.exclude_sites.map(clean_list);
    guard.exclude_labels = guard.exclude_labels.map(clean_list);
    let warning = h.persist_state(|st| {
        st.seed_policy_guard = guard.clone();
    });
    let mut resp = json!({"saved": true});
    if !warning.is_empty() {
        resp["warning"] = json!(warning);
    }
    crate::api::util::ok(resp)
}

/// 手动执行一轮做种策略。
pub async fn run_seed_policy(State(h): State<Arc<Handler>>) -> Response {
    match h.seedpolicy.tick().await {
        Ok(res) => crate::api::util::ok(json!({"result": res, "at": now_unix()})),
        Err(e) => crate::api::util::err(StatusCode::BAD_GATEWAY, format!("执行失败: {e}")),
    }
}

/// 清空已处理标记，让所有种子重新参与达标判定。
pub async fn reset_seed_policy(
    State(h): State<Arc<Handler>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let rule_id = q.get("rule").cloned().unwrap_or_default();
    let mut cleared = 0usize;
    let result = h.state.update(|st| {
        let prefix = if rule_id.is_empty() {
            String::new()
        } else {
            format!("{rule_id}\x00")
        };
        st.processed_policy.retain(|k, _| {
            let keep = prefix.is_empty() || k.starts_with(&prefix);
            if !keep {
                cleared += 1;
            }
            keep
        });
    });
    if let Err(e) = &result {
        tracing::warn!(err = %e, "状态持久化失败");
    }
    let mut resp = json!({"cleared": cleared});
    if let Err(e) = result {
        resp["warning"] = json!(format!("已重置，但写入磁盘失败：{e}"));
    }
    crate::api::util::ok(resp)
}

/// 清空执行记录。
pub async fn clear_seed_policy_logs(State(h): State<Arc<Handler>>) -> Response {
    let warning = h.persist_state(|st| {
        st.seed_policy_logs = Vec::new();
    });
    let mut resp = json!({"cleared": true});
    if !warning.is_empty() {
        resp["warning"] = json!(warning);
    }
    crate::api::util::ok(resp)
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

    fn rule(inherit_site: bool) -> crate::state::SeedPolicyRule {
        crate::state::SeedPolicyRule {
            action: POLICY_ACTION_PAUSE.to_string(),
            inherit_site,
            ..Default::default()
        }
    }

    #[test]
    fn inherit_only_rule_accepted_with_zero_thresholds() {
        // 纯继承规则自身阈值全 0 应允许保存：运行时由 effectiveRule 按站点补齐阈值。
        assert!(validate_seed_policy_rule(&rule(true)).is_ok());
    }

    #[test]
    fn requires_condition_when_not_inherit() {
        // 未开启继承且自身无任何达标条件时，仍按原口径拒绝。
        let err = validate_seed_policy_rule(&rule(false)).unwrap_err();
        assert!(err.contains("至少设置一个达标条件"));
    }
}
