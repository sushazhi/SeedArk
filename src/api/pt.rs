//! PT 中心（保种台）HTTP 端点。迁移自 Go `internal/api/pt.go`。
//!
//! `routes()` 合并 pt_v3 / pt_source 子路由；所有路径相对 `/api` 前缀。

use std::collections::HashMap;
use std::sync::Arc;

use axum::{
    Router,
    body::to_bytes,
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode},
    response::Response,
    routing,
};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::de::DeserializeOwned;
use serde_json::json;

use crate::api::util;
use crate::api::Handler;
use crate::pt::Service;
use crate::pt::types::{ContractRequest, SitesResponse};
use crate::state::{match_site_profile, SiteProfile, Store};

/// 合并全部 PT 子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new()
        // ---------- pt.go ----------
        .route("/pt/overview", routing::get(pt_overview))
        .route("/pt/ledger", routing::get(pt_ledger))
        .route("/pt/calendar", routing::get(pt_calendar))
        .route("/pt/vault", routing::get(pt_vault))
        .route("/pt/vault/{id}", routing::get(pt_vault_detail))
        .route("/pt/vault/{id}/file", routing::get(pt_vault_file))
        .route("/pt/vault/{id}/revive", routing::post(pt_vault_revive))
        .route("/pt/vault/{id}", routing::delete(pt_vault_delete))
        .route("/pt/matrix", routing::get(pt_matrix))
        .route("/pt/sites", routing::get(pt_sites))
        .route("/pt/sites", routing::post(pt_save_site))
        .route("/pt/sites/seed", routing::post(pt_seed_sites))
        .route("/pt/sites/{id}", routing::delete(pt_delete_site))
        .route("/pt/sample", routing::post(pt_sample))
        .route("/pt/traffic/sites", routing::get(pt_farm_traffic))
        .route("/pt/contract", routing::post(pt_set_contract))
        .route("/pt/contract/{hash}", routing::delete(pt_delete_contract))
        .merge(crate::api::pt_v3::routes())
        .merge(crate::api::pt_source::routes())
}

/// PT 服务是否可用；不可用时返回已写好的 503 响应。
pub(crate) fn pt_ready(h: &Handler) -> Result<&Arc<Service>, Response> {
    match &h.pt_svc {
        Some(svc) => Ok(svc),
        None => Err(util::err(
            StatusCode::SERVICE_UNAVAILABLE,
            "PT 服务未启用",
        )),
    }
}

