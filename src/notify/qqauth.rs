//! QQ 机器人扫码绑定：任务创建、轮询结果、AES-GCM 密钥解密与凭据持久化。

use std::collections::HashMap;

use aes_gcm::{aead::Aead, aead::KeyInit, Aes256Gcm, Key, Nonce};
use anyhow::anyhow;
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::*;

pub const DEFAULT_QQ_TOKEN_BASE: &str = "https://bots.qq.com";
pub const DEFAULT_QQ_API_BASE: &str = "https://api.sgroup.qq.com";
pub const DEFAULT_QQ_BIND_BASE: &str = "https://q.qq.com";

const QQ_BIND_STATUS_NONE: i64 = 0;
const QQ_BIND_STATUS_COMPLETED: i64 = 2;
const QQ_BIND_STATUS_EXPIRED: i64 = 3;
const QQ_QRCODE_STATUS_WAITING: &str = "waiting";
const QQ_QRCODE_STATUS_EXPIRED: &str = "expired";
const QQ_QRCODE_STATUS_CONFIRMED: &str = "confirmed";
const QQ_OPENCLAW_CONNECT_PAGE_PATH: &str = "/qqbot/openclaw/connect.html";

/// QQ 机器人扫码绑定任务的持久化状态。
#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub(crate) struct QQBotAuthState {
    #[serde(rename = "taskId", skip_serializing_if = "Option::is_none")]
    task_id: Option<String>,
    #[serde(rename = "key", skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(rename = "qrcodeUrl", skip_serializing_if = "Option::is_none")]
    qrcode_url: Option<String>,
    #[serde(rename = "qrcodeStatus", skip_serializing_if = "Option::is_none")]
    qrcode_status: Option<String>,
    #[serde(rename = "qrcodeUpdatedAt", skip_serializing_if = "Option::is_none")]
    qrcode_updated_at: Option<i64>,
    #[serde(rename = "managed", skip_serializing_if = "Option::is_none")]
    pub(crate) managed: Option<bool>,
}

