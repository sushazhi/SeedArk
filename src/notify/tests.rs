//! 可移植自 Go `internal/notify` 的关键单元测试（纯逻辑，不依赖外部 HTTP 服务）。

use super::*;
use base64::Engine;
use channels::CHANNEL_ORDER;

fn temp_dir() -> std::path::PathBuf {
    let mut p = std::env::temp_dir();
    let id = rand::random::<u64>();
    p.push(format!("seedark-notify-test-{id:x}"));
    let _ = std::fs::create_dir_all(&p);
    p
}

fn channel(typ: &str, enabled: bool, config: HashMap<String, String>) -> Channel {
    Channel {
        typ: typ.to_string(),
        enabled,
        config: Some(config),
        categories: None,
        min_level: None,
    }
}

fn status_of<'a>(settings: &'a Settings, typ: &str) -> &'a ChannelStatus {
    settings
        .channels
        .iter()
        .find(|c| c.typ == typ)
        .expect("channel status should exist")
}

#[test]
fn add_list_persistence_and_filters() {
    let dir = temp_dir();
    let svc = Service::new(dir.to_str().unwrap()).expect("New");

    let first = svc
        .add(Notification {
            level: LEVEL_INFO.to_string(),
            category: CATEGORY_SYSTEM.to_string(),
            title: "first".to_string(),
            message: "m1".to_string(),
            ..Default::default()
        })
        .unwrap();
    assert!(!first.id.is_empty());
    let second = svc
        .add(Notification {
            level: LEVEL_WARNING.to_string(),
            category: CATEGORY_POLICY.to_string(),
            title: "second".to_string(),
            message: "m2".to_string(),
            params: Some(HashMap::from([("rule".to_string(), "r1".to_string())])),
            ..Default::default()
        })
        .unwrap();

    let res = svc.list(ListQuery::default());
    assert_eq!(res.items.len(), 2);
    assert_eq!(res.unread, 2);
    assert_eq!(res.total, 2);
    // 最新在前。
    assert_eq!(res.items[0].id, second.id);
    assert_eq!(res.items[1].id, first.id);
    assert_eq!(res.items[0].params.as_ref().unwrap()["rule"], "r1");

    assert_eq!(svc.set_read(&[first.id.clone()], true), 1);
    let res = svc.list(ListQuery {
        filter: "unread".to_string(),
        ..Default::default()
    });
    assert_eq!(res.items.len(), 1);
    assert_eq!(res.items[0].id, second.id);
    assert_eq!(res.unread, 1);
    assert_eq!(res.total, 1);

    let cat = svc.list(ListQuery {
        category: CATEGORY_POLICY.to_string(),
        ..Default::default()
    });
    assert_eq!(cat.items.len(), 1);
    assert_eq!(cat.items[0].id, second.id);
    assert_eq!(cat.unread, 1);

    // 重新加载验证持久化（读状态、参数、分类）。
    let reloaded = Service::new(dir.to_str().unwrap()).expect("reload");
    let r2 = reloaded.list(ListQuery::default());
    assert_eq!(r2.items.len(), 2);
    assert_eq!(r2.unread, 1);
    assert!(r2.items[1].read);
    assert_eq!(r2.items[1].id, first.id);
}

#[test]
fn read_delete_clear() {
    let svc = Service::new("").expect("New");
    let a = svc
        .add(Notification { title: "a".to_string(), ..Default::default() })
        .unwrap();
    let b = svc
        .add(Notification { title: "b".to_string(), ..Default::default() })
        .unwrap();
    let c = svc
        .add(Notification { title: "c".to_string(), ..Default::default() })
        .unwrap();

    assert_eq!(svc.set_read(&[a.id.clone(), b.id.clone()], true), 2);
    assert_eq!(svc.set_read(&[a.id.clone()], false), 1);
    let sum = svc.summary();
    assert_eq!(sum.unread, 2);
    assert_eq!(sum.total, 3);

    assert_eq!(svc.mark_all_read(), 2);
    assert_eq!(svc.summary().unread, 0);

    svc.set_read(&[c.id.clone()], false);
    assert_eq!(svc.clear("read"), 2);
    let res = svc.list(ListQuery::default());
    assert_eq!(res.items.len(), 1);
    assert_eq!(res.items[0].id, c.id);

    assert_eq!(svc.clear("all"), 1);
    let res = svc.list(ListQuery::default());
    assert_eq!(res.items.len(), 0);
}

