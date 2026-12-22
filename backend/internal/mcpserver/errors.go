package mcpserver

import (
	"errors"
	"log/slog"

	"github.com/sushazhi/seedark/backend/internal/rpc"
)

// 下载器连接失败时回传给客户端的通用提示。原始错误细节（内部地址、端口、API 路径、
// dial 原文）只写入服务端日志，避免泄露内部拓扑。
const connectionFailedMsg = "下载器连接失败：请确认下载器正在运行，且地址、端口与鉴权配置正确"

// sanitizeManagerErr 包装下载器管理器返回的错误：
// 连接/网络类失败收敛为通用提示并把原始细节记入服务端日志；业务类错误（如种子
// 不存在）保留原提示并做凭据脱敏。
func sanitizeManagerErr(err error) error {
	if err == nil {
		return nil
	}
	if rpc.IsConnectionError(err) {
		slog.Warn("MCP 工具调用失败：下载器连接异常", "err", rpc.SanitizeClientMsg(err.Error()))
		return errors.New(connectionFailedMsg)
	}
	return errors.New(rpc.SanitizeClientMsg(err.Error()))
}

// wrapManagerErr 与 sanitizeManagerErr 相同的收敛口径，供 Server 上的工具处理器使用。
func (s *Server) wrapManagerErr(err error) error {
	return sanitizeManagerErr(err)
}
