//! 下载器错误收敛（迁移自 Go `internal/mcpserver/errors.go`）。
//!
//! 连接/网络类失败收敛为通用提示，原始细节（内部地址、端口、API 路径、dial 原文）
//! 只写入服务端日志，避免泄露内部拓扑；业务类错误（如种子不存在）保留原提示并做凭据脱敏。

use anyhow::Error as AnyhowError;

use crate::rpc;

/// 下载器连接失败时回传给客户端的通用提示。
pub(crate) const CONNECTION_FAILED_MSG: &str =
    "下载器连接失败：请确认下载器正在运行，且地址、端口与鉴权配置正确";

/// 包装下载器管理器返回的错误：连接/网络类失败收敛为通用提示并把原始细节记入服务端日志；
/// 业务类错误保留原提示并做凭据脱敏。
pub(crate) fn sanitize_manager_err(err: &AnyhowError) -> String {
    if rpc::is_connection_error(err) {
        tracing::warn!(
            "MCP 工具调用失败：下载器连接异常: {err}",
            err = rpc::sanitize_client_msg(&err.to_string())
        );
        return CONNECTION_FAILED_MSG.to_string();
    }
    rpc::sanitize_client_msg(&err.to_string())
}

/// 只有错误文案、没有 `anyhow::Error` 时的同口径收敛（如聚合视图逐台错误列表）。
pub(crate) fn sanitize_manager_msg(msg: &str) -> String {
    if rpc::is_connection_msg(msg) {
        tracing::warn!(
            "MCP 工具调用失败：下载器连接异常: {err}",
            err = rpc::sanitize_client_msg(msg)
        );
        return CONNECTION_FAILED_MSG.to_string();
    }
    rpc::sanitize_client_msg(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converges_connection_failure() {
        let raw = anyhow::anyhow!(
            "Get \"http://127.0.0.1:22170/api/v2/torrents/info\": dial tcp 127.0.0.1:22170: connect: connection refused"
        );
        let msg = sanitize_manager_err(&raw);
        assert_eq!(msg, CONNECTION_FAILED_MSG);
        for leak in ["127.0.0.1", "22170", "/api/v2", "dial tcp", "connection refused"] {
            assert!(!msg.contains(leak), "收敛后仍泄露内部细节 {leak}: {msg}");
        }
    }

    #[test]
    fn keeps_business_error() {
        let biz = anyhow::anyhow!("种子 3 不存在");
        assert_eq!(sanitize_manager_err(&biz), "种子 3 不存在");
        assert_eq!(sanitize_manager_msg("种子 3 不存在"), "种子 3 不存在");
    }
}
