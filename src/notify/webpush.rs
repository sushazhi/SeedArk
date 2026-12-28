//! Web Push（浏览器后台推送）支持：VAPID 密钥、订阅持久化与 aes128gcm 加密投递。
//!
//! 页面内轮询在应用切到后台时会被浏览器节流甚至冻结（移动端 PWA、桌面休眠标签页），
//! 只有推送服务把消息送达到 Service Worker 才能真正做到「应用在后台也能收到」。
//! 这里按 RFC 8030 / RFC 8291 / RFC 8292 实现最简推送链路：
//!   - VAPID：ES256 签名的 JWT，身份凭据首次启动生成并持久化到 webpush.json；
//!   - 订阅：同源每个浏览器/设备一条 PushSubscription，按通知级别筛选后投递；
//!   - 载荷：单条 aes128gcm 记录加密（ECDH P-256 + HKDF-SHA256 + AES-128-GCM）。

use std::net::IpAddr;

use aes_gcm::aead::AeadInPlace;
use aes_gcm::{Aes128Gcm, Key, KeyInit, Nonce};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::SigningKey;
use p256::elliptic_curve::ecdh::diffie_hellman;
use p256::{PublicKey, SecretKey};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

use super::Notification;

/// 推送在推送服务侧保留的时长（秒），设备短暂离线后上线仍能收到。
const WEB_PUSH_TTL: i64 = 86_400;
/// 单条 aes128gcm 记录声明的最大长度（RFC 8188）。
const WEB_PUSH_RECORD_SIZE: u32 = 4096;
/// 通知载荷上限（远小于单记录容量，避免分片加密）。
const WEB_PUSH_MAX_PAYLOAD: usize = 3000;
/// 单实例允许保存的浏览器订阅数上限。
const WEB_PUSH_MAX_SUBSCRIPTIONS: usize = 64;
/// VAPID JWT 有效期（规范上限 24 小时，这里取 12 小时）。
const VAPID_TOKEN_TTL: i64 = 12 * 3600;
const WEB_PUSH_VAPID_SUB: &str = "mailto:seedark@localhost";

type HmacSha256 = Hmac<Sha256>;

/// 浏览器 PushSubscription 的密钥对（与浏览器 `toJSON().keys` 字段一致）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PushKeys {
    #[serde(rename = "p256dh")]
    pub p256dh: String,
    pub auth: String,
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

/// 一个浏览器的 Web Push 订阅，随应用启动持久化。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PushSubscription {
    pub endpoint: String,
    pub keys: PushKeys,
    #[serde(rename = "minLevel", skip_serializing_if = "Option::is_none")]
    pub min_level: Option<String>,
    #[serde(rename = "userAgent", skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    #[serde(rename = "addedAt", skip_serializing_if = "is_zero_i64", default)]
    pub added_at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct WebPushState {
    #[serde(rename = "vapidPrivateKey")]
    vapid_private_key: String,
    #[serde(rename = "subscriptions", skip_serializing_if = "Option::is_none")]
    subscriptions: Option<Vec<PushSubscription>>,
}

/// 推送到 Service Worker 的通知内容；标题/正文沿用服务端兜底文本。
#[derive(Debug, Serialize)]
struct WebPushPayload<'a> {
    id: &'a str,
    title: &'a str,
    message: &'a str,
    level: &'a str,
    category: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    event: Option<&'a String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    params: Option<&'a std::collections::HashMap<String, String>>,
    time: i64,
}

/// 投递失败分类：`Gone` 表示订阅已失效（404/410），需清理本地记录；
/// `Other` 为瞬时/配置类错误，保留订阅并记日志。
pub(crate) enum PushSendError {
    Gone,
    Other(String),
}

// ---------------------------------------------------------------------------
// 解码 / 校验
// ---------------------------------------------------------------------------

fn decode_push_key(raw: &str) -> Result<Vec<u8>, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("缺少密钥".to_string());
    }
    let raw = raw.trim_end_matches('=');
    URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| "无效的推送密钥".to_string())
}

/// 仅允许回环地址使用 http 推送地址（本地测试）。
fn valid_loopback_host(host: &str) -> bool {
    host == "localhost" || host.parse::<IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(false)
}

