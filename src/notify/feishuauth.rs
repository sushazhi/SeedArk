//! 飞书/Lark 开放平台扫码注册：device_code 轮询、域名切换、凭据落盘。

use std::collections::HashMap;

use anyhow::anyhow;
use base64::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use std::io::Write;
use url::Url;

use super::*;

pub const DEFAULT_FEISHU_AUTH_BASE: &str = "https://accounts.feishu.cn";
pub const DEFAULT_FEISHU_LARK_AUTH_BASE: &str = "https://accounts.larksuite.com";
const FEISHU_REGISTRATION_ENDPOINT: &str = "/oauth/v1/app/registration";
const FEISHU_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(12);
const FEISHU_POLL_INTERVAL: i64 = 5;
const FEISHU_QRCODE_EXPIRES: i64 = 600;
const FEISHU_DOMAIN_FEISHU: &str = "feishu";
const FEISHU_DOMAIN_LARK: &str = "lark";
const FEISHU_QRCODE_STATUS_WAITING: &str = "waiting";
const FEISHU_QRCODE_STATUS_EXPIRED: &str = "expired";
const FEISHU_QRCODE_STATUS_FAILED: &str = "failed";

/// 归一化租户品牌：去首尾空白并转小写（对齐 Go `strings.ToLower(TrimSpace(...))`）。
pub(crate) fn normalize_feishu_brand(brand: &str) -> String {
    brand.trim().to_lowercase()
}

/// 归一化飞书 open_id：去首尾空白（对齐 Go `strings.TrimSpace`）。
pub(crate) fn normalize_feishu_open_id(open_id: &str) -> String {
    open_id.trim().to_string()
}

/// 飞书扫码注册任务的持久化状态。
#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub(crate) struct FeishuAuthState {
    #[serde(rename = "deviceCode", skip_serializing_if = "Option::is_none")]
    device_code: Option<String>,
    #[serde(rename = "domain", skip_serializing_if = "Option::is_none")]
    domain: Option<String>,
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

/// 飞书扫码注册状态（不返回 AppSecret）。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct FeishuAuthStatus {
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

#[derive(Debug, Default, Deserialize)]
struct FeishuRegisterResponse {
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: String,
    #[serde(default)]
    verification_uri_complete: String,
    #[serde(default)]
    device_code: String,
    #[serde(default)]
    interval: i64,
    #[serde(default)]
    expires_in: i64,
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    client_secret: String,
    #[serde(default)]
    user_info: Option<FeishuUserInfo>,
}

#[derive(Debug, Default, Deserialize)]
struct FeishuUserInfo {
    #[serde(default)]
    open_id: String,
    #[serde(default)]
    tenant_brand: String,
}

impl Service {
    pub(crate) fn load_feishu_auth_state(&self) {
        let state = self.feishu.lock();
        if self.feishu_path.is_empty() {
            return;
        }
        let data = match std::fs::read(&self.feishu_path) {
            Ok(d) => d,
            Err(_) => return,
        };
        if let Ok(st) = serde_json::from_slice::<FeishuAuthState>(&data) {
            drop(state);
            *self.feishu.lock() = st;
        }
    }

    /// 写盘（调用方持有 `feishu` 锁时直接传引用，避免重复加锁死锁）。
    fn write_feishu_auth_state(&self, feishu: &FeishuAuthState) {
        write_state_json(&self.feishu_path, feishu);
    }

    fn feishu_auth_base_url(&self, domain: &str) -> String {
        let configured = if domain == FEISHU_DOMAIN_LARK {
            self.feishu_lark_auth_base.trim_end_matches('/')
        } else {
            self.feishu_auth_base.trim_end_matches('/')
        };
        if configured.is_empty() {
            if domain == FEISHU_DOMAIN_LARK {
                DEFAULT_FEISHU_LARK_AUTH_BASE
            } else {
                DEFAULT_FEISHU_AUTH_BASE
            }
            .to_string()
        } else {
            configured.to_string()
        }
    }

    fn feishu_config(&self) -> HashMap<String, String> {
        let inner = self.inner.lock();
        inner
            .channels
            .get(ChannelFeishu)
            .map(|c| c.config())
            .unwrap_or_default()
    }

