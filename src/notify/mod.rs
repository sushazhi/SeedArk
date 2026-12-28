//! 通知中心：事件落盘、已读管理、筛选查询，以及多种外部推送渠道。
//!
//! 等价迁移自 Go `internal/notify`：通知带级别/分类/未读态、同类事件去重、
//! 最多保留固定条数；外部推送异步投递不阻塞主流程；微信 ClawBot 支持扫码登录与
//! 长轮询记录接收目标；QQ 机器人、飞书、钉钉支持扫码鉴权流程。

#![allow(non_upper_case_globals)]

mod channels;
mod clawbot;
mod dingtalkauth;
mod feishuauth;
mod qqauth;
mod webpush;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::{anyhow, Context};
use parking_lot::Mutex;
use rand::RngCore;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

pub use channels::{
    Channel, ChannelStatus, Settings, ChannelDingTalk, ChannelDiscord, ChannelFeishu,
    ChannelQQBot, ChannelSlack, ChannelSynologyChat, ChannelTelegram, ChannelVoceChat,
    ChannelWebhook, ChannelWeChat, ChannelWeChatClawBot,
};
pub use clawbot::{ClawBotStatus, ClawBotTarget};
pub use dingtalkauth::DingTalkAuthStatus;
pub use feishuauth::FeishuAuthStatus;
pub use qqauth::QQBotStatus;
pub use webpush::{PushKeys, PushSubscription};

// ---------------------------------------------------------------------------
// 通知级别 / 分类常量
// ---------------------------------------------------------------------------

/// 通知级别：普通信息。
pub const LEVEL_INFO: &str = "info";
/// 通知级别：成功。
pub const LEVEL_SUCCESS: &str = "success";
/// 通知级别：警告。
pub const LEVEL_WARNING: &str = "warning";
/// 通知级别：错误。
pub const LEVEL_ERROR: &str = "error";

/// 通知分类：系统。
pub const CATEGORY_SYSTEM: &str = "system";
/// 通知分类：连接。
pub const CATEGORY_CONNECTION: &str = "connection";
/// 通知分类：做种任务。
pub const CATEGORY_TORRENT: &str = "torrent";
/// 通知分类：保种策略。
pub const CATEGORY_POLICY: &str = "policy";
/// 通知分类：自动整理。
pub const CATEGORY_AUTO_MOVE: &str = "automove";

/// 通知中心最多保留的条数（超出时丢弃最旧的一条）。
pub const DEFAULT_MAX_ITEMS: usize = 300;

// ---------------------------------------------------------------------------
// 数据模型
// ---------------------------------------------------------------------------

/// 一条站内通知。
///
/// `Title`/`Message` 是服务端兜底文本（也是 Webhook 推送内容）；
/// `Event` + `Params` 供前端按语言本地化渲染。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Notification {
    #[serde(rename = "id")]
    pub id: String,
    /// Unix 秒。
    #[serde(rename = "time")]
    pub time: i64,
    #[serde(rename = "level")]
    pub level: String,
    #[serde(rename = "category")]
    pub category: String,
    #[serde(rename = "event", skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    #[serde(rename = "params", skip_serializing_if = "Option::is_none")]
    pub params: Option<HashMap<String, String>>,
    #[serde(rename = "title")]
    pub title: String,
    #[serde(rename = "message")]
    pub message: String,
    #[serde(rename = "read")]
    pub read: bool,

    /// 去重控制（不落盘）：同 [`Self::dedupe_key`] 在
    /// [`Self::dedupe_window`] 秒内只保留第一条。
    #[serde(skip)]
    pub dedupe_key: String,
    /// 去重窗口（秒），对应 Go `time.Duration`。
    #[serde(skip)]
    pub dedupe_window: i64,
}

impl Default for Notification {
    fn default() -> Self {
        Self {
            id: String::new(),
            time: 0,
            level: String::new(),
            category: String::new(),
            event: None,
            params: None,
            title: String::new(),
            message: String::new(),
            read: false,
            dedupe_key: String::new(),
            dedupe_window: 0,
        }
    }
}

impl Notification {
    /// 构造一条空通知，字段由调用方填充。
    pub fn new() -> Self {
        Self::default()
    }
}

/// 通知列表查询参数。
#[derive(Debug, Default, Clone)]
pub struct ListQuery {
    /// `all`（默认）| `unread`。
    pub filter: String,
    /// 空或 `all` 表示不过滤。
    pub category: String,
    pub limit: i64,
    pub offset: i64,
}

/// 通知列表响应。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ListResult {
    #[serde(rename = "items")]
    pub items: Vec<Notification>,
    #[serde(rename = "total")]
    pub total: usize,
    #[serde(rename = "unread")]
    pub unread: usize,
}

/// 未读摘要（顶栏角标轮询用）。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct SummaryResult {
    #[serde(rename = "unread")]
    pub unread: usize,
    #[serde(rename = "total")]
    pub total: usize,
}