/// QQ 机器人扫码绑定状态（不返回 AppSecret）。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct QQBotStatus {
    #[serde(rename = "connected")]
    pub connected: bool,
    #[serde(rename = "appId", skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(rename = "openId", skip_serializing_if = "Option::is_none")]
    pub open_id: Option<String>,
    #[serde(rename = "qrcodeUrl", skip_serializing_if = "Option::is_none")]
    pub qrcode_url: Option<String>,
    #[serde(rename = "qrcodeStatus", skip_serializing_if = "Option::is_none")]
    pub qrcode_status: Option<String>,
    #[serde(rename = "qrcodeUpdatedAt", skip_serializing_if = "Option::is_none")]
    pub qrcode_updated_at: Option<i64>,
    #[serde(rename = "message", skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl Service {
    pub(crate) fn load_qq_bot_state(&self) {
        let qq = self.qq.lock();
        if self.qq_path.is_empty() {
            return;
        }
        let data = match std::fs::read(&self.qq_path) {
            Ok(d) => d,
            Err(_) => return,
        };
        if let Ok(st) = serde_json::from_slice::<QQBotAuthState>(&data) {
            drop(qq);
            *self.qq.lock() = st;
        }
    }

    /// 写盘（调用方持有 `qq` 锁时直接传引用，避免重复加锁死锁）。
    fn write_qq_bot_state(&self, qq: &QQBotAuthState) {
        write_state_json(&self.qq_path, qq);
    }

    fn qq_bind_base_url(&self) -> String {
        let base = self.qq_bind_base.trim().trim_end_matches('/');
        if base.is_empty() {
            DEFAULT_QQ_BIND_BASE.to_string()
        } else {
            base.to_string()
        }
    }

    fn qq_bot_config(&self) -> HashMap<String, String> {
        let inner = self.inner.lock();
        inner
            .channels
            .get(ChannelQQBot)
            .map(|c| c.config())
            .unwrap_or_default()
    }

    fn save_qq_bot_login(&self, app_id: &str, app_secret: &str, open_id: &str) {
        let mut inner = self.inner.lock();
        let ch = inner.channels.entry(ChannelQQBot.to_string()).or_insert(Channel {
            typ: ChannelQQBot.to_string(),
            enabled: false,
            config: Some(HashMap::new()),
            categories: None,
            min_level: None,
        });
        if ch.config.is_none() {
            ch.config = Some(HashMap::new());
        }
        if let Some(cfg) = ch.config.as_mut() {
            cfg.insert("appId".to_string(), app_id.to_string());
            cfg.insert("appSecret".to_string(), app_secret.to_string());
            let existing = cfg.get("openId").cloned().unwrap_or_default();
            if !open_id.trim().is_empty() && existing.trim().is_empty() {
                cfg.insert("openId".to_string(), open_id.trim().to_string());
            }
        }
        inner.persist(&self.path);
    }

    fn clear_qq_bot_credentials(&self) {
        let mut inner = self.inner.lock();
        let Some(ch) = inner.channels.get_mut(ChannelQQBot) else {
            return;
        };
        if let Some(cfg) = ch.config.as_mut() {
            cfg.remove("appId");
            cfg.remove("appSecret");
        }
        inner.persist(&self.path);
    }

    /// 调用 QQ 开放平台创建扫码绑定任务并返回二维码地址。
    pub async fn qq_bot_refresh_qrcode(&self) -> anyhow::Result<QQBotStatus> {
        if self.qq_bot_status(false).await.connected {
            return Ok(self.qq_bot_status(false).await);
        }
        let mut key_bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut key_bytes);
        let key = base64::engine::general_purpose::STANDARD.encode(key_bytes);

        let base = self.qq_bind_base_url();
        let payload = serde_json::json!({ "key": key });
        let (raw, _) = self
            .post_json(
                None,
                &format!("{base}/lite/create_bind_task"),
                &HashMap::new(),
                &payload,
            )
            .await?;
        let res: Value = serde_json::from_slice(&raw)
            .map_err(|e| anyhow!("解析 QQ 扫码任务失败：{e}"))?;
        let ret_code = res.get("retcode").and_then(|v| v.as_i64()).unwrap_or(0);
        let msg = res.get("msg").and_then(|v| v.as_str()).unwrap_or_default();
        let task_id = res
            .get("data")
            .and_then(|d| d.get("task_id"))
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if ret_code != 0 || task_id.trim().is_empty() {
            let msg = if msg.trim().is_empty() {
                format!("retcode={ret_code}")
            } else {
                msg.trim().to_string()
            };
            return Err(anyhow!("创建 QQ 扫码任务失败：{msg}"));
        }

        let mut form = url::Url::parse("http://localhost")?;
        form.query_pairs_mut()
            .append_pair("task_id", task_id.trim())
            .append_pair("source", "seedark")
            .append_pair("_wv", "2");
        let qr_url = format!("{base}{QQ_OPENCLAW_CONNECT_PAGE_PATH}?{}", form.query().unwrap_or_default());

        {
            let mut qq = self.qq.lock();
            qq.task_id = Some(task_id.trim().to_string());
            qq.key = Some(key);
            qq.qrcode_url = Some(qr_url);
            qq.qrcode_status = Some(QQ_QRCODE_STATUS_WAITING.to_string());
            qq.qrcode_updated_at = Some(chrono::Utc::now().timestamp());
            self.write_qq_bot_state(&qq);
        }
        Ok(self.qq_bot_status(false).await)
    }

    /// 返回 QQ 机器人绑定状态；`refresh_remote` 为 true 时会查询扫码结果。
    pub async fn qq_bot_status(&self, refresh_remote: bool) -> QQBotStatus {
        let cfg = self.qq_bot_config();
        let mut connected = !cfg
            .get("appId")
            .map(|v| v.trim().is_empty())
            .unwrap_or(true)
            && !cfg
                .get("appSecret")
                .map(|v| v.trim().is_empty())
                .unwrap_or(true);
        let mut message = String::new();

        if !connected && refresh_remote {
            let (task_id, key, status) = {
                let qq = self.qq.lock();
                (
                    qq.task_id.clone().unwrap_or_default(),
                    qq.key.clone().unwrap_or_default(),
                    qq.qrcode_status.clone().unwrap_or_default(),
                )
            };
            if !task_id.is_empty() && status != QQ_QRCODE_STATUS_EXPIRED {
                let payload = serde_json::json!({ "task_id": task_id });
                let polled = self
                    .post_json(
                        None,
                        &format!("{}/lite/poll_bind_result", self.qq_bind_base_url()),
                        &HashMap::new(),
                        &payload,
                    )
                    .await;
                match polled {
                    Ok((raw, _)) => {
                        let res: Value = match serde_json::from_slice(&raw) {
                            Ok(v) => v,
                            Err(e) => {
                                message = format!("解析 QQ 扫码结果失败：{e}");
                                Value::Null
                            }
                        };
                        if message.is_empty() {
                            let ret_code =
                                res.get("retcode").and_then(|v| v.as_i64()).unwrap_or(0);
                            let msg = res.get("msg").and_then(|v| v.as_str()).unwrap_or_default();
                            let data = res.get("data").cloned().unwrap_or(Value::Null);
                            if ret_code != 0 {
                                message = if msg.trim().is_empty() {
                                    format!("retcode={ret_code}")
                                } else {
                                    msg.trim().to_string()
                                };
                            } else {
                                let data_status = data
                                    .get("status")
                                    .and_then(|v| v.as_i64())
                                    .unwrap_or(QQ_BIND_STATUS_NONE);
                                {
                                    let mut qq = self.qq.lock();
                                    if qq.task_id.as_deref() == Some(task_id.as_str()) {
                                        qq.qrcode_updated_at = Some(chrono::Utc::now().timestamp());
                                        match data_status {
                                            QQ_BIND_STATUS_COMPLETED => {
                                                qq.qrcode_status =
                                                    Some(QQ_QRCODE_STATUS_CONFIRMED.to_string());
                                            }
                                            QQ_BIND_STATUS_EXPIRED => {
                                                qq.qrcode_status =
                                                    Some(QQ_QRCODE_STATUS_EXPIRED.to_string());
                                                qq.qrcode_url = None;
                                            }
                                            _ => {
                                                qq.qrcode_status =
                                                    Some(QQ_QRCODE_STATUS_WAITING.to_string());
                                            }
                                        }
                                        self.write_qq_bot_state(&qq);
                                    }
                                }
                                if data_status == QQ_BIND_STATUS_COMPLETED {
                                    let app_id = parse_flexible_json_string(
                                        data.get("bot_appid").cloned().unwrap_or(Value::Null),
                                    );
                                    let encrypt_secret = data
                                        .get("bot_encrypt_secret")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or_default();
                                    let open_id = data
                                        .get("user_openid")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or_default();
                                    let mut app_secret = String::new();
                                    if !encrypt_secret.trim().is_empty() {
                                        match decrypt_qq_bot_secret(encrypt_secret, &key) {
                                            Ok(decrypted) => app_secret = decrypted,
                                            Err(derr) => {
                                                message = format!("解密 QQ 机器人密钥失败：{derr}");
                                            }
                                        }
                                    }
                                    if app_id.is_empty() || app_secret.is_empty() {
                                        if message.is_empty() {
                                            message = "QQ 扫码结果缺少机器人凭据".to_string();
                                        }
                                    } else {
                                        self.save_qq_bot_login(&app_id, &app_secret, open_id);
                                        {
                                            let mut qq = self.qq.lock();
                                            *qq = QQBotAuthState {
                                                managed: Some(true),
                                                ..QQBotAuthState::default()
                                            };
                                            self.write_qq_bot_state(&qq);
                                        }
                                        connected = true;
                                        message = String::new();
                                    }
                                }
                            }
                        }
                    }
                    Err(err) => message = err.to_string(),
                }
            } else if status == QQ_QRCODE_STATUS_EXPIRED {
                message = "二维码已过期，请刷新".to_string();
            }
        }

        let cfg = if connected { self.qq_bot_config() } else { cfg };
        let mut status = QQBotStatus {
            connected,
            app_id: cfg.get("appId").cloned(),
            open_id: cfg.get("openId").cloned(),
            qrcode_url: None,
            qrcode_status: None,
            qrcode_updated_at: None,
            message: if message.is_empty() { None } else { Some(message) },
        };
        let qq = self.qq.lock();
        if !connected {
            status.qrcode_url = qq.qrcode_url.clone();
            status.qrcode_status = qq.qrcode_status.clone();
            status.qrcode_updated_at = qq.qrcode_updated_at;
        }
        status
    }

    /// 清除扫码绑定的 QQ 机器人凭据。
    pub async fn qq_bot_logout(&self) -> QQBotStatus {
        self.clear_qq_bot_credentials();
        {
            let mut qq = self.qq.lock();
            *qq = QQBotAuthState::default();
            self.write_qq_bot_state(&qq);
        }
        self.qq_bot_status(false).await
    }
}

