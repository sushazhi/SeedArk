//! MoviePilot 只读数据源同步。迁移自 Go `internal/pt/mpsource.go`。
//!
//! 单向只读：拉回来写进 `site-snapshots.json`（source=auto），绝不向 MoviePilot 写任何东西。
//! 通道顺序：REST 双认证（X-API-KEY → Bearer）→ 都拒则走 MCP 端点；按 200/页翻页。

use crate::pt::types::SiteSnapshot;
use crate::state::{match_site_profile, SiteProfile, State};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

pub const MP_DEFAULT_INTERVAL_MINUTES: i32 = 30;
pub const MP_MIN_INTERVAL_MINUTES: i32 = 5;
pub const MP_MAX_INTERVAL_MINUTES: i32 = 1440;
pub const MP_HEARTBEAT_HOURS: i64 = 6;
pub const MP_MIN_GAP_MINUTES: i64 = 10;
pub const MP_STALE_HOURS: i64 = 12;
pub const MP_STALE_STREAK: i32 = 3;
pub const MP_MAX_BODY: usize = 8 << 20;
pub const MP_PAGE_SIZE: i32 = 200;
pub const MP_MAX_PAGES: i32 = 50;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MPSourceConfig {
    #[serde(rename = "enabled", default)]
    pub enabled: bool,
    #[serde(rename = "baseUrl", default)]
    pub base_url: String,
    #[serde(rename = "token", default)]
    pub token: String,
    #[serde(rename = "intervalMinutes", default)]
    pub interval_minutes: i32,
    #[serde(rename = "clearToken", default)]
    pub clear_token: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MPSourceStatus {
    #[serde(rename = "enabled", default)]
    pub enabled: bool,
    #[serde(rename = "baseUrl", default)]
    pub base_url: String,
    #[serde(rename = "tokenSet", default)]
    pub token_set: bool,
    #[serde(rename = "intervalMinutes", default)]
    pub interval_minutes: i32,
    #[serde(rename = "lastSyncAt", default)]
    pub last_sync_at: i64,
    #[serde(rename = "lastError", default)]
    pub last_error: String,
    #[serde(rename = "lastCount", default)]
    pub last_count: i32,
    #[serde(rename = "lastMessage", default)]
    pub last_message: String,
    #[serde(rename = "snapshotCount", default)]
    pub snapshot_count: i32,
    #[serde(rename = "siteCount", default)]
    pub site_count: i32,
    #[serde(rename = "lastDataAt", default)]
    pub last_data_at: i64,
    #[serde(rename = "dataAgeHours", default)]
    pub data_age_hours: f64,
    #[serde(rename = "stale", default)]
    pub stale: bool,
    #[serde(rename = "unchangedSyncs", default)]
    pub unchanged_syncs: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MPSyncResult {
    #[serde(rename = "at", default)]
    pub at: i64,
    #[serde(rename = "written", default)]
    pub written: i32,
    #[serde(rename = "skipped", default)]
    pub skipped: i32,
    #[serde(rename = "sites", default)]
    pub sites: Vec<String>,
    #[serde(rename = "message", default)]
    pub message: String,
}

pub fn mp_interval(v: i32) -> i32 {
    if v <= 0 {
        return MP_DEFAULT_INTERVAL_MINUTES;
    }
    if v < MP_MIN_INTERVAL_MINUTES {
        return MP_MIN_INTERVAL_MINUTES;
    }
    if v > MP_MAX_INTERVAL_MINUTES {
        return MP_MAX_INTERVAL_MINUTES;
    }
    v
}

/// 计算保存后应写入的 BaseURL：提交为空沿用旧值（与令牌同一口径）。
/// 返回 `None` 表示沿用旧地址；`Some` 为归一化后的新地址。
pub fn resolve_preserved_base(_existing: &str, submitted: &str) -> Result<Option<String>, String> {
    let raw = submitted.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    normalize_mp_base(raw).map(|n| Some(n))
}

/// 把数据源配置应用到状态副本。地址/令牌留空沿用旧值；返回归一化后的新地址（未改则 `None`）。
/// 校验失败（地址无法解析、启用时无地址）原样返回错误，调用方决定是否落盘。
pub fn apply_mp_source_config(
    st: &mut State,
    in_cfg: &MPSourceConfig,
) -> Result<Option<String>, String> {
    let existing = st.movie_pilot.base_url.trim().to_string();
    let base = resolve_preserved_base(&existing, &in_cfg.base_url)?;
    // 启用时必须有地址：新提交为空就沿用旧地址，两者都为空才拒绝。
    if in_cfg.enabled && base.is_none() && existing.is_empty() {
        return Err("启用数据源前请填写 MoviePilot 地址".to_string());
    }
    st.movie_pilot.enabled = in_cfg.enabled;
    if let Some(b) = &base {
        st.movie_pilot.base_url = b.clone();
    }
    st.movie_pilot.interval_minutes = mp_interval(in_cfg.interval_minutes);
    if in_cfg.clear_token {
        st.movie_pilot.token = String::new();
    } else if !in_cfg.token.trim().is_empty() {
        st.movie_pilot.token = in_cfg.token.trim().to_string();
    }
    // 地址或开关变化后，旧的失败原因已经无意义。
    st.movie_pilot.last_error = String::new();
    Ok(base)
}

/// 容忍把文档地址整条粘进来：按 `/api/v1` 截断，保留反代前缀。
pub fn normalize_mp_base(raw: &str) -> Result<String, String> {
    // Go 的 url.Parse 对没有 scheme 的字符串（如 "notaurl"）不报解析错，随后在 scheme
    // 校验处返回「必须以 http:// 或 https:// 开头」；Rust url 会直接报 RelativeUrlWithoutBase。
    let u = match url::Url::parse(raw) {
        Ok(u) => u,
        Err(_) => {
            let lower = raw.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                let rest = raw.split_once("://").map(|x| x.1.trim()).unwrap_or("");
                if rest.is_empty() {
                    return Err("MoviePilot 地址缺少主机名".to_string());
                }
                return Err("MoviePilot 地址无法解析".to_string());
            }
            return Err("MoviePilot 地址必须以 http:// 或 https:// 开头".to_string());
        }
    };
    let scheme = u.scheme();
    if scheme != "http" && scheme != "https" {
        return Err("MoviePilot 地址必须以 http:// 或 https:// 开头".to_string());
    }
    if u.host_str().is_none() {
        return Err("MoviePilot 地址缺少主机名".to_string());
    }
    let path = u.path().trim_end_matches('/').to_string();
    let path = if let Some(i) = path.find("/api/v1") {
        path[..i].to_string()
    } else if let Some(p) = path.strip_suffix("/api") {
        p.to_string()
    } else {
        path
    };
    let mut u = u;
    u.set_path(&path);
    u.set_query(None);
    u.set_fragment(None);
    Ok(u.as_str().trim_end_matches('/').to_string())
}

pub fn mp_sync_message(source: &str, read: i32, written: i32, deduped: i32, unusable: i32) -> String {
    let mut msg = format!("从 {source} 读取 {read} 个站点，写入 {written} 条快照");
    if deduped > 0 {
        msg += &format!("，{deduped} 条数值没变未重复写");
    }
    if unusable > 0 {
        msg += &format!("，{unusable} 条没有任何可用数值（或字段名没认出来）");
    }
    msg
}

pub fn mp_stale_hint(written: i32, deduped: i32, data_at: i64, streak: i32, now: i64) -> String {
    if written > 0 || deduped == 0 {
        return String::new();
    }
    if data_at > 0 && now - data_at >= MP_STALE_HOURS * 3600 {
        let t = crate::pt::farm::local_dt(data_at).format("%Y-%m-%d %H:%M").to_string();
        return format!(
            "MoviePilot 侧最近一条站点数据是 {t} 采集的（约 {}前），读数一直没变——实测时魔要等它刷新后才有新点；去 MP 的站点页对某个站刷一次再同步即可验证",
            mp_age_text(now - data_at)
        );
    }
    if streak >= MP_STALE_STREAK {
        let mut msg = format!("已连续 {streak} 次同步没有任何数值变化");
        if data_at > 0 {
            let t = crate::pt::farm::local_dt(data_at).format("%m-%d %H:%M").to_string();
            msg += &format!("（数据源自称最近采集于 {t}）");
        }
        return msg + "；实测时魔要读数真的增长才出数";
    }
    String::new()
}

pub fn mp_age_text(seconds: i64) -> String {
    let s = seconds.max(0);
    let h = s / 3600;
    if h < 1 {
        return format!("{} 分钟", s / 60);
    }
    if h < 24 {
        return format!("{h} 小时");
    }
    let days = h / 24;
    let rest = h % 24;
    if rest == 0 {
        format!("{days} 天")
    } else {
        format!("{days} 天 {rest} 小时")
    }
}

pub fn mp_min_gate_seconds() -> i64 {
    MP_MIN_GAP_MINUTES * 60
}

/// 去重：数值没变且距上一条不足心跳间隔 → 不写；变了但间隔过近 → 也不写。
pub fn skip_mp_duplicate(latest: &HashMap<String, SiteSnapshot>, snap: &SiteSnapshot, now: i64) -> bool {
    let Some(prev) = latest.get(&snap.site) else { return false };
    let same = prev.uploaded == snap.uploaded
        && prev.downloaded == snap.downloaded
        && prev.bonus == snap.bonus
        && prev.seed_bonus == snap.seed_bonus;
    if same {
        return now - prev.at < MP_HEARTBEAT_HOURS * 3600;
    }
    now - prev.at < mp_min_gate_seconds()
}

// ---------------------------------------------------------------------------
// HTTP 层
// ---------------------------------------------------------------------------

struct MPEndpoint {
    path: &'static str,
    op: &'static str,
    label: &'static str,
}

const MP_USER_ENDPOINTS: [MPEndpoint; 2] = [
    MPEndpoint { path: "/api/v1/site/userdata/latest", op: "site.userdata.latest", label: "/site/userdata/latest" },
    MPEndpoint { path: "/api/v1/site/statistic", op: "site.statistics", label: "/site/statistic" },
];

/// 拉全部站点账号数据（自动翻页），返回实际生效的端点名。
pub async fn fetch_mp_site_stats(base: &str, token: &str) -> Result<(Vec<HashMap<String, Value>>, String), String> {
    let mut last_err: Option<String> = None;
    let mut saw_access_only = false;
    for ep in MP_USER_ENDPOINTS {
        match collect_mp_pages(base, token, &ep).await {
            Ok((items, _)) => {
                if items.is_empty() {
                    continue;
                }
                if !mp_items_have_account_data(&items) {
                    saw_access_only = true;
                    continue;
                }
                return Ok((items, ep.label.to_string()));
            }
            Err(e) => last_err = Some(e),
        }
    }
    if saw_access_only {
        return Err("MoviePilot 只返回了站点访问统计（成功/失败/耗时），没有账号数据（魔力/上传/下载）。MP v3 的账号数据在 /api/v1/site/userdata/latest；若该接口为空，说明 MP 还没采集过站点数据——到 MP 的「站点」页对某个站点点一次刷新（或等它的定时任务跑完）后重试".to_string());
    }
    if let Some(e) = last_err {
        return Err(e);
    }
    Err("MoviePilot 没有返回任何站点数据".to_string())
}

fn mp_item_has_account_data(item: &HashMap<String, Value>) -> bool {
    for k in ["bonus", "bonus_value", "magic", "upload", "uploaded", "download", "downloaded", "ratio", "seeding", "seeding_size", "seedingCount"] {
        if item.contains_key(k) {
            return true;
        }
    }
    false
}

fn mp_items_have_account_data(items: &[HashMap<String, Value>]) -> bool {
    items.iter().any(|it| mp_item_has_account_data(it))
}

async fn collect_mp_pages(
    base: &str,
    token: &str,
    ep: &MPEndpoint,
) -> Result<(Vec<HashMap<String, Value>>, i32), String> {
    let mut all: Vec<HashMap<String, Value>> = Vec::new();
    let mut total = 0;
    for page in 1..=MP_MAX_PAGES {
        match fetch_mp_page(base, token, ep, page).await {
            Ok((items, page_total)) => {
                if page_total > 0 {
                    total = page_total;
                }
                // 对齐 Go `collectMPPages`：以「当前页条数」是否不足一页判断收尾，
                // 而不是累计条数；部分尾页不应继续拉下一页。
                let page_len = items.len();
                all.extend(items);
                if page_len < MP_PAGE_SIZE as usize {
                    break;
                }
                if total > 0 && all.len() >= total as usize {
                    break;
                }
            }
            Err(e) => {
                if page == 1 {
                    return Err(e);
                }
                break;
            }
        }
    }
    Ok((all, total))
}

async fn fetch_mp_page(
    base: &str,
    token: &str,
    ep: &MPEndpoint,
    page: i32,
) -> Result<(Vec<HashMap<String, Value>>, i32), String> {
    let endpoint = format!("{}{}?page={page}&count={MP_PAGE_SIZE}", base, ep.path);
    let mut last_err: Option<String> = None;
    for style in ["x-api-key", "bearer"] {
        let (body, status) = mp_get(&endpoint, token, style).await?;
        if status == 401 || status == 403 {
            last_err = Some(format!(
                "MoviePilot 拒绝访问（HTTP {status}，{}）：{}",
                auth_style_name(style),
                mp_auth_hint(&body)
            ));
            continue;
        }
        return parse_mp_stats(&body, status, ep);
    }
    // REST 双认证都被拒 → 兜底 MCP 通道。
    match fetch_mp_page_via_mcp(base, token, ep, page).await {
        Ok(v) => Ok(v),
        Err(e) => match last_err {
            Some(le) => Err(format!("{le}；MCP 通道（{}）同样失败：{e}", ep.op)),
            None => Err(e),
        },
    }
}

fn auth_style_name(style: &str) -> &'static str {
    if style == "x-api-key" { "X-API-KEY" } else { "Bearer" }
}