#[test]
fn duplicate_suppressed() {
    let svc = Service::new("").expect("New");
    let n1 = svc.add(Notification {
        title: "first".to_string(),
        dedupe_key: "k".to_string(),
        dedupe_window: 3600,
        ..Default::default()
    });
    assert!(n1.is_some());
    assert!(svc
        .add(Notification {
            title: "second".to_string(),
            dedupe_key: "k".to_string(),
            dedupe_window: 3600,
            ..Default::default()
        })
        .is_none());
    assert!(svc
        .add(Notification {
            title: "other".to_string(),
            dedupe_key: "k2".to_string(),
            dedupe_window: 3600,
            ..Default::default()
        })
        .is_some());
    // 空窗口不去重。
    assert!(svc
        .add(Notification {
            title: "no window".to_string(),
            dedupe_key: "k".to_string(),
            ..Default::default()
        })
        .is_some());
}

#[test]
fn max_items_trimmed() {
    let svc = Service::new("").expect("New");
    svc.set_max_for_test(2);
    let a = svc
        .add(Notification { title: "a".to_string(), ..Default::default() })
        .unwrap();
    let b = svc
        .add(Notification { title: "b".to_string(), ..Default::default() })
        .unwrap();
    let c = svc
        .add(Notification { title: "c".to_string(), ..Default::default() })
        .unwrap();

    let res = svc.list(ListQuery::default());
    assert_eq!(res.items.len(), 2);
    assert_eq!(res.items[0].id, c.id);
    assert_eq!(res.items[1].id, b.id);
    assert!(!svc.delete(&a.id));
}

