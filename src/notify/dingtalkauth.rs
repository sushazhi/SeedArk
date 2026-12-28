//! 钉钉开放平台扫码注册：device_code 轮询、应用机器人凭据落盘。

use std::collections::HashMap;

use anyhow::anyhow;
use serde::{Deserialize, Serialize};

use super::*;

pub const DEFAULT_DINGTALK_AUTH_BASE: &str = "https://oapi.dingtalk.com";
pub const DEFAULT_DINGTALK_API_BASE: &str = "https://api.dingtalk.com";
const DINGTALK_REGISTRATION_SOURCE: &str = "DING_DWS_CLAW";
const DINGTALK_AUTH_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
const DINGTALK_DEFAULT_POLL_INTERVAL: i64 = 5;
const DINGTALK_DEFAULT_EXPIRES_IN: i64 = 7200;
const DINGTALK_QRCODE_STATUS_WAITING: &str = "waiting";
const DINGTALK_QRCODE_STATUS_EXPIRED: &str = "expired";
const DINGTALK_QRCODE_STATUS_FAILED: &str = "failed";

/// 钉钉扫码注册任务的持久化状态。
#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub(crate) struct DingTalkAuthState {
    #[serde(rename = "deviceCode", skip_serializing_if = "Option::is_none")]
    device_code: Option<String>,
    #[serde(rename = "qrcodeUrl", skip_serializing_if = "Option::is_none")]
    qrcode_url: Option<String>,
    #[serde(rename = "qrcodeStatus", skip_serializing_if = "Option::is_none")]
    qrcode_status: Option<String>,
    #[serde(rename = "qrcodeUpdatedAt", skip_serializing_if = "Option::is_none")]
    qrcode_updated_at: Option<i64>,
    #[serde(rename = "expiresAt", skip_serializing_if = "Option::is_none")]
    expires_at: Option<i64>,
    #[serde(rename = "intervalSeconds", skip_serializing_if = "Option::is_none")]
    interval_seconds: Option<i64>,
    #[serde(rename = "nextPollAt", skip_serializing_if = "Option::is_none")]
    next_poll_at: Option<i64>,
    #[serde(rename = "managed", skip_serializing_if = "Option::is_none")]
    pub(crate) managed: Option<bool>,
}

/// 钉钉扫码绑定状态（不返回 Client Secret）。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct DingTalkAuthStatus {
    #[serde(rename = "connected")]
    pub connected: bool,
    #[serde(rename = "clientId", skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(rename = "userId", skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(rename = "openConversationId", skip_serializing_if = "Option::is_none")]
    pub open_conversation_id: Option<String>,
    #[serde(rename = "qrcodeUrl", skip_serializing_if = "Option::is_none")]
    pub qrcode_url: Option<String>,
    #[serde(rename = "qrcodeStatus", skip_serializing_if = "Option::is_none")]
    pub qrcode_status: Option<String>,
    #[serde(rename = "qrcodeUpdatedAt", skip_serializing_if = "Option::is_none")]
    pub qrcode_updated_at: Option<i64>,
    #[serde(rename = "message", skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct DingTalkAuthResponse {
    #[serde(default)]
    errcode: i64,
    #[serde(default)]
    errmsg: String,
    #[serde(default)]
    nonce: String,
    #[serde(default)]
    device_code: String,
    #[serde(default)]
    verification_uri_complete: String,
    #[serde(default)]
    expires_in: i64,
    #[serde(default)]
    interval: i64,
    #[serde(default)]
    status: String,
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    client_secret: String,
    #[serde(default)]
    fail_reason: String,
}

impl Service {
    pub(crate) fn load_dingtalk_auth_state(&self) {
        let state = self.dingtalk.lock();
        if self.dingtalk_path.is_empty() {
            return;
        }
        let data = match std::fs::read(&self.dingtalk_path) {
            Ok(d) => d,
            Err(_) => return,
        };
        if let Ok(st) = serde_json::from_slice::<DingTalkAuthState>(&data) {
            drop(state);
            *self.dingtalk.lock() = st;
        }
    }