/// 旧版单 Webhook 配置，仅用于兼容读取并迁移到 Channels。
#[derive(Debug, Default, Serialize, Deserialize)]
struct LegacyWebhookConfig {
    #[serde(rename = "enabled")]
    enabled: bool,
    #[serde(rename = "url")]
    url: String,
    #[serde(rename = "secret", skip_serializing_if = "Option::is_none")]
    secret: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Persisted {
    #[serde(rename = "items")]
    items: Vec<Notification>,
    #[serde(rename = "channels", skip_serializing_if = "Option::is_none")]
    channels: Option<Vec<Channel>>,
    #[serde(rename = "webhook", skip_serializing_if = "Option::is_none")]
    webhook: Option<LegacyWebhookConfig>,
}

// ---------------------------------------------------------------------------
// 内部状态
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
struct ChannelState {
    last_delivered_at: i64,
    last_error: String,
}

#[derive(Debug, Default)]
struct Inner {
    items: Vec<Notification>,
    channels: HashMap<String, Channel>,
    states: HashMap<String, ChannelState>,
    max: usize,
    dedupe: HashMap<String, i64>,
}

/// ClawBot 长轮询句柄：取消令牌与完成信号。
struct ClawPollHandle {
    cancel: oneshot::Sender<()>,
    done: oneshot::Receiver<()>,
}

// ---------------------------------------------------------------------------
// Service
// ---------------------------------------------------------------------------

/// 通知中心服务（并发安全，所有变更同步落盘）。
#[derive(Clone)]
pub struct Service {
    inner: Arc<Mutex<Inner>>,
    claw: Arc<Mutex<clawbot::ClawState>>,
    qq: Arc<Mutex<qqauth::QQBotAuthState>>,
    feishu: Arc<Mutex<feishuauth::FeishuAuthState>>,
    dingtalk: Arc<Mutex<dingtalkauth::DingTalkAuthState>>,

    http: Arc<reqwest::Client>,
    /// 按代理地址复用的 HTTP 客户端缓存，避免每条投递新建连接池。
    proxy_clients: Arc<Mutex<HashMap<String, reqwest::Client>>>,

    path: String,
    claw_path: String,
    qq_path: String,
    feishu_path: String,
    dingtalk_path: String,
    push_path: String,

    /// 浏览器 Web Push 状态（VAPID 密钥与订阅），见 `webpush` 模块。
    push: Arc<Mutex<webpush::WebPushState>>,

    /// 通知新增回调（如 WebSocket 广播事件让前端立即刷新）；`Add` 中只读调用。
    on_add: Arc<Mutex<Option<Box<dyn Fn(Notification) + Send + Sync>>>>,

    claw_poll: Arc<Mutex<Option<ClawPollHandle>>>,
    claw_poll_disabled: bool,

    // ClawBot 串行投递队列：合并突发通知、限制发送间隔、瞬时失败重试。
    claw_queue: Arc<Mutex<Vec<clawbot::ClawQueuedNotification>>>,
    claw_queue_run: Arc<Mutex<bool>>,
    claw_last_sent: Arc<Mutex<Option<std::time::Instant>>>,
    claw_batch_window: std::time::Duration,
    claw_min_send_gap: std::time::Duration,
    claw_retry_delays: Vec<std::time::Duration>,

    // 第三方 API Base 地址（测试时可替换）。
    telegram_base: String,
    feishu_base: String,
    wechat_base: String,
    slack_base: String,
    discord_base: String,
    clawbot_base: String,
    qq_token_base: String,
    qq_api_base: String,
    qq_bind_base: String,
    feishu_auth_base: String,
    feishu_lark_auth_base: String,
    dingtalk_api_base: String,
    dingtalk_auth_base: String,
}

impl Service {
    /// 创建通知服务并从 `data_dir` 加载历史通知与推送渠道设置。
    /// 存储文件损坏时按空通知继续运行，不阻塞服务启动。
    pub fn new(data_dir: &str) -> anyhow::Result<Self> {
        let http = Arc::new(
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(8))
                .build()
                .context("构建通知 HTTP 客户端失败")?,
        );

