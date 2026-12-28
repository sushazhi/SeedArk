//! 多服务器管理端点（迁移自 Go `internal/api/servers.go`）。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{delete, get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::json;

use crate::api::util;
use crate::api::Handler;
use crate::config;
use crate::driver::Kind;
use crate::rpc;
use crate::state;

// ---------------------------------------------------------------------------
// 路由
// ---------------------------------------------------------------------------

/// 合并服务器管理子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new()
        .route("/servers", get(list_servers).post(save_servers))
        .route("/servers/{index}", delete(delete_server))
        .route("/servers/switch", post(switch_server))
        .route("/servers/{index}/session", get(crate::api::session::get_server_session).put(crate::api::session::set_server_session))
        .route("/servers/{index}/free-space", get(crate::api::session::server_free_space))
}

// ---------------------------------------------------------------------------
// 列表
// ---------------------------------------------------------------------------

/// GET /api/servers 获取服务器列表（脱敏密码）。
pub async fn list_servers(State(h): State<Arc<Handler>>) -> Response {
    let guard = h.state.lock_read();
    let out: Vec<serde_json::Value> = guard
        .servers
        .iter()
        .enumerate()
        .map(|(i, s)| {
            json!({
                "id": s.id,
                "index": i,
                "name": s.name,
                "type": Kind::normalize(&s.r#type).as_str(),
                "url": s.url,
                "user": s.user,
                "hasPass": !s.pass.is_empty(),
                "enabled": s.enabled,
                "diskTotal": s.disk_total.unwrap_or(0),
            })
        })
        .collect();
    util::ok(json!({ "servers": out, "activeServer": guard.active_server }))
}

// ---------------------------------------------------------------------------
// 全量保存
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct ServerInput {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    r#type: String,
    #[serde(default)]
    url: String,
    /// 未提交用户名（None）沿用原值；显式 Some("") 表示清空。
    /// 与 pass 同口径，避免界面仅编辑地址或名称时静默清空凭据。
    #[serde(default)]
    user: Option<String>,
    /// 未提交密码（None）沿用原值；显式 Some("") 表示清空。
    pass: Option<String>,
    #[serde(default)]
    enabled: bool,
    #[serde(default, rename = "diskTotal")]
    disk_total: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
struct SaveServersBody {
    #[serde(default)]
    servers: Vec<ServerInput>,
}

/// 为一条保存输入解析要继承身份的旧服务器（ID / 密码 / 磁盘容量来源）。
///
/// 匹配顺序与 Go `saveServers` 对齐：输入 ID → 地址+名称键 → 索引回退（仅旧版不带 ID 的
/// 列表，且旧行 ID 尚未被前面条目占用）。返回 `None` 表示应生成新 ID。
#[allow(clippy::too_many_arguments)]
fn resolve_old_server<'a>(
    inp: &ServerInput,
    by_id: &'a HashMap<String, state::Server>,
    by_key: &'a HashMap<String, Vec<state::Server>>,
    prev: &'a [state::Server],
    next_len: usize,
    has_server_ids: bool,
    used_ids: &HashSet<String>,
) -> Option<&'a state::Server> {
    if !inp.id.is_empty() && !used_ids.contains(&inp.id) {
        if let Some(o) = by_id.get(&inp.id) {
            return Some(o);
        }
    }
    let key = format!("{}\u{0}{}", inp.url, inp.name);
    if let Some(cands) = by_key.get(&key) {
        for c in cands {
            if !c.id.is_empty() && !used_ids.contains(&c.id) {
                return Some(c);
            }
        }
    }
    if !has_server_ids
        && next_len < prev.len()
        && !used_ids.contains(&prev[next_len].id)
    {
        return Some(&prev[next_len]);
    }
    None
}