fn validate_push_endpoint(endpoint: &str) -> Result<(), String> {
    let u = Url::parse(endpoint).map_err(|_| "推送订阅地址无效")?;
    if u.host_str().is_none() {
        return Err("推送订阅地址无效".to_string());
    }
    match u.scheme() {
        "https" => Ok(()),
        "http" => {
            if valid_loopback_host(u.host_str().unwrap_or_default()) {
                Ok(())
            } else {
                Err("推送订阅地址必须使用 HTTPS".to_string())
            }
        }
        _ => Err("推送订阅地址必须使用 HTTPS".to_string()),
    }
}

fn validate_push_keys(keys: &PushKeys) -> Result<(Vec<u8>, Vec<u8>), String> {
    let dh = decode_push_key(&keys.p256dh)?;
    if dh.len() != 65 || dh[0] != 0x04 || PublicKey::from_sec1_bytes(&dh).is_err() {
        return Err("无效的推送公钥".to_string());
    }
    let auth = decode_push_key(&keys.auth)?;
    if auth.len() != 16 {
        return Err("无效的推送认证密钥".to_string());
    }
    Ok((dh, auth))
}

// ---------------------------------------------------------------------------
// HKDF（RFC 5869，SHA-256）
// ---------------------------------------------------------------------------

fn hkdf_extract(ikm: &[u8], salt: &[u8]) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(salt).expect("HMAC 密钥长度合法");
    mac.update(ikm);
    mac.finalize().into_bytes().into()
}

fn hkdf_expand(prk: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut t: Vec<u8> = Vec::new();
    let mut counter: u8 = 1;
    while out.len() < len {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(prk).expect("HMAC 密钥长度合法");
        mac.update(&t);
        mac.update(info);
        mac.update(&[counter]);
        t = mac.finalize().into_bytes().to_vec();
        out.extend_from_slice(&t);
        counter = counter.wrapping_add(1);
    }
    out.truncate(len);
    out
}

// ---------------------------------------------------------------------------
// VAPID 密钥
// ---------------------------------------------------------------------------

fn generate_vapid_private_key() -> String {
    let secret = SecretKey::random(&mut rand::thread_rng());
    URL_SAFE_NO_PAD.encode(secret.to_bytes())
}

/// 由持久化的私钥标量还原私钥与未压缩公钥（65 字节）。
fn parse_vapid_private_key(raw: &str) -> Result<(SecretKey, Vec<u8>), String> {
    let d = decode_push_key(raw)?;
    if d.len() != 32 {
        return Err("无效的 VAPID 私钥".to_string());
    }
    let secret = SecretKey::from_slice(&d).map_err(|_| "无效的 VAPID 私钥")?;
    let pub_bytes = secret.public_key().to_sec1_bytes().to_vec();
    if pub_bytes.len() != 65 || pub_bytes[0] != 0x04 {
        return Err("无效的 VAPID 公钥".to_string());
    }
    Ok((secret, pub_bytes))
}

// ---------------------------------------------------------------------------
// 加密（RFC 8291 单条 aes128gcm 记录）
// ---------------------------------------------------------------------------

fn encrypt_web_push_payload(
    ua_public: &[u8],
    auth_secret: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    if plaintext.len() > WEB_PUSH_MAX_PAYLOAD {
        return Err(format!("推送载荷过大（{} 字节）", plaintext.len()));
    }
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    // 每条消息生成一个全新的临时 P-256 私钥（用完即弃）。
    let eph = SecretKey::random(&mut rand::thread_rng());
    encrypt_with(ua_public, auth_secret, plaintext, &salt, &eph)
}