        let svc = Self {
            inner: Arc::new(Mutex::new(Inner {
                max: DEFAULT_MAX_ITEMS,
                ..Inner::default()
            })),
            claw: Arc::new(Mutex::new(clawbot::ClawState::default())),
            qq: Arc::new(Mutex::new(qqauth::QQBotAuthState::default())),
            feishu: Arc::new(Mutex::new(feishuauth::FeishuAuthState::default())),
            dingtalk: Arc::new(Mutex::new(dingtalkauth::DingTalkAuthState::default())),
            http,
            proxy_clients: Arc::new(Mutex::new(HashMap::new())),
            path: String::new(),
            claw_path: String::new(),
            qq_path: String::new(),
            feishu_path: String::new(),
            dingtalk_path: String::new(),
            push_path: String::new(),
            push: Arc::new(Mutex::new(webpush::WebPushState::default())),
            on_add: Arc::new(Mutex::new(None)),
            claw_poll: Arc::new(Mutex::new(None)),
            claw_poll_disabled: false,
            claw_queue: Arc::new(Mutex::new(Vec::new())),
            claw_queue_run: Arc::new(Mutex::new(false)),
            claw_last_sent: Arc::new(Mutex::new(None)),
            claw_batch_window: clawbot::DEFAULT_CLAW_BOT_BATCH_WINDOW,
            claw_min_send_gap: clawbot::DEFAULT_CLAW_BOT_MIN_SEND_GAP,
            claw_retry_delays: clawbot::DEFAULT_CLAW_BOT_RETRY_DELAYS.to_vec(),
            telegram_base: "https://api.telegram.org".to_string(),
            feishu_base: "https://open.feishu.cn".to_string(),
            wechat_base: "https://qyapi.weixin.qq.com".to_string(),
            slack_base: "https://slack.com".to_string(),
            discord_base: "https://discord.com/api/v10".to_string(),
            clawbot_base: clawbot::DEFAULT_CLAW_BOT_BASE.to_string(),
            qq_token_base: qqauth::DEFAULT_QQ_TOKEN_BASE.to_string(),
            qq_api_base: qqauth::DEFAULT_QQ_API_BASE.to_string(),
            qq_bind_base: qqauth::DEFAULT_QQ_BIND_BASE.to_string(),
            feishu_auth_base: feishuauth::DEFAULT_FEISHU_AUTH_BASE.to_string(),
            feishu_lark_auth_base: feishuauth::DEFAULT_FEISHU_LARK_AUTH_BASE.to_string(),
            dingtalk_api_base: dingtalkauth::DEFAULT_DINGTALK_API_BASE.to_string(),
            dingtalk_auth_base: dingtalkauth::DEFAULT_DINGTALK_AUTH_BASE.to_string(),
        };

        if data_dir.trim().is_empty() {
            // 内存模式也生成 VAPID 密钥，保证推送接口行为一致。
            svc.load_push_state();
            return Ok(svc);
        }

        let mut svc = svc;
        svc.path = std::path::Path::new(data_dir)
            .join("notifications.json")
            .to_string_lossy()
            .into_owned();
        svc.push_path = std::path::Path::new(data_dir)
            .join("webpush.json")
            .to_string_lossy()
            .into_owned();
        svc.claw_path = std::path::Path::new(data_dir)
            .join("clawbot.json")
            .to_string_lossy()
            .into_owned();
        svc.qq_path = std::path::Path::new(data_dir)
            .join("qqbot.json")
            .to_string_lossy()
            .into_owned();
        svc.feishu_path = std::path::Path::new(data_dir)
            .join("feishu-auth.json")
            .to_string_lossy()
            .into_owned();
        svc.dingtalk_path = std::path::Path::new(data_dir)
            .join("dingtalk-auth.json")
            .to_string_lossy()
            .into_owned();

        svc.load_claw_bot_state();
        svc.load_qq_bot_state();
        svc.load_feishu_auth_state();
        svc.load_dingtalk_auth_state();
        svc.load_push_state();

