//! 微信 ClawBot：扫码登录状态、接收目标缓存、长轮询记录与 iLink Bot 报文发送。

use std::collections::HashMap;
use std::time::Duration;

use anyhow::anyhow;
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::channels::{render_text, single_line, truncate_runes, truncate_utf8};
use super::*;

pub const DEFAULT_CLAW_BOT_BASE: &str = "https://ilinkai.weixin.qq.com";
const CLAW_BOT_CHANNEL_VERSION: &str = "1.0.2";
const CLAW_BOT_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const CLAW_BOT_POLL_TIMEOUT: Duration = Duration::from_secs(40);
pub(crate) const CLAW_BOT_SEND_TIMEOUT: Duration = Duration::from_secs(15);
const CLAW_BOT_POLL_STOP_TIMEOUT: Duration = Duration::from_secs(2);
const CLAW_BOT_MAX_ATTEMPTS: usize = 3;
/// 超过该时长未收到用户新消息时，context_token 很可能已失效。
const CLAW_BOT_STALE_TOKEN_AGE: Duration = Duration::from_secs(6 * 3600);
/// 通知合并窗口：窗口内到达的多条通知合并成一条微信消息发送，减少并发限流与
/// 24 小时 10 条主动消息配额的消耗。
pub const DEFAULT_CLAW_BOT_BATCH_WINDOW: Duration = Duration::from_millis(800);
/// 相邻两次发送的最小间隔，避免短时间内连续下行被服务端拒绝。
pub const DEFAULT_CLAW_BOT_MIN_SEND_GAP: Duration = Duration::from_millis(1500);
/// 每次重试前的等待时长（仅针对连接失败与 5xx 等瞬时错误）。
pub const DEFAULT_CLAW_BOT_RETRY_DELAYS: [Duration; 2] =
    [Duration::from_millis(1500), Duration::from_secs(3)];

/// ClawBot 投递失败；`retryable` 标记是否值得重试。
pub(crate) struct ClawBotDeliveryError {
    pub msg: String,
    pub retryable: bool,
}

impl std::fmt::Display for ClawBotDeliveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::fmt::Debug for ClawBotDeliveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl std::error::Error for ClawBotDeliveryError {}

fn clawbot_retryable(err: &anyhow::Error) -> bool {
    err.downcast_ref::<ClawBotDeliveryError>()
        .map(|d| d.retryable)
        .unwrap_or(false)
}

/// 队列中的一条待投递通知。
pub(crate) struct ClawQueuedNotification {
    pub ch: super::Channel,
    pub n: super::Notification,
}

// ---------------------------------------------------------------------------
// 持久化状态 / 对外状态模型
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub(crate) struct ClawBotTargetState {
    #[serde(rename = "userId")]
    user_id: String,
    #[serde(rename = "username", skip_serializing_if = "Option::is_none")]
    username: Option<String>,
    #[serde(rename = "lastActive")]
    last_active: i64,
}

#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub(crate) struct ClawState {
    #[serde(rename = "qrcode", skip_serializing_if = "Option::is_none")]
    qrcode: Option<String>,
    #[serde(rename = "qrcodeUrl", skip_serializing_if = "Option::is_none")]
    qrcode_url: Option<String>,
    #[serde(rename = "qrcodeStatus", skip_serializing_if = "Option::is_none")]
    qrcode_status: Option<String>,
    #[serde(rename = "qrcodeUpdatedAt", skip_serializing_if = "Option::is_none")]
    qrcode_updated_at: Option<i64>,
    #[serde(rename = "syncBuf", skip_serializing_if = "Option::is_none")]
    sync_buf: Option<String>,
    #[serde(rename = "knownTargets", skip_serializing_if = "Option::is_none")]
    known_targets: Option<HashMap<String, ClawBotTargetState>>,
    #[serde(rename = "contextTokens", skip_serializing_if = "Option::is_none")]
    context_tokens: Option<HashMap<String, String>>,
    #[serde(rename = "contextUpdatedAt", skip_serializing_if = "Option::is_none")]
    context_updated_at: Option<HashMap<String, i64>>,
    /// 登录态相关提示（如会话过期需重新扫码），登录成功后清空。
    #[serde(rename = "message", skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

/// 微信 ClawBot 曾互动的接收用户。
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ClawBotTarget {
    #[serde(rename = "userId")]
    pub user_id: String,
    #[serde(rename = "username", skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(rename = "lastActive")]
    pub last_active: i64,
}