/// 解析 JSON 请求体；格式非法时返回 400，文案与 Go `ShouldBindJSON` 对齐。
pub(crate) async fn json_body<T: DeserializeOwned>(body: axum::body::Body) -> Result<T, Response> {
    let bytes = to_bytes(body, usize::MAX)
        .await
        .map_err(|e| util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")))
}

/// 读取查询参数并去除首尾空白（对齐 Go `strings.TrimSpace(c.Query(...))`）。
pub(crate) fn query_trim(q: &HashMap<String, String>, key: &str) -> String {
    q.get(key).map(|s| s.trim()).unwrap_or_default().to_string()
}

/// 读取原始查询参数（不去空白，对齐 Go `c.Query(...)`）。
pub(crate) fn query_raw(q: &HashMap<String, String>, key: &str) -> String {
    q.get(key).cloned().unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 概览 / 台账 / 日历 / 档案库 / 矩阵
// ---------------------------------------------------------------------------

/// GET /pt/overview 概览。
async fn pt_overview(State(h): State<Arc<Handler>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.overview().await {
        Ok(out) => util::ok(out),
        Err(e) => util::err(StatusCode::BAD_GATEWAY, e),
    }
}

/// GET /pt/ledger 资产台账。
async fn pt_ledger(State(h): State<Arc<Handler>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.ledger().await {
        Ok(out) => util::ok(out),
        Err(e) => util::err(StatusCode::BAD_GATEWAY, e),
    }
}

/// GET /pt/calendar 释放日历（month=YYYY-MM，缺省当月）。
async fn pt_calendar(State(h): State<Arc<Handler>>, Query(q): Query<HashMap<String, String>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let month = query_trim(&q, "month");
    match svc.calendar(&month).await {
        Ok(out) => util::ok(out),
        Err(e) => util::err(StatusCode::BAD_REQUEST, e),
    }
}

/// GET /pt/vault 档案列表（q=名称/hash/站点）。
async fn pt_vault(State(h): State<Arc<Handler>>, Query(q): Query<HashMap<String, String>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    util::ok(svc.vault_list(&query_raw(&q, "q")))
}

/// GET /pt/vault/:id 档案详情。
async fn pt_vault_detail(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (entry, files, ok) = svc.vault_detail(&id);
    if !ok {
        return util::err(StatusCode::NOT_FOUND, "档案不存在");
    }
    util::ok(json!({"entry": entry, "files": files}))
}

/// GET /pt/vault/:id/file 下载留档的 .torrent（v1 驱动未导出时返回 404）。
async fn pt_vault_file(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (data, ok) = svc.vault_torrent_bytes(&id);
    if !ok {
        return util::err(StatusCode::NOT_FOUND, "该档案没有留存的种子文件");
    }
    torrent_response(&id, data)
}

/// POST /pt/vault/:id/revive 复活档案。
async fn pt_vault_revive(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.revive(&id).await {
        Ok((id, via)) => {
            svc.invalidate_refs();
            util::ok(json!({"id": id, "via": via}))
        }
        Err(e) => {
            // 档案不存在返回 404；下载器/上游失败才是 502，两者不能混为一谈。
            if e.is_not_found() {
                util::err(StatusCode::NOT_FOUND, e.to_string())
            } else {
                util::err(StatusCode::BAD_GATEWAY, e.to_string())
            }
        }
    }
}

/// DELETE /pt/vault/:id 删除档案。
async fn pt_vault_delete(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    if !svc.vault_remove(&id) {
        return util::err(StatusCode::NOT_FOUND, "档案不存在");
    }
    util::ok(json!({"deleted": true}))
}

/// GET /pt/matrix 同内容矩阵。
async fn pt_matrix(State(h): State<Arc<Handler>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.matrix().await {
        Ok(out) => util::ok(out),
        Err(e) => util::err(StatusCode::BAD_GATEWAY, e),
    }
}

// ---------------------------------------------------------------------------
// 站点规则
// ---------------------------------------------------------------------------

/// GET /pt/sites 站点规则 + 当前检测到的站点。
async fn pt_sites(State(h): State<Arc<Handler>>) -> Response {
    let profiles = h.state.snapshot(|st| st.site_profiles.clone());
    let mut detected = Vec::new();
    if let Some(svc) = &h.pt_svc {
        if let Ok(d) = svc.detected_sites().await {
            detected = d;
        }
    }
    util::ok(SitesResponse { profiles, detected })
}

/// POST /pt/sites 新增/更新站点规则。
async fn pt_save_site(State(h): State<Arc<Handler>>, body: axum::body::Body) -> Response {
    let profile: SiteProfile = match json_body(body).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    match upsert_profile(&h.state, profile) {
        Ok(saved) => {
            if let Some(svc) = &h.pt_svc {
                svc.invalidate_refs();
            }
            util::ok(saved)
        }
        Err(e) => util::err(StatusCode::BAD_REQUEST, e),
    }
}

/// POST /pt/sites/seed 为检测到的站点批量生成占位规则（不猜天数）。
async fn pt_seed_sites(State(h): State<Arc<Handler>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match seed_profiles(svc, &h.state).await {
        Ok(n) => {
            svc.invalidate_refs();
            util::ok(json!({"created": n}))
        }
        Err(e) => util::err(StatusCode::BAD_GATEWAY, e),
    }
}

/// DELETE /pt/sites/:id 删除站点规则。
async fn pt_delete_site(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Response {
    match delete_profile(&h.state, &id) {
        Ok(true) => {
            if let Some(svc) = &h.pt_svc {
                svc.invalidate_refs();
            }
            util::ok(json!({"deleted": true}))
        }
        Ok(false) => util::err(StatusCode::NOT_FOUND, "站点规则不存在"),
        Err(e) => util::err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

// ---------------------------------------------------------------------------
// 采样 / 刷流看板 / 保种契约
// ---------------------------------------------------------------------------

/// POST /pt/sample 手动采样。
async fn pt_sample(State(h): State<Arc<Handler>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.sample().await {
        Ok(n) => util::ok(json!({"sampled": true, "count": n})),
        Err(e) => util::err(StatusCode::BAD_GATEWAY, e),
    }
}

/// GET /pt/traffic/sites 站点刷流看板（days=7|30，缺省 30）。
async fn pt_farm_traffic(State(h): State<Arc<Handler>>, Query(q): Query<HashMap<String, String>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let mut days = 0;
    let raw = query_trim(&q, "days");
    if !raw.is_empty() {
        match raw.parse::<i32>() {
            Ok(n) => days = n,
            Err(_) => return util::err(StatusCode::BAD_REQUEST, "days 必须是整数"),
        }
    }
    let from = query_raw(&q, "from");
    let to = query_raw(&q, "to");
    match svc.farm_traffic_range(days, &from, &to).await {
        Ok(out) => util::ok(out),
        Err(e) => util::err(StatusCode::BAD_REQUEST, e),
    }
}

/// POST /pt/contract 设置/覆盖一颗种子的保种契约（只写承诺，不触发动作）。
async fn pt_set_contract(State(h): State<Arc<Handler>>, body: axum::body::Body) -> Response {
    let req: ContractRequest = match json_body(body).await {
        Ok(r) => r,
        Err(r) => return r,
    };
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.set_contract(req) {
        Ok(saved) => util::ok(saved),
        Err(e) => util::err(StatusCode::BAD_REQUEST, e),
    }
}

/// DELETE /pt/contract/:hash 解除保种契约。
async fn pt_delete_contract(State(h): State<Arc<Handler>>, Path(hash): Path<String>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.remove_contract(&hash) {
        Ok((true, _)) => util::ok(json!({"deleted": true})),
        Ok((false, _)) => util::err(StatusCode::NOT_FOUND, "该种子没有保种契约"),
        Err(e) => util::err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

// ---------------------------------------------------------------------------
// 站点规则辅助（对齐 Go `internal/pt` 包级函数）
// ---------------------------------------------------------------------------

/// 保存/更新一条站点规则（空 ID 视为新建）。
fn upsert_profile(st: &Store, mut p: SiteProfile) -> Result<SiteProfile, String> {
    if p.name.trim().is_empty() {
        return Err("站点名不能为空".to_string());
    }
    if p.r#match.trim().is_empty() {
        p.r#match = p.name.trim().to_lowercase();
    }
    if p.id.is_empty() {
        p.id = util::new_id("sp-");
    }
    st.update(|s| {
        if let Some(existing) = s.site_profiles.iter_mut().find(|x| x.id == p.id) {
            *existing = p.clone();
        } else {
            s.site_profiles.push(p.clone());
        }
    })
    .map_err(|e| e.to_string())?;
    Ok(p)
}

/// 删除站点规则；返回是否找到。
fn delete_profile(st: &Store, id: &str) -> Result<bool, String> {
    let mut found = false;
    st.update(|s| {
        if let Some(pos) = s.site_profiles.iter().position(|x| x.id == id) {
            s.site_profiles.remove(pos);
            found = true;
        }
    })
    .map_err(|e| e.to_string())?;
    Ok(found)
}

/// 为尚未配置规则的站点批量创建占位规则（不猜任何天数）。
async fn seed_profiles(svc: &Service, st: &Store) -> Result<i32, String> {
    let detected = svc.detected_sites().await?;
    let mut created = 0;
    st.update(|s| {
        for d in &detected {
            let name = d.site.trim().to_string();
            if name.is_empty() {
                continue;
            }
            let exists = s.site_profiles.iter().any(|p| {
                p.name.trim().eq_ignore_ascii_case(&name)
                    || match_site_profile(std::slice::from_ref(p), &name).1
            });
            if exists {
                continue;
            }
            let mut profile = SiteProfile::default();
            profile.id = format!(
                "sp-{}-{}",
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0),
                created
            );
            profile.name = name.clone();
            profile.r#match = name.to_lowercase();
            profile.enabled = true;
            s.site_profiles.push(profile);
            created += 1;
        }
    })
    .map_err(|e| e.to_string())?;
    Ok(created)
}

// ---------------------------------------------------------------------------
// 下载响应
// ---------------------------------------------------------------------------

/// 构造 .torrent 下载响应；文件名收敛对齐 Go `safeDownloadName`。
fn torrent_response(id: &str, data: Vec<u8>) -> Response {
    let name = safe_download_name(id);
    let mut resp = Response::new(axum::body::Body::from(data));
    resp.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-bittorrent"),
    );
    resp.headers_mut().insert(
        axum::http::header::CONTENT_DISPOSITION,
        content_disposition(&name),
    );
    resp
}

/// 生成安全的 `Content-Disposition` 头值。
///
/// 纯可见 ASCII（不含引号/控制符）走普通 `filename` 参数；含非 ASCII 或非法字符时按
/// RFC 5987 用 `filename*=UTF-8''<percent-encoded>` 表达，并附 ASCII 兜底名。Go 参考用
/// `mime.FormatMediaType` 完成等价编码；这里不再对 HeaderValue 做 `unwrap()`，非法输入回退到
/// 静态安全值，避免 handler panic。
fn content_disposition(name: &str) -> HeaderValue {
    let file_name = format!("{name}.torrent");
    let ascii_safe = file_name
        .bytes()
        .all(|b| b == b' ' || (b.is_ascii_graphic() && b != b'"'));
    if ascii_safe {
        let raw = format!(r#"attachment; filename="{file_name}""#);
        return HeaderValue::from_str(&raw)
            .unwrap_or_else(|_| HeaderValue::from_static("attachment; filename=\"seedark.torrent\""));
    }
    let encoded = utf8_percent_encode(&file_name, NON_ALPHANUMERIC).to_string();
    let raw = format!(r#"attachment; filename="seedark.torrent"; filename*=UTF-8''{encoded}"#);
    HeaderValue::from_str(&raw)
        .unwrap_or_else(|_| HeaderValue::from_static("attachment; filename=\"seedark.torrent\""))
}

/// 收敛下载文件名：去掉路径分隔与引号，超长截断 80 字符。
fn safe_download_name(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() {
        return "seedark".to_string();
    }
    let bad: &[char] = &['/', '\\', '"', '\n', '\r'];
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if bad.contains(&ch) {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    if out.chars().count() > 80 {
        out = out.chars().take(80).collect();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cjk_filename_disposition_uses_rfc5987() {
        let resp = torrent_response("电影 种子 演示", vec![1, 2, 3]);
        let h = resp
            .headers()
            .get(axum::http::header::CONTENT_DISPOSITION)
            .expect("Content-Disposition 已写入");
        let raw = h.to_str().expect("头值可解析");
        assert!(raw.contains("filename*=UTF-8''"), "{raw}");
        assert!(raw.contains("%E7%94%B5"), "{raw}");
        // RFC 5987 百分号编码可还原出原始中文文件名。
        let encoded = raw
            .rsplit_once("filename*=UTF-8''")
            .expect("filename* 段存在")
            .1;
        let decoded = percent_encoding::percent_decode_str(encoded)
            .decode_utf8()
            .expect("编码为合法 UTF-8");
        assert!(decoded.starts_with("电影 种子 演示"), "{decoded}");
    }

    #[test]
    fn ascii_filename_disposition_plain() {
        let resp = torrent_response("ubuntu-24.04", vec![1, 2, 3]);
        let h = resp
            .headers()
            .get(axum::http::header::CONTENT_DISPOSITION)
            .expect("Content-Disposition 已写入");
        assert_eq!(
            h.to_str().unwrap(),
            r#"attachment; filename="ubuntu-24.04.torrent""#
        );
    }

    #[test]
    fn quote_in_filename_escaped_and_safe() {
        // 引号/控制符被 safe_download_name 替换为下划线，整体仍为 ASCII 安全值。
        let resp = torrent_response(r#"a"b"c"#, vec![1, 2, 3]);
        let h = resp
            .headers()
            .get(axum::http::header::CONTENT_DISPOSITION)
            .expect("Content-Disposition 已写入");
        assert!(h.to_str().unwrap().starts_with("attachment; filename="));
    }
}