        match std::fs::read(&svc.path) {
            Ok(data) => {
                let mut inner = svc.inner.lock();
                match serde_json::from_slice::<Persisted>(&data) {
                    Ok(p) => {
                        inner.items = p.items;
                        if let Some(channels) = p.channels {
                            for ch in channels {
                                let typ = ch.typ.trim().to_lowercase();
                                if !channels::is_supported_channel(&typ) {
                                    continue;
                                }
                                let mut ch = ch;
                                ch.typ = typ;
                                if ch.config.is_none() {
                                    ch.config = Some(HashMap::new());
                                }
                                inner.channels.insert(ch.typ.clone(), ch);
                            }
                        }
                        // 兼容旧版单 Webhook 配置：首次读取时迁移为 webhook 渠道。
                        if inner.channels.is_empty() {
                            if let Some(webhook) = p.webhook {
                                if webhook.enabled || !webhook.url.trim().is_empty() {
                                    let mut cfg = HashMap::new();
                                    let url = webhook.url.trim();
                                    if !url.is_empty() {
                                        cfg.insert("url".to_string(), url.to_string());
                                    }
                                    if let Some(secret) = webhook.secret {
                                        let secret = secret.trim();
                                        if !secret.is_empty() {
                                            cfg.insert("secret".to_string(), secret.to_string());
                                        }
                                    }
                                    inner.channels.insert(
                                        ChannelWebhook.to_string(),
                                        Channel {
                                            typ: ChannelWebhook.to_string(),
                                            enabled: webhook.enabled,
                                            config: Some(cfg),
                                            categories: None,
                                            min_level: None,
                                        },
                                    );
                                }
                            }
                        }
                    }
                    Err(err) => {
                        tracing::warn!("通知：通知存储文件解析失败，已从空通知继续：{err}");
                    }
                }
                if inner.items.is_empty() {
                    inner.items = Vec::new();
                }
                if inner.items.len() > inner.max {
                    let max = inner.max;
                    inner.items.truncate(max);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(anyhow!("读取通知存储失败：{err}")),
        }

        Ok(svc)
    }

    // ------------------------------------------------------------------
    // 通知写入 / 查询
    // ------------------------------------------------------------------

    /// 写入一条通知；被去重窗口命中时返回 `None`。
    pub fn add(&self, mut n: Notification) -> Option<Notification> {
        let now = chrono::Utc::now();
        if n.time == 0 {
            n.time = now.timestamp();
        }

        let mut inner = self.inner.lock();

        if !n.dedupe_key.is_empty() && n.dedupe_window > 0 {
            if let Some(last) = inner.dedupe.get(&n.dedupe_key) {
                if now.timestamp() - last < n.dedupe_window {
                    drop(inner);
                    return None;
                }
            }
            inner.dedupe.insert(n.dedupe_key.clone(), now.timestamp());
            if inner.dedupe.len() > 512 {
                inner.prune_dedupe(now.timestamp());
            }
        }
        if n.id.is_empty() {
            n.id = inner.new_id();
        }
        if n.level.is_empty() {
            n.level = LEVEL_INFO.to_string();
        }
        if n.category.is_empty() {
            n.category = CATEGORY_SYSTEM.to_string();
        }
        n.read = false;
        inner.items.insert(0, n.clone());
        if inner.items.len() > inner.max {
            let max = inner.max;
            inner.items.truncate(max);
        }
        inner.persist(&self.path);

        let targets = inner.enabled_channels();
        drop(inner);

        for ch in targets {
            if !channels::channel_matches_notification(&ch, &n) {
                continue;
            }
            if ch.typ == channels::ChannelWeChatClawBot {
                // ClawBot 走串行队列：合并突发通知、控制发送节奏，避免并发推送触发限流。
                self.enqueue_clawbot_delivery(ch, n.clone());
                continue;
            }
            let n = n.clone();
            let svc = self.clone();
            tokio::spawn(async move {
                svc.deliver_one(ch, n).await;
            });
        }
        // 浏览器 Web Push：应用切到后台/关闭时仍可由推送服务唤醒 Service Worker 弹出通知。
        for sub in self.push_targets(&n) {
            self.deliver_push(sub, n.clone());
        }
        self.fire_on_add(&n);
        Some(n)
    }

    /// 注册通知新增回调（需在服务对外提供写入前调用）。
    pub fn set_on_add(&self, f: impl Fn(Notification) + Send + Sync + 'static) {
        *self.on_add.lock() = Some(Box::new(f));
    }

    fn fire_on_add(&self, n: &Notification) {
        let hook = self.on_add.lock();
        if let Some(f) = hook.as_ref() {
            f(n.clone());
        }
    }

    /// 按筛选条件返回通知（最新在前）以及全局未读数。
    pub fn list(&self, q: ListQuery) -> ListResult {
        let mut res = ListResult {
            items: Vec::new(),
            total: 0,
            unread: 0,
        };
        let inner = self.inner.lock();
        for n in &inner.items {
            if !n.read {
                res.unread += 1;
            }
        }
        let filter = q.filter.trim().to_lowercase();
        let category = q.category.trim();
        let mut matched: Vec<Notification> = Vec::with_capacity(inner.items.len());
        for n in &inner.items {
            if filter == "unread" && n.read {
                continue;
            }
            if !category.is_empty() && category != "all" && n.category != category {
                continue;
            }
            matched.push(n.clone());
        }
        res.total = matched.len();
        let mut limit = q.limit;
        if limit <= 0 {
            limit = 100;
        }
        if limit > 500 {
            limit = 500;
        }
        let mut offset = q.offset;
        if offset < 0 {
            offset = 0;
        }
        if (offset as usize) < matched.len() {
            let end = std::cmp::min(offset as usize + limit as usize, matched.len());
            res.items.extend_from_slice(&matched[offset as usize..end]);
        }
        res
    }

    /// 返回未读数与总数。
    pub fn summary(&self) -> SummaryResult {
        let inner = self.inner.lock();
        let mut res = SummaryResult::default();
        for n in &inner.items {
            if !n.read {
                res.unread += 1;
            }
        }
        res.total = inner.items.len();
        res
    }

    /// 批量设置通知的已读状态，返回实际变更的条数。
    pub fn set_read(&self, ids: &[String], read: bool) -> usize {
        if ids.is_empty() {
            return 0;
        }
        let set: HashSet<&str> = ids.iter().map(|s| s.as_str()).collect();
        let mut inner = self.inner.lock();
        let mut changed = 0;
        for item in inner.items.iter_mut() {
            if !set.contains(item.id.as_str()) {
                continue;
            }
            if item.read != read {
                item.read = read;
                changed += 1;
            }
        }
        if changed > 0 {
            inner.persist(&self.path);
        }
        changed
    }

    /// 全部标为已读，返回变更条数。
    pub fn mark_all_read(&self) -> usize {
        let mut inner = self.inner.lock();
        let mut changed = 0;
        for item in inner.items.iter_mut() {
            if !item.read {
                item.read = true;
                changed += 1;
            }
        }
        if changed > 0 {
            inner.persist(&self.path);
        }
        changed
    }

    /// 删除单条通知，返回是否删除成功。
    pub fn delete(&self, id: &str) -> bool {
        let mut inner = self.inner.lock();
        let pos = inner.items.iter().position(|n| n.id == id);
        match pos {
            Some(i) => {
                inner.items.remove(i);
                inner.persist(&self.path);
                true
            }
            None => false,
        }
    }

    /// 清空通知；`scope` 为 `"read"` 时只清已读，`"all"` 时全部清空。返回删除条数。
    pub fn clear(&self, scope: &str) -> usize {
        let mut inner = self.inner.lock();
        let mut kept: Vec<Notification> = Vec::with_capacity(inner.items.len());
        let mut removed = 0;
        for n in &inner.items {
            if scope == "all" || n.read {
                removed += 1;
                continue;
            }
            kept.push(n.clone());
        }
        if removed > 0 {
            inner.items = kept;
            inner.persist(&self.path);
        }
        removed
    }

    // ------------------------------------------------------------------
    // 渠道配置 / 状态
    // ------------------------------------------------------------------

    /// 返回全部支持渠道的配置与最近投递状态。
    pub fn channels(&self) -> Settings {
        let inner = self.inner.lock();
        let mut channels = Vec::with_capacity(channels::CHANNEL_ORDER.len());
        for typ in channels::CHANNEL_ORDER {
            let ch = inner.channels.get(typ);
            let st = inner.states.get(typ);
            let raw = match ch {
                Some(c) => c.config.clone().unwrap_or_default(),
                None => HashMap::new(),
            };
            let (config, configured) = channels::mask_channel_config(&raw);
            channels.push(ChannelStatus {
                typ: (*typ).to_string(),
                enabled: ch.map(|c| c.enabled).unwrap_or(false),
                config,
                categories: ch.and_then(|c| c.categories.clone()),
                min_level: ch.and_then(|c| c.min_level.clone()),
                last_delivered_at: st.map(|s| s.last_delivered_at).unwrap_or(0),
                last_error: st.map(|s| s.last_error.clone()).unwrap_or_default(),
                configured: (!configured.is_empty()).then_some(configured),
            });
        }
        Settings { channels }
    }

    /// 校验并整体保存推送渠道配置。
    pub fn save_channels(&self, channels: Vec<Channel>) -> anyhow::Result<()> {
        let mut next: HashMap<String, Channel> = HashMap::new();
        for raw in channels {
            let raw = self.preserve_managed_channel_config(raw);
            let ch = channels::normalize_channel(raw)?;
            if next.contains_key(&ch.typ) {
                let name = channels::channel_name(&ch.typ);
                return Err(anyhow!("{name}：渠道重复"));
            }
            next.insert(ch.typ.clone(), ch);
        }

        let mut inner = self.inner.lock();
        if inner.states.is_empty() {
            inner.states = HashMap::new();
        }
        for (typ, ch) in &next {
            let existed = inner.channels.get(typ);
            let same = match existed {
                Some(prev) => {
                    prev.enabled == ch.enabled
                        && channels::maps_equal(prev.config.as_ref(), ch.config.as_ref())
                        && channels::string_slices_equal(
                            prev.categories.as_deref(),
                            ch.categories.as_deref(),
                        )
                        && prev.min_level == ch.min_level
                }
                None => false,
            };
            if !same {
                let st = inner.states.entry(typ.clone()).or_default();
                st.last_error = String::new();
            }
        }
        inner.channels = next;
        inner.persist(&self.path);
        Ok(())
    }

    /// 保留由扫码登录等流程托管、前端表单不直接回传的凭据字段：
    /// ClawBot 的 botToken/accountId，以及扫码绑定的 QQ/飞书/钉钉凭据。
    fn preserve_managed_channel_config(&self, raw: Channel) -> Channel {
        let typ = raw.typ.trim().to_lowercase();
        let keys: &[&str] = match typ.as_str() {
            ChannelWeChatClawBot => &["botToken", "accountId"],
            ChannelQQBot => {
                if self.qq.lock().managed.unwrap_or(false) {
                    &["appId", "appSecret"]
                } else {
                    &[]
                }
            }
            ChannelFeishu => {
                if self.feishu.lock().managed.unwrap_or(false) {
                    &["appId", "appSecret"]
                } else {
                    &[]
                }
            }
            ChannelDingTalk => {
                if self.dingtalk.lock().managed.unwrap_or(false) {
                    &["clientId", "clientSecret"]
                } else {
                    &[]
                }
            }
            _ => &[],
        };
        let prev_cfg = self
            .inner
            .lock()
            .channels
            .get(&typ)
            .and_then(|c| c.config.clone())
            .unwrap_or_default();
        let mut merged = raw.config.unwrap_or_default();
        for key in keys {
            if merged.get(*key).map(|v| v.trim().is_empty()).unwrap_or(true) {
                if let Some(v) = prev_cfg.get(*key) {
                    if !v.trim().is_empty() {
                        merged.insert((*key).to_string(), v.clone());
                    }
                }
            }
        }
        // 敏感凭据字段：未提供、空值或回显掩码均沿用旧值；旧值不存在则丢弃该键，
        // 防止前端把掩码当作真实凭据写回。
        for key in channels::PRESERVE_CONFIG_KEYS {
            let val = merged.get(*key).map(|v| v.trim()).unwrap_or_default();
            if !val.is_empty() && val != channels::MASKED_CREDENTIAL {
                continue;
            }
            match prev_cfg.get(*key) {
                Some(v) if !v.trim().is_empty() => {
                    merged.insert((*key).to_string(), v.clone());
                }
                _ => {
                    merged.remove(*key);
                }
            }
        }
        Channel {
            config: Some(merged),
            ..raw
        }
    }

    #[cfg(test)]
    fn set_max_for_test(&self, max: usize) {
        self.inner.lock().max = max;
    }

    /// 使用已保存的配置向指定渠道同步发送一条测试消息。
    pub async fn test_channel(&self, typ: &str) -> anyhow::Result<()> {
        let typ = typ.trim().to_lowercase();
        if !channels::is_supported_channel(&typ) {
            return Err(anyhow!("不支持的通知渠道：{typ}"));
        }
        let ch = {
            let inner = self.inner.lock();
            match inner.channels.get(&typ) {
                Some(c) => c.clone(),
                None => return Err(anyhow!("{}：请先保存渠道配置", channels::channel_name(&typ))),
            }
        };
        if ch.config.as_ref().map(|c| c.is_empty()).unwrap_or(true) {
            return Err(anyhow!("{}：请先保存渠道配置", channels::channel_name(&typ)));
        }
        let mut ch = ch;
        ch.enabled = true;
        let norm = channels::normalize_channel(ch)?;

        let now = chrono::Utc::now();
        let item = Notification {
            id: format!("test-{}", now.timestamp_millis()),
            time: now.timestamp(),
            level: LEVEL_INFO.to_string(),
            category: CATEGORY_SYSTEM.to_string(),
            event: Some("notify.test".to_string()),
            params: None,
            title: "SeedArk 测试通知".to_string(),
            message: "这是一条测试通知，用于验证推送渠道是否配置正确。".to_string(),
            read: false,
            dedupe_key: String::new(),
            dedupe_window: 0,
        };

        match self.send_channel(norm.clone(), item).await {
            Ok(()) => {
                self.record_channel_result(&norm.typ, Ok(()));
                Ok(())
            }
            Err(err) => {
                self.record_channel_result(&norm.typ, Err(err.to_string()));
                Err(err)
            }
        }
    }

    // ------------------------------------------------------------------
    // 投递与状态记录（内部）
    // ------------------------------------------------------------------

    async fn deliver_one(&self, ch: Channel, n: Notification) {
        let result = self.send_channel(ch.clone(), n).await;
        match &result {
            Ok(()) => self.record_channel_result(&ch.typ, Ok(())),
            Err(err) => {
                tracing::warn!("通知：推送失败，channel={} err={err}", ch.typ);
                self.record_channel_result(&ch.typ, Err(err.to_string()));
            }
        }
    }

    fn record_channel_result(&self, typ: &str, err: Result<(), String>) {
        let mut inner = self.inner.lock();
        if inner.states.is_empty() {
            inner.states = HashMap::new();
        }
        let st = inner.states.entry(typ.to_string()).or_default();
        match err {
            Ok(()) => {
                st.last_delivered_at = chrono::Utc::now().timestamp();
                st.last_error = String::new();
            }
            Err(msg) => {
                st.last_error = msg;
            }
        }
    }

    async fn send_channel(&self, ch: Channel, n: Notification) -> anyhow::Result<()> {
        match ch.typ.as_str() {
            ChannelWebhook => self.send_webhook(ch.config(), n).await,
            ChannelTelegram => self.send_telegram(ch.config(), n).await,
            ChannelFeishu => self.send_feishu(ch.config(), n).await,
            ChannelWeChat => self.send_wechat(ch.config(), n).await,
            ChannelWeChatClawBot => self.send_wechat_clawbot(ch.config(), n).await,
            ChannelQQBot => self.send_qq_bot(ch.config(), n).await,
            ChannelDingTalk => self.send_dingtalk(ch.config(), n).await,
            ChannelSlack => self.send_slack(ch.config(), n).await,
            ChannelDiscord => self.send_discord(ch.config(), n).await,
            ChannelSynologyChat => self.send_synology_chat(ch.config(), n).await,
            ChannelVoceChat => self.send_voce_chat(ch.config(), n).await,
            other => Err(anyhow!("不支持的推送渠道：{other}")),
        }
    }

    // ------------------------------------------------------------------
    // HTTP 基础工具
    // ------------------------------------------------------------------

    fn http_client(&self) -> reqwest::Client {
        (*self.http).clone()
    }

    fn client_with_proxy(&self, proxy: &str) -> anyhow::Result<reqwest::Client> {
        let proxy = proxy.trim();
        if proxy.is_empty() {
            return Ok(self.http_client());
        }
        let pu = url::Url::parse(proxy).map_err(|_| {
            anyhow!("代理地址必须是有效的 http/https/socks5 URL")
        })?;
        match pu.scheme() {
            "http" | "https" | "socks5" | "socks5h" => {}
            _ => return Err(anyhow!("代理地址必须是有效的 http/https/socks5 URL")),
        }
        // 命中缓存直接复用客户端及其连接池；未命中再构建并放回缓存。
        if let Some(client) = self.proxy_clients.lock().get(proxy).cloned() {
            return Ok(client);
        }
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(8))
            .proxy(
                reqwest::Proxy::all(proxy)
                    .map_err(|_| anyhow!("代理地址必须是有效的 http/https/socks5 URL"))?,
            )
            .build()
            .context("构建代理 HTTP 客户端失败")?;
        self.proxy_clients
            .lock()
            .insert(proxy.to_string(), client.clone());
        Ok(client)
    }