/// 微信 ClawBot 扫码登录与接收目标状态。
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ClawBotStatus {
    #[serde(rename = "connected")]
    pub connected: bool,
    #[serde(rename = "accountId", skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(rename = "qrcode", skip_serializing_if = "Option::is_none")]
    pub qrcode: Option<String>,
    #[serde(rename = "qrcodeUrl", skip_serializing_if = "Option::is_none")]
    pub qrcode_url: Option<String>,
    #[serde(rename = "qrcodeStatus", skip_serializing_if = "Option::is_none")]
    pub qrcode_status: Option<String>,
    #[serde(rename = "qrcodeUpdatedAt", skip_serializing_if = "Option::is_none")]
    pub qrcode_updated_at: Option<i64>,
    #[serde(rename = "knownTargets")]
    pub known_targets: Vec<ClawBotTarget>,
    #[serde(rename = "defaultTarget", skip_serializing_if = "Option::is_none")]
    pub default_target: Option<String>,
    #[serde(rename = "baseUrl")]
    pub base_url: String,
    #[serde(rename = "message", skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

struct ClawBotInbound {
    user_id: String,
    username: String,
    context_token: String,
}

struct ClawBotQRStatusResult {
    token: String,
    account_id: String,
    base_url: String,
    status: String,
    qrcode_url: String,
}

// ---------------------------------------------------------------------------
// 状态加载 / 落盘
// ---------------------------------------------------------------------------

impl Service {
    pub(crate) fn load_claw_bot_state(&self) {
        let mut claw = self.claw.lock();
        if claw.known_targets.is_none() {
            claw.known_targets = Some(HashMap::new());
        }
        if claw.context_tokens.is_none() {
            claw.context_tokens = Some(HashMap::new());
        }
        if claw.context_updated_at.is_none() {
            claw.context_updated_at = Some(HashMap::new());
        }
        if self.claw_path.is_empty() {
            return;
        }
        let data = match std::fs::read(&self.claw_path) {
            Ok(d) => d,
            Err(err) => {
                if err.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("通知：读取微信 ClawBot 状态失败：{err}");
                }
                return;
            }
        };
        match serde_json::from_slice::<ClawState>(&data) {
            Ok(mut st) => {
                if st.known_targets.is_none() {
                    st.known_targets = Some(HashMap::new());
                }
                if st.context_tokens.is_none() {
                    st.context_tokens = Some(HashMap::new());
                }
                if st.context_updated_at.is_none() {
                    st.context_updated_at = Some(HashMap::new());
                }
                *claw = st;
            }
            Err(err) => {
                tracing::warn!("通知：微信 ClawBot 状态解析失败，已重置：{err}");
            }
        }
    }

    /// 写盘（调用方持有 `self.claw` 锁时直接传引用，避免重复加锁死锁）。
    fn write_claw_bot_state(&self, claw: &ClawState) {
        if self.claw_path.is_empty() {
            return;
        }
        let data = match serde_json::to_vec(claw) {
            Ok(d) => d,
            Err(err) => {
                tracing::warn!("通知：序列化微信 ClawBot 状态失败：{err}");
                return;
            }
        };
        atomic_write_file(&self.claw_path, &data, "clawbot");
    }

    fn clawbot_config(&self) -> HashMap<String, String> {
        let inner = self.inner.lock();
        inner
            .channels
            .get(ChannelWeChatClawBot)
            .map(|c| c.config())
            .unwrap_or_default()
    }

    fn clawbot_base_url(&self, configured: &str) -> String {
        let base = configured.trim().trim_end_matches('/');
        if !base.is_empty() {
            return base.to_string();
        }
        let base = self.clawbot_base.trim().trim_end_matches('/');
        if !base.is_empty() {
            return base.to_string();
        }
        DEFAULT_CLAW_BOT_BASE.to_string()
    }

    fn save_claw_bot_login(&self, token: &str, account_id: &str, base_url: &str) {
        let mut inner = self.inner.lock();
        let ch = inner.channels.entry(ChannelWeChatClawBot.to_string()).or_insert(Channel {
            typ: ChannelWeChatClawBot.to_string(),
            enabled: false,
            config: Some(HashMap::new()),
            categories: None,
            min_level: None,
        });
        ch.typ = ChannelWeChatClawBot.to_string();
        if ch.config.is_none() {
            ch.config = Some(HashMap::new());
        }
        if let Some(cfg) = ch.config.as_mut() {
            cfg.insert("botToken".to_string(), token.to_string());
            if !account_id.is_empty() {
                cfg.insert("accountId".to_string(), account_id.to_string());
            }
            if !base_url.is_empty() {
                cfg.insert(
                    "baseUrl".to_string(),
                    base_url.trim_end_matches('/').to_string(),
                );
            }
        }
        inner.persist(&self.path);
        // 重新登录成功后清掉之前的过期提示。
        let mut claw = self.claw.lock();
        if claw.message.take().is_some() {
            self.write_claw_bot_state(&claw);
        }
    }

    /// 处理长轮询返回的登录态失效：清理凭据并记录提示，让设置页显示「未登录」并引导
    /// 重新扫码，而不是无限重试。
    fn mark_claw_bot_session_expired(&self) {
        self.clear_claw_bot_credentials();
        let mut claw = self.claw.lock();
        claw.sync_buf = None;
        claw.qrcode = None;
        claw.qrcode_url = None;
        claw.qrcode_status = None;
        claw.qrcode_updated_at = None;
        claw.context_tokens = Some(HashMap::new());
        claw.context_updated_at = Some(HashMap::new());
        claw.message = Some("微信 ClawBot 登录已过期，请重新扫码登录".to_string());
        self.write_claw_bot_state(&claw);
    }

    fn clear_claw_bot_credentials(&self) {
        let mut inner = self.inner.lock();
        let Some(ch) = inner.channels.get_mut(ChannelWeChatClawBot) else {
            return;
        };
        if let Some(cfg) = ch.config.as_mut() {
            cfg.remove("botToken");
            cfg.remove("accountId");
            cfg.remove("contextToken");
        }
        inner.persist(&self.path);
    }

    // ------------------------------------------------------------------
    // 轮询生命周期
    // ------------------------------------------------------------------

    /// 在服务启动后为已登录的微信 ClawBot 启动长轮询，持续记录给机器人发消息的
    /// 用户与 context_token，供主动通知使用。
    pub fn start_claw_bot_polling(&self) {
        if self.claw_poll_disabled {
            return;
        }
        let cfg = self.clawbot_config();
        if cfg.get("botToken").map(|v| v.trim().is_empty()).unwrap_or(true) {
            return;
        }
        let svc = self.clone();
        tokio::spawn(async move {
            svc.start_claw_bot_poller().await;
        });
    }

    /// 停止微信 ClawBot 长轮询。
    pub fn stop_claw_bot_polling(&self) {
        let svc = self.clone();
        tokio::spawn(async move {
            svc.stop_claw_bot_poller().await;
        });
    }

    pub(crate) async fn start_claw_bot_poller(&self) {
        self.stop_claw_bot_poller().await;
        let cfg = self.clawbot_config();
        if cfg.get("botToken").map(|v| v.trim().is_empty()).unwrap_or(true) {
            return;
        }
        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        let (done_tx, done_rx) = oneshot::channel::<()>();
        *self.claw_poll.lock() = Some(ClawPollHandle {
            cancel: cancel_tx,
            done: done_rx,
        });
        let svc = self.clone();
        tokio::spawn(async move {
            svc.claw_bot_poll_loop(cancel_rx, done_tx).await;
        });
    }

    pub(crate) async fn stop_claw_bot_poller(&self) {
        let handle = self.claw_poll.lock().take();
        let Some(handle) = handle else {
            return;
        };
        let _ = handle.cancel.send(());
        // 与 Go stopClawBotPoller 对齐：等待旧轮询任务退出，最多 2 秒；
        // 锁已在等待前释放，不在持锁状态下 join，避免死锁。
        let _ = tokio::time::timeout(CLAW_BOT_POLL_STOP_TIMEOUT, handle.done).await;
    }

    // ------------------------------------------------------------------
    // 串行投递队列：合并突发通知、控制发送间隔、瞬时失败重试
    // ------------------------------------------------------------------

    fn claw_batch_window(&self) -> Duration {
        if !self.claw_batch_window.is_zero() {
            self.claw_batch_window
        } else {
            DEFAULT_CLAW_BOT_BATCH_WINDOW
        }
    }

    fn claw_min_send_gap(&self) -> Duration {
        if !self.claw_min_send_gap.is_zero() {
            self.claw_min_send_gap
        } else {
            DEFAULT_CLAW_BOT_MIN_SEND_GAP
        }
    }

    fn claw_retry_delay(&self, idx: usize) -> Duration {
        let delays = &self.claw_retry_delays;
        if delays.is_empty() {
            return Duration::from_secs(1);
        }
        let idx = idx.min(delays.len() - 1);
        delays[idx]
    }

    /// 把通知放入串行投递队列，由单个后台任务合并后发送。
    pub(crate) fn enqueue_clawbot_delivery(&self, ch: super::Channel, n: super::Notification) {
        self.claw_queue.lock().push(ClawQueuedNotification { ch, n });
        let mut run = self.claw_queue_run.lock();
        if *run {
            return;
        }
        *run = true;
        drop(run);
        let svc = self.clone();
        tokio::spawn(async move {
            svc.claw_bot_delivery_loop().await;
        });
    }

    async fn claw_bot_delivery_loop(&self) {
        loop {
            // 等待合并窗口，让同一突发内的多条通知攒成一条微信消息。
            tokio::time::sleep(self.claw_batch_window()).await;
            let batch: Vec<ClawQueuedNotification> = {
                let mut queue = self.claw_queue.lock();
                let batch = std::mem::take(&mut *queue);
                if batch.is_empty() {
                    *self.claw_queue_run.lock() = false;
                    return;
                }
                batch
            };
            self.deliver_clawbot_batch(batch).await;
        }
    }

    async fn deliver_clawbot_batch(&self, batch: Vec<ClawQueuedNotification>) {
        let ch = batch[0].ch.clone();
        let items: Vec<super::Notification> = batch.into_iter().map(|b| b.n).collect();
        let n = merge_clawbot_batch(items);

        // 先取出上次发送时刻并立即释放锁，避免 parking_lot 守卫跨 await 导致 future 非 Send。
        let last_sent = self.claw_last_sent.lock().clone();
        if let Some(last) = last_sent.as_ref() {
            if let Some(wait) = self.claw_min_send_gap().checked_sub(last.elapsed()) {
                tokio::time::sleep(wait).await;
            }
        }

        let mut last_err: Option<anyhow::Error> = None;
        for attempt in 1..=CLAW_BOT_MAX_ATTEMPTS {
            let err = self.send_channel(ch.clone(), n.clone()).await;
            *self.claw_last_sent.lock() = Some(std::time::Instant::now());
            match err {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(e) => {
                    let retryable = clawbot_retryable(&e);
                    if !retryable || attempt == CLAW_BOT_MAX_ATTEMPTS {
                        last_err = Some(e);
                        break;
                    }
                    let delay = self.claw_retry_delay(attempt - 1);
                    tracing::info!(
                        "通知：微信 ClawBot 发送失败，稍后重试：attempt={attempt}, delay={delay:?}"
                    );
                    tokio::time::sleep(delay).await;
                }
            }
        }

        match last_err {
            Some(err) => {
                self.record_channel_result(&ch.typ, Err(err.to_string()));
                tracing::warn!("通知：推送失败：channel={}, err={}", ch.typ, err);
            }
            None => self.record_channel_result(&ch.typ, Ok(())),
        }
    }

    async fn claw_bot_poll_loop(
        &self,
        mut cancel: oneshot::Receiver<()>,
        done_tx: oneshot::Sender<()>,
    ) {
        let mut backoff = Duration::from_secs(1);
        loop {
            tokio::select! {
                _ = &mut cancel => break,
                _ = async {
                    let cfg = self.clawbot_config();
                    let token = cfg
                        .get("botToken")
                        .cloned()
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    if token.is_empty() {
                        return;
                    }
                    let base = self.clawbot_base_url(cfg.get("baseUrl").cloned().unwrap_or_default().as_str());
                    let sync_buf = self.claw.lock().sync_buf.clone().unwrap_or_default();
                    match self.clawbot_poll_once(&base, &token, &sync_buf).await {
                        Ok((updates, next_buf, has_next)) => {
                            backoff = Duration::from_secs(1);
                            let mut claw = self.claw.lock();
                            if has_next && claw.sync_buf.as_deref() != Some(next_buf.as_str()) {
                                claw.sync_buf = Some(next_buf);
                            }
                            let now_sec = chrono::Utc::now().timestamp();
                            for u in updates {
                                let existed = claw
                                    .known_targets
                                    .as_ref()
                                    .and_then(|m| m.get(&u.user_id))
                                    .cloned();
                                let is_new = existed.is_none();
                                let mut name = u.username;
                                if name.is_empty() {
                                    match &existed {
                                        Some(t)
                                            if !t
                                                .username
                                                .clone()
                                                .unwrap_or_default()
                                                .is_empty() =>
                                        {
                                            name = t.username.clone().unwrap_or_default();
                                        }
                                        _ => name = u.user_id.clone(),
                                    }
                                }
                                let target = ClawBotTargetState {
                                    user_id: u.user_id.clone(),
                                    username: Some(name),
                                    last_active: now_sec,
                                };
                                if let Some(map) = claw.known_targets.as_mut() {
                                    map.insert(u.user_id.clone(), target);
                                }
                                if !u.context_token.is_empty() {
                                    if let Some(map) = claw.context_tokens.as_mut() {
                                        map.insert(u.user_id.clone(), u.context_token.clone());
                                    }
                                    if let Some(map) = claw.context_updated_at.as_mut() {
                                        map.insert(u.user_id.clone(), now_sec);
                                    }
                                }
                                if is_new {
                                    tracing::info!(
                                        "通知：微信 ClawBot 记录到新的接收用户，userId={}",
                                        u.user_id
                                    );
                                }
                            }
                            self.write_claw_bot_state(&claw);
                        }
                        Err(err) => {
                            if err.downcast_ref::<ClawBotSessionExpired>().is_some() {
                                tracing::warn!("通知：微信 ClawBot 登录会话已过期，停止轮询并等待重新扫码");
                                self.mark_claw_bot_session_expired();
                                return;
                            }
                            tracing::debug!("通知：微信 ClawBot 轮询失败：{err}");
                            tokio::time::sleep(backoff).await;
                            if backoff < Duration::from_secs(10) {
                                backoff *= 2;
                            }
                        }
                    }
                } => {}
            }
        }
        let _ = done_tx.send(());
    }

    // ------------------------------------------------------------------
    // 单次轮询与报文解析
    // ------------------------------------------------------------------

    async fn clawbot_poll_once(
        &self,
        base: &str,
        token: &str,
        sync_buf: &str,
    ) -> anyhow::Result<(Vec<ClawBotInbound>, String, bool)> {
        let client = reqwest::Client::builder()
            .timeout(CLAW_BOT_POLL_TIMEOUT)
            .build()?;
        let body = serde_json::json!({
            "get_updates_buf": sync_buf,
            "base_info": { "channel_version": CLAW_BOT_CHANNEL_VERSION },
        });
        let headers = clawbot_headers(token, true);
        let (raw, status) = self
            .post_json(
                Some(&client),
                &format!("{base}/ilink/bot/getupdates"),
                &headers,
                &body,
            )
            .await
            .map_err(|e| anyhow!("{e}"))?;
        let payload = parse_json_object(&raw);
        if clawbot_is_session_expired(status, &payload) {
            return Err(anyhow::Error::new(ClawBotSessionExpired));
        }
        let canonical = payload.get("msgs").and_then(|v| v.as_array()).is_some();
        let explicit = clawbot_explicit_success(&payload);
        // 与 Go 保持一致：无显式结果时以 canonical(msgs 数组)判定；显式成功时，
        // 只要没有请求错误即视为成功（此处 post_json 返回 Ok 表示请求无错误）。
        let success = !payload.is_empty()
            && match &explicit {
                None => canonical,
                Some(ok) => *ok,
            };
        if !success {
            if status < 200 || status >= 300 {
                return Err(anyhow!(
                    "HTTP {status}：{}",
                    clawbot_err_message(&payload, &raw)
                ));
            }
            return Err(anyhow!(
                "getupdates 失败：{}",
                clawbot_err_message(&payload, &raw)
            ));
        }
        let mut updates = Vec::new();
        if let Some(msgs) = payload.get("msgs").and_then(|v| v.as_array()) {
            for one in msgs {
                let Some(item) = one.as_object() else { continue };
                let (user_id, username, context_token) = parse_clawbot_incoming(item);
                if user_id.is_empty() {
                    continue;
                }
                updates.push(ClawBotInbound {
                    user_id,
                    username,
                    context_token,
                });
            }
        }
        let mut next_buf = sync_buf.to_string();
        let mut has_next = false;
        for key in ["get_updates_buf", "sync_buf", "syncBuf"] {
            if let Some(v) = payload.get(key) {
                if !v.is_null() {
                    next_buf = scalar_string(v);
                    has_next = true;
                    break;
                }
            }
        }
        Ok((updates, next_buf, has_next))
    }

    // ------------------------------------------------------------------
    // 对外状态 / 扫码 / 登出
    // ------------------------------------------------------------------

    /// 返回扫码登录与接收目标状态；`refresh_remote` 为 true 时会查询二维码扫码结果。
    pub async fn claw_bot_status(&self, refresh_remote: bool) -> ClawBotStatus {
        self.claw_bot_status_with_options(refresh_remote, true).await
    }

    async fn claw_bot_status_with_options(
        &self,
        refresh_remote: bool,
        auto_poll: bool,
    ) -> ClawBotStatus {
        let cfg = self.clawbot_config();
        let mut base = self.clawbot_base_url(cfg.get("baseUrl").cloned().unwrap_or_default().as_str());
        let mut connected = !cfg
            .get("botToken")
            .map(|v| v.trim().is_empty())
            .unwrap_or(true);
        let mut message = String::new();

        if !connected && refresh_remote {
            let qrcode = {
                let claw = self.claw.lock();
                claw.qrcode.clone().unwrap_or_default()
            };
            if !qrcode.is_empty() {
                let fetched = self.clawbot_fetch_qr_status(&base, &qrcode).await;
                match fetched {
                    Ok(res) => {
                        {
                            let mut claw = self.claw.lock();
                            if claw.qrcode.as_deref() == Some(qrcode.as_str()) {
                                claw.qrcode_status = Some(res.status);
                                claw.qrcode_updated_at = Some(chrono::Utc::now().timestamp());
                                if !res.qrcode_url.is_empty() {
                                    claw.qrcode_url = Some(res.qrcode_url);
                                }
                                if !res.token.is_empty() {
                                    claw.qrcode = None;
                                    claw.qrcode_url = None;
                                    claw.qrcode_status = None;
                                    claw.qrcode_updated_at = Some(0);
                                    claw.sync_buf = None;
                                    claw.context_tokens = Some(HashMap::new());
                                    claw.context_updated_at = Some(HashMap::new());
                                }
                                self.write_claw_bot_state(&claw);
                            }
                        }
                        if !res.token.is_empty() {
                            self.save_claw_bot_login(&res.token, &res.account_id, &res.base_url);
                            if auto_poll && !self.claw_poll_disabled {
                                self.start_claw_bot_poller().await;
                            }
                            let cfg = self.clawbot_config();
                            connected = true;
                            base = self.clawbot_base_url(cfg.get("baseUrl").cloned().unwrap_or_default().as_str());
                            message = String::new();
                        }
                    }
                    Err(err) => message = err.to_string(),
                }
            }
        }

        let mut status = ClawBotStatus {
            connected,
            account_id: cfg.get("accountId").cloned(),
            qrcode: None,
            qrcode_url: None,
            qrcode_status: None,
            qrcode_updated_at: None,
            known_targets: Vec::new(),
            default_target: cfg.get("toUser").cloned(),
            base_url: base,
            message: if message.is_empty() { None } else { Some(message) },
        };
        let claw = self.claw.lock();
        if !connected {
            status.qrcode = claw.qrcode.clone();
            status.qrcode_url = claw.qrcode_url.clone();
            status.qrcode_status = claw.qrcode_status.clone();
            status.qrcode_updated_at = claw.qrcode_updated_at;
            if status.message.is_none() {
                status.message = claw.message.clone();
            }
        }
        let mut targets: Vec<ClawBotTarget> = claw
            .known_targets
            .as_ref()
            .map(|m| {
                m.values()
                    .map(|t| ClawBotTarget {
                        user_id: t.user_id.clone(),
                        username: t.username.clone(),
                        last_active: t.last_active,
                    })
                    .collect()
            })
            .unwrap_or_default();
        drop(claw);
        targets.sort_by(|a, b| {
            b.last_active
                .cmp(&a.last_active)
                .then_with(|| a.user_id.cmp(&b.user_id))
        });
        status.known_targets = targets;
        if status.default_target.is_none() && !status.known_targets.is_empty() {
            status.default_target = Some(status.known_targets[0].user_id.clone());
        }
        status
    }

    /// 未登录时向 iLink 申请新的登录二维码并记录到本地状态。
    pub async fn claw_bot_refresh_qrcode(&self) -> anyhow::Result<ClawBotStatus> {
        let cfg = self.clawbot_config();
        if !cfg.get("botToken").map(|v| v.trim().is_empty()).unwrap_or(true) {
            // 已登录直接返回当前状态。
            return Ok(self.claw_bot_status_with_options(false, true).await);
        }
        let base = self.clawbot_base_url(cfg.get("baseUrl").cloned().unwrap_or_default().as_str());
        let (qrcode, qr_url) = self.clawbot_fetch_qr_code(&base).await?;
        {
            let mut claw = self.claw.lock();
            claw.qrcode = Some(qrcode);
            claw.qrcode_url = Some(qr_url);
            claw.qrcode_status = Some("waiting".to_string());
            claw.qrcode_updated_at = Some(chrono::Utc::now().timestamp());
            self.write_claw_bot_state(&claw);
        }
        Ok(self.claw_bot_status_with_options(false, true).await)
    }

    /// 退出微信 ClawBot 登录并停止长轮询。
    pub async fn claw_bot_logout(&self) -> ClawBotStatus {
        self.stop_claw_bot_poller().await;
        self.clear_claw_bot_credentials();
        {
            let mut claw = self.claw.lock();
            *claw = ClawState {
                known_targets: Some(HashMap::new()),
                context_tokens: Some(HashMap::new()),
                ..ClawState::default()
            };
            self.write_claw_bot_state(&claw);
        }
        self.claw_bot_status_with_options(false, false).await
    }

    // ------------------------------------------------------------------
    // 二维码拉取
    // ------------------------------------------------------------------

    async fn clawbot_fetch_qr_code(&self, base: &str) -> anyhow::Result<(String, String)> {
        let client = reqwest::Client::builder()
            .timeout(CLAW_BOT_REQUEST_TIMEOUT)
            .build()?;
        let headers = clawbot_headers("", false);
        let (raw, _) = self
            .get_json(
                Some(&client),
                &format!("{base}/ilink/bot/get_bot_qrcode?bot_type=3"),
                &headers,
            )
            .await?;
        let payload = parse_json_object(&raw);
        if payload.is_empty() || !clawbot_payload_ok(&payload, &raw) {
            return Err(anyhow!(
                "获取微信 ClawBot 二维码失败：{}",
                clawbot_err_message(&payload, &raw)
            ));
        }
        let qrcode = find_first_string(
            &Value::Object(payload.clone()),
            &["qrcode", "qr_code", "qrcode_id", "ticket"],
        );
        let qr_url = normalize_clawbot_qrcode_url(&find_first_string(
            &Value::Object(payload.clone()),
            &[
                "qrcode_url",
                "url",
                "qrcodeUrl",
                "qr_url",
                "qrcode_img_content",
                "qrcode_img_url",
                "qr_img",
            ],
        ));
        if qrcode.is_empty() && qr_url.is_empty() {
            return Err(anyhow!("获取微信 ClawBot 二维码失败：响应缺少 qrcode"));
        }
        let qr_url = if qr_url.is_empty() {
            format!(
                "https://liteapp.weixin.qq.com/q/7GiQu1?qrcode={}&bot_type=3",
                url::form_urlencoded::byte_serialize(qrcode.as_bytes()).collect::<String>()
            )
        } else {
            qr_url
        };
        Ok((qrcode, qr_url))
    }

    async fn clawbot_fetch_qr_status(
        &self,
        base: &str,
        qrcode: &str,
    ) -> anyhow::Result<ClawBotQRStatusResult> {
        let client = reqwest::Client::builder()
            .timeout(CLAW_BOT_REQUEST_TIMEOUT)
            .build()?;
        let endpoint = format!(
            "{base}/ilink/bot/get_qrcode_status?qrcode={}",
            url::form_urlencoded::byte_serialize(qrcode.as_bytes()).collect::<String>()
        );
        let headers = clawbot_headers("", false);
        let (raw, _) = self.get_json(Some(&client), &endpoint, &headers).await?;
        let payload = parse_json_object(&raw);
        if payload.is_empty() {
            return Err(anyhow!("查询微信 ClawBot 扫码状态失败：空响应"));
        }
        let token = find_first_string(
            &Value::Object(payload.clone()),
            &["bot_token", "token", "access_token", "jwt", "auth_token"],
        );
        let account_id = find_first_string(
            &Value::Object(payload.clone()),
            &["account_id", "ilink_bot_id", "wxid", "uid", "user_id"],
        );
        let base_url = find_first_string(
            &Value::Object(payload.clone()),
            &["baseurl", "base_url"],
        );
        let status = find_first_string(
            &Value::Object(payload.clone()),
            &["status", "state", "scan_status"],
        )
        .to_lowercase();
        let qrcode_url = normalize_clawbot_qrcode_url(&find_first_string(
            &Value::Object(payload.clone()),
            &[
                "qrcode_url",
                "url",
                "qrcodeUrl",
                "qr_url",
                "qrcode_img_content",
                "qrcode_img_url",
                "qr_img",
            ],
        ));
        let status = if status.is_empty() { "waiting".to_string() } else { status };
        if token.is_empty() && !clawbot_payload_ok(&payload, &raw) {
            return Err(anyhow!(
                "查询微信 ClawBot 扫码状态失败：{}",
                clawbot_err_message(&payload, &raw)
            ));
        }
        Ok(ClawBotQRStatusResult {
            token,
            account_id,
            base_url,
            status,
            qrcode_url,
        })
    }

    // ------------------------------------------------------------------
    // 主动消息发送
    // ------------------------------------------------------------------

    /// 按 iLink Bot 协议发送标准文本消息。
    pub(crate) async fn send_wechat_clawbot(
        &self,
        cfg: HashMap<String, String>,
        n: Notification,
    ) -> anyhow::Result<()> {
        let token = cfg
            .get("botToken")
            .cloned()
            .unwrap_or_default()
            .trim()
            .to_string();
        if token.is_empty() {
            return Err(anyhow!("微信 ClawBot：请先扫码登录"));
        }
        let (target, context_token, token_updated_at) =
            self.resolve_clawbot_target_with_time(&cfg);
        if target.is_empty() {
            return Err(anyhow!(
                "微信 ClawBot：请先让管理员在微信中向机器人发送一条消息，或在配置中填写接收用户 ID"
            ));
        }
        let base = self.clawbot_base_url(cfg.get("baseUrl").cloned().unwrap_or_default().as_str());
        let text = truncate_utf8(&render_text(&n), 3000);

        let mut msg = serde_json::json!({
            // iLink 协议要求出站消息的 from_user_id 必须为空，由服务端根据 token 填充。
            "from_user_id": "",
            "to_user_id": target,
            "client_id": format!("seedark-{}", random_hex(16)),
            "message_type": 2,
            "message_state": 2,
            "item_list": [
                { "type": 1, "text_item": { "text": text } }
            ],
        });
        if !context_token.is_empty() {
            msg["context_token"] = serde_json::json!(context_token);
        }
        let body = serde_json::json!({
            "msg": msg,
            "base_info": { "channel_version": CLAW_BOT_CHANNEL_VERSION },
        });
        let endpoint = format!("{base}/ilink/bot/sendmessage");
        let headers = clawbot_headers(&token, true);

        let (raw, status) = match self.post_json_status(&endpoint, &headers, &body).await {
            Ok(v) => v,
            Err(e) => {
                // 传输层错误：超时可能已送达，不重试以免重复占用配额；连接失败可重试。
                let is_timeout = e
                    .downcast_ref::<reqwest::Error>()
                    .map(|e| e.is_timeout())
                    .unwrap_or(false);
                return Err(anyhow::Error::new(ClawBotDeliveryError {
                    msg: format!("微信 ClawBot 发送失败：{e}"),
                    retryable: !is_timeout,
                }));
            }
        };
        let payload = parse_json_object(&raw);
        if clawbot_is_session_expired(status, &payload) {
            return Err(anyhow::Error::new(ClawBotDeliveryError {
                msg: "微信 ClawBot 发送失败：登录已过期，请重新扫码登录".to_string(),
                retryable: false,
            }));
        }
        if status < 200 || status >= 300 {
            return Err(anyhow::Error::new(ClawBotDeliveryError {
                msg: format!(
                    "微信 ClawBot 发送失败：HTTP {status}：{}",
                    truncate_runes(clawbot_err_message(&payload, &raw).trim(), 160)
                ),
                retryable: status >= 500,
            }));
        }
        if !clawbot_payload_is_failure(&payload) {
            return Ok(());
        }
        let err_msg = clawbot_err_message(&payload, &raw);
        let (ret, has_ret) = clawbot_ret_code(&payload);
        let lower = err_msg.trim().to_lowercase();
        if (has_ret && ret == -2) || lower == "prepare failed" || lower.contains("rate limit") {
            return Err(anyhow::Error::new(ClawBotDeliveryError {
                msg: clawbot_limit_message(&err_msg, ret, has_ret, &context_token, token_updated_at),
                retryable: false,
            }));
        }
        if context_token.is_empty() && lower == "invalid arguments" {
            return Err(anyhow::Error::new(ClawBotDeliveryError {
                msg: format!("微信 ClawBot 发送失败：{err_msg}（缺少会话令牌，请先在微信中向机器人发送一条消息后重试）"),
                retryable: false,
            }));
        }
        Err(anyhow::Error::new(ClawBotDeliveryError {
            msg: format!("微信 ClawBot 发送失败：{err_msg}"),
            retryable: false,
        }))
    }

    fn resolve_clawbot_target_with_time(
        &self,
        cfg: &HashMap<String, String>,
    ) -> (String, String, i64) {
        let mut target = cfg
            .get("toUser")
            .cloned()
            .unwrap_or_default()
            .trim()
            .to_string();
        let claw = self.claw.lock();
        if target.is_empty() {
            let empty = HashMap::new();
            let targets = claw.known_targets.as_ref().unwrap_or(&empty);
            let mut best: Option<&ClawBotTargetState> = None;
            for t in targets.values() {
                match best {
                    None => best = Some(t),
                    Some(cur) => {
                        if t.last_active > cur.last_active
                            || (t.last_active == cur.last_active && t.user_id < cur.user_id)
                        {
                            best = Some(t);
                        }
                    }
                }
            }
            if let Some(best) = best {
                target = best.user_id.clone();
            }
        }
        let mut context_token = String::new();
        let mut token_updated_at = 0;
        if !target.is_empty() {
            for candidate in clawbot_user_candidates(&target) {
                let Some(tok) = claw
                    .context_tokens
                    .as_ref()
                    .and_then(|m| m.get(&candidate))
                else {
                    continue;
                };
                if tok.is_empty() {
                    continue;
                }
                context_token = tok.clone();
                token_updated_at = claw
                    .context_updated_at
                    .as_ref()
                    .and_then(|m| m.get(&candidate))
                    .copied()
                    .unwrap_or(0);
                break;
            }
        }
        // 轮询记录来自用户最近一次入站消息，比手动配置的旧令牌更新，优先使用。
        if context_token.is_empty() {
            context_token = cfg
                .get("contextToken")
                .cloned()
                .unwrap_or_default()
                .trim()
                .to_string();
            if !context_token.is_empty() {
                token_updated_at = 0;
            }
        }
        (target, context_token, token_updated_at)
    }
}