#[test]
fn channel_validation_and_persistence() {
    let dir = temp_dir();
    let svc = Service::new(dir.to_str().unwrap()).expect("New");
    assert_eq!(svc.channels().channels.len(), CHANNEL_ORDER.len());

    assert!(svc
        .save_channels(vec![channel("unknown", true, HashMap::new())])
        .is_err());
    assert!(svc
        .save_channels(vec![channel(ChannelWebhook, true, HashMap::new())])
        .is_err());
    assert!(svc
        .save_channels(vec![channel(ChannelWebhook, false, HashMap::new())])
        .is_ok());

    for bad in ["ftp://example.com", "not a url"] {
        assert!(svc
            .save_channels(vec![channel(
                ChannelWebhook,
                true,
                HashMap::from([("url".to_string(), bad.to_string())])
            )])
            .is_err());
    }
    assert!(svc
        .save_channels(vec![channel(
            ChannelTelegram,
            true,
            HashMap::from([("botToken".to_string(), "1:abc".to_string())])
        )])
        .is_err());
    assert!(svc
        .save_channels(vec![channel(
            ChannelTelegram,
            true,
            HashMap::from([
                ("botToken".to_string(), "1:abc".to_string()),
                ("chatId".to_string(), "42".to_string()),
                ("proxy".to_string(), "ftp://127.0.0.1:21".to_string()),
            ])
        )])
        .is_err());
    assert!(svc
        .save_channels(vec![channel(
            ChannelTelegram,
            true,
            HashMap::from([
                ("botToken".to_string(), "1:abc".to_string()),
                ("chatId".to_string(), "42".to_string()),
                ("topicId".to_string(), "abc".to_string()),
            ])
        )])
        .is_err());
    assert!(svc
        .save_channels(vec![channel(
            ChannelFeishu,
            true,
            HashMap::from([
                ("appId".to_string(), "cli_1".to_string()),
                ("appSecret".to_string(), "sec".to_string()),
            ])
        )])
        .is_err());
    assert!(svc
        .save_channels(vec![channel(
            ChannelWeChat,
            true,
            HashMap::from([
                ("corpId".to_string(), "corp".to_string()),
                ("agentId".to_string(), "abc".to_string()),
                ("appSecret".to_string(), "sec".to_string()),
            ])
        )])
        .is_err());
    assert!(svc
        .save_channels(vec![channel(
            ChannelSlack,
            true,
            HashMap::from([("botToken".to_string(), "xoxb-1".to_string())])
        )])
        .is_err());
    assert!(svc
        .save_channels(vec![channel(
            ChannelVoceChat,
            true,
            HashMap::from([
                ("host".to_string(), "https://voce.example.com".to_string()),
                ("apiKey".to_string(), "k".to_string()),
                ("channelId".to_string(), "abc".to_string()),
            ])
        )])
        .is_err());

    let valid = vec![
        channel(
            ChannelWebhook,
            true,
            HashMap::from([
                ("url".to_string(), "https://example.com/hook".to_string()),
                ("secret".to_string(), " s ".to_string()),
                ("junk".to_string(), "drop-me".to_string()),
            ]),
        ),
        channel(
            ChannelTelegram,
            true,
            HashMap::from([
                ("botToken".to_string(), "123:abc".to_string()),
                ("chatId".to_string(), "42".to_string()),
                ("topicId".to_string(), "7".to_string()),
                ("apiUrl".to_string(), "https://tg.example.com/".to_string()),
                ("proxy".to_string(), "socks5://127.0.0.1:1080".to_string()),
            ]),
        ),
        channel(
            ChannelFeishu,
            true,
            HashMap::from([
                ("appId".to_string(), "cli_1".to_string()),
                ("appSecret".to_string(), "sec".to_string()),
                ("openId".to_string(), "ou_1".to_string()),
                ("baseUrl".to_string(), "https://open.feishu.cn/".to_string()),
            ]),
        ),
        channel(
            ChannelWeChat,
            true,
            HashMap::from([
                ("corpId".to_string(), "corp".to_string()),
                ("agentId".to_string(), "1000002".to_string()),
                ("appSecret".to_string(), "sec".to_string()),
                ("toUser".to_string(), "@all".to_string()),
            ]),
        ),
        channel(
            ChannelDingTalk,
            true,
            HashMap::from([
                ("webhook".to_string(), "https://oapi.dingtalk.com/robot/send?access_token=abc".to_string()),
                ("secret".to_string(), "SECx".to_string()),
            ]),
        ),
        channel(
            ChannelSlack,
            true,
            HashMap::from([
                ("botToken".to_string(), "xoxb-1".to_string()),
                ("channel".to_string(), "C123".to_string()),
            ]),
        ),
        channel(
            ChannelDiscord,
            true,
            HashMap::from([
                ("botToken".to_string(), "discord-token".to_string()),
                ("channelId".to_string(), "123456".to_string()),
            ]),
        ),
        channel(
            ChannelSynologyChat,
            true,
            HashMap::from([("webhook".to_string(), "https://nas.example.com/webapi/entry.cgi?api=SYNO.Chat.External".to_string())]),
        ),
        channel(
            ChannelVoceChat,
            true,
            HashMap::from([
                ("host".to_string(), "https://voce.example.com/".to_string()),
                ("apiKey".to_string(), "voce-key".to_string()),
                ("channelId".to_string(), "12".to_string()),
            ]),
        ),
    ];
    svc.save_channels(valid).expect("save valid channels");

    let settings = svc.channels();
    let webhook = status_of(&settings, ChannelWebhook);
    assert!(webhook.enabled);
    assert_eq!(webhook.config["url"], "https://example.com/hook");
    assert_eq!(webhook.config["secret"], channels::MASKED_CREDENTIAL);
    assert_eq!(webhook.configured.as_ref().and_then(|c| c.get("secret")), Some(&true));
    assert!(!webhook.config.contains_key("junk"));

    let tg = status_of(&settings, ChannelTelegram);
    assert_eq!(tg.config["apiUrl"], "https://tg.example.com");
    assert_eq!(tg.config["topicId"], "7");

    let feishu = status_of(&settings, ChannelFeishu);
    assert_eq!(feishu.config["baseUrl"], "https://open.feishu.cn");

    let voce = status_of(&settings, ChannelVoceChat);
    assert_eq!(voce.config["host"], "https://voce.example.com");

    // 重新加载验证渠道配置持久化。
    let reloaded = Service::new(dir.to_str().unwrap()).expect("reload");
    let reloaded_settings = reloaded.channels();
    let r = status_of(&reloaded_settings, ChannelTelegram);
    assert!(r.enabled);
    assert_eq!(r.config["botToken"], channels::MASKED_CREDENTIAL);
    assert_eq!(r.configured.as_ref().and_then(|c| c.get("botToken")), Some(&true));
    assert_eq!(r.config["chatId"], "42");
    assert_eq!(r.config["proxy"], "socks5://127.0.0.1:1080");
    let r2 = status_of(&reloaded_settings, ChannelWebhook);
    assert!(r2.enabled);
    assert_eq!(r2.config["url"], "https://example.com/hook");
}