/// 使用给定盐值与临时私钥执行加密（便于用 RFC 8291 向量校验）。
fn encrypt_with(
    ua_public: &[u8],
    auth_secret: &[u8],
    plaintext: &[u8],
    salt: &[u8],
    eph: &SecretKey,
) -> Result<Vec<u8>, String> {
    if plaintext.len() > WEB_PUSH_MAX_PAYLOAD {
        return Err(format!("推送载荷过大（{} 字节）", plaintext.len()));
    }
    if salt.len() != 16 {
        return Err("无效的加密盐值".to_string());
    }
    let ua_pub = PublicKey::from_sec1_bytes(ua_public).map_err(|_| "无效的订阅公钥")?;
    let shared = diffie_hellman(eph.to_nonzero_scalar(), ua_pub.as_affine());
    let eph_pub = eph.public_key().to_sec1_bytes().to_vec();

    let prk_key = hkdf_extract(shared.raw_secret_bytes(), auth_secret);
    // RFC 8291：info 为原始字节拼接（公钥是二进制，不能做 UTF-8 有损转换）。
    let mut info_key = b"WebPush: info\0".to_vec();
    info_key.extend_from_slice(ua_public);
    info_key.extend_from_slice(&eph_pub);
    let ikm = hkdf_expand(&prk_key, &info_key, 32);
    let prk = hkdf_extract(&ikm, salt);
    let cek = hkdf_expand(&prk, b"Content-Encoding: aes128gcm\0", 16);
    let nonce = hkdf_expand(&prk, b"Content-Encoding: nonce\0", 12);

    let cipher = Aes128Gcm::new(Key::<Aes128Gcm>::from_slice(&cek));
    let nonce = Nonce::from_slice(&nonce);
    let mut record = plaintext.to_vec();
    record.push(0x02); // 单条记录的末尾分隔符
    let tag = cipher
        .encrypt_in_place_detached(nonce, b"", &mut record)
        .map_err(|_| "推送载荷加密失败")?;
    record.extend_from_slice(&tag);

    let mut body = Vec::with_capacity(16 + 4 + 1 + eph_pub.len() + record.len());
    body.extend_from_slice(salt);
    body.extend_from_slice(&WEB_PUSH_RECORD_SIZE.to_be_bytes());
    body.push(eph_pub.len() as u8);
    body.extend_from_slice(&eph_pub);
    body.extend_from_slice(&record);
    Ok(body)
}

// ---------------------------------------------------------------------------
// Service 接入
// ---------------------------------------------------------------------------

impl super::Service {
    /// 载入（或首次生成）VAPID 密钥与历史订阅；失败时按空订阅继续运行。
    pub(crate) fn load_push_state(&self) {
        let mut state = self.push.lock();
        if !self.push_path.is_empty() {
            if let Ok(data) = std::fs::read(&self.push_path) {
                if let Ok(st) = serde_json::from_slice::<WebPushState>(&data) {
                    if parse_vapid_private_key(&st.vapid_private_key).is_ok() {
                        *state = st;
                        return;
                    }
                }
                tracing::warn!("通知：Web Push 存储解析失败，已重新生成 VAPID 密钥");
            }
        }
        let key = generate_vapid_private_key();
        *state = WebPushState {
            vapid_private_key: key,
            subscriptions: None,
        };
        drop(state);
        self.persist_push_state();
    }

    fn persist_push_state(&self) {
        if self.push_path.is_empty() {
            return;
        }
        let data = match serde_json::to_vec(&*self.push.lock()) {
            Ok(d) => d,
            Err(err) => {
                tracing::warn!("通知：序列化 Web Push 存储失败：{err}");
                return;
            }
        };
        let _ = super::atomic_write_file(&self.push_path, &data, "webpush");
    }

    /// VAPID 公钥（base64url 无填充），前端用作 `applicationServerKey`。
    pub fn web_push_public_key(&self) -> String {
        let raw = self.push.lock().vapid_private_key.clone();
        match parse_vapid_private_key(&raw) {
            Ok((_, pub_bytes)) => URL_SAFE_NO_PAD.encode(pub_bytes),
            Err(_) => String::new(),
        }
    }

    /// 保存或更新一个浏览器的 Web Push 订阅（按 endpoint 去重）。
    pub fn save_push_subscription(&self, mut sub: PushSubscription) -> Result<(), String> {
        sub.endpoint = sub.endpoint.trim().to_string();
        validate_push_endpoint(&sub.endpoint)?;
        validate_push_keys(&sub.keys)?;
        sub.keys.p256dh = sub.keys.p256dh.trim_end_matches('=').trim().to_string();
        sub.keys.auth = sub.keys.auth.trim_end_matches('=').trim().to_string();
        sub.min_level = match sub.min_level.as_deref().unwrap_or("").trim() {
            "" | super::LEVEL_INFO => None,
            super::LEVEL_WARNING | super::LEVEL_ERROR => Some(sub.min_level.unwrap()),
            _ => return Err("推送级别仅支持 info、warning 或 error".to_string()),
        };
        let ua = sub.user_agent.clone().unwrap_or_default();
        let ua = ua.trim().chars().take(256).collect::<String>();
        sub.user_agent = if ua.is_empty() { None } else { Some(ua) };

        let mut state = self.push.lock();
        let now = chrono::Utc::now().timestamp();
        let subs = state.subscriptions.get_or_insert_with(Vec::new);
        for existing in subs.iter_mut() {
            if existing.endpoint != sub.endpoint {
                continue;
            }
            // 同一浏览器重复订阅只刷新密钥、级别与 UA，保留首次订阅时间。
            if existing.added_at > 0 {
                sub.added_at = existing.added_at;
            }
            if sub.added_at == 0 {
                sub.added_at = now;
            }
            *existing = sub;
            drop(state);
            self.persist_push_state();
            return Ok(());
        }
        if subs.len() >= WEB_PUSH_MAX_SUBSCRIPTIONS {
            return Err("已保存的浏览器订阅数量已达上限，请先关闭其他设备的通知".to_string());
        }
        sub.added_at = now;
        subs.push(sub);
        drop(state);
        self.persist_push_state();
        Ok(())
    }