    async fn get_json(
        &self,
        client: Option<&reqwest::Client>,
        endpoint: &str,
        headers: &HashMap<String, String>,
    ) -> anyhow::Result<(Vec<u8>, u16)> {
        self.do_request(client, Method::GET, endpoint, headers, "", &[])
            .await
    }

    async fn post_json(
        &self,
        client: Option<&reqwest::Client>,
        endpoint: &str,
        headers: &HashMap<String, String>,
        payload: &serde_json::Value,
    ) -> anyhow::Result<(Vec<u8>, u16)> {
        let body = serde_json::to_vec(payload)?;
        self.post_raw(
            client,
            endpoint,
            headers,
            "application/json; charset=utf-8",
            &body,
        )
        .await
    }

    async fn post_raw(
        &self,
        client: Option<&reqwest::Client>,
        endpoint: &str,
        headers: &HashMap<String, String>,
        content_type: &str,
        body: &[u8],
    ) -> anyhow::Result<(Vec<u8>, u16)> {
        self.do_request(client, Method::POST, endpoint, headers, content_type, body)
            .await
    }

    /// 与 [`Self::post_json`] 相同，但非 2xx 不转成错误，保留状态码供调用方分类
    /// （登录态失效 / 5xx 可重试 / 请求被拒）。
    pub(crate) async fn post_json_status(
        &self,
        endpoint: &str,
        headers: &HashMap<String, String>,
        payload: &serde_json::Value,
    ) -> anyhow::Result<(Vec<u8>, u16)> {
        let body = serde_json::to_vec(payload)?;
        // 发送超时与 Go clawBotSendTimeout 对齐（默认客户端 8s 偏短）。
        let client = reqwest::Client::builder()
            .timeout(crate::notify::clawbot::CLAW_BOT_SEND_TIMEOUT)
            .build()
            .unwrap_or_else(|_| self.http_client());
        let mut req = client.post(endpoint);
        req = req.header(reqwest::header::CONTENT_TYPE, "application/json; charset=utf-8");
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        req = req.header(reqwest::header::USER_AGENT, channels::NOTIFY_USER_AGENT);
        let resp = req
            .body(body)
            .send()
            .await
            .map_err(|e| anyhow!("请求失败：{e}"))?;
        let status = resp.status().as_u16();
        let raw = resp
            .bytes()
            .await
            .map_err(|e| anyhow!("读取响应失败：{e}"))?;
        Ok((raw.into_iter().take(16 << 10).collect(), status))
    }