fn mp_auth_hint(body: &[u8]) -> String {
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let msg = v.get("detail").and_then(|x| x.as_str()).unwrap_or("");
    let msg = if msg.is_empty() { v.get("message").and_then(|x| x.as_str()).unwrap_or("") } else { msg };
    let msg = msg.trim();
    let msg = if msg.is_empty() { clip(&String::from_utf8_lossy(body).to_string(), 120) } else { msg.to_string() };
    let msg = if msg.is_empty() { "令牌无效".to_string() } else { msg };
    format!("{msg}（提示：这里要填 MoviePilot 的 API_TOKEN，不是网页登录的用户名/密码；且该令牌需属于超级管理员）")
}

async fn fetch_mp_page_via_mcp(
    base: &str,
    token: &str,
    ep: &MPEndpoint,
    page: i32,
) -> Result<(Vec<HashMap<String, Value>>, i32), String> {
    let endpoint = format!("{base}/api/v1/mcp");
    let call = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "moviepilot_api",
            "arguments": {
                "operation_id": ep.op,
                "query": { "page": page, "count": MP_PAGE_SIZE }
            }
        }
    });
    let mut last_err: Option<String> = None;
    for style in ["x-api-key", "bearer"] {
        let (body, status) = mp_post_json(&endpoint, token, style, &call).await?;
        if status == 401 || status == 403 {
            last_err = Some(format!("MCP 通道被拒（HTTP {status}，{}）：{}", auth_style_name(style), mp_auth_hint(&body)));
            continue;
        }
        if status != 200 {
            return Err(format!("MCP 端点返回 HTTP {status}：{}", mp_api_error_text(&body, status)));
        }
        let text = mp_extract_mcp_text(&body)?;
        return parse_mp_stats(text.as_bytes(), 200, ep);
    }
    Err(last_err.unwrap_or_else(|| "MCP 通道失败".to_string()))
}