#[test]
fn channel_filter_matching_and_normalization() {
    let ch = Channel {
        typ: ChannelWebhook.to_string(),
        enabled: true,
        config: None,
        categories: Some(vec![CATEGORY_TORRENT.to_string()]),
        min_level: Some(LEVEL_WARNING.to_string()),
    };
    let info = Notification {
        category: CATEGORY_TORRENT.to_string(),
        level: LEVEL_INFO.to_string(),
        ..Default::default()
    };
    let policy_err = Notification {
        category: CATEGORY_POLICY.to_string(),
        level: LEVEL_ERROR.to_string(),
        ..Default::default()
    };
    let torrent_err = Notification {
        category: CATEGORY_TORRENT.to_string(),
        level: LEVEL_ERROR.to_string(),
        ..Default::default()
    };
    assert!(!channels::channel_matches_notification(&ch, &info));
    assert!(!channels::channel_matches_notification(&ch, &policy_err));
    assert!(channels::channel_matches_notification(&ch, &torrent_err));

    let unrestricted = Channel {
        typ: ChannelDingTalk.to_string(),
        enabled: true,
        config: None,
        categories: None,
        min_level: None,
    };
    assert!(channels::channel_matches_notification(
        &unrestricted,
        &Notification {
            category: CATEGORY_SYSTEM.to_string(),
            level: LEVEL_INFO.to_string(),
            ..Default::default()
        }
    ));

    // 全选分类归一化为空（全部）；warn 归一化为 warning。
    let svc = Service::new("").expect("New");
    let all_categories = vec![
        CATEGORY_SYSTEM,
        CATEGORY_CONNECTION,
        CATEGORY_TORRENT,
        CATEGORY_POLICY,
        CATEGORY_AUTO_MOVE,
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    let ok = svc.save_channels(vec![Channel {
        typ: ChannelWebhook.to_string(),
        enabled: true,
        config: Some(HashMap::from([("url".to_string(), "https://example.com/hook".to_string())])),
        categories: Some(all_categories),
        min_level: Some("warn".to_string()),
    }]);
    assert!(ok.is_ok());
    let svc_settings = svc.channels();
    let norm = status_of(&svc_settings, ChannelWebhook);
    assert!(norm.categories.as_ref().map(|v| v.is_empty()).unwrap_or(true));
    assert_eq!(norm.min_level.as_deref(), Some(LEVEL_WARNING));

    // 未知分类 / 不支持级别应被拒绝。
    assert!(svc
        .save_channels(vec![channel(
            ChannelWebhook,
            true,
            HashMap::from([("url".to_string(), "https://example.com/hook".to_string())])
        )])
        .is_ok());
    let mut bad = channel(
        ChannelWebhook,
        true,
        HashMap::from([("url".to_string(), "https://example.com/hook".to_string())]),
    );
    bad.categories = Some(vec!["unknown".to_string()]);
    assert!(svc.save_channels(vec![bad]).is_err());
    let mut bad = channel(
        ChannelWebhook,
        true,
        HashMap::from([("url".to_string(), "https://example.com/hook".to_string())]),
    );
    bad.min_level = Some("debug".to_string());
    assert!(svc.save_channels(vec![bad]).is_err());
}

#[test]
fn truncate_utf8_keeps_valid_encoding() {
    let s = "中文".repeat(20);
    let got = channels::truncate_utf8(&s, 20);
    assert!(got.len() <= 20);
    assert!(got.ends_with('…'));
    assert!(std::str::from_utf8(got.as_bytes()).is_ok());
}

#[test]
fn dingtalk_sign_matches_hmac() {
    let secret = "SECtestsecret";
    let ts = "1700000000000";
    let sign = channels::dingtalk_sign(secret, ts);
    let expected = {
        use hmac::{Hmac, Mac};
        type H = Hmac<sha2::Sha256>;
        let mut mac = H::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(format!("{ts}\n{secret}").as_bytes());
        base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
    };
    assert_eq!(sign, expected);
}

#[test]
fn feishu_addons_is_url_safe_base64() {
    let addons = feishuauth::encode_feishu_addons().expect("encode addons");
    assert!(!addons.is_empty());
    assert!(!addons.contains('+'));
    assert!(!addons.contains('/'));
    assert!(!addons.contains('='));
}

#[test]
fn feishu_addons_gzip_decompress_roundtrip() {
    use std::io::Read;
    let addons = feishuauth::encode_feishu_addons().expect("encode addons");
    // base64url → 恢复填充后按标准 base64 解码，再用标准 gzip 解回 JSON。
    let mut padded = addons.replace('-', "+").replace('_', "/");
    while padded.len() % 4 != 0 {
        padded.push('=');
    }
    let gz = base64::engine::general_purpose::STANDARD
        .decode(&padded)
        .expect("decode addons");
    let mut decoder = flate2::read::GzDecoder::new(&gz[..]);
    let mut out = String::new();
    decoder.read_to_string(&mut out).expect("decompress addons");
    let v: serde_json::Value = serde_json::from_str(&out).expect("parse addons json");
    assert_eq!(v["preset"], serde_json::json!(false));
    let tenant = v["scopes"]["tenant"].as_array().expect("tenant scopes");
    assert_eq!(tenant.len(), 1);
    assert_eq!(tenant[0], "im:message:send_as_bot");
}

#[test]
fn qq_decrypt_rejects_invalid_input() {
    // 非法 base64。
    assert!(qqauth::decrypt_qq_bot_secret("!!!", "c2VjcmV0c2VjcmV0c2VjcmV0c2VjcmV0c2VjcmV0c2VjcmV0").is_err());
    // 长度不足（< 12 nonce + 16 tag）。
    assert!(qqauth::decrypt_qq_bot_secret(
        &base64::engine::general_purpose::STANDARD.encode([1u8; 20]),
        "c2VjcmV0c2VjcmV0c2VjcmV0c2VjcmV0c2VjcmV0c2VjcmV0"
    )
    .is_err());
    // 密钥长度错误。
    assert!(qqauth::decrypt_qq_bot_secret("c2VjcmV0", "c2VjcmV0").is_err());
}

#[test]
fn qq_gcm_roundtrip_and_tamper_rejected() {
    use aes_gcm::{aead::Aead, aead::KeyInit, Aes256Gcm, Key, Nonce};
    let key: [u8; 32] = [0x5a; 32];
    let plaintext = b"qq-secret-xyz";
    let nonce = b"0123456789ab";

    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
    let sealed = cipher
        .encrypt(Nonce::from_slice(&nonce[..]), &plaintext[..])
        .expect("seal");
    let mut blob = Vec::with_capacity(12 + sealed.len());
    blob.extend_from_slice(nonce);
    blob.extend_from_slice(&sealed);

    let key_b64 = base64::engine::general_purpose::STANDARD.encode(key);
    let blob_b64 = base64::engine::general_purpose::STANDARD.encode(&blob);
    let decrypted = qqauth::decrypt_qq_bot_secret(&blob_b64, &key_b64).expect("decrypt");
    assert_eq!(decrypted, "qq-secret-xyz");

    // 篡改认证标签（末字节）应被 GCM 校验拒绝。
    let mut tampered = blob.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0xff;
    let tampered_b64 = base64::engine::general_purpose::STANDARD.encode(&tampered);
    assert!(qqauth::decrypt_qq_bot_secret(&tampered_b64, &key_b64).is_err());
}

#[test]
fn feishu_brand_normalization_trims_and_lowercases() {
    assert_eq!(feishuauth::normalize_feishu_brand("  Lark  "), "lark");
    assert_eq!(feishuauth::normalize_feishu_brand("FEISHU"), "feishu");
    assert_eq!(feishuauth::normalize_feishu_brand(""), "");
    assert_eq!(feishuauth::normalize_feishu_brand("  "), "");
}

#[test]
fn feishu_open_id_trim_before_persist() {
    assert_eq!(
        feishuauth::normalize_feishu_open_id("  ou_test_123  "),
        "ou_test_123"
    );
    assert_eq!(feishuauth::normalize_feishu_open_id("ou_plain"), "ou_plain");
    assert_eq!(feishuauth::normalize_feishu_open_id(""), "");
}

#[tokio::test]
async fn clawbot_stop_poller_waits_for_exit() {
    let svc = Service::new("").expect("New");
    let mut cfg = HashMap::new();
    cfg.insert("botToken".to_string(), "claw-token".to_string());
    svc.save_channels(vec![channel(ChannelWeChatClawBot, true, cfg)])
        .expect("save clawbot channel");

    svc.start_claw_bot_poller().await;
    // 启动任务在后台调度，稍等句柄登记完成后再断言。
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert!(svc.claw_poll.lock().is_some());

    // 停止并等待旧轮询任务退出；返回后句柄应被清空，不在后台残留。
    svc.stop_claw_bot_poller().await;
    assert!(svc.claw_poll.lock().is_none());
}