    async fn do_request(
        &self,
        client: Option<&reqwest::Client>,
        method: Method,
        endpoint: &str,
        headers: &HashMap<String, String>,
        content_type: &str,
        body: &[u8],
    ) -> anyhow::Result<(Vec<u8>, u16)> {
        let client = match client {
            Some(c) => c.clone(),
            None => self.http_client(),
        };
        let mut req = client.request(method, endpoint);
        if !content_type.is_empty() {
            req = req.header(reqwest::header::CONTENT_TYPE, content_type);
        }
        req = req.header(reqwest::header::USER_AGENT, channels::NOTIFY_USER_AGENT);
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        if !body.is_empty() {
            req = req.body(body.to_vec());
        }
        let resp = req.send().await.map_err(|e| anyhow!("请求失败：{e}"))?;
        let status = resp.status().as_u16();
        let raw = resp
            .bytes()
            .await
            .map_err(|e| anyhow!("读取响应失败：{e}"))?;
        let raw = raw.into_iter().take(16 << 10).collect::<Vec<u8>>();
        if !(200..300).contains(&status) {
            return Err(response_error(&raw, status));
        }
        Ok((raw, status))
    }
}

// ---------------------------------------------------------------------------
// 内部：Inner 辅助方法
// ---------------------------------------------------------------------------

impl Inner {
    fn prune_dedupe(&mut self, now: i64) {
        self.dedupe.retain(|_, ts| now - *ts <= 24 * 3600);
    }