fn mp_extract_mcp_text(body: &[u8]) -> Result<String, String> {
    let v: Value = serde_json::from_slice(body).map_err(|e| format!("MCP 响应不是合法 JSON: {e}"))?;
    if let Some(err) = v.get("error").and_then(|x| x.get("message")).and_then(|x| x.as_str()) {
        return Err("MCP 返回错误: ".to_string() + &clip(err, 160));
    }
    let result = v.get("result").ok_or_else(|| "MCP 响应缺少 result.content".to_string())?;
    let content = result.get("content").and_then(|x| x.as_array()).ok_or_else(|| "MCP 响应缺少 result.content".to_string())?;
    if content.is_empty() {
        return Err("MCP 响应缺少 result.content".to_string());
    }
    if result.get("isError").and_then(|x| x.as_bool()).unwrap_or(false) {
        return Err("MCP 调用返回 isError: ".to_string() + &clip(content[0].get("text").and_then(|x| x.as_str()).unwrap_or(""), 160));
    }
    Ok(content[0].get("text").and_then(|x| x.as_str()).unwrap_or_default().to_string())
}

async fn mp_get(endpoint: &str, token: &str, style: &str) -> Result<(Vec<u8>, u16), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(25))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.get(endpoint);
    req = req.header("Accept", "application/json").header("Content-Type", "application/json");
    req = match style {
        "x-api-key" => req.header("X-API-KEY", token.trim()),
        _ => req.header("Authorization", format!("Bearer {}", token.trim())),
    };
    let resp = req.send().await.map_err(|e| format!("连接 MoviePilot 失败: {e}{}", mp_conn_hint(&e.to_string())))?;
    let status = resp.status().as_u16();
    let body = read_body_limited(resp, "读取响应失败").await?;
    Ok((body, status))
}