// ---------------------------------------------------------------------------
// 纯函数：候选用户 / 报文解析 / 状态判定
// ---------------------------------------------------------------------------

fn clawbot_user_candidates(to_user: &str) -> Vec<String> {
    let raw = to_user.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    let mut candidates = vec![raw.to_string()];
    if raw.contains('@') {
        if let Some(head) = raw.split('@').next() {
            candidates.push(head.to_string());
        }
    }
    if raw.ends_with("@im.wechat") {
        candidates.push(raw.trim_end_matches("@im.wechat").to_string());
    } else {
        candidates.push(format!("{raw}@im.wechat"));
    }
    let mut seen: HashMap<String, bool> = HashMap::new();
    let mut out: Vec<String> = Vec::new();
    for c in candidates {
        let c = c.trim().to_string();
        if c.is_empty() || seen.contains_key(&c) {
            continue;
        }
        seen.insert(c.clone(), true);
        out.push(c);
    }
    out
}

fn clawbot_headers(token: &str, auth: bool) -> HashMap<String, String> {
    let mut headers = HashMap::new();
    headers.insert("Content-Type".to_string(), "application/json".to_string());
    headers.insert("Accept".to_string(), "application/json, text/plain, */*".to_string());
    headers.insert(
        "User-Agent".to_string(),
        "SeedArk-WechatClawBot/1.0".to_string(),
    );
    if auth && !token.is_empty() {
        headers.insert("AuthorizationType".to_string(), "ilink_bot_token".to_string());
        headers.insert("Authorization".to_string(), format!("Bearer {token}"));
        headers.insert("X-WECHAT-UIN".to_string(), clawbot_wechat_uin());
    }
    headers
}

