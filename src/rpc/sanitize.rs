//! 错误文本脱敏（迁移自 Go `internal/rpc/sanitize.go`）。
//!
//! RPC 客户端用 URL userinfo 承载认证，底层错误可能把完整 URL 打进错误字符串；
//! 不抹掉密码就等于把下载器凭据回传给调用方。

use std::collections::HashSet;
use std::sync::RwLock;

use anyhow::Error as AnyhowError;
use regex::Regex;
use std::sync::LazyLock;

/// 过短的敏感值全局替换会误伤正常文本（如 1~2 字符密码），不做登记。
const MIN_SECRET_LEN: usize = 3;

static USERINFO_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(https?://)[^\s/"?#]*@"#).expect("userinfo regex")
});

static KNOWN_SECRETS: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// 登记需要在错误文本中抹除的敏感值（密码）。
/// 空值、过短值忽略，重复值不重复登记；按长度降序排列，避免长密码被短密码先替换掉一部分。
pub fn register_secret(values: &[String]) {
    let mut guard = KNOWN_SECRETS.write().expect("secrets lock");
    let mut seen: HashSet<String> = guard.iter().cloned().collect();
    for v in values {
        if v.len() < MIN_SECRET_LEN || v == "***" {
            continue;
        }
        if seen.insert(v.clone()) {
            guard.push(v.clone());
        }
    }
    guard.sort_by(|a, b| b.len().cmp(&a.len()));
}

/// 收敛回传给客户端的错误文本：先按登记值替换，再按 URL userinfo 模式兜底，
/// 最后截断到 512 个字符。
pub fn sanitize_client_msg(msg: &str) -> String {
    let mut out = String::from(msg);
    {
        let guard = KNOWN_SECRETS.read().expect("secrets lock");
        for s in guard.iter() {
            out = out.replace(s, "***");
        }
    }
    out = USERINFO_RE.replace_all(&out, "$1***@").into_owned();
    let chars: Vec<char> = out.chars().collect();
    if chars.len() > 512 {
        out = chars[..512].iter().collect::<String>() + "…";
    }
    out
}

/// 连接/网络层错误的常见措辞（小写匹配）。
/// 驱动或第三方库未把错误包装成标准库 `std::io::Error` / reqwest 类型时，按文本兜底识别。
const CONN_ERROR_KEYWORDS: &[&str] = &[
    "dial tcp",
    "connection refused",
    "connection reset",
    "connection closed",
    "broken pipe",
    "no such host",
    "no route to host",
    "network is unreachable",
    "host is down",
    "unexpected eof",
    "i/o timeout",
    "deadline exceeded",
    "server is not responding",
    "server is unreachable",
];

/// 纯文本是否命中连接/网络层错误措辞。
fn msg_is_connection(msg: &str) -> bool {
    let lower = msg.to_lowercase();
    CONN_ERROR_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

/// 判断错误是否属于下载器连接/网络层失败（连接被拒绝、主机不可达、
/// DNS 解析失败、链路中断、超时等）。这类错误的原始文本可能携带下载器内部地址、
/// 端口、API 路径与 dial 细节，不应原样回传给客户端。
pub fn is_connection_error(err: &AnyhowError) -> bool {
    // reqwest 传输层错误：连接建立 / 超时 / 请求构造阶段失败。
    for source in err.chain() {
        if let Some(req) = source.downcast_ref::<reqwest::Error>() {
            if req.is_connect() || req.is_timeout() || req.is_request() {
                return true;
            }
        }
    }
    // 类型未包装成可识别错误类型时，按文本兜底，避免把非网络错误一并判成断连。
    msg_is_connection(&err.to_string())
}

/// 纯消息文本是否按连接错误处理（供只有错误文案、没有 `anyhow::Error` 的调用方使用）。
pub fn is_connection_msg(msg: &str) -> bool {
    msg_is_connection(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_network_failures() {
        let network: &[&str] = &[
            "Get \"http://127.0.0.1:22170/api/v2/torrents/info\": dial tcp 127.0.0.1:22170: connect: connection refused",
            "connection reset by peer",
            "read: unexpected EOF",
            "i/o timeout",
            "no such host: qb.example.com",
        ];
        for msg in network {
            assert!(is_connection_msg(msg), "应判为断连: {msg}");
            let err = anyhow::anyhow!("{msg}");
            assert!(is_connection_error(&err), "链式错误应判为断连: {msg}");
        }
    }

    #[test]
    fn business_errors_are_not_connection() {
        let business: &[&str] = &[
            "种子 3 不存在",
            "添加成功但未返回 ID",
            "无效的队列方向: up",
            "invalid scheme",
        ];
        for msg in business {
            assert!(!is_connection_msg(msg), "业务错误不应判为断连: {msg}");
            let err = anyhow::anyhow!("{msg}");
            assert!(!is_connection_error(&err), "业务错误不应判为断连: {msg}");
        }
    }

    #[test]
    fn still_redacts_secrets() {
        register_secret(&["plain-secret".to_string()]);
        let msg = sanitize_client_msg(
            "Get \"http://plain-secret@127.0.0.1:22170/api/v2\": dial tcp 127.0.0.1:22170: connect: connection refused",
        );
        assert!(!msg.contains("plain-secret"));
    }

    #[test]
    fn keeps_business_text() {
        assert_eq!(
            sanitize_client_msg("种子 3 不存在（可能已删除）"),
            "种子 3 不存在（可能已删除）"
        );
    }
}