/// 流式读取响应体，最多保留 `MP_MAX_BODY`(8MB)；对齐 Go `io.LimitReader(resp.Body, mpMaxBody)`，
/// 不在内存里先放全量响应再截断。
async fn read_body_limited(
    resp: reqwest::Response,
    err_prefix: &str,
) -> Result<Vec<u8>, String> {
    use futures_util::StreamExt;
    let mut buf: Vec<u8> = Vec::with_capacity(MP_MAX_BODY.min(8192));
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("{err_prefix}: {e}"))?;
        let remain = MP_MAX_BODY.saturating_sub(buf.len());
        if chunk.len() >= remain {
            buf.extend_from_slice(&chunk[..remain]);
            break;
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

async fn mp_post_json(
    endpoint: &str,
    token: &str,
    style: &str,
    payload: &Value,
) -> Result<(Vec<u8>, u16), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(25))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.post(endpoint);
    req = req.header("Content-Type", "application/json").header("Accept", "application/json, text/event-stream");
    req = match style {
        "x-api-key" => req.header("X-API-KEY", token.trim()),
        _ => req.header("Authorization", format!("Bearer {}", token.trim())),
    };
    let resp = req.json(payload).send().await.map_err(|e| format!("连接 MoviePilot MCP 失败: {e}{}", mp_conn_hint(&e.to_string())))?;
    let status = resp.status().as_u16();
    let body = read_body_limited(resp, "读取 MCP 响应失败").await?;
    Ok((body, status))
}

fn mp_conn_hint(err: &str) -> String {
    let msg = err.to_lowercase();
    if msg.contains("actively refused") || msg.contains("connection refused") {
        return "（该端口没有服务在监听：同机部署请用 127.0.0.1:<MP 实际端口，飞牛原生应用默认 3002，可被 app.env 的 PORT 覆盖>；跨机部署看 MP 容器/应用的宿主端口映射，别直接用文档默认的 3000）".to_string();
    }
    if msg.contains("timeout") || msg.contains("i/o timeout") || msg.contains("no route to host") {
        return "（主机不可达：确认地址与网段；SeedArk 在容器里时不要用 127.0.0.1，要用宿主内网 IP 或 host.docker.internal；反过来，若两者同机且 MP 只绑回环，则只能用 127.0.0.1）".to_string();
    }
    String::new()
}