/// POST /api/servers 全量保存服务器列表。
pub async fn save_servers(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    let body: SaveServersBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };

    for (i, inp) in body.servers.iter().enumerate() {
        // 空地址行是尚未填完的草稿，必须收下；但写进 .env.local 的值不能含换行（配置注入）。
        if let Err(e) = config::validate_env_value("地址", &inp.url) {
            return util::err(StatusCode::BAD_REQUEST, format!("第 {} 个服务器：{e}", i + 1));
        }
        // 用户名仅在显式提交时校验：缺省沿用旧值，不参与空值检查。
        if let Some(user) = &inp.user {
            if let Err(e) = config::validate_env_value("用户名", user) {
                return util::err(StatusCode::BAD_REQUEST, format!("第 {} 个服务器：{e}", i + 1));
            }
        }
        if let Some(pass) = &inp.pass {
            if let Err(e) = config::validate_env_value("密码", pass) {
                return util::err(StatusCode::BAD_REQUEST, format!("第 {} 个服务器：{e}", i + 1));
            }
        }
        if let Some(t) = inp.disk_total {
            if t < 0 {
                return util::err(
                    StatusCode::BAD_REQUEST,
                    format!("第 {} 个服务器：磁盘总容量不能为负", i + 1),
                );
            }
        }
    }

    // 新版客户端会回传已有服务器 ID；混合 ID 列表中的空 ID 表示新建项，
    // 不能再按索引继承旧身份，否则在中间插入新服务器会把后续旧服务器的 ID 串走。
    let has_server_ids = body.servers.iter().any(|s| !s.id.is_empty());

    if let Err(e) = h.state.update(|st| {
        let mut by_id: HashMap<String, state::Server> = HashMap::new();
        for s in &st.servers {
            by_id.insert(s.id.clone(), s.clone());
        }
        let mut by_key: HashMap<String, Vec<state::Server>> = HashMap::new();
        for s in &st.servers {
            let key = format!("{}\u{0}{}", s.url, s.name);
            by_key.entry(key).or_default().push(s.clone());
        }
        let mut used_ids: HashSet<String> = HashSet::new();
        let mut next: Vec<state::Server> = Vec::with_capacity(body.servers.len());

        for inp in &body.servers {
            let mut s = state::Server {
                name: inp.name.clone(),
                r#type: Kind::normalize(&inp.r#type).as_str().to_string(),
                url: inp.url.clone(),
                user: String::default(),
                enabled: inp.enabled,
                ..Default::default()
            };

            // 密码沿用采用两级匹配：地址+名称相同（覆盖仅调整顺序）；索引相同（覆盖改了地址或名称）。
            let old = resolve_old_server(
                inp,
                &by_id,
                &by_key,
                &st.servers,
                next.len(),
                has_server_ids,
                &used_ids,
            );

            match &old {
                Some(old) => s.id = old.id.clone(),
                None => {
                    loop {
                        let id = state::new_server_id();
                        if !used_ids.contains(&id) {
                            s.id = id;
                            break;
                        }
                    }
                }
            }
            used_ids.insert(s.id.clone());

            // 用户名与密码同口径：缺省沿用旧值，显式传空串才清空。
            match &inp.user {
                Some(user) => s.user = user.clone(),
                None => {
                    if let Some(old) = &old {
                        s.user = old.user.clone();
                    }
                }
            }
            if let Some(pass) = &inp.pass {
                s.pass = pass.clone();
            } else if let Some(old) = &old {
                s.pass = old.pass.clone();
            }
            if let Some(t) = inp.disk_total {
                s.disk_total = Some(t);
            } else if let Some(old) = &old {
                s.disk_total = old.disk_total;
            }
            next.push(s);
        }

        st.servers = next;
        match st.servers.len() {
            0 => st.active_server = -1,
            _ if st.active_server < 0 || st.active_server >= st.servers.len() as i32 => {
                st.active_server = 0
            }
            _ => {}
        }
    }) {
        return util::err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    h.sync_aggregate_targets();
    util::ok(json!({ "updated": true }))
}

// ---------------------------------------------------------------------------
// 删除
// ---------------------------------------------------------------------------