fn clawbot_wechat_uin() -> String {
    let mut buf = [0u8; 4];
    rand::thread_rng().fill_bytes(&mut buf);
    let n = u32::from_be_bytes(buf);
    base64::engine::general_purpose::STANDARD.encode(n.to_string().as_bytes())
}

pub(crate) fn random_hex(n: usize) -> String {
    let n = if n == 0 { 8 } else { n };
    let mut buf = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut buf);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = Vec::with_capacity(n * 2);
    for b in buf {
        out.push(HEX[(b >> 4) as usize]);
        out.push(HEX[(b & 0x0f) as usize]);
    }
    String::from_utf8(out).unwrap_or_default()
}

fn normalize_clawbot_qrcode_url(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    let lower = s.to_lowercase();
    if lower.starts_with("data:image/") {
        return s.to_string();
    }
    if s.starts_with("//") {
        return format!("https:{s}");
    }
    if s.len() >= 128 && is_base64_like(s) {
        return format!("data:image/png;base64,{s}");
    }
    s.to_string()
}

fn is_base64_like(s: &str) -> bool {
    s.chars().all(|r| {
        r.is_ascii_alphanumeric() || "+/=_-".contains(r)
    })
}

fn parse_json_object(raw: &[u8]) -> serde_json::Map<String, Value> {
    if raw.is_empty() {
        return serde_json::Map::new();
    }
    match serde_json::from_slice::<serde_json::Map<String, Value>>(raw) {
        Ok(obj) => obj,
        Err(_) => serde_json::Map::new(),
    }
}