fn parse_mp_stats(body: &[u8], status: u16, ep: &MPEndpoint) -> Result<(Vec<HashMap<String, Value>>, i32), String> {
    match status {
        200 => {}
        404 => return Err(format!("MoviePilot 返回 404：该版本没有 {} 接口", ep.path)),
        _ => return Err(format!("MoviePilot 返回 {}", mp_api_error_text(body, status))),
    }
    let env: Value = serde_json::from_slice(body).map_err(|e| format!("MoviePilot 响应不是合法 JSON: {e}"))?;
    if let Some(success) = env.get("success").and_then(|x| x.as_bool()) {
        if !success {
            return Err(format!("MoviePilot 返回失败: {}", mp_api_error_text(body, status)));
        }
    }
    let mut payload = env.get("data").cloned().unwrap_or(Value::Null);
    if payload.is_null() || payload.as_str() == Some("null") {
        payload = serde_json::from_slice(body).unwrap_or(Value::Null);
    }
    let list: Result<Vec<HashMap<String, Value>>, _> = serde_json::from_value(payload.clone());
    if let Ok(list) = list {
        return Ok((flatten_mp_items(list), total_count(&env)));
    }
    if let Some(wrapper) = env.get("data").cloned().unwrap_or(Value::Null).as_object() {
        if let Some(items) = wrapper.get("items").and_then(|x| x.as_array()) {
            let list: Vec<HashMap<String, Value>> = items
                .iter()
                .filter_map(|x| x.as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect()))
                .collect();
            return Ok((flatten_mp_items(list), total_count(&env)));
        }
        if let Some(list) = wrapper.get("list").and_then(|x| x.as_array()) {
            let list: Vec<HashMap<String, Value>> = list
                .iter()
                .filter_map(|x| x.as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect()))
                .collect();
            return Ok((flatten_mp_items(list), total_count(&env)));
        }
    }
    Err("无法解析 MoviePilot 站点统计结构".to_string())
}

fn total_count(env: &Value) -> i32 {
    env.pointer("/collection/total_count")
        .and_then(|x| x.as_i64())
        .map(|v| v as i32)
        .unwrap_or(0)
}

fn mp_api_error_text(body: &[u8], status: u16) -> String {
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let mut parts: Vec<String> = Vec::new();
    if let Some(msg) = v.get("message").and_then(|x| x.as_str()) {
        if !msg.trim().is_empty() {
            parts.push(msg.trim().to_string());
        }
    }
    if let Some(data) = v.get("data").and_then(|x| x.as_array()) {
        for d in data {
            let msg = d.get("message").and_then(|x| x.as_str()).unwrap_or("");
            if msg.is_empty() {
                continue;
            }
            let loc: String = d.get("location").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|y| y.as_str()).collect::<Vec<_>>().join(".")).unwrap_or_default();
            if loc.is_empty() {
                parts.push(msg.to_string());
            } else {
                parts.push(format!("{loc}：{msg}"));
            }
        }
    }
    if !parts.is_empty() {
        return format!("HTTP {status}（{}）", clip(&parts.join("；"), 240));
    }
    format!("HTTP {status}：{}", clip(&String::from_utf8_lossy(body).to_string(), 200))
}