    /// 写盘（调用方持有 `dt` 锁时直接传引用，避免重复加锁死锁）。
    fn write_dingtalk_auth_state(&self, dt: &DingTalkAuthState) {
        write_state_json(&self.dingtalk_path, dt);
    }

    fn dingtalk_config(&self) -> HashMap<String, String> {
        let inner = self.inner.lock();
        inner
            .channels
            .get(ChannelDingTalk)
            .map(|c| c.config())
            .unwrap_or_default()
    }

    fn save_dingtalk_login(&self, client_id: &str, client_secret: &str) {
        let mut inner = self.inner.lock();
        let ch = inner
            .channels
            .entry(ChannelDingTalk.to_string())
            .or_insert(Channel {
                typ: ChannelDingTalk.to_string(),
                enabled: false,
                config: Some(HashMap::new()),
                categories: None,
                min_level: None,
            });
        if ch.config.is_none() {
            ch.config = Some(HashMap::new());
        }
        if let Some(cfg) = ch.config.as_mut() {
            cfg.insert("clientId".to_string(), client_id.to_string());
            cfg.insert("clientSecret".to_string(), client_secret.to_string());
        }
        inner.persist(&self.path);
    }

    fn clear_dingtalk_credentials(&self) {
        let mut inner = self.inner.lock();
        let Some(ch) = inner.channels.get_mut(ChannelDingTalk) else {
            return;
        };
        if let Some(cfg) = ch.config.as_mut() {
            cfg.remove("clientId");
            cfg.remove("clientSecret");
        }
        inner.persist(&self.path);
    }

    /// 调用钉钉设备注册协议生成扫码创建应用机器人二维码。
    pub async fn dingtalk_auth_refresh_qrcode(&self) -> anyhow::Result<DingTalkAuthStatus> {
        if self.dingtalk_auth_status(false).await.connected {
            return Ok(self.dingtalk_auth_status(false).await);
        }

        let init_raw = self
            .dingtalk_register(
                "/app/registration/init",
                &serde_json::json!({ "source": DINGTALK_REGISTRATION_SOURCE }),
            )
            .await?;
        let init_res: DingTalkAuthResponse =
            serde_json::from_slice(&init_raw).map_err(|e| anyhow!("解析钉钉扫码任务失败：{e}"))?;
        if init_res.errcode != 0 || init_res.nonce.trim().is_empty() {
            let msg = init_res.errmsg.trim().to_string();
            let msg = if msg.is_empty() {
                "钉钉未返回 nonce".to_string()
            } else {
                msg
            };
            return Err(anyhow!("创建钉钉扫码任务失败：{msg}"));
        }

        let begin_raw = self
            .dingtalk_register(
                "/app/registration/begin",
                &serde_json::json!({ "nonce": init_res.nonce.trim() }),
            )
            .await?;
        let begin_res: DingTalkAuthResponse =
            serde_json::from_slice(&begin_raw).map_err(|e| anyhow!("解析钉钉二维码失败：{e}"))?;
        if begin_res.errcode != 0
            || begin_res.device_code.trim().is_empty()
            || begin_res.verification_uri_complete.trim().is_empty()
        {
            let msg = begin_res.errmsg.trim().to_string();
            let msg = if msg.is_empty() {
                "钉钉未返回二维码地址".to_string()
            } else {
                msg
            };
            return Err(anyhow!("创建钉钉扫码任务失败：{msg}"));
        }

        let interval = if begin_res.interval > 0 {
            begin_res.interval
        } else {
            DINGTALK_DEFAULT_POLL_INTERVAL
        };
        let expires_in = if begin_res.expires_in > 0 {
            begin_res.expires_in
        } else {
            DINGTALK_DEFAULT_EXPIRES_IN
        };
        let now = chrono::Utc::now().timestamp();
        let managed = self.dingtalk.lock().managed.unwrap_or(false);
        {
            let mut dt = self.dingtalk.lock();
            *dt = DingTalkAuthState {
                device_code: Some(begin_res.device_code.trim().to_string()),
                qrcode_url: Some(begin_res.verification_uri_complete.trim().to_string()),
                qrcode_status: Some(DINGTALK_QRCODE_STATUS_WAITING.to_string()),
                qrcode_updated_at: Some(now),
                expires_at: Some(now + expires_in),
                interval_seconds: Some(interval),
                next_poll_at: None,
                managed: Some(managed),
            };
            self.write_dingtalk_auth_state(&dt);
        }
        Ok(self.dingtalk_auth_status(false).await)
    }