    fn feishu_managed(&self) -> bool {
        self.feishu.lock().managed.unwrap_or(false)
    }

    fn save_feishu_login(&self, app_id: &str, app_secret: &str, open_id: &str) {
        let mut inner = self.inner.lock();
        let ch = inner.channels.entry(ChannelFeishu.to_string()).or_insert(Channel {
            typ: ChannelFeishu.to_string(),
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

    fn clear_feishu_credentials(&self) {
        let mut inner = self.inner.lock();
        let Some(ch) = inner.channels.get_mut(ChannelFeishu) else {
            return;
        };
        if let Some(cfg) = ch.config.as_mut() {
            cfg.remove("appId");
            cfg.remove("appSecret");
        }
        inner.persist(&self.path);
    }

    /// 创建飞书扫码注册任务并返回二维码地址。
    pub async fn feishu_auth_refresh_qrcode(&self) -> anyhow::Result<FeishuAuthStatus> {
        if self.feishu_auth_status(false).await.connected {
            return Ok(self.feishu_auth_status(false).await);
        }
        let mut form = HashMap::new();
        form.insert("action".to_string(), "begin".to_string());
        form.insert("archetype".to_string(), "PersonalAgent".to_string());
        form.insert("auth_method".to_string(), "client_secret".to_string());
        form.insert("request_user_info".to_string(), "open_id".to_string());

        let base = self.feishu_auth_base_url(FEISHU_DOMAIN_FEISHU);
        let raw = self.feishu_register(&base, &form).await?;
        let res: FeishuRegisterResponse =
            serde_json::from_slice(&raw).map_err(|e| anyhow!("解析飞书扫码任务失败：{e}"))?;
        if !res.error.is_empty()
            || res.verification_uri_complete.is_empty()
            || res.device_code.is_empty()
        {
            let msg = if !res.error_description.is_empty() {
                res.error_description.clone()
            } else if !res.error.is_empty() {
                res.error.clone()
            } else {
                "飞书未返回二维码地址".to_string()
            };
            return Err(anyhow!("创建飞书扫码任务失败：{msg}"));
        }

        let qr_url: String = {
            let mut qr_url = Url::parse(&res.verification_uri_complete)
                .map_err(|w| anyhow!("解析飞书二维码地址失败：{w}"))?;
            let addons = encode_feishu_addons()?;
            {
                let mut query = qr_url.query_pairs_mut();
                query.append_pair("from", "sdk");
                query.append_pair("source", "node-sdk/seedark");
                query.append_pair("tp", "sdk");
                query.append_pair("name", "SeedArk 通知");
                query.append_pair("desc", "接收 SeedArk 系统事件通知");
                query.append_pair("createOnly", "true");
                query.append_pair("addons", &addons);
            }
            qr_url.to_string()
        };

        let interval = if res.interval > 0 {
            res.interval
        } else {
            FEISHU_POLL_INTERVAL
        };
        let expires_in = if res.expires_in > 0 {
            res.expires_in
        } else {
            FEISHU_QRCODE_EXPIRES
        };
        let now = chrono::Utc::now().timestamp();
        let managed = self.feishu_managed();
        {
            let mut feishu = self.feishu.lock();
            *feishu = FeishuAuthState {
                device_code: Some(res.device_code),
                domain: Some(FEISHU_DOMAIN_FEISHU.to_string()),
                qrcode_url: Some(qr_url),
                qrcode_status: Some(FEISHU_QRCODE_STATUS_WAITING.to_string()),
                qrcode_updated_at: Some(now),
                expires_at: Some(now + expires_in),
                interval_seconds: Some(interval),
                next_poll_at: None,
                managed: Some(managed),
            };
            self.write_feishu_auth_state(&feishu);
        }
        Ok(self.feishu_auth_status(false).await)
    }

    /// 返回飞书扫码注册状态；`refresh_remote` 为 true 时会轮询注册结果。
    pub async fn feishu_auth_status(&self, refresh_remote: bool) -> FeishuAuthStatus {
        let cfg = self.feishu_config();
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
            message = self.poll_feishu_registration().await;
            let cfg = self.feishu_config();
            connected = !cfg
                .get("appId")
                .map(|v| v.trim().is_empty())
                .unwrap_or(true)
                && !cfg
                    .get("appSecret")
                    .map(|v| v.trim().is_empty())
                    .unwrap_or(true);
        }

        let mut status = FeishuAuthStatus {
            connected,
            app_id: cfg.get("appId").cloned(),
            open_id: cfg.get("openId").cloned(),
            qrcode_url: None,
            qrcode_status: None,
            qrcode_updated_at: None,
            message: if message.is_empty() { None } else { Some(message) },
        };
        let feishu = self.feishu.lock();
        if !connected {
            status.qrcode_url = feishu.qrcode_url.clone();
            status.qrcode_status = feishu.qrcode_status.clone();
            status.qrcode_updated_at = feishu.qrcode_updated_at;
        }
        status
    }

    /// 清除扫码注册的飞书应用凭据。
    pub async fn feishu_auth_logout(&self) -> FeishuAuthStatus {
        self.clear_feishu_credentials();
        {
            let mut feishu = self.feishu.lock();
            *feishu = FeishuAuthState::default();
            self.write_feishu_auth_state(&feishu);
        }
        self.feishu_auth_status(false).await
    }

    // ------------------------------------------------------------------
    // 轮询内部
    // ------------------------------------------------------------------

    async fn poll_feishu_registration(&self) -> String {
        let (device_code, domain, status, expires_at, interval, next_poll_at) = {
            let feishu = self.feishu.lock();
            (
                feishu.device_code.clone().unwrap_or_default(),
                feishu.domain.clone().unwrap_or_default(),
                feishu.qrcode_status.clone().unwrap_or_default(),
                feishu.expires_at.unwrap_or(0),
                feishu.interval_seconds.unwrap_or(FEISHU_POLL_INTERVAL),
                feishu.next_poll_at.unwrap_or(0),
            )
        };
        if device_code.is_empty() {
            return String::new();
        }
        if status == FEISHU_QRCODE_STATUS_EXPIRED {
            return "二维码已过期，请刷新".to_string();
        }
        if status == FEISHU_QRCODE_STATUS_FAILED {
            return "二维码绑定失败，请刷新重试".to_string();
        }
        let now = chrono::Utc::now().timestamp();
        if expires_at > 0 && now > expires_at {
            self.mark_feishu_qr_status(&device_code, FEISHU_QRCODE_STATUS_EXPIRED);
            return "二维码已过期，请刷新".to_string();
        }
        if next_poll_at > 0 && now < next_poll_at {
            return String::new();
        }

        let mut interval = if interval > 0 {
            interval
        } else {
            FEISHU_POLL_INTERVAL
        };
        let mut domain = if domain.is_empty() {
            FEISHU_DOMAIN_FEISHU.to_string()
        } else {
            domain
        };

        for _ in 0..2 {
            let base = self.feishu_auth_base_url(&domain);
            let mut form = HashMap::new();
            form.insert("action".to_string(), "poll".to_string());
            form.insert("device_code".to_string(), device_code.clone());
            let raw = match self.feishu_register(&base, &form).await {
                Ok(raw) => raw,
                Err(err) => return err.to_string(),
            };
            let res: FeishuRegisterResponse = match serde_json::from_slice(&raw) {
                Ok(r) => r,
                Err(err) => return format!("解析飞书扫码结果失败：{err}"),
            };
            let brand = res
                .user_info
                .as_ref()
                .map(|u| normalize_feishu_brand(&u.tenant_brand))
                .unwrap_or_default();
            let open_id = res
                .user_info
                .as_ref()
                .map(|u| normalize_feishu_open_id(&u.open_id))
                .unwrap_or_default();

            if brand == FEISHU_DOMAIN_LARK && domain != FEISHU_DOMAIN_LARK {
                domain = FEISHU_DOMAIN_LARK.to_string();
                let mut feishu = self.feishu.lock();
                if feishu.device_code.as_deref() == Some(device_code.as_str()) {
                    feishu.domain = Some(domain.clone());
                    self.write_feishu_auth_state(&feishu);
                }
                drop(feishu);
                continue;
            }

            if !res.client_id.is_empty() && !res.client_secret.is_empty() {
                self.save_feishu_login(&res.client_id, &res.client_secret, &open_id);
                let mut feishu = self.feishu.lock();
                *feishu = FeishuAuthState {
                    managed: Some(true),
                    ..FeishuAuthState::default()
                };
                self.write_feishu_auth_state(&feishu);
                return String::new();
            }

            match res.error.as_str() {
                "" | "authorization_pending" | "slow_down" => {
                    if res.error == "slow_down" {
                        interval += 5;
                    }
                    let now_after = chrono::Utc::now().timestamp();
                    let mut feishu = self.feishu.lock();
                    if feishu.device_code.as_deref() == Some(device_code.as_str())
                        && feishu
                            .qrcode_status
                            .as_deref()
                            .unwrap_or_default()
                            == FEISHU_QRCODE_STATUS_WAITING
                    {
                        feishu.qrcode_updated_at = Some(now_after);
                        feishu.interval_seconds = Some(interval);
                        feishu.next_poll_at = Some(now_after + interval);
                        self.write_feishu_auth_state(&feishu);
                    }
                    return String::new();
                }
                "access_denied" => {
                    self.mark_feishu_qr_status(&device_code, FEISHU_QRCODE_STATUS_FAILED);
                    return if !res.error_description.is_empty() {
                        res.error_description
                    } else {
                        "已拒绝授权".to_string()
                    };
                }
                "expired_token" => {
                    self.mark_feishu_qr_status(&device_code, FEISHU_QRCODE_STATUS_EXPIRED);
                    return "二维码已过期，请刷新".to_string();
                }
                _ => {
                    self.mark_feishu_qr_status(&device_code, FEISHU_QRCODE_STATUS_FAILED);
                    let msg = if !res.error_description.is_empty() {
                        res.error_description
                    } else if !res.error.is_empty() {
                        res.error
                    } else {
                        "飞书扫码绑定失败".to_string()
                    };
                    return msg;
                }
            }
        }
        String::new()
    }

    fn mark_feishu_qr_status(&self, device_code: &str, status: &str) {
        let mut feishu = self.feishu.lock();
        if feishu.device_code.as_deref() != Some(device_code) {
            return;
        }
        feishu.qrcode_status = Some(status.to_string());
        if status == FEISHU_QRCODE_STATUS_EXPIRED {
            feishu.qrcode_url = None;
        }
        feishu.qrcode_updated_at = Some(chrono::Utc::now().timestamp());
        self.write_feishu_auth_state(&feishu);
    }

    async fn feishu_register(
        &self,
        base_url: &str,
        form: &HashMap<String, String>,
    ) -> anyhow::Result<Vec<u8>> {
        let client = reqwest::Client::builder()
            .timeout(FEISHU_REQUEST_TIMEOUT)
            .build()?;
        let endpoint = format!("{}{}", base_url.trim_end_matches('/'), FEISHU_REGISTRATION_ENDPOINT);
        let mut headers = HashMap::new();
        headers.insert("Accept".to_string(), "application/json".to_string());
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form.iter())
            .finish();
        let (raw, _) = self
            .post_raw(
                Some(&client),
                &endpoint,
                &headers,
                "application/x-www-form-urlencoded",
                body.as_bytes(),
            )
            .await?;
        if raw.is_empty() {
            return Err(anyhow!("飞书注册接口响应为空"));
        }
        Ok(raw)
    }
}

/// 生成飞书 addons：JSON → gzip → base64url。
pub(crate) fn encode_feishu_addons() -> anyhow::Result<String> {
    let payload = serde_json::json!({
        "preset": false,
        "scopes": {
            "tenant": ["im:message:send_as_bot"]
        }
    });
    let data = serde_json::to_vec(&payload).context("生成飞书 addons 失败")?;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&data)
        .context("gzip 压缩 addons 失败")?;
    let gz = encoder.finish().context("gzip 压缩 addons 失败")?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(gz);
    let url_safe = b64
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string();
    Ok(url_safe)
}