fn flatten_mp_items(list: Vec<HashMap<String, Value>>) -> Vec<HashMap<String, Value>> {
    let mut out: Vec<HashMap<String, Value>> = Vec::with_capacity(list.len());
    for item in list {
        let mut merged: Map<String, Value> = Map::new();
        for (k, v) in &item {
            merged.insert(k.clone(), v.clone());
        }
        for key in ["userdata", "user_data", "user", "statistic", "stats"] {
            if let Some(nested) = item.get(key).and_then(|x| x.as_object()) {
                for (k, v) in nested {
                    if !merged.contains_key(k) {
                        merged.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        out.push(merged.into_iter().collect());
    }
    out
}

// ---------------------------------------------------------------------------
// 字段别名映射
// ---------------------------------------------------------------------------

const MP_SITE_KEYS: [&str; 5] = ["site", "site_name", "sitename", "name", "nickname"];
const MP_DOMAIN_KEYS: [&str; 5] = ["domain", "site_domain", "site_url", "siteurl", "url"];
const MP_UPLOADED_KEYS: [&str; 6] = ["uploaded", "upload", "uploaded_bytes", "upload_bytes", "total_upload", "uploadedBytes"];
const MP_DOWNLOADED_KEYS: [&str; 6] = ["downloaded", "download", "downloaded_bytes", "download_bytes", "total_download", "downloadedBytes"];
const MP_RATIO_KEYS: [&str; 4] = ["ratio", "share_ratio", "shareRatio", "upload_ratio"];
const MP_BONUS_KEYS: [&str; 5] = ["bonus", "bonus_value", "magic", "magic_value", "points"];
const MP_SEED_BONUS_KEYS: [&str; 5] = ["seeding_point", "seed_bonus", "seedBonus", "seeding_bonus", "seedingPoint"];
const MP_LEVEL_KEYS: [&str; 5] = ["level_name", "levelName", "level", "user_level", "userLevel"];
const MP_SEEDING_COUNT_KEYS: [&str; 5] = ["seeding", "seeding_count", "seedingCount", "torrents", "seeding_num"];
const MP_SEEDING_SIZE_KEYS: [&str; 4] = ["seeding_size", "seedingSize", "seeding_size_bytes", "seed_size"];
const MP_HNR_UNSATISFIED_KEY: [&str; 5] = ["hr_unsatisfied", "hnr_unsatisfied", "hnrUnsatisfied", "hr_unsatisfy", "un_satisfied"];
const MP_HNR_PRE_WARNING_KEYS: [&str; 4] = ["hr_pre_warning", "hnr_pre_warning", "hnrPreWarning", "hr_prewarn"];
const MP_UPDATED_KEYS: [&str; 15] = [
    "updated_at", "update_at", "updatedAt", "updateAt",
    "last_update", "lastUpdate", "last_update_at", "lastUpdateAt",
    "data_updated_at", "dataUpdatedAt", "last_refresh", "refresh_at",
    "last_state_time", "sync_at", "data_time",
];

/// 把一条 MoviePilot 站点统计映射成快照。
pub fn mp_snapshot_from(
    raw: &HashMap<String, Value>,
    profiles: &[SiteProfile],
    now: i64,
) -> (SiteSnapshot, bool) {
    let domain = pick_string(raw, &MP_DOMAIN_KEYS);
    let mut site = pick_string(raw, &MP_SITE_KEYS);
    if site.is_empty() {
        site = domain.clone();
    }
    if site.is_empty() {
        return (SiteSnapshot::default(), false);
    }
    let (p, ok) = match_site_profile(profiles, &site);
    if ok && !p.name.trim().is_empty() {
        site = p.name;
    }

    let snap = SiteSnapshot {
        site: site.clone(),
        domain,
        at: now,
        source_at: pick_time(raw, now, &MP_UPDATED_KEYS),
        source: crate::pt::snap::SNAPSHOT_SOURCE_AUTO.to_string(),
        note: "MoviePilot 自动采集".to_string(),
        uploaded: pick_bytes(raw, &MP_UPLOADED_KEYS),
        downloaded: pick_bytes(raw, &MP_DOWNLOADED_KEYS),
        ratio: pick_float(raw, &MP_RATIO_KEYS),
        bonus: pick_float(raw, &MP_BONUS_KEYS),
        seed_bonus: pick_float(raw, &MP_SEED_BONUS_KEYS),
        level_name: pick_string(raw, &MP_LEVEL_KEYS),
        seeding_count: pick_bytes(raw, &MP_SEEDING_COUNT_KEYS) as i32,
        seeding_size: pick_bytes(raw, &MP_SEEDING_SIZE_KEYS),
        hnr_unsatisfied: pick_bytes(raw, &MP_HNR_UNSATISFIED_KEY) as i32,
        hnr_pre_warning: pick_bytes(raw, &MP_HNR_PRE_WARNING_KEYS) as i32,
        ..Default::default()
    };
    if snap.uploaded == 0 && snap.downloaded == 0 && snap.bonus == 0.0 && snap.seed_bonus == 0.0
        && snap.seeding_count == 0 && snap.seeding_size == 0 && snap.ratio == 0.0 && snap.level_name.is_empty()
    {
        return (SiteSnapshot::default(), false);
    }
    if validate_snapshot_full(&snap, now).is_err() {
        return (SiteSnapshot::default(), false);
    }
    (snap, true)
}

/// 完整复刻 Go `validateSnapshot`，返回与 Go 一致的错误文案。
pub fn validate_snapshot_full(s: &SiteSnapshot, now: i64) -> Result<(), String> {
    let site = s.site.trim();
    if site.is_empty() {
        return Err("site 必填".to_string());
    }
    if site.len() > 80 {
        return Err("site 过长".to_string());
    }
    let at = if s.at <= 0 { now } else { s.at };
    if at > now + 300 {
        return Err("快照时间不能晚于当前时间".to_string());
    }
    if at < now - 180 * 86400 {
        return Err("快照时间超出 180 天保留窗口".to_string());
    }
    if s.uploaded < 0
        || s.downloaded < 0
        || s.seeding_count < 0
        || s.seeding_size < 0
        || s.hnr_unsatisfied < 0
        || s.hnr_pre_warning < 0
    {
        return Err("流量、做种数量与 H&R 计数不能为负数".to_string());
    }
    if !s.ratio.is_finite()
        || s.ratio < 0.0
        || !s.bonus.is_finite()
        || s.bonus < 0.0
        || !s.seed_bonus.is_finite()
        || s.seed_bonus < 0.0
    {
        return Err("分享率、魔力值必须是非负有限数".to_string());
    }
    match s.source.trim() {
        "" | "manual" | "auto" => {}
        _ => return Err("快照来源只能是 manual 或 auto".to_string()),
    }
    Ok(())
}

fn pick_string(m: &HashMap<String, Value>, keys: &[&str]) -> String {
    for k in keys {
        if let Some(v) = m.get(*k) {
            match v {
                Value::String(s) => {
                    if !s.trim().is_empty() {
                        return s.trim().to_string();
                    }
                }
                Value::Number(n) => return n.to_string(),
                _ => {}
            }
        }
    }
    String::new()
}

fn pick_float(m: &HashMap<String, Value>, keys: &[&str]) -> f64 {
    for k in keys {
        if let Some(v) = m.get(*k) {
            if let Some(f) = any_to_float(v) {
                return f;
            }
        }
    }
    0.0
}

fn pick_bytes(m: &HashMap<String, Value>, keys: &[&str]) -> i64 {
    for k in keys {
        if let Some(v) = m.get(*k) {
            if let Some(n) = any_to_bytes(v) {
                return n;
            }
        }
    }
    0
}

fn pick_time(m: &HashMap<String, Value>, now: i64, keys: &[&str]) -> i64 {
    for k in keys {
        if let Some(v) = m.get(*k) {
            let t = any_to_unix(v);
            if t > 0 && t <= now + 300 {
                return t;
            }
        }
    }
    0
}

fn any_to_unix(v: &Value) -> i64 {
    match v {
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or(0.0);
            ms_or_seconds(f as i64)
        }
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                return 0;
            }
            if let Ok(f) = s.replace(',', "").parse::<f64>() {
                return ms_or_seconds(f as i64);
            }
            // 带偏移量的 RFC3339（对应 Go RFC3339Nano / RFC3339），offset 直接参与换算。
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
                return dt.timestamp();
            }
            // 不带时区的本地时间：对齐 Go `ParseInLocation(layout, s, time.Local)`，按宿主本地时区归位。
            let naive_layouts = [
                "%Y-%m-%dT%H:%M:%S%.f",
                "%Y-%m-%dT%H:%M:%S",
                "%Y-%m-%dT%H:%M",
                "%Y-%m-%d %H:%M:%S",
                "%Y-%m-%d %H:%M",
                "%Y/%m/%d %H:%M:%S",
            ];
            for layout in naive_layouts {
                if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(s, layout) {
                    if let Some(dt) =
                        chrono::TimeZone::from_local_datetime(&chrono::Local, &naive).single()
                    {
                        return dt.timestamp();
                    }
                }
            }
            // 纯日期（Go "2006-01-02"），按本地零点归位。
            if let Ok(d) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d") {
                if let Some(dt) = chrono::TimeZone::from_local_datetime(
                    &chrono::Local,
                    &d.and_hms_opt(0, 0, 0).unwrap(),
                )
                .single()
                {
                    return dt.timestamp();
                }
            }
            0
        }
        _ => 0,
    }
}