    fn new_id(&mut self) -> String {
        let mut buf = [0u8; 6];
        rand::thread_rng().fill_bytes(&mut buf);
        format!(
            "{}-{}",
            chrono::Utc::now().timestamp_millis(),
            hex::encode(buf)
        )
    }

    fn enabled_channels(&self) -> Vec<Channel> {
        let mut out = Vec::with_capacity(self.channels.len());
        for typ in channels::CHANNEL_ORDER {
            if let Some(ch) = self.channels.get(typ) {
                if ch.enabled {
                    out.push(ch.clone());
                }
            }
        }
        out
    }

    fn persist(&self, path: &str) {
        if path.is_empty() {
            return;
        }
        let channels: Vec<Channel> = {
            let mut out = Vec::with_capacity(self.channels.len());
            for typ in channels::CHANNEL_ORDER {
                if let Some(ch) = self.channels.get(typ) {
                    out.push(ch.clone());
                }
            }
            out
        };
        let persisted = Persisted {
            items: self.items.clone(),
            channels: Some(channels),
            webhook: None,
        };
        let data = match serde_json::to_vec(&persisted) {
            Ok(d) => d,
            Err(err) => {
                tracing::warn!("通知：序列化通知存储失败：{err}");
                return;
            }
        };
        atomic_write_file(path, &data, "notifications");
    }
}

/// 原子写入：同目录临时文件 → 0600 权限 → 重命名覆盖。
pub(crate) fn atomic_write_file(path: &str, data: &[u8], prefix: &str) {
    let dir = match std::path::Path::new(path).parent() {
        Some(d) => d,
        None => return,
    };
    if std::fs::create_dir_all(dir).is_err() {
        tracing::warn!("通知：创建数据目录失败");
        return;
    }
    let tmp_name = dir.join(format!(
        "{prefix}-{}-{}.tmp",
        std::process::id(),
        clawbot::random_hex(6)
    ));
    if std::fs::write(&tmp_name, data).is_err() {
        tracing::warn!("通知：写入通知存储失败");
        let _ = std::fs::remove_file(&tmp_name);
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            &tmp_name,
            std::fs::Permissions::from_mode(0o600),
        );
    }
    if std::fs::rename(&tmp_name, path).is_err() {
        tracing::warn!("通知：写入通知存储失败");
        let _ = std::fs::remove_file(&tmp_name);
    }
}

