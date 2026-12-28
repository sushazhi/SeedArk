//! 推送渠道类型、配置校验/归一化，以及各渠道的报文组装与投递。

#![allow(non_upper_case_globals)]

use std::collections::HashMap;

use anyhow::{anyhow, Context};
use base64::Engine;
use serde::{Deserialize, Serialize};
use url::Url;

use super::*;

pub const NOTIFY_USER_AGENT: &str = "SeedArk-Notify/1.0";

// 推送渠道类型（参考 MoviePilot v3 内置通知渠道；通用 Webhook 作为扩展入口）。
pub const ChannelWeChat: &str = "wechat";
pub const ChannelWeChatClawBot: &str = "wechatclawbot";
pub const ChannelQQBot: &str = "qqbot";
pub const ChannelFeishu: &str = "feishu";
pub const ChannelTelegram: &str = "telegram";
pub const ChannelDingTalk: &str = "dingtalk";
pub const ChannelSlack: &str = "slack";
pub const ChannelDiscord: &str = "discord";
pub const ChannelSynologyChat: &str = "synologychat";
pub const ChannelVoceChat: &str = "vocechat";
pub const ChannelWebhook: &str = "webhook";

pub static CHANNEL_ORDER: [&str; 11] = [
    ChannelWeChat,
    ChannelWeChatClawBot,
    ChannelQQBot,
    ChannelFeishu,
    ChannelTelegram,
    ChannelDingTalk,
    ChannelSlack,
    ChannelDiscord,
    ChannelSynologyChat,
    ChannelVoceChat,
    ChannelWebhook,
];

fn channel_names() -> HashMap<&'static str, &'static str> {
    HashMap::from([
        (ChannelWeChat, "企业微信"),
        (ChannelWeChatClawBot, "微信 ClawBot"),
        (ChannelQQBot, "QQ 机器人"),
        (ChannelFeishu, "飞书"),
        (ChannelTelegram, "Telegram"),
        (ChannelDingTalk, "钉钉机器人"),
        (ChannelSlack, "Slack"),
        (ChannelDiscord, "Discord"),
        (ChannelSynologyChat, "Synology Chat"),
        (ChannelVoceChat, "VoceChat"),
        (ChannelWebhook, "Webhook"),
    ])
}

pub(crate) fn channel_name(typ: &str) -> &'static str {
    match channel_names().get(typ) {
        Some(n) => *n,
        None => "未知渠道",
    }
}

/// 回显给前端时需要掩码处理的凭据字段（值不回传明文）。
pub const SENSITIVE_CONFIG_KEYS: &[&str] = &[
    "botToken",
    "appSecret",
    "secret",
    "apiKey",
    "clientSecret",
    "contextToken",
];

/// 保存时「沿用旧值」的凭据字段：前端回传掩码占位或空串时保留旧配置，不覆盖成空。
pub(crate) const PRESERVE_CONFIG_KEYS: &[&str] = &[
    "botToken",
    "appSecret",
    "secret",
    "apiKey",
    "clientSecret",
];

/// 掩码占位：表示该字段已配置，明文不回传。
pub const MASKED_CREDENTIAL: &str = "********";

/// 回显渠道配置：敏感凭据替换为掩码，并返回各敏感键是否已配置。
pub(crate) fn mask_channel_config(
    cfg: &HashMap<String, String>,
) -> (HashMap<String, String>, HashMap<String, bool>) {
    let mut out = cfg.clone();
    let mut configured = HashMap::new();
    for key in SENSITIVE_CONFIG_KEYS {
        match out.get(*key) {
            Some(v) if !v.is_empty() => {
                configured.insert((*key).to_string(), true);
                out.insert((*key).to_string(), MASKED_CREDENTIAL.to_string());
            }
            _ => {
                out.remove(*key);
            }
        }
    }
    (out, configured)
}

/// 各渠道允许保存的配置字段（避免把任意键写入配置文件）。
fn channel_fields(typ: &str) -> &'static [&'static str] {
    match typ {
        ChannelWeChat => &["corpId", "agentId", "appSecret", "toUser", "proxy"],
        ChannelWeChatClawBot => &["baseUrl", "botToken", "accountId", "toUser", "contextToken"],
        ChannelQQBot => &["appId", "appSecret", "openId", "groupOpenId", "targetType"],
        ChannelFeishu => &["appId", "appSecret", "openId", "chatId", "baseUrl"],
        ChannelTelegram => &["botToken", "chatId", "topicId", "apiUrl", "proxy"],
        ChannelDingTalk => &[
            "webhook",
            "secret",
            "clientId",
            "clientSecret",
            "targetType",
            "userId",
            "openConversationId",
        ],
        ChannelSlack => &["botToken", "channel"],
        ChannelDiscord => &["botToken", "channelId"],
        ChannelSynologyChat => &["webhook"],
        ChannelVoceChat => &["host", "apiKey", "channelId"],
        ChannelWebhook => &["url", "secret"],
        _ => &[],
    }
}

// ---------------------------------------------------------------------------
// 渠道配置 / 状态模型
// ---------------------------------------------------------------------------