fn ms_or_seconds(n: i64) -> i64 {
    if n > 100_000_000_000 {
        n / 1000
    } else {
        n
    }
}

fn any_to_float(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let s = s.trim().replace(',', "");
            if s.is_empty() {
                return None;
            }
            let mut num = s.as_str();
            for (i, ch) in num.char_indices() {
                if !ch.is_ascii_digit() && ch != '.' && ch != '-' {
                    num = &num[..i];
                    break;
                }
            }
            let f: f64 = num.parse().ok()?;
            let rest = &s[num.len()..];
            if let Some(mult) = byte_unit_multiplier(rest) {
                Some(f * mult)
            } else {
                Some(f)
            }
        }
        _ => None,
    }
}

fn any_to_bytes(v: &Value) -> Option<i64> {
    let f = any_to_float(v)?;
    // 对齐 Go `anyToBytes`：负数视为不命中，交回退链尝试下一个别名字段，而不是截断到 0。
    if f < 0.0 {
        return None;
    }
    Some(f as i64)
}

fn byte_unit_multiplier(rest: &str) -> Option<f64> {
    let s = rest.trim().to_uppercase().trim_end_matches('B').trim().to_string();
    match s.as_str() {
        "" => Some(1.0),
        "K" | "KI" => Some(1024.0),
        "M" | "MI" => Some(1024.0 * 1024.0),
        "G" | "GI" => Some(1024.0 * 1024.0 * 1024.0),
        "T" | "TI" => Some(1024.0 * 1024.0 * 1024.0 * 1024.0),
        "P" | "PI" => Some(1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0),
        _ => Some(1.0),
    }
}