    /// 返回钉钉扫码绑定状态；`refresh_remote` 为 true 时会查询扫码结果。
    pub async fn dingtalk_auth_status(&self, refresh_remote: bool) -> DingTalkAuthStatus {
        let cfg = self.dingtalk_config();
        let mut connected = !cfg
            .get("clientId")
            .map(|v| v.trim().is_empty())
            .unwrap_or(true)
            && !cfg
                .get("clientSecret")
                .map(|v| v.trim().is_empty())
                .unwrap_or(true);
        let mut message = String::new();

        if !connected && refresh_remote {
            message = self.poll_dingtalk_registration().await;
            let cfg = self.dingtalk_config();
            connected = !cfg
                .get("clientId")
                .map(|v| v.trim().is_empty())
                .unwrap_or(true)
                && !cfg
                    .get("clientSecret")
                    .map(|v| v.trim().is_empty())
                    .unwrap_or(true);
        }

        let mut status = DingTalkAuthStatus {
            connected,
            client_id: cfg.get("clientId").cloned(),
            user_id: cfg.get("userId").cloned(),
            open_conversation_id: cfg.get("openConversationId").cloned(),
            qrcode_url: None,
            qrcode_status: None,
            qrcode_updated_at: None,
            message: if message.is_empty() { None } else { Some(message) },
        };
        let dt = self.dingtalk.lock();
        if !connected {
            status.qrcode_url = dt.qrcode_url.clone();
            status.qrcode_status = dt.qrcode_status.clone();
            status.qrcode_updated_at = dt.qrcode_updated_at;
        }
        status
    }

    /// 清除扫码绑定的钉钉应用机器人凭据。
    pub async fn dingtalk_auth_logout(&self) -> DingTalkAuthStatus {
        self.clear_dingtalk_credentials();
        {
            let mut dt = self.dingtalk.lock();
            *dt = DingTalkAuthState::default();
            self.write_dingtalk_auth_state(&dt);
        }
        self.dingtalk_auth_status(false).await
    }

    // ------------------------------------------------------------------
    // 轮询内部
    // ------------------------------------------------------------------