// ---------------------------------------------------------------------------
// 响应错误解析
// ---------------------------------------------------------------------------

fn response_error(raw: &[u8], status: u16) -> anyhow::Error {
    if let Ok(obj) = serde_json::from_slice::<serde_json::Value>(raw) {
        for key in ["description", "errmsg", "msg", "message", "error"] {
            if let Some(msg) = obj.get(key).and_then(|v| v.as_str()) {
                if !msg.trim().is_empty() {
                    return anyhow!("HTTP {status}：{}", msg.trim());
                }
            }
        }
    }
    let msg = String::from_utf8_lossy(raw).trim().to_string();
    if msg.is_empty() {
        return anyhow!("HTTP {status}");
    }
    anyhow!("HTTP {status}：{}", channels::truncate_runes(&msg, 160))
}

/// 解析 errcode/errmsg 形式的业务错误响应。
pub(crate) fn check_err_code(raw: &[u8]) -> anyhow::Result<()> {
    #[derive(Deserialize)]
    struct ErrResp {
        #[serde(rename = "errcode", default)]
        err_code: i64,
        #[serde(rename = "errmsg", default)]
        err_msg: String,
    }
    if let Ok(res) = serde_json::from_slice::<ErrResp>(raw) {
        if res.err_code != 0 {
            if !res.err_msg.is_empty() {
                return Err(anyhow!("返回错误 {}：{}", res.err_code, res.err_msg));
            }
            return Err(anyhow!("返回错误 {}", res.err_code));
        }
    }
    Ok(())
}

/// 写入带缩进的鉴权状态 JSON（qq/feishu/dingtalk 共用）。
pub(crate) fn write_state_json(path: &str, value: &impl Serialize) {
    if path.trim().is_empty() {
        return;
    }
    let data = match serde_json::to_vec_pretty(value) {
        Ok(d) => d,
        Err(_) => return,
    };
    atomic_write_file(path, &data, ".auth");
}