fn clip(s: &str, n: usize) -> String {
    let r: Vec<char> = s.trim().chars().collect();
    if r.len() <= n {
        s.trim().to_string()
    } else {
        let mut out: String = r[..n].iter().collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Number;

    #[test]
    fn any_to_unix_rfc3339_offset() {
        let expect = chrono::DateTime::parse_from_rfc3339("2026-12-22T15:04:05+08:00")
            .unwrap()
            .timestamp();
        assert_eq!(
            any_to_unix(&Value::String("2026-12-22T15:04:05+08:00".into())),
            expect
        );
    }

    #[test]
    fn any_to_unix_naive_uses_local() {
        let naive = chrono::NaiveDateTime::parse_from_str("2026-12-22 15:04:05", "%Y-%m-%d %H:%M:%S").unwrap();
        let expect = chrono::TimeZone::from_local_datetime(&chrono::Local, &naive)
            .single()
            .unwrap()
            .timestamp();
        assert_eq!(
            any_to_unix(&Value::String("2026-12-22 15:04:05".into())),
            expect
        );
    }

    #[test]
    fn any_to_unix_plain_date_local() {
        let d = chrono::NaiveDate::parse_from_str("2026-12-22", "%Y-%m-%d").unwrap();
        let expect = chrono::TimeZone::from_local_datetime(
            &chrono::Local,
            &d.and_hms_opt(0, 0, 0).unwrap(),
        )
        .single()
        .unwrap()
        .timestamp();
        assert_eq!(any_to_unix(&Value::String("2026-12-22".into())), expect);
    }

    #[test]
    fn any_to_unix_seconds_and_millis() {
        assert_eq!(
            any_to_unix(&Value::Number(Number::from(1_700_000_000_i64))),
            1_700_000_000
        );
        // 13 位毫秒收回秒。
        assert_eq!(
            any_to_unix(&Value::Number(Number::from(1_700_000_000_000_i64))),
            1_700_000_000
        );
    }

    #[test]
    fn any_to_bytes_negative_is_none() {
        // 负数不命中，交回退链（对齐 Go anyToBytes）。
        assert_eq!(any_to_bytes(&Value::Number(Number::from(-5_i64))), None);
        assert_eq!(any_to_bytes(&Value::Number(Number::from(1024_i64))), Some(1024));
        // 带单位字符串：1.5 TB。
        let v = Value::String("1.5 TB".into());
        let expect = (1.5 * 1024.0 * 1024.0 * 1024.0 * 1024.0) as i64;
        assert_eq!(any_to_bytes(&v), Some(expect));
    }

    #[test]
    fn mp_interval_clamps() {
        assert_eq!(mp_interval(0), MP_DEFAULT_INTERVAL_MINUTES);
        assert_eq!(mp_interval(1), MP_MIN_INTERVAL_MINUTES);
        assert_eq!(mp_interval(100_000), MP_MAX_INTERVAL_MINUTES);
        assert_eq!(mp_interval(30), 30);
    }

    #[test]
    fn resolve_preserved_base_preserves_when_empty() {
        // 提交为空沿用旧地址；新地址才归一化覆盖。
        assert_eq!(resolve_preserved_base("http://old:3000", ""), Ok(None));
        assert_eq!(resolve_preserved_base("", "  "), Ok(None));
        assert_eq!(
            resolve_preserved_base("", "http://127.0.0.1:3000/api/v1"),
            Ok(Some("http://127.0.0.1:3000".into()))
        );
        assert!(resolve_preserved_base("", "notaurl").is_err());
    }

    /// 二次保存省略 baseUrl/token 时，已存地址与令牌沿用旧值；启用且旧地址为空才拒绝。
    #[test]
    fn apply_preserves_base_url_and_token() {
        let mut st = State::default();
        // 先保存完整配置。
        let first = MPSourceConfig {
            enabled: true,
            base_url: "http://127.0.0.1:22152/api/v1/mcp".into(),
            token: "t".into(),
            ..Default::default()
        };
        apply_mp_source_config(&mut st, &first).unwrap();
        assert!(st.movie_pilot.enabled);
        assert_eq!(st.movie_pilot.base_url, "http://127.0.0.1:22152");
        assert_eq!(st.movie_pilot.token, "t");

        // 只提交开关，不带地址与令牌：两者都必须沿用旧值。
        let second = MPSourceConfig { enabled: false, ..Default::default() };
        apply_mp_source_config(&mut st, &second).unwrap();
        assert_eq!(st.movie_pilot.base_url, "http://127.0.0.1:22152");
        assert_eq!(st.movie_pilot.token, "t");

        // 再打开开关：旧地址仍在，不应报「尚未配置地址」。
        let third = MPSourceConfig { enabled: true, ..Default::default() };
        apply_mp_source_config(&mut st, &third).unwrap();
        assert!(st.movie_pilot.enabled);

        // 全新状态下启用且没有地址，仍要拒绝。
        let mut fresh = State::default();
        let bad = MPSourceConfig { enabled: true, ..Default::default() };
        assert!(apply_mp_source_config(&mut fresh, &bad).is_err());
    }

    #[test]
    fn skip_mp_duplicate_same_within_heartbeat() {
        let now = 1_700_000_000;
        let prev = SiteSnapshot {
            site: "A".into(),
            uploaded: 100,
            downloaded: 200,
            bonus: 3.0,
            seed_bonus: 1.0,
            at: now,
            ..Default::default()
        };
        let latest = HashMap::from([("A".to_string(), prev)]);
        let cur = SiteSnapshot {
            site: "A".into(),
            uploaded: 100,
            downloaded: 200,
            bonus: 3.0,
            seed_bonus: 1.0,
            at: now,
            ..Default::default()
        };
        // 数值没变且不足 6h 心跳 → 去重。
        assert!(skip_mp_duplicate(&latest, &cur, now + 60));
    }
}
