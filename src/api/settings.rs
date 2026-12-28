//! 连接配置与 MCP 开关端点（迁移自 Go `internal/api/settings.go`）。

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use serde::Deserialize;
use serde_json::json;

use crate::api::util;
use crate::api::Handler;
use crate::config;
use crate::driver::Kind;
use crate::models::ERR_CODE_SERVER_UNREACHABLE;
use crate::rpc;

// ---------------------------------------------------------------------------
// 路由
// ---------------------------------------------------------------------------

/// 合并设置子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new().route("/settings", get(get_settings).put(update_settings))
}

// ---------------------------------------------------------------------------
// 读取
// ---------------------------------------------------------------------------

/// GET /api/settings 获取当前连接配置（不返回明文密码）与 MCP 服务开关。
/// MCP 接入令牌明文返回：它只用于外部 AI 客户端接入（能力面小于管理口令），
/// 且用户需要复制到 AI 客户端配置里，不回显就无法接入。
pub async fn get_settings(State(h): State<Arc<Handler>>) -> Response {
    let cred = h.rpc.credentials();
    let mcp_token = h.mcp.token.read().clone().unwrap_or_default();
    util::ok(json!({
        "type": cred.kind.as_str(),
        "url": cred.url,
        "user": cred.user,
        "pollInterval": util::format_duration(h.hub.get_poll_interval()),
        "mcpEnabled": h.mcp.enabled.load(std::sync::atomic::Ordering::Relaxed),
        "mcpAllowDelete": h.mcp.allow_delete.load(std::sync::atomic::Ordering::Relaxed),
        "mcpAllowDangerous": h.mcp.allow_dangerous.load(std::sync::atomic::Ordering::Relaxed),
        "mcpToken": mcp_token,
        "mcpPort": h.get_mcp_port(),
    }))
}

// ---------------------------------------------------------------------------
// 保存
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct SettingsBody {
    #[serde(default)]
    r#type: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    user: String,
    #[serde(default)]
    pass: String,
    #[serde(default, rename = "pollInterval")]
    poll_interval: String,
    #[serde(default, rename = "mcpEnabled")]
    mcp_enabled: Option<bool>,
    #[serde(default, rename = "mcpAllowDelete")]
    mcp_allow_delete: Option<bool>,
    #[serde(default, rename = "mcpAllowDangerous")]
    mcp_allow_dangerous: Option<bool>,
    #[serde(default, rename = "mcpToken")]
    mcp_token: Option<String>,
    #[serde(default, rename = "mcpPort")]
    mcp_port: Option<String>,
}