/// 一个外部推送渠道的配置（按类型唯一，持久化到 notifications.json）。
/// `Categories` 为空表示接收全部通知分类；`MinLevel` 为空或 info 表示不限制级别。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Channel {
    #[serde(rename = "type", default)]
    pub typ: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(rename = "config", skip_serializing_if = "Option::is_none")]
    pub config: Option<HashMap<String, String>>,
    #[serde(rename = "categories", skip_serializing_if = "Option::is_none")]
    pub categories: Option<Vec<String>>,
    #[serde(rename = "minLevel", skip_serializing_if = "Option::is_none")]
    pub min_level: Option<String>,
}

impl Channel {
    /// 返回配置副本（缺失时为空表）。
    pub fn config(&self) -> HashMap<String, String> {
        self.config.clone().unwrap_or_default()
    }
}

/// 设置接口返回的渠道配置与最近投递状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelStatus {
    #[serde(rename = "type")]
    pub typ: String,
    pub enabled: bool,
    pub config: HashMap<String, String>,
    #[serde(rename = "categories", skip_serializing_if = "Option::is_none")]
    pub categories: Option<Vec<String>>,
    #[serde(rename = "minLevel", skip_serializing_if = "Option::is_none")]
    pub min_level: Option<String>,
    #[serde(rename = "lastDeliveredAt")]
    pub last_delivered_at: i64,
    #[serde(rename = "lastError")]
    pub last_error: String,
    #[serde(rename = "configured", skip_serializing_if = "Option::is_none")]
    pub configured: Option<HashMap<String, bool>>,
}

/// 通知推送设置响应。
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(rename = "channels")]
    pub channels: Vec<ChannelStatus>,
}

/// 后端允许订阅的通知分类（与前端筛选项保持一致）。
pub static NOTIFY_CATEGORY_ORDER: [&str; 5] = [
    CATEGORY_SYSTEM,
    CATEGORY_CONNECTION,
    CATEGORY_TORRENT,
    CATEGORY_POLICY,
    CATEGORY_AUTO_MOVE,
];

// ---------------------------------------------------------------------------
// 校验 / 归一化
// ---------------------------------------------------------------------------

pub(crate) fn is_supported_channel(typ: &str) -> bool {
    channel_names().contains_key(typ)
}

pub(crate) fn maps_equal(
    a: Option<&HashMap<String, String>>,
    b: Option<&HashMap<String, String>>,
) -> bool {
    let empty = HashMap::new();
    let a = a.unwrap_or(&empty);
    let b = b.unwrap_or(&empty);
    if a.len() != b.len() {
        return false;
    }
    for (k, v) in a {
        if b.get(k) != Some(v) {
            return false;
        }
    }
    true
}