    /// 移除指定 endpoint 的浏览器订阅（不存在时视为成功）。
    pub fn delete_push_subscription(&self, endpoint: &str) -> Result<(), String> {
        let endpoint = endpoint.trim();
        if endpoint.is_empty() {
            return Err("缺少推送订阅地址".to_string());
        }
        let mut state = self.push.lock();
        let before = state.subscriptions.as_ref().map(|s| s.len()).unwrap_or(0);
        if let Some(subs) = state.subscriptions.as_mut() {
            subs.retain(|s| s.endpoint != endpoint);
            if subs.len() != before {
                drop(state);
                self.persist_push_state();
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn push_subscription_count(&self) -> usize {
        self.push.lock().subscriptions.as_ref().map(|s| s.len()).unwrap_or(0)
    }

    /// 返回满足通知级别筛选条件的浏览器订阅副本。
    pub(crate) fn push_targets(&self, n: &Notification) -> Vec<PushSubscription> {
        let state = self.push.lock();
        let Some(subs) = state.subscriptions.as_ref() else { return Vec::new() };
        let rank = |level: &str| match level {
            super::LEVEL_ERROR => 2,
            super::LEVEL_WARNING => 1,
            _ => 0,
        };
        subs.iter()
            .filter(|s| match s.min_level.as_deref() {
                Some(min) => rank(&n.level) >= rank(min),
                None => true,
            })
            .cloned()
            .collect()
    }

    /// 异步投递单条浏览器推送；订阅已失效（404/410）时顺手清掉本地记录。
    pub(crate) fn deliver_push(&self, sub: PushSubscription, n: Notification) {
        let svc = self.clone();
        tokio::spawn(async move {
            match svc.send_web_push(&sub, &n).await {
                Ok(()) => {}
                Err(PushSendError::Gone) => {
                    let _ = svc.delete_push_subscription(&sub.endpoint);
                }
                Err(PushSendError::Other(err)) => {
                    tracing::warn!("通知：浏览器推送投递失败：{err}");
                }
            }
        });
    }

    fn vapid_authorization(&self, endpoint: &str) -> Result<String, String> {
        let u = Url::parse(endpoint).map_err(|_| "无效的推送订阅地址")?;
        let aud = format!("{}://{}", u.scheme(), u.host_str().unwrap_or_default());
        let raw = self.push.lock().vapid_private_key.clone();
        let (secret, pub_bytes) = parse_vapid_private_key(&raw)?;

        let header = serde_json::json!({"typ": "JWT", "alg": "ES256"});
        let claims = serde_json::json!({
            "aud": aud,
            "exp": chrono::Utc::now().timestamp() + VAPID_TOKEN_TTL,
            "sub": WEB_PUSH_VAPID_SUB,
        });
        let enc = URL_SAFE_NO_PAD;
        let signing_input = format!(
            "{}.{}",
            enc.encode(serde_json::to_vec(&header).unwrap_or_default()),
            enc.encode(serde_json::to_vec(&claims).unwrap_or_default())
        );
        let digest = Sha256::digest(signing_input.as_bytes());
        let signing_key = SigningKey::from_slice(secret.to_bytes().as_slice())
            .map_err(|_| "无效的 VAPID 私钥")?;
        let signature: p256::ecdsa::Signature = signing_key.sign(digest.as_slice());
        let sig = signature.to_bytes();
        let jwt = format!("{}.{}", signing_input, enc.encode(sig));
        Ok(format!("vapid t={jwt}, k={}", enc.encode(pub_bytes)))
    }

    async fn send_web_push(
        &self,
        sub: &PushSubscription,
        n: &Notification,
    ) -> Result<(), PushSendError> {
        let (dh, auth) = validate_push_keys(&sub.keys)
            .map_err(|e| PushSendError::Other(e))?;
        let payload = WebPushPayload {
            id: &n.id,
            title: &n.title,
            message: &n.message,
            level: &n.level,
            category: &n.category,
            event: n.event.as_ref(),
            params: n.params.as_ref(),
            time: n.time,
        };
        let body = serde_json::to_vec(&payload)
            .map_err(|_| PushSendError::Other("推送载荷序列化失败".to_string()))?;
        let body = encrypt_web_push_payload(&dh, &auth, &body)
            .map_err(PushSendError::Other)?;
        let authz = self
            .vapid_authorization(&sub.endpoint)
            .map_err(PushSendError::Other)?;

        let client = self.http_client();
        let resp = client
            .post(&sub.endpoint)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .header("Content-Encoding", "aes128gcm")
            .header("TTL", WEB_PUSH_TTL.to_string())
            .header("Authorization", authz)
            .body(body)
            .send()
            .await
            .map_err(|e| PushSendError::Other(format!("请求失败：{e}")))?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::GONE {
            return Err(PushSendError::Gone);
        }
        if !status.is_success() {
            let detail = resp
                .bytes()
                .await
                .map(|b| String::from_utf8_lossy(&b).trim().to_string())
                .unwrap_or_default();
            let detail = if detail.is_empty() {
                status.to_string()
            } else {
                format!("{status}：{detail}")
            };
            return Err(PushSendError::Other(format!("推送服务返回 {detail}")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::{Service, LEVEL_ERROR, LEVEL_INFO, LEVEL_WARNING};

    #[test]
    fn hkdf_extract_expand_roundtrip() {
        let prk = hkdf_extract(b"secret", b"salt");
        let out = hkdf_expand(&prk, b"info", 32);
        assert_eq!(out.len(), 32);
    }

    #[test]
    fn rfc8291_vector_encrypts_byte_identical() {
        let enc = URL_SAFE_NO_PAD;
        let must_decode = |s: &str| -> Vec<u8> {
            enc.decode(s.replace('\n', "")).unwrap()
        };
        let ua_public = must_decode(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        );
        let auth_secret = must_decode("BTBZMqHH6r4Tts7J_aSIgg");
        let salt = must_decode("DGv6ra1nlYgDCS1FRnbzlw");
        let eph_priv = must_decode("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw");
        let eph = SecretKey::from_slice(&eph_priv).unwrap();
        let want = must_decode(&[
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27ml",
            "mlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPT",
            "pK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN",
        ].concat());
        let got = encrypt_with(
            &ua_public,
            &auth_secret,
            b"When I grow up, I want to be a watermelon",
            &salt,
            &eph,
        )
        .unwrap();
        assert_eq!(got, want);
    }

    fn sample_sub(endpoint: &str, min_level: Option<&str>) -> PushSubscription {
        PushSubscription {
            endpoint: endpoint.to_string(),
            keys: PushKeys {
                p256dh: "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"
                    .into(),
                auth: "BTBZMqHH6r4Tts7J_aSIgg".into(),
            },
            min_level: min_level.map(|s| s.to_string()),
            user_agent: None,
            added_at: 0,
        }
    }

    #[test]
    fn subscriptions_dedup_and_min_level_filter() {
        let svc = Service::new("").unwrap();
        svc.save_push_subscription(sample_sub("https://push.example.com/sw", Some("warning")))
            .unwrap();
        // 同一 endpoint 重复订阅只刷新级别/密钥，不新增记录。
        svc.save_push_subscription(sample_sub("https://push.example.com/sw", Some("error")))
            .unwrap();
        assert_eq!(svc.push_subscription_count(), 1);

        let info = Notification {
            level: LEVEL_INFO.to_string(),
            ..Default::default()
        };
        let warn = Notification {
            level: LEVEL_WARNING.to_string(),
            ..Default::default()
        };
        let err = Notification {
            level: LEVEL_ERROR.to_string(),
            ..Default::default()
        };
        // 同一 endpoint 更新为 error 后，warning 级通知不再命中，error 级仍命中。
        assert!(svc.push_targets(&info).is_empty());
        assert!(svc.push_targets(&warn).is_empty());
        assert_eq!(svc.push_targets(&err).len(), 1);

        svc.delete_push_subscription("https://push.example.com/sw").unwrap();
        assert_eq!(svc.push_subscription_count(), 0);
    }
}