/// 解析可能为数字或字符串的 JSON 字段。
fn parse_flexible_json_string(raw: Value) -> String {
    let text = raw.to_string().trim().to_string();
    if text.is_empty() || text == "null" {
        return String::new();
    }
    if text.starts_with('"') {
        if let Ok(unquoted) = serde_json::from_str::<String>(&text) {
            return unquoted.trim().to_string();
        }
    }
    text.trim_matches('"').to_string()
}

/// AES-256-GCM 解密 QQ 机器人加密密钥。
///
/// 布局与 Go 一致：base64 解码后为 12 字节 nonce + 密文 + 16 字节认证标签，AAD 为空；
/// 密钥为 32 字节（base64）。标签校验失败、长度不足或密钥长度不符均按 Go 语义报错。
pub(crate) fn decrypt_qq_bot_secret(encrypted: &str, key_base64: &str) -> anyhow::Result<String> {
    let key = base64::engine::general_purpose::STANDARD
        .decode(key_base64.trim())
        .map_err(|_| anyhow!("invalid key"))?;
    if key.len() != 32 {
        return Err(anyhow!("invalid key length {}", key.len()));
    }
    let blob = base64::engine::general_purpose::STANDARD
        .decode(encrypted.trim())
        .map_err(|_| anyhow!("invalid encrypted secret"))?;
    if blob.len() < 12 + 16 {
        return Err(anyhow!("invalid encrypted secret"));
    }
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
    let nonce = Nonce::from_slice(&blob[..12]);
    let plain = cipher
        .decrypt(nonce, &blob[12..])
        .map_err(|_| anyhow!("invalid encrypted secret"))?;
    Ok(String::from_utf8_lossy(&plain).to_string())
}