/// PUT /api/settings 更新设置：连接配置（带 URL 时）与 MCP 开关（提供字段时）可分别提交，
/// 持久化统一合并当前生效值整文件写入 .env.local，两类设置互不覆盖。
pub async fn update_settings(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    let body: SettingsBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };

    if body.url.is_empty()
        && body.poll_interval.is_empty()
        && body.mcp_enabled.is_none()
        && body.mcp_allow_delete.is_none()
        && body.mcp_allow_dangerous.is_none()
        && body.mcp_token.is_none()
        && body.mcp_port.is_none()
    {
        return util::err(StatusCode::BAD_REQUEST, "没有要保存的设置");
    }

    if let Some(token) = &body.mcp_token {
        let trimmed = token.trim().to_string();
        if let Err(e) = config::validate_env_value("接入令牌", &trimmed) {
            return util::err(StatusCode::BAD_REQUEST, e.to_string());
        }
    }
    if let Some(port) = &body.mcp_port {
        let trimmed = port.trim().to_string();
        // "0" 与空等价：都表示关闭直连端口（配置文件里也有人写成 0）。
        let port = if trimmed == "0" { String::new() } else { trimmed };
        if !port.is_empty() {
            let p: i32 = match port.parse() {
                Ok(p) => p,
                Err(_) => {
                    return util::err(
                        StatusCode::BAD_REQUEST,
                        "MCP 直连端口必须是 1-65535 的端口号",
                    )
                }
            };
            if p < 1 || p > 65535 {
                return util::err(
                    StatusCode::BAD_REQUEST,
                    "MCP 直连端口必须是 1-65535 的端口号",
                );
            }
        }
    }

    // 先算出 MCP 各项的「目标值」（未提交的类目沿用当前生效值），在改动内存之前完成校验：
    // 校验失败时不能留下「内存已改、文件未改」的半成品状态。
    let target_enabled = body
        .mcp_enabled
        .unwrap_or_else(|| h.mcp.enabled.load(std::sync::atomic::Ordering::Relaxed));
    let target_allow_delete = body
        .mcp_allow_delete
        .unwrap_or_else(|| h.mcp.allow_delete.load(std::sync::atomic::Ordering::Relaxed));
    let target_allow_dangerous = body
        .mcp_allow_dangerous
        .unwrap_or_else(|| h.mcp.allow_dangerous.load(std::sync::atomic::Ordering::Relaxed));
    let target_token = match &body.mcp_token {
        Some(t) => t.trim().to_string(),
        None => h.mcp.token.read().clone().unwrap_or_default(),
    };
    let target_port = match &body.mcp_port {
        Some(p) => {
            let trimmed = p.trim().to_string();
            if trimmed == "0" {
                String::new()
            } else {
                trimmed
            }
        }
        None => h.get_mcp_port(),
    };

    // 直连端口不经过宿主网关认证，其唯一边界就是接入令牌：
    // 拒绝「端口开启但无令牌」的组合。仅在本次确实改动了 MCP 端口/令牌时校验，
    // 避免历史遗留配置连带卡住连接设置等无关保存。
    if (body.mcp_port.is_some() || body.mcp_token.is_some())
        && !target_port.is_empty()
        && target_token.is_empty()
    {
        return util::err(
            StatusCode::BAD_REQUEST,
            "MCP 直连端口必须配合接入令牌：请先填写接入令牌，或清空直连端口",
        );
    }

    if !body.url.is_empty() {
        // 这些值会以 KEY=value 写入 .env.local 并被按行解析，含换行即等于注入新的配置键。
        for (name, value) in [
            ("地址", body.url.as_str()),
            ("用户名", body.user.as_str()),
            ("密码", body.pass.as_str()),
        ] {
            if let Err(e) = config::validate_env_value(name, value) {
                return util::err(StatusCode::BAD_REQUEST, e.to_string());
            }
        }
    }

    // 校验轮询间隔（可选）。
    let mut poll_interval: Option<Duration> = None;
    if !body.poll_interval.is_empty() {
        match parse_poll_duration(&body.poll_interval) {
            Ok(d) if d >= Duration::from_millis(500) => poll_interval = Some(d),
            _ => {
                return util::err(
                    StatusCode::BAD_REQUEST,
                    "轮询间隔格式无效（如 2s，最小 0.5s）",
                )
            }
        }
    }

    if !body.url.is_empty() {
        // 密码未提供时沿用现有凭据：前端出于安全不回显明文密码，
        // 未修改密码直接保存时 body.pass 为空，若用它重新探测会导致 502 认证失败。
        let old = h.rpc.credentials();
        let pass = if body.pass.is_empty() { old.pass.clone() } else { body.pass.clone() };
        // 未提交类型时沿用当前类型：设置界面只在切换下载器时才带该字段。
        let kind = if body.r#type.is_empty() {
            old.kind.clone()
        } else {
            Kind::normalize(&body.r#type)
        };
        let cred = rpc::Credentials {
            kind,
            url: body.url.clone(),
            user: body.user.clone(),
            pass,
        };

        // 先测试新配置连通性（按类型探测对应下载器）。
        let probe = match rpc::new_probe(cred.clone()) {
            Ok(p) => p,
            Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("配置无效: {e}")),
        };
        if let Err(e) = probe.ping().await {
            return util::err_code(
                StatusCode::BAD_GATEWAY,
                ERR_CODE_SERVER_UNREACHABLE,
                format!("无法连接{}: {e}", cred.kind.label()),
            );
        }

        // 先热更新运行中的客户端（内存切换成功后再持久化，避免 .env.local 与内存不一致）。
        if let Err(e) = h.rpc.reconfigure(cred) {
            return util::err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
        }
    }

    // 持久化到数据目录的 .env.local：未提交的类目沿用当前生效值。
    // 直接写入本次算出的目标值（不读内存），落盘成功后再更新内存，
    // 避免写盘失败时留下「内存已改、文件未改」的不一致状态。
    let cred = h.rpc.credentials();
    let poll_str = if body.poll_interval.is_empty() {
        util::format_duration(h.hub.get_poll_interval())
    } else {
        body.poll_interval.clone()
    };
    let saved = config::LocalSettings {
        r#type: cred.kind.as_str().to_string(),
        transmission_url: cred.url,
        user: cred.user,
        pass: cred.pass,
        poll_interval: poll_str,
        mcp_enabled: target_enabled,
        mcp_allow_delete: target_allow_delete,
        mcp_allow_dangerous: target_allow_dangerous,
        mcp_token: target_token.clone(),
        mcp_port: target_port.clone(),
    };
    if let Err(e) = config::save_local_settings(&h.data_dir, &saved) {
        // 内存连接已在上方热更新（Reconfigure 同时作废了聚合成员），
        // 写盘失败也要把聚合成员建回来；Reconfigure 已切换运行态连接，必须强制刷新 WebSocket。
        h.sync_aggregate_targets();
        if !body.url.is_empty() {
            h.hub.bump();
        }
        return util::err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    // 热更新轮询间隔。
    if let Some(d) = poll_interval {
        h.hub.set_poll_interval(d);
    }
    // 下载器类型可能已变，重新计算聚合成员；连接配置变更必须强制拉取新下载器数据。
    h.sync_aggregate_targets();
    if !body.url.is_empty() {
        h.hub.bump();
    }

    // MCP 开关：落盘成功后统一应用，切换即时生效。
    h.mcp.enabled.store(target_enabled, std::sync::atomic::Ordering::Relaxed);
    h.mcp
        .allow_delete
        .store(target_allow_delete, std::sync::atomic::Ordering::Relaxed);
    h.mcp
        .allow_dangerous
        .store(target_allow_dangerous, std::sync::atomic::Ordering::Relaxed);
    *h.mcp.token.write() = if target_token.is_empty() {
        None
    } else {
        Some(target_token)
    };
    // 端口无法热应用（监听器随进程启动绑定），仅更新内存值供回显，重启后生效。
    h.set_mcp_port(target_port);

    util::ok(json!({ "updated": true }))
}

/// 解析 Go 风格时长（复合串如 1m30s，后缀 ns/us/µs/ms/s/m/h）。
fn parse_poll_duration(s: &str) -> Result<Duration, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("空时长".to_string());
    }
    let mut total = Duration::ZERO;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let mut j = i;
        while j < chars.len() && (chars[j].is_ascii_digit() || chars[j] == '.') {
            j += 1;
        }
        if j == i {
            return Err(format!("无法解析时长: {s}"));
        }
        let num: f64 = chars[i..j].iter().collect::<String>().parse().map_err(|_| "数值解析失败")?;
        let mut k = j;
        while k < chars.len() && chars[k].is_ascii_alphabetic() {
            k += 1;
        }
        let suffix: String = chars[j..k].iter().collect();
        let unit = match suffix.as_str() {
            "ns" => Duration::from_nanos(1),
            "us" | "µs" => Duration::from_micros(1),
            "ms" => Duration::from_millis(1),
            "s" => Duration::from_secs(1),
            "m" => Duration::from_secs(60),
            "h" => Duration::from_secs(3600),
            other => return Err(format!("未知时间单位: {other}")),
        };
        total += unit.mul_f64(num);
        i = k;
    }
    Ok(total)
}