/// DELETE /api/servers/:index 删除指定服务器。
/// 若删掉的正是当前连接的服务器，必须显式热切换 RPC 客户端：连接不会被状态修改
/// 自动带走，否则界面显示的是新的活动服务器、数据却仍来自已被删除的那台。
pub async fn delete_server(State(h): State<Arc<Handler>>, Path(index): Path<String>) -> Response {
    let idx: i32 = match index.parse() {
        Ok(i) => i,
        Err(_) => return util::err(StatusCode::BAD_REQUEST, "无效的服务器索引"),
    };

    let mut deletion_blocked = false;
    let mut deleted = false;
    let mut was_active = false;
    let mut next: Option<rpc::Credentials> = None;

    let update_err = h.state.update(|st| {
        if idx < 0 || idx as usize >= st.servers.len() {
            return;
        }
        let server = st.servers[idx as usize].clone();

        // 删除下载器会让 Manager 丢弃该成员的连接实例；若组内限速仍有接管记录，
        // 后续将无法向已删除的下载器发送恢复限速的请求，可能留下引擎侧限速残留。
        // 检查必须放在状态更新锁内，与限速接管记录的持久化更新串行化。
        for (torrent_id, applied) in &st.speed_policy_applied {
            let owned = if applied.server_key.as_deref().map(|k| !k.is_empty()).unwrap_or(false) {
                applied.server_key.as_deref() == Some(server.id.as_str())
            } else if let Some(owner_idx) = applied.server_index {
                owner_idx == idx
            } else {
                let (owner, _) = rpc::decode_id(*torrent_id);
                if owner >= 0 {
                    owner == idx
                } else {
                    st.active_server == idx
                }
            };
            if owned {
                deletion_blocked = true;
                return;
            }
        }

        was_active = st.active_server == idx;
        st.servers.remove(idx as usize);
        match st.servers.len() {
            0 => st.active_server = -1,
            _ if st.active_server > idx => st.active_server -= 1,
            _ if st.active_server == idx => st.active_server = 0,
            _ => {}
        }
        if st.active_server >= 0 && (st.active_server as usize) < st.servers.len() {
            let srv = &st.servers[st.active_server as usize];
            if !srv.url.is_empty() {
                next = Some(rpc::Credentials {
                    kind: Kind::normalize(&srv.r#type),
                    url: srv.url.clone(),
                    user: srv.user.clone(),
                    pass: srv.pass.clone(),
                });
            }
        }
        deleted = true;
    });

    if deletion_blocked {
        return util::err(
            StatusCode::CONFLICT,
            "该服务器仍有组内限速接管记录，请先恢复该服务器的限速设置后再删除；服务器离线时请先恢复连接",
        );
    }
    if !deleted {
        return util::err(StatusCode::BAD_REQUEST, "服务器不存在");
    }

    let mut warnings: Vec<String> = Vec::new();
    if let Err(e) = update_err {
        warnings.push(format!("删除已生效但写入状态文件失败: {e}"));
    }

    if was_active {
        match &next {
            None => warnings.push("已删除当前服务器且没有可用的备用服务器，连接保持不变".to_string()),
            Some(cred) => {
                if let Err(e) = h.rpc.reconfigure(cred.clone()) {
                    warnings.push("切换到备用服务器失败，连接仍指向已删除的服务器".to_string());
                    tracing::warn!("切换到备用服务器失败: {e}");
                } else {
                    if let Err(e) = h.rpc.ping().await {
                        warnings.push(format!("已切换到备用服务器，但连接测试失败: {e}"));
                    }
                    let poll = util::format_duration(h.hub.get_poll_interval());
                    if let Err(e) = config::save_local_settings(
                        &h.data_dir,
                        &h.current_local_settings(cred.clone(), poll),
                    ) {
                        warnings.push("连接配置未能写入 .env.local，重启后仍会使用原地址".to_string());
                        tracing::warn!("持久化连接配置失败: {e}");
                    }
                    h.hub.bump();
                }
            }
        }
    }

    // 聚合成员必须按删除后的列表重建：members 以服务器索引为键，删掉一台会让后面
    // 所有条目的索引整体前移；放在 Reconfigure 之后（Reconfigure 会清空 members）。
    h.sync_aggregate_targets();

    let mut out = json!({ "deleted": true });
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("；"));
    }
    util::ok(out)
}

// ---------------------------------------------------------------------------
// 切换
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SwitchBody {
    index: i32,
}