    async fn poll_dingtalk_registration(&self) -> String {
        let (device_code, status, expires_at, interval, next_poll_at) = {
            let dt = self.dingtalk.lock();
            (
                dt.device_code.clone().unwrap_or_default(),
                dt.qrcode_status.clone().unwrap_or_default(),
                dt.expires_at.unwrap_or(0),
                dt.interval_seconds.unwrap_or(DINGTALK_DEFAULT_POLL_INTERVAL),
                dt.next_poll_at.unwrap_or(0),
            )
        };
        if device_code.is_empty() {
            return String::new();
        }
        if status == DINGTALK_QRCODE_STATUS_EXPIRED {
            return "二维码已过期，请刷新".to_string();
        }
        if status == DINGTALK_QRCODE_STATUS_FAILED {
            return "二维码绑定失败，请刷新重试".to_string();
        }
        let now = chrono::Utc::now().timestamp();
        if expires_at > 0 && now > expires_at {
            self.mark_dingtalk_qr_status(&device_code, DINGTALK_QRCODE_STATUS_EXPIRED);
            return "二维码已过期，请刷新".to_string();
        }
        if next_poll_at > 0 && now < next_poll_at {
            return String::new();
        }
        let mut interval = if interval > 0 {
            interval
        } else {
            DINGTALK_DEFAULT_POLL_INTERVAL
        };

        let raw = match self
            .dingtalk_register(
                "/app/registration/poll",
                &serde_json::json!({ "device_code": device_code }),
            )
            .await
        {
            Ok(raw) => raw,
            Err(err) => return err.to_string(),
        };
        let res: DingTalkAuthResponse = match serde_json::from_slice(&raw) {
            Ok(r) => r,
            Err(err) => return format!("解析钉钉扫码结果失败：{err}"),
        };

        let now_after = chrono::Utc::now().timestamp();
        if interval > 0 && res.interval > 0 && res.interval != interval {
            interval = res.interval;
        }
        let schedule_next_poll = |device_code: &str, interval: i64| {
            let mut dt = self.dingtalk.lock();
            if dt.device_code.as_deref() == Some(device_code)
                && dt.qrcode_status.as_deref().unwrap_or_default() == DINGTALK_QRCODE_STATUS_WAITING
            {
                dt.qrcode_updated_at = Some(now_after);
                dt.interval_seconds = Some(interval);
                dt.next_poll_at = Some(now_after + interval);
                self.write_dingtalk_auth_state(&dt);
            }
            drop(dt);
        };

        if res.errcode != 0 {
            schedule_next_poll(&device_code, interval);
            let msg = res.errmsg.trim().to_string();
            let msg = if msg.is_empty() {
                "查询钉钉扫码结果失败".to_string()
            } else {
                msg
            };
            return msg;
        }

        match res.status.trim().to_uppercase().as_str() {
            "WAITING" | "" => {
                schedule_next_poll(&device_code, interval);
                String::new()
            }
            "SUCCESS" => {
                let client_id = res.client_id.trim().to_string();
                let client_secret = res.client_secret.trim().to_string();
                if client_id.is_empty() || client_secret.is_empty() {
                    self.mark_dingtalk_qr_status(&device_code, DINGTALK_QRCODE_STATUS_FAILED);
                    return "钉钉未返回应用凭据".to_string();
                }
                self.save_dingtalk_login(&client_id, &client_secret);
                let mut dt = self.dingtalk.lock();
                *dt = DingTalkAuthState {
                    managed: Some(true),
                    ..DingTalkAuthState::default()
                };
                self.write_dingtalk_auth_state(&dt);
                drop(dt);
                String::new()
            }
            "EXPIRED" => {
                self.mark_dingtalk_qr_status(&device_code, DINGTALK_QRCODE_STATUS_EXPIRED);
                "二维码已过期，请刷新".to_string()
            }
            "FAIL" | "FAILED" => {
                self.mark_dingtalk_qr_status(&device_code, DINGTALK_QRCODE_STATUS_FAILED);
                let msg = res.fail_reason.trim().to_string();
                if msg.is_empty() {
                    "钉钉扫码绑定失败，请刷新重试".to_string()
                } else {
                    msg
                }
            }
            _ => {
                schedule_next_poll(&device_code, interval);
                String::new()
            }
        }
    }

    fn mark_dingtalk_qr_status(&self, device_code: &str, status: &str) {
        let mut dt = self.dingtalk.lock();
        if dt.device_code.as_deref() != Some(device_code) {
            return;
        }
        dt.qrcode_status = Some(status.to_string());
        if status == DINGTALK_QRCODE_STATUS_EXPIRED {
            dt.qrcode_url = None;
        }
        dt.qrcode_updated_at = Some(chrono::Utc::now().timestamp());
        self.write_dingtalk_auth_state(&dt);
    }

    async fn dingtalk_register(
        &self,
        path: &str,
        payload: &serde_json::Value,
    ) -> anyhow::Result<Vec<u8>> {
        let client = reqwest::Client::builder()
            .timeout(DINGTALK_AUTH_REQUEST_TIMEOUT)
            .build()?;
        let base = self.dingtalk_auth_base.trim_end_matches('/');
        let base = if base.is_empty() {
            DEFAULT_DINGTALK_AUTH_BASE
        } else {
            base
        };
        let endpoint = format!("{}{}", base, path);
        let mut headers = HashMap::new();
        headers.insert("Accept".to_string(), "application/json".to_string());
        let (raw, _) = self
            .post_json(Some(&client), &endpoint, &headers, payload)
            .await?;
        if raw.is_empty() {
            return Err(anyhow!("钉钉注册接口响应为空"));
        }
        Ok(raw)
    }
}