pub(crate) fn string_slices_equal(a: Option<&[String]>, b: Option<&[String]>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

fn notify_level_rank(level: &str) -> i32 {
    match level.trim().to_lowercase().as_str() {
        LEVEL_ERROR => 2,
        LEVEL_WARNING => 1,
        _ => 0,
    }
}

/// 判断通知是否满足渠道的订阅筛选条件。
pub(crate) fn channel_matches_notification(ch: &Channel, n: &Notification) -> bool {
    if let Some(categories) = &ch.categories {
        let matched = categories
            .iter()
            .any(|cat| cat.eq_ignore_ascii_case(&n.category));
        if !matched {
            return false;
        }
    }
    if let Some(min_level) = &ch.min_level {
        if !min_level.is_empty() && notify_level_rank(&n.level) < notify_level_rank(min_level) {
            return false;
        }
    }
    true
}

fn normalize_notify_categories(raw: &Option<Vec<String>>) -> anyhow::Result<Option<Vec<String>>> {
    let raw = match raw {
        Some(r) => r,
        None => return Ok(None),
    };
    if raw.is_empty() {
        return Ok(None);
    }
    let mut seen: HashMap<String, bool> = HashMap::new();
    let mut out: Vec<String> = Vec::with_capacity(raw.len());
    for item in raw {
        let cat = item.trim().to_lowercase();
        if cat.is_empty() || seen.contains_key(&cat) {
            continue;
        }
        let valid = NOTIFY_CATEGORY_ORDER.contains(&cat.as_str());
        if !valid {
            return Err(anyhow!("不支持的推送分类：{item}"));
        }
        seen.insert(cat.clone(), true);
        out.push(cat);
    }
    if out.len() == NOTIFY_CATEGORY_ORDER.len() {
        // 选中全部分类等价于不限制分类，保持存储精简。
        return Ok(None);
    }
    Ok(Some(out))
}

fn normalize_notify_min_level(raw: &Option<String>) -> anyhow::Result<Option<String>> {
    let level = match raw {
        Some(v) => v.trim().to_lowercase(),
        None => String::new(),
    };
    match level.as_str() {
        "" | LEVEL_INFO => Ok(None),
        LEVEL_WARNING | LEVEL_ERROR => Ok(Some(level)),
        "warn" => Ok(Some(LEVEL_WARNING.to_string())),
        _ => Err(anyhow!("推送级别仅支持 info、warning 或 error")),
    }
}

/// 归一化并校验渠道配置。
pub(crate) fn normalize_channel(raw: Channel) -> anyhow::Result<Channel> {
    let typ = raw.typ.trim().to_lowercase();
    let name = match channel_names().get(typ.as_str()) {
        Some(n) => *n,
        None => return Err(anyhow!("不支持的通知渠道：{}", raw.typ)),
    };
    let mut clean: HashMap<String, String> = HashMap::new();
    let raw_cfg = raw.config.unwrap_or_default();
    for key in channel_fields(&typ) {
        if let Some(v) = raw_cfg.get(*key) {
            let mut v = v.trim().to_string();
            match *key {
                "baseUrl" | "apiUrl" | "host" => {
                    v = v.trim_end_matches('/').to_string();
                }
                _ => {}
            }
            if !v.is_empty() {
                clean.insert((*key).to_string(), v);
            }
        }
    }
    let categories = normalize_notify_categories(&raw.categories)
        .with_context(|| format!("{name}"))?;
    let min_level = normalize_notify_min_level(&raw.min_level)
        .with_context(|| format!("{name}"))?;

    let ch = Channel {
        typ: typ.clone(),
        enabled: raw.enabled,
        config: Some(clean.clone()),
        categories,
        min_level,
    };
    validate_channel_config(&typ, &clean, raw.enabled)
        .with_context(|| format!("{name}"))?;
    Ok(ch)
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn validate_http_url(raw: &str) -> anyhow::Result<()> {
    let u = Url::parse(raw).map_err(|_| anyhow!("invalid url"))?;
    if (u.scheme() != "http" && u.scheme() != "https") || u.host().is_none() {
        return Err(anyhow!("invalid url"));
    }
    Ok(())
}

fn validate_proxy_url(raw: &str) -> anyhow::Result<()> {
    let u = Url::parse(raw).map_err(|_| anyhow!("代理地址必须是有效的 http/https/socks5 URL"))?;
    if u.host().is_none() {
        return Err(anyhow!("代理地址必须是有效的 http/https/socks5 URL"));
    }
    match u.scheme() {
        "http" | "https" | "socks5" | "socks5h" => Ok(()),
        _ => Err(anyhow!("代理地址必须是有效的 http/https/socks5 URL")),
    }
}

fn validate_channel_config(
    typ: &str,
    cfg: &HashMap<String, String>,
    enabled: bool,
) -> anyhow::Result<()> {
    let require = |label: &str, keys: &[&str]| -> anyhow::Result<()> {
        if !enabled {
            return Ok(());
        }
        for key in keys {
            if cfg.get(*key).map(|v| v.is_empty()).unwrap_or(true) {
                return Err(anyhow!("{label}不能为空"));
            }
        }
        Ok(())
    };
    let check_url = |key: &str, label: &str, required: bool| -> anyhow::Result<()> {
        let v = cfg.get(key).cloned().unwrap_or_default();
        if v.is_empty() {
            if enabled && required {
                return Err(anyhow!("{label}不能为空"));
            }
            return Ok(());
        }
        validate_http_url(&v).map_err(|_| anyhow!("{label}必须是有效的 http(s) URL"))?;
        Ok(())
    };
    let check_optional_digits = |key: &str, label: &str| -> anyhow::Result<()> {
        if let Some(v) = cfg.get(key) {
            if !v.is_empty() && !is_digits(v) {
                return Err(anyhow!("{label}必须是数字"));
            }
        }
        Ok(())
    };

    match typ {
        ChannelWebhook => check_url("url", "推送地址", true),
        ChannelTelegram => {
            require("Telegram Bot Token 和 Chat ID", &["botToken", "chatId"])?;
            check_optional_digits("topicId", "Topic ID")?;
            check_url("apiUrl", "API 地址", false)?;
            if let Some(p) = cfg.get("proxy") {
                if !p.is_empty() {
                    validate_proxy_url(p)?;
                }
            }
            Ok(())
        }
        ChannelFeishu => {
            require("App ID 和 App Secret", &["appId", "appSecret"])?;
            if enabled && cfg.get("openId").map(|v| v.is_empty()).unwrap_or(true)
                && cfg.get("chatId").map(|v| v.is_empty()).unwrap_or(true)
            {
                return Err(anyhow!("Open ID 和 Chat ID 至少填写一项"));
            }
            check_url("baseUrl", "服务地址", false)
        }
        ChannelWeChatClawBot => {
            if enabled && cfg.get("botToken").map(|v| v.is_empty()).unwrap_or(true) {
                return Err(anyhow!("请先扫码登录微信 ClawBot"));
            }
            check_url("baseUrl", "服务地址", false)
        }
        ChannelQQBot => {
            let target_type = cfg
                .get("targetType")
                .cloned()
                .unwrap_or_default()
                .to_lowercase();
            if !target_type.is_empty() && target_type != "private" && target_type != "group" {
                return Err(anyhow!("发送目标类型仅支持 private 或 group"));
            }
            if !enabled {
                return Ok(());
            }
            if cfg.get("appId").map(|v| v.is_empty()).unwrap_or(true)
                || cfg.get("appSecret").map(|v| v.is_empty()).unwrap_or(true)
            {
                return Err(anyhow!("App ID 和 App Secret 不能为空"));
            }
            if cfg.get("openId").map(|v| v.is_empty()).unwrap_or(true)
                && cfg.get("groupOpenId").map(|v| v.is_empty()).unwrap_or(true)
            {
                return Err(anyhow!("单聊 OpenID 和群聊 Group OpenID 至少填写一项"));
            }
            if target_type == "private"
                && cfg.get("openId").map(|v| v.is_empty()).unwrap_or(true)
            {
                return Err(anyhow!("选择单聊时需填写单聊 OpenID"));
            }
            if target_type == "group"
                && cfg.get("groupOpenId").map(|v| v.is_empty()).unwrap_or(true)
            {
                return Err(anyhow!("选择群聊时需填写群聊 Group OpenID"));
            }
            Ok(())
        }
        ChannelWeChat => {
            require("CorpID、AgentID 和 App Secret", &["corpId", "agentId", "appSecret"])?;
            if let Some(agent_id) = cfg.get("agentId") {
                if !agent_id.is_empty() && !is_digits(agent_id) {
                    return Err(anyhow!("AgentID 必须是数字"));
                }
            }
            if let Some(p) = cfg.get("proxy") {
                if !p.is_empty() {
                    validate_proxy_url(p)?;
                }
            }
            Ok(())
        }
        ChannelDingTalk => {
            let client_id = cfg.get("clientId").cloned().unwrap_or_default();
            let client_secret = cfg.get("clientSecret").cloned().unwrap_or_default();
            // 填了 Client ID / Client Secret 即使用应用机器人主动消息，否则沿用群自定义机器人 Webhook。
            if !client_id.trim().is_empty() || !client_secret.trim().is_empty() {
                let mut target_type = cfg
                    .get("targetType")
                    .cloned()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase();
                if !target_type.is_empty()
                    && target_type != "user"
                    && target_type != "private"
                    && target_type != "group"
                {
                    return Err(anyhow!("接收目标类型仅支持 user 或 group"));
                }
                if target_type == "private" {
                    target_type = "user".to_string();
                }
                if !enabled {
                    return Ok(());
                }
                if client_id.trim().is_empty() || client_secret.trim().is_empty() {
                    return Err(anyhow!("钉钉 Client ID 和 Client Secret 不能为空"));
                }
                let user_id = cfg.get("userId").cloned().unwrap_or_default();
                let conversation_id = cfg.get("openConversationId").cloned().unwrap_or_default();
                let mut target_type = target_type;
                if target_type.is_empty() {
                    if !conversation_id.trim().is_empty() && user_id.trim().is_empty() {
                        target_type = "group".to_string();
                    } else {
                        target_type = "user".to_string();
                    }
                }
                if target_type == "user" && user_id.trim().is_empty() {
                    return Err(anyhow!("选择单聊时需填写接收用户 userId"));
                }
                if target_type == "group" && conversation_id.trim().is_empty() {
                    return Err(anyhow!("选择群聊时需填写群 openConversationId"));
                }
                Ok(())
            } else {
                if !enabled {
                    return Ok(());
                }
                check_url("webhook", "Webhook 地址", true)
            }
        }
        ChannelSlack => require("Bot Token 和频道", &["botToken", "channel"]),
        ChannelDiscord => require("Bot Token 和频道 ID", &["botToken", "channelId"]),
        ChannelSynologyChat => check_url("webhook", "Webhook 地址", true),
        ChannelVoceChat => {
            check_url("host", "服务地址", true)?;
            require("API Key 和频道 ID", &["apiKey", "channelId"])?;
            if let Some(channel_id) = cfg.get("channelId") {
                if !channel_id.is_empty() && !is_digits(channel_id) {
                    return Err(anyhow!("频道 ID 必须是数字"));
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// 消息渲染 / 截断
// ---------------------------------------------------------------------------

pub(crate) fn render_text(n: &Notification) -> String {
    let title = n.title.trim();
    let message = n.message.trim();
    if title.is_empty() {
        return message.to_string();
    }
    if message.is_empty() {
        return title.to_string();
    }
    format!("{title}\n\n{message}")
}

pub(crate) fn render_markdown(n: &Notification) -> String {
    let title = single_line(&n.title);
    let message = n.message.trim();
    if title.is_empty() {
        return message.to_string();
    }
    if message.is_empty() {
        return format!("### {title}");
    }
    format!("### {title}\n\n{message}")
}

pub(crate) fn single_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn truncate_runes(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_string();
    }
    format!("{}{}", chars[..max].iter().collect::<String>(), "…")
}

pub(crate) fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if max_bytes == 0 || s.len() <= max_bytes {
        return s.to_string();
    }
    const ELLIPSIS: &str = "…";
    if max_bytes < ELLIPSIS.len() {
        return s.to_string();
    }
    let limit = max_bytes - ELLIPSIS.len();
    let mut cut = 0;
    for (i, _) in s.char_indices() {
        if i > limit {
            break;
        }
        cut = i;
    }
    format!("{}{}", &s[..cut], ELLIPSIS)
}

// ---------------------------------------------------------------------------
// 各渠道投递实现
// ---------------------------------------------------------------------------

impl Service {
    pub(crate) async fn send_webhook(
        &self,
        cfg: HashMap<String, String>,
        n: Notification,
    ) -> anyhow::Result<()> {
        let payload = serde_json::json!({
            "id": n.id,
            "time": n.time,
            "level": n.level,
            "category": n.category,
            "event": n.event,
            "title": n.title,
            "message": n.message,
            "params": n.params,
        });
        let mut headers = HashMap::new();
        if let Some(event) = &n.event {
            if !event.is_empty() {
                headers.insert("X-SeedArk-Event".to_string(), event.clone());
            }
        }
        if let Some(secret) = cfg.get("secret") {
            if !secret.is_empty() {
                headers.insert("X-SeedArk-Secret".to_string(), secret.clone());
            }
        }
        self.post_json(None, cfg.get("url").cloned().unwrap_or_default().as_str(), &headers, &payload)
            .await?;
        Ok(())
    }

    pub(crate) async fn send_telegram(
        &self,
        cfg: HashMap<String, String>,
        n: Notification,
    ) -> anyhow::Result<()> {
        let client = self.client_with_proxy(cfg.get("proxy").cloned().unwrap_or_default().as_str())?;
        let mut base = cfg.get("apiUrl").cloned().unwrap_or_default();
        if base.trim().is_empty() {
            base = self.telegram_base.trim_end_matches('/').to_string();
        }
        if base.trim().is_empty() {
            base = "https://api.telegram.org".to_string();
        }
        let endpoint = format!("{base}/bot{}/sendMessage", cfg.get("botToken").cloned().unwrap_or_default());
        let mut payload = serde_json::json!({
            "chat_id": cfg.get("chatId").cloned().unwrap_or_default(),
            "text": truncate_runes(&render_text(&n), 3800),
            "disable_web_page_preview": true,
        });
        if let Ok(topic_id) = cfg
            .get("topicId")
            .cloned()
            .unwrap_or_default()
            .parse::<i64>()
        {
            if topic_id > 0 {
                payload["message_thread_id"] = serde_json::json!(topic_id);
            }
        }
        let (raw, _) = self
            .post_json(Some(&client), &endpoint, &HashMap::new(), &payload)
            .await?;
        let res: serde_json::Value = serde_json::from_slice(&raw).unwrap_or(serde_json::Value::Null);
        if let Some(ok) = res.get("ok").and_then(|v| v.as_bool()) {
            if !ok {
                let desc = res
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                if !desc.is_empty() {
                    return Err(anyhow!("{desc}"));
                }
                return Err(anyhow!("Telegram 返回失败"));
            }
        }
        Ok(())
    }

    pub(crate) async fn send_feishu(
        &self,
        cfg: HashMap<String, String>,
        n: Notification,
    ) -> anyhow::Result<()> {
        let mut base = cfg.get("baseUrl").cloned().unwrap_or_default();
        if base.trim().is_empty() {
            base = self.feishu_base.trim_end_matches('/').to_string();
        }
        if base.trim().is_empty() {
            base = "https://open.feishu.cn".to_string();
        }
        let token_payload = serde_json::json!({
            "app_id": cfg.get("appId").cloned().unwrap_or_default(),
            "app_secret": cfg.get("appSecret").cloned().unwrap_or_default(),
        });
        let (token_raw, _) = self
            .post_json(
                None,
                &format!("{base}/open-apis/auth/v3/tenant_access_token/internal"),
                &HashMap::new(),
                &token_payload,
            )
            .await?;
        let token_res: serde_json::Value =
            serde_json::from_slice(&token_raw).map_err(|_| anyhow!("飞书返回无法解析"))?;
        let code = token_res.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
        let msg = token_res.get("msg").and_then(|v| v.as_str()).unwrap_or_default();
        let token = token_res
            .get("tenant_access_token")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if code != 0 || token.is_empty() {
            if !msg.is_empty() {
                return Err(anyhow!("飞书获取访问令牌失败 {code}：{msg}"));
            }
            return Err(anyhow!("飞书获取访问令牌失败 {code}"));
        }

        let (receive_type, receive_id) = if cfg.get("chatId").map(|v| !v.is_empty()).unwrap_or(false) {
            ("chat_id", cfg.get("chatId").cloned().unwrap_or_default())
        } else {
            ("open_id", cfg.get("openId").cloned().unwrap_or_default())
        };
        let content = serde_json::json!({
            "text": truncate_runes(&render_text(&n), 4000),
        });
        let content_str = serde_json::to_string(&content)?;
        let endpoint = format!(
            "{base}/open-apis/im/v1/messages?receive_id_type={}",
            url_escape(receive_type)
        );
        let payload = serde_json::json!({
            "receive_id": receive_id,
            "msg_type": "text",
            "content": content_str,
        });
        let mut headers = HashMap::new();
        headers.insert("Authorization".to_string(), format!("Bearer {token}"));
        let (raw, _) = self.post_json(None, &endpoint, &headers, &payload).await?;
        let res: serde_json::Value = serde_json::from_slice(&raw).unwrap_or(serde_json::Value::Null);
        if let Some(code) = res.get("code").and_then(|v| v.as_i64()) {
            if code != 0 {
                let msg = res.get("msg").and_then(|v| v.as_str()).unwrap_or_default();
                if !msg.is_empty() {
                    return Err(anyhow!("飞书返回错误 {code}：{msg}"));
                }
                return Err(anyhow!("飞书返回错误 {code}"));
            }
        }
        Ok(())
    }

    pub(crate) async fn send_wechat(
        &self,
        cfg: HashMap<String, String>,
        n: Notification,
    ) -> anyhow::Result<()> {
        let client = self.client_with_proxy(cfg.get("proxy").cloned().unwrap_or_default().as_str())?;
        let base = self.wechat_base.trim_end_matches('/');
        let base = if base.is_empty() {
            "https://qyapi.weixin.qq.com"
        } else {
            base
        };
        let mut token_query = url::Url::parse("http://localhost")?;
        token_query
            .query_pairs_mut()
            .append_pair("corpid", cfg.get("corpId").cloned().unwrap_or_default().as_str())
            .append_pair(
                "corpsecret",
                cfg.get("appSecret").cloned().unwrap_or_default().as_str(),
            );
        let token_endpoint = format!("{base}/cgi-bin/gettoken?{}", token_query.query().unwrap_or_default());
        let (token_raw, _) = self
            .get_json(Some(&client), &token_endpoint, &HashMap::new())
            .await?;
        let token_res: serde_json::Value =
            serde_json::from_slice(&token_raw).map_err(|_| anyhow!("企业微信返回无法解析"))?;
        let err_code = token_res.get("errcode").and_then(|v| v.as_i64()).unwrap_or(0);
        let err_msg = token_res.get("errmsg").and_then(|v| v.as_str()).unwrap_or_default();
        let access_token = token_res
            .get("access_token")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if err_code != 0 || access_token.is_empty() {
            if !err_msg.is_empty() {
                return Err(anyhow!("企业微信获取访问令牌失败 {err_code}：{err_msg}"));
            }
            return Err(anyhow!("企业微信获取访问令牌失败 {err_code}"));
        }

        let agent_id = cfg
            .get("agentId")
            .cloned()
            .unwrap_or_default()
            .parse::<i64>()
            .unwrap_or(0);
        let mut to_user = cfg.get("toUser").cloned().unwrap_or_default();
        if to_user.is_empty() {
            to_user = "@all".to_string();
        }
        let payload = serde_json::json!({
            "touser": to_user,
            "msgtype": "text",
            "agentid": agent_id,
            "text": {
                "content": truncate_utf8(&render_text(&n), 2000),
            },
            "safe": 0,
        });
        let mut msg_query = url::Url::parse("http://localhost")?;
        msg_query
            .query_pairs_mut()
            .append_pair("access_token", access_token);
        let msg_endpoint = format!(
            "{base}/cgi-bin/message/send?{}",
            msg_query.query().unwrap_or_default()
        );
        let (raw, _) = self
            .post_json(Some(&client), &msg_endpoint, &HashMap::new(), &payload)
            .await?;
        check_err_code(&raw)
    }

    pub(crate) async fn send_dingtalk(
        &self,
        cfg: HashMap<String, String>,
        n: Notification,
    ) -> anyhow::Result<()> {
        if !cfg.get("clientId").cloned().unwrap_or_default().trim().is_empty()
            || !cfg.get("clientSecret").cloned().unwrap_or_default().trim().is_empty()
        {
            return self.send_dingtalk_robot(cfg, n).await;
        }
        let mut endpoint = cfg.get("webhook").cloned().unwrap_or_default();
        if let Some(secret) = cfg.get("secret") {
            if !secret.is_empty() {
                let mut u = Url::parse(&endpoint).map_err(|_| anyhow!("钉钉 Webhook 地址无效"))?;
                let ts = chrono::Utc::now().timestamp_millis().to_string();
                let sign = dingtalk_sign(secret, &ts);
                u.query_pairs_mut()
                    .append_pair("timestamp", &ts)
                    .append_pair("sign", &sign);
                endpoint = u.to_string();
            }
        }
        let title = single_line(&n.title);
        let title = if title.is_empty() {
            "SeedArk 通知".to_string()
        } else {
            title
        };
        let payload = serde_json::json!({
            "msgtype": "markdown",
            "markdown": {
                "title": title,
                "text": truncate_utf8(&render_markdown(&n), 18000),
            },
        });
        let (raw, _) = self.post_json(None, &endpoint, &HashMap::new(), &payload).await?;
        check_err_code(&raw)
    }

    /// 通过钉钉开放平台发送应用机器人主动消息。
    pub(crate) async fn send_dingtalk_robot(
        &self,
        cfg: HashMap<String, String>,
        n: Notification,
    ) -> anyhow::Result<()> {
        let client_id = cfg.get("clientId").cloned().unwrap_or_default();
        let client_secret = cfg.get("clientSecret").cloned().unwrap_or_default();
        if client_id.trim().is_empty() || client_secret.trim().is_empty() {
            return Err(anyhow!("钉钉 Client ID 和 Client Secret 不能为空"));
        }
        let api_base = self.dingtalk_api_client_base_url();
        let token_payload = serde_json::json!({
            "appKey": client_id,
            "appSecret": client_secret,
        });
        let (token_raw, _) = self
            .post_json(
                None,
                &format!("{api_base}/v1.0/oauth2/accessToken"),
                &HashMap::new(),
                &token_payload,
            )
            .await
            .context("钉钉获取访问令牌失败")?;
        let token_res: serde_json::Value =
            serde_json::from_slice(&token_raw).map_err(|_| anyhow!("钉钉访问令牌返回无法解析"))?;
        let access_token = token_res
            .get("accessToken")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if access_token.is_empty() {
            let mut msg = token_res
                .get("errmsg")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .trim()
                .to_string();
            if msg.is_empty() {
                msg = token_res
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .trim()
                    .to_string();
            }
            if msg.is_empty() {
                msg = "响应缺少 accessToken".to_string();
            }
            return Err(anyhow!("钉钉获取访问令牌失败：{msg}"));
        }

        let mut target_type = cfg
            .get("targetType")
            .cloned()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        if target_type == "private" {
            target_type = "user".to_string();
        }
        let user_id = cfg.get("userId").cloned().unwrap_or_default();
        let conversation_id = cfg.get("openConversationId").cloned().unwrap_or_default();
        if target_type.is_empty() {
            if !conversation_id.trim().is_empty() && user_id.trim().is_empty() {
                target_type = "group".to_string();
            } else {
                target_type = "user".to_string();
            }
        }
        let title = single_line(&n.title);
        let title = if title.is_empty() {
            "SeedArk 通知".to_string()
        } else {
            title
        };
        let msg_param = serde_json::json!({
            "title": title,
            "text": truncate_utf8(&render_markdown(&n), 18000),
        });
        let msg_param_str = serde_json::to_string(&msg_param)?;
        let mut payload = serde_json::json!({
            "robotCode": client_id,
            "msgKey": "sampleMarkdown",
            "msgParam": msg_param_str,
        });
        let endpoint;
        if target_type == "group" {
            if conversation_id.trim().is_empty() {
                return Err(anyhow!("钉钉群 openConversationId 不能为空"));
            }
            payload["openConversationId"] = serde_json::json!(conversation_id);
            endpoint = format!("{api_base}/v1.0/robot/groupMessages/send");
        } else {
            if user_id.trim().is_empty() {
                return Err(anyhow!("钉钉接收用户 userId 不能为空"));
            }
            payload["userIds"] = serde_json::json!([user_id]);
            endpoint = format!("{api_base}/v1.0/robot/oToMessages/batchSend");
        }
        let mut headers = HashMap::new();
        headers.insert(
            "x-acs-dingtalk-access-token".to_string(),
            access_token.to_string(),
        );
        let (raw, _) = self
            .post_json(None, &endpoint, &headers, &payload)
            .await
            .context("钉钉应用机器人发送失败")?;
        let send_res: serde_json::Value = serde_json::from_slice(&raw).unwrap_or(serde_json::Value::Null);
        let process_key = send_res
            .get("processQueryKey")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let code = send_res.get("code").and_then(|v| v.as_str()).unwrap_or_default();
        let message = send_res
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if !code.is_empty() && process_key.is_empty() {
            let mut msg = message.trim().to_string();
            if msg.is_empty() {
                msg = code.to_string();
            }
            return Err(anyhow!("钉钉应用机器人返回错误：{msg}"));
        }
        Ok(())
    }

    pub(crate) async fn send_slack(
        &self,
        cfg: HashMap<String, String>,
        n: Notification,
    ) -> anyhow::Result<()> {
        let base = self.slack_base.trim_end_matches('/');
        let base = if base.is_empty() { "https://slack.com" } else { base };
        let payload = serde_json::json!({
            "channel": cfg.get("channel").cloned().unwrap_or_default(),
            "text": truncate_runes(&render_text(&n), 3900),
        });
        let mut headers = HashMap::new();
        headers.insert(
            "Authorization".to_string(),
            format!("Bearer {}", cfg.get("botToken").cloned().unwrap_or_default()),
        );
        let (raw, _) = self
            .post_json(None, &format!("{base}/api/chat.postMessage"), &headers, &payload)
            .await?;
        let res: serde_json::Value = serde_json::from_slice(&raw).unwrap_or(serde_json::Value::Null);
        if let Some(ok) = res.get("ok").and_then(|v| v.as_bool()) {
            if !ok {
                let error = res.get("error").and_then(|v| v.as_str()).unwrap_or_default();
                if !error.is_empty() {
                    return Err(anyhow!("Slack 返回错误：{error}"));
                }
                return Err(anyhow!("Slack 返回失败"));
            }
        }
        Ok(())
    }

    pub(crate) async fn send_discord(
        &self,
        cfg: HashMap<String, String>,
        n: Notification,
    ) -> anyhow::Result<()> {
        let base = self.discord_base.trim_end_matches('/');
        let base = if base.is_empty() {
            "https://discord.com/api/v10"
        } else {
            base
        };
        let endpoint = format!(
            "{base}/channels/{}/messages",
            url_path_escape(&cfg.get("channelId").cloned().unwrap_or_default())
        );
        let payload = serde_json::json!({
            "content": truncate_runes(&render_text(&n), 1900),
        });
        let mut headers = HashMap::new();
        headers.insert(
            "Authorization".to_string(),
            format!("Bot {}", cfg.get("botToken").cloned().unwrap_or_default()),
        );
        self.post_json(None, &endpoint, &headers, &payload).await?;
        Ok(())
    }

    pub(crate) async fn send_synology_chat(
        &self,
        cfg: HashMap<String, String>,
        n: Notification,
    ) -> anyhow::Result<()> {
        let text = truncate_runes(&render_text(&n), 4000);
        let payload = serde_json::json!({ "text": quote_synology_text(&text) });
        let payload_str = serde_json::to_string(&payload)?;
        let mut form = url::Url::parse("http://localhost")?;
        form.query_pairs_mut().append_pair("payload", &payload_str);
        let (raw, _) = self
            .post_raw(
                None,
                cfg.get("webhook").cloned().unwrap_or_default().as_str(),
                &HashMap::new(),
                "application/x-www-form-urlencoded",
                form.query().unwrap_or_default().as_bytes(),
            )
            .await?;
        let res: serde_json::Value = serde_json::from_slice(&raw).unwrap_or(serde_json::Value::Null);
        if let Some(success) = res.get("success").and_then(|v| v.as_bool()) {
            if !success {
                return Err(anyhow!("Synology Chat 返回失败"));
            }
        }
        if let Some(error) = res.get("error") {
            let err_text = error.to_string().trim().to_string();
            if !err_text.is_empty() && err_text != "null" && err_text != "{}" {
                return Err(anyhow!(
                    "Synology Chat 返回错误：{}",
                    truncate_runes(&err_text, 160)
                ));
            }
        }
        Ok(())
    }

    pub(crate) async fn send_voce_chat(
        &self,
        cfg: HashMap<String, String>,
        n: Notification,
    ) -> anyhow::Result<()> {
        let host = cfg.get("host").cloned().unwrap_or_default().trim_end_matches('/').to_string();
        let endpoint = format!(
            "{host}/api/bot/send_to_group/{}",
            url_path_escape(&cfg.get("channelId").cloned().unwrap_or_default())
        );
        let title = single_line(&n.title);
        let message = n.message.trim();
        let body = match (!title.is_empty(), !message.is_empty()) {
            (true, true) => format!("**{title}**\n{message}"),
            (true, false) => format!("**{title}**"),
            _ => message.to_string(),
        };
        let mut headers = HashMap::new();
        headers.insert("x-api-key".to_string(), cfg.get("apiKey").cloned().unwrap_or_default());
        self.post_raw(
            None,
            &endpoint,
            &headers,
            "text/markdown; charset=utf-8",
            truncate_utf8(&body, 4000).as_bytes(),
        )
        .await?;
        Ok(())
    }

    /// 通过 QQ 开放平台发送主动通知。
    pub(crate) async fn send_qq_bot(
        &self,
        cfg: HashMap<String, String>,
        n: Notification,
    ) -> anyhow::Result<()> {
        let token_base = self.qq_token_base.trim_end_matches('/');
        let token_base = if token_base.is_empty() {
            super::qqauth::DEFAULT_QQ_TOKEN_BASE
        } else {
            token_base
        };
        let token_payload = serde_json::json!({
            "appId": cfg.get("appId").cloned().unwrap_or_default(),
            "clientSecret": cfg.get("appSecret").cloned().unwrap_or_default(),
        });
        let (raw, _) = self
            .post_json(
                None,
                &format!("{token_base}/app/getAppAccessToken"),
                &HashMap::new(),
                &token_payload,
            )
            .await?;
        let token_res: serde_json::Value =
            serde_json::from_slice(&raw).map_err(|_| anyhow!("QQ 访问令牌返回无法解析"))?;
        let access_token = token_res
            .get("access_token")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if access_token.is_empty() {
            let code = token_res.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
            let message = token_res
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if !message.is_empty() {
                return Err(anyhow!("QQ 获取访问令牌失败 {code}：{message}"));
            }
            return Err(anyhow!("QQ 获取访问令牌失败：响应缺少 access_token"));
        }

        let api_base = self.qq_api_base.trim_end_matches('/');
        let api_base = if api_base.is_empty() {
            super::qqauth::DEFAULT_QQ_API_BASE
        } else {
            api_base
        };
        let target_type = cfg
            .get("targetType")
            .cloned()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let use_group = target_type == "group"
            || (target_type != "private"
                && !cfg.get("groupOpenId").map(|v| v.is_empty()).unwrap_or(true));
        let (endpoint, target) = if use_group {
            let target = cfg
                .get("groupOpenId")
                .cloned()
                .unwrap_or_default()
                .trim()
                .to_string();
            if target.is_empty() {
                return Err(anyhow!("QQ 机器人：未配置群聊 Group OpenID"));
            }
            (
                format!("{api_base}/v2/groups/{}/messages", url_path_escape(&target)),
                target,
            )
        } else {
            let target = cfg
                .get("openId")
                .cloned()
                .unwrap_or_default()
                .trim()
                .to_string();
            if target.is_empty() {
                return Err(anyhow!("QQ 机器人：未配置单聊 OpenID"));
            }
            (
                format!("{api_base}/v2/users/{}/messages", url_path_escape(&target)),
                target,
            )
        };
        let _ = target;

        let payload = serde_json::json!({
            "content": truncate_runes(&render_text(&n), 1800),
            "msg_type": 0,
        });
        let mut headers = HashMap::new();
        headers.insert(
            "Authorization".to_string(),
            format!("QQBot {access_token}"),
        );
        let (raw, _) = self
            .post_json(None, &endpoint, &headers, &payload)
            .await?;
        let res: serde_json::Value =
            serde_json::from_slice(&raw).unwrap_or(serde_json::Value::Null);
        let code = res.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
        if code != 0 {
            let message = res
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if !message.is_empty() {
                return Err(anyhow!("QQ 机器人返回错误 {code}：{message}"));
            }
            return Err(anyhow!("QQ 机器人返回错误 {code}"));
        }
        Ok(())
    }

    fn dingtalk_api_client_base_url(&self) -> String {
        let base = self.dingtalk_api_base.trim_end_matches('/');
        if base.is_empty() {
            "https://api.dingtalk.com".to_string()
        } else {
            base.to_string()
        }
    }
}

/// 钉钉机器人签名：HMAC-SHA256(key=secret, msg=timestamp+"\n"+secret)，Base64。
pub(crate) fn dingtalk_sign(secret: &str, timestamp: &str) -> String {
    use hmac::{Hmac, Mac};
    type HmacSha256 = Hmac<sha2::Sha256>;
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .expect("HMAC 密钥长度无限制");
    mac.update(format!("{timestamp}\n{secret}").as_bytes());
    base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
}

fn quote_synology_text(s: &str) -> String {
    url_escape(s).replace('+', "%20")
}

fn url_escape(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn url_path_escape(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}
