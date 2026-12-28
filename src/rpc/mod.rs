//! 下载器 RPC 管理层（迁移自 Go `internal/rpc`）。
//!
//! 提供 Transmission 客户端、多服务器聚合 Manager、ID 编解码、错误脱敏与链接校验。

mod mapper;
mod manager;
mod sanitize;
mod transmission;

pub use manager::{
    decode_id, encode_id, new_manager, new_probe, Credentials, ErrTargetsChanged, IDGroup,
    Manager, Target,
};
pub use sanitize::{
    is_connection_error, is_connection_msg, register_secret, sanitize_client_msg,
};
pub use transmission::Client as TransmissionClient;

use std::borrow::Cow;

/// 校验「按链接添加种子」的 URL / 磁力链接 scheme。
/// 不限制 scheme 时，调用方可借 Transmission 进程权限读取任意本地路径或发起任意出网下载。
pub fn valid_torrent_link(link: &str) -> bool {
    let l: Cow<str> = link.trim().to_lowercase().into();
    l.starts_with("http://") || l.starts_with("https://") || l.starts_with("magnet:")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_roundtrip() {
        let local = 456;
        let encoded = encode_id(0, local);
        assert_eq!(decode_id(encoded), (0, local));

        let encoded = encode_id(3, 789);
        assert_eq!(decode_id(encoded), (3, 789));

        // 未编码的本地 ID 直传。
        assert_eq!(decode_id(123), (-1, 123));
        assert_eq!(encode_id(-1, 123), 123);
    }

    #[test]
    fn link_scheme_validation() {
        assert!(valid_torrent_link("https://example.com/a.torrent"));
        assert!(valid_torrent_link("http://example.com/a.torrent"));
        assert!(valid_torrent_link("magnet:?xt=urn:btih:abc"));
        assert!(!valid_torrent_link("file:///etc/passwd"));
        assert!(!valid_torrent_link("ftp://example.com/a.torrent"));
    }
}