/// POST /api/servers/switch 切换到指定服务器（测试连通后热更新并持久化）。
pub async fn switch_server(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    let body: SwitchBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };

    let cred = {
        let guard = h.state.lock_read();
        if body.index < 0 || body.index >= guard.servers.len() as i32 {
            return util::err(StatusCode::BAD_REQUEST, "服务器不存在");
        }
        let srv = &guard.servers[body.index as usize];
        if srv.url.is_empty() {
            return util::err(StatusCode::BAD_REQUEST, "该服务器未填写地址");
        }
        if !srv.enabled {
            return util::err(StatusCode::BAD_REQUEST, "该服务器未启用");
        }
        credentials_of(srv)
    };

    // 记录当前配置以便失败回滚。
    let old = h.rpc.credentials();

    // 热更新客户端（按服务器类型切换到对应驱动）。
    if let Err(e) = h.rpc.reconfigure(cred.clone()) {
        return util::err(StatusCode::BAD_GATEWAY, format!("切换失败: {e}"));
    }
    // 测试连通性。
    let version = match h.rpc.ping().await {
        Ok(v) => v,
        Err(e) => {
            let _ = h.rpc.reconfigure(old);
            // Reconfigure 会把聚合成员整批作废，回滚后必须按当前配置重建。
            h.sync_aggregate_targets();
            return util::err_code(
                StatusCode::BAD_GATEWAY,
                crate::models::ERR_CODE_SERVER_UNREACHABLE,
                format!("无法连接该服务器，已回滚: {e}"),
            );
        }
    };

    // 持久化：内存已切换成功，写盘失败不回滚连接，但必须显式告知用户重启后会回滚。
    let mut warnings: Vec<String> = Vec::new();
    let warn = h.persist_state(|s| {
        s.active_server = body.index;
    });
    if !warn.is_empty() {
        warnings.push("活动服务器未能写入状态文件，重启后会回到原服务器".to_string());
    }

    // 必须携带全部受管键：.env.local 是整文件重写，漏传的键会被写成空值。
    let poll = util::format_duration(h.hub.get_poll_interval());
    if let Err(e) = config::save_local_settings(
        &h.data_dir,
        &h.current_local_settings(cred.clone(), poll),
    ) {
        warnings.push("连接配置未能写入 .env.local，重启后仍会使用原地址".to_string());
        tracing::warn!("持久化连接配置失败: {e}");
    }

    // 服务器列表/类型可能已变，重新计算聚合成员；切换后立即触发一次拉取。
    h.sync_aggregate_targets();
    h.hub.bump();

    let mut out = json!({ "index": body.index, "version": version });
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("；"));
    }
    util::ok(out)
}

/// 把持久化的一台服务器条目转成连接凭据。
fn credentials_of(s: &state::Server) -> rpc::Credentials {
    rpc::Credentials {
        kind: Kind::normalize(&s.r#type),
        url: s.url.clone(),
        user: s.user.clone(),
        pass: s.pass.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(id: &str, url: &str, name: &str) -> state::Server {
        state::Server {
            id: id.into(),
            name: name.into(),
            url: url.into(),
            ..Default::default()
        }
    }

    #[test]
    fn index_fallback_skips_already_used_id() {
        let prev = vec![server("s1", "http://a", "A"), server("s2", "http://b", "B")];
        let mut used_ids = HashSet::new();
        used_ids.insert("s1".to_string());
        let by_id = HashMap::new();
        let by_key = HashMap::new();
        let inp = ServerInput {
            name: "B".into(),
            url: "http://b".into(),
            ..Default::default()
        };
        let old = resolve_old_server(&inp, &by_id, &by_key, &prev, 0, false, &used_ids);
        assert!(old.is_none(), "已被占用的 s1 不得经索引回退继承");
    }

    #[test]
    fn index_fallback_inherits_unused_id() {
        let prev = vec![server("s1", "http://a", "A")];
        let used_ids = HashSet::new();
        let by_id = HashMap::new();
        let by_key = HashMap::new();
        let inp = ServerInput {
            name: "A".into(),
            url: "http://a".into(),
            ..Default::default()
        };
        let old = resolve_old_server(&inp, &by_id, &by_key, &prev, 0, false, &used_ids);
        assert_eq!(old.map(|o| o.id.as_str()), Some("s1"));
    }

    #[test]
    fn mixed_id_list_skips_index_fallback() {
        let prev = vec![server("s1", "http://a", "A")];
        let used_ids = HashSet::new();
        let by_id = HashMap::new();
        let by_key = HashMap::new();
        let inp = ServerInput {
            name: "A".into(),
            url: "http://a".into(),
            ..Default::default()
        };
        // 新版客户端回传了 ID：索引回退分支整体不生效。
        let old = resolve_old_server(&inp, &by_id, &by_key, &prev, 0, true, &used_ids);
        assert!(old.is_none());
    }
}