fn scalar_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return i.to_string();
            }
            n.as_f64().map(|f| format!("{f}")).unwrap_or_default()
        }
        Value::Bool(b) => {
            if *b { "true".to_string() } else { "false".to_string() }
        }
        _ => String::new(),
    }
}

fn pick_string(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> String {
    for key in keys {
        if let Some(val) = obj.get(*key) {
            if !val.is_null() {
                let s = scalar_string(val);
                if !s.is_empty() {
                    return s;
                }
            }
        }
    }
    String::new()
}

fn find_first_string(data: &Value, keys: &[&str]) -> String {
    find_first_string_depth(data, keys, 5)
}

fn find_first_string_depth(data: &Value, keys: &[&str], depth: i32) -> String {
    if depth < 0 || data.is_null() {
        return String::new();
    }
    match data {
        Value::Object(map) => {
            let s = pick_string(map, keys);
            if !s.is_empty() {
                return s;
            }
            for key in ["data", "result"] {
                if let Some(child) = map.get(key) {
                    let s = find_first_string_depth(child, keys, depth - 1);
                    if !s.is_empty() {
                        return s;
                    }
                }
            }
            for (k, v) in map {
                if k == "data" || k == "result" {
                    continue;
                }
                let s = find_first_string_depth(v, keys, depth - 1);
                if !s.is_empty() {
                    return s;
                }
            }
            String::new()
        }
        Value::Array(arr) => {
            for v in arr {
                let s = find_first_string_depth(v, keys, depth - 1);
                if !s.is_empty() {
                    return s;
                }
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn parse_clawbot_incoming(item: &serde_json::Map<String, Value>) -> (String, String, String) {
    let mut message: &serde_json::Map<String, Value> = item;
    for key in ["message", "msg", "event", "payload", "data", "body"] {
        if let Some(child) = item.get(key).and_then(|v| v.as_object()) {
            message = child;
            break;
        }
    }
    let mut sender: Option<&serde_json::Map<String, Value>> = None;
    for key in ["from", "sender", "user", "from_user"] {
        if let Some(child) = message.get(key).and_then(|v| v.as_object()) {
            sender = Some(child);
            break;
        }
    }
    let (mut user_id, mut username) = (String::new(), String::new());
    if let Some(sender) = sender {
        user_id = pick_string(sender, &["user_id", "id", "wxid", "uid"]);
        username = pick_string(sender, &["name", "nickname", "username", "remark"]);
    }
    if user_id.is_empty() {
        user_id = pick_string(
            message,
            &[
                "from_user_id",
                "from_user",
                "user_id",
                "uid",
                "wxid",
                "from_uid",
                "fromUser",
                "fromUserId",
                "openid",
            ],
        );
    }
    if user_id.is_empty() {
        user_id = pick_string(
            item,
            &[
                "from_user_id",
                "from_user",
                "user_id",
                "uid",
                "wxid",
                "from_uid",
                "fromUser",
                "fromUserId",
                "openid",
            ],
        );
    }
    if username.is_empty() {
        username = pick_string(
            message,
            &["username", "nickname", "from_name", "fromNick", "sender_name"],
        );
    }
    let mut context_token = pick_string(message, &["context_token", "contextToken"]);
    if context_token.is_empty() {
        context_token = pick_string(item, &["context_token", "contextToken"]);
    }
    (
        user_id.trim().to_string(),
        username.trim().to_string(),
        context_token.trim().to_string(),
    )
}

fn clawbot_explicit_success(payload: &serde_json::Map<String, Value>) -> Option<bool> {
    if payload.is_empty() {
        return None;
    }
    for key in ["errcode", "code", "ret", "result_code", "status_code"] {
        if let Some(val) = payload.get(key) {
            if !val.is_null() {
                let s = scalar_string(val).to_lowercase();
                let ok = s == "0" || s == "ok" || s == "success" || s == "succeed";
                return Some(ok);
            }
        }
    }
    for key in ["success", "ok", "is_success"] {
        if let Some(val) = payload.get(key) {
            if !val.is_null() {
                let ok = match val {
                    Value::Bool(b) => *b,
                    _ => {
                        let s = scalar_string(val).to_lowercase();
                        s == "1" || s == "true" || s == "ok" || s == "success" || s == "succeed"
                    }
                };
                return Some(ok);
            }
        }
    }
    for key in ["status", "state"] {
        let s = pick_string(payload, &[key]).to_lowercase();
        if !s.is_empty() {
            if ["ok", "success", "succeed", "done"].contains(&s.as_str()) {
                return Some(true);
            }
            if ["failed", "fail", "error", "denied", "blocked"].contains(&s.as_str()) {
                return Some(false);
            }
        }
    }
    None
}

fn clawbot_payload_ok(payload: &serde_json::Map<String, Value>, _raw: &[u8]) -> bool {
    if payload.is_empty() {
        return false;
    }
    if let Some(explicit) = clawbot_explicit_success(payload) {
        return explicit;
    }
    let msg = pick_string(payload, &["errmsg", "error", "error_msg"]);
    let lower = msg.trim().to_lowercase();
    if !lower.is_empty() && lower != "ok" && lower != "success" && lower != "succeed" {
        return false;
    }
    true
}

fn clawbot_payload_is_failure(payload: &serde_json::Map<String, Value>) -> bool {
    if payload.is_empty() {
        return false;
    }
    if let Some(explicit) = clawbot_explicit_success(payload) {
        return !explicit;
    }
    let msg = clawbot_err_message(payload, &[]);
    let lower = msg.trim().to_lowercase();
    if !lower.is_empty()
        && lower != "ok"
        && lower != "success"
        && lower != "succeed"
        && lower != "sent"
    {
        return true;
    }
    false
}

fn clawbot_err_message(payload: &serde_json::Map<String, Value>, raw: &[u8]) -> String {
    let msg = pick_string(
        payload,
        &["errmsg", "error", "error_msg", "message", "detail", "msg"],
    );
    if !msg.is_empty() {
        return msg;
    }
    if !raw.is_empty() {
        return truncate_runes(&String::from_utf8_lossy(raw).trim(), 160);
    }
    "未知错误".to_string()
}

/// 从响应中提取数字错误码（ret/errcode/code/...），返回 `(code, 是否存在)``。
fn clawbot_ret_code(payload: &serde_json::Map<String, Value>) -> (i64, bool) {
    for key in ["ret", "errcode", "code", "result_code", "status_code"] {
        let Some(val) = payload.get(key) else { continue };
        if val.is_null() {
            continue;
        }
        let s = scalar_string(val);
        let s = s.trim();
        if s.is_empty() || s.eq_ignore_ascii_case("ok") || s.eq_ignore_ascii_case("success") {
            return (0, false);
        }
        if let Ok(n) = s.parse::<i64>() {
            return (n, true);
        }
        return (0, false);
    }
    (0, false)
}

/// HTTP 401/403 或 ret=-14、会话过期文案均视为登录态失效。
fn clawbot_is_session_expired(status: u16, payload: &serde_json::Map<String, Value>) -> bool {
    if status == 401 || status == 403 {
        return true;
    }
    let (ret, ok) = clawbot_ret_code(payload);
    if ok && ret == -14 {
        return true;
    }
    let msg = pick_string(payload, &["errmsg", "error", "error_msg", "message"])
        .to_lowercase();
    msg.contains("session expired") || msg.contains("session_expired")
}

/// ret=-2 同时表示会话令牌过期与主动消息配额/限流，按令牌年龄给出不同提示。
fn clawbot_limit_message(
    err_msg: &str,
    ret: i64,
    has_ret: bool,
    context_token: &str,
    token_updated_at: i64,
) -> String {
    let mut detail = err_msg.to_string();
    if detail.trim_start().starts_with('{') && has_ret {
        detail = format!("ret={ret}");
    }
    let stale = context_token.is_empty()
        || token_updated_at == 0
        || chrono::Utc::now().timestamp() - token_updated_at > CLAW_BOT_STALE_TOKEN_AGE.as_secs() as i64;
    if stale {
        format!("微信 ClawBot 发送失败：{detail}（会话令牌可能已过期，请在微信中向机器人发送一条消息刷新会话后再试）")
    } else {
        format!("微信 ClawBot 发送失败：{detail}（触发微信消息配额/限流：每次互动后 24 小时内最多主动发送 10 条，请稍后再试，或在微信中向机器人发送一条消息重置配额）")
    }
}

/// 会话失效错误（区别于可重试的瞬时错误）。
struct ClawBotSessionExpired;

impl std::fmt::Display for ClawBotSessionExpired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("微信 ClawBot 登录已过期")
    }
}
impl std::fmt::Debug for ClawBotSessionExpired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
impl std::error::Error for ClawBotSessionExpired {}


/// 合并同一窗口内的多条通知成一条文本消息（对齐 Go `mergeClawBotBatch`），
/// 既减少突发推送触发的限流，也节省微信 24 小时内主动消息配额。
fn merge_clawbot_batch(items: Vec<Notification>) -> Notification {
    if items.len() == 1 {
        return items.into_iter().next().unwrap();
    }
    let total = items.len();
    let mut lines: Vec<String> = Vec::with_capacity(total);
    for n in &items {
        let title = single_line(&n.title);
        let msg = single_line(&n.message);
        let mut line = title;
        if !msg.is_empty() {
            if !line.is_empty() {
                line.push_str("：");
                line.push_str(&msg);
            } else {
                line = msg;
            }
        }
        if !line.is_empty() {
            lines.push(format!("• {line}"));
        }
    }
    let mut first = items.into_iter().next().unwrap();
    first.title = format!("SeedArk 通知（{total} 条）");
    first.message = lines.join("\n");
    first
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(title: &str, message: &str) -> Notification {
        let mut n = Notification::new();
        n.title = title.into();
        n.message = message.into();
        n
    }

    #[test]
    fn merge_batch_single_passthrough() {
        let single = vec![note("下载完成", "「A」已下载完成")];
        let merged = merge_clawbot_batch(single);
        assert_eq!(merged.title, "下载完成");
        assert_eq!(merged.message, "「A」已下载完成");
    }

    #[test]
    fn merge_batch_multi_lines() {
        let items = vec![
            note("下载完成", "「A」已下载完成"),
            note("任务出错", "「B」出现错误：超时"),
        ];
        let merged = merge_clawbot_batch(items);
        assert_eq!(merged.title, "SeedArk 通知（2 条）");
        assert_eq!(
            merged.message,
            "• 下载完成：「A」已下载完成\n• 任务出错：「B」出现错误：超时"
        );
    }
}
