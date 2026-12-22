// Package mcpserver 把 seedark 的种子管理能力以 MCP（Model Context Protocol）工具
// 暴露给 AI 客户端：streamable HTTP 传输，鉴权复用与 REST 相同的令牌机制（中间件层处理）。
package mcpserver

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"runtime/debug"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/modelcontextprotocol/go-sdk/jsonrpc"
	"github.com/modelcontextprotocol/go-sdk/mcp"
	"github.com/sushazhi/seedark/backend/internal/driver"
	"github.com/sushazhi/seedark/backend/internal/platform"
	"github.com/sushazhi/seedark/backend/internal/pt"
	"github.com/sushazhi/seedark/backend/internal/rpc"
	"github.com/sushazhi/seedark/backend/internal/seedpolicy"
	"github.com/sushazhi/seedark/backend/internal/state"
)

// Server MCP 工具服务：复用 RPC 管理器、做种策略引擎与文件访问白名单
type Server struct {
	manager *rpc.Manager
	policy  *seedpolicy.Service
	store   *state.Store
	plat    platform.Platform
	// ptSvc 保种台数据服务（台账/日历/档案/同内容）。数据目录不可写时为 nil，
	// 此时不注册保种台相关工具（AI 客户端看不到用不上的工具）
	ptSvc *pt.Service
	// allowDelete 控制删除类工具是否可用（高危操作，默认关闭）；
	// 指向共享的原子开关，设置界面修改后无需重启即生效
	allowDelete *atomic.Bool
	// allowDangerous 控制移动 / 重命名 / 立即执行做种策略等其它高危工具（默认关闭）
	allowDangerous *atomic.Bool
	// onMutation 写操作成功后回调（触发 WebSocket 立即刷新），可为 nil
	onMutation func()
	// tasks 管理可轮询、可取消的后台批量校验 / 重宣告任务
	tasks *batchTaskManager
	// startedAt 进程启动时刻，供诊断工具回答「跑了多久」
	startedAt time.Time
	// mu 保护 cache
	mu sync.Mutex
	// cache 按驱动签名缓存工具服务实例（见 server()）
	cache map[driverSig]*mcp.Server
}

// New 创建 MCP 服务。ptSvc 可为 nil（保种台不可用时不注册相关工具）
func New(manager *rpc.Manager, policy *seedpolicy.Service, store *state.Store, plat platform.Platform, allowDelete, allowDangerous *atomic.Bool, onMutation func(), ptSvc *pt.Service) *Server {
	s := &Server{
		manager:        manager,
		policy:         policy,
		store:          store,
		plat:           plat,
		ptSvc:          ptSvc,
		allowDelete:    allowDelete,
		allowDangerous: allowDangerous,
		onMutation:     onMutation,
		startedAt:      time.Now(),
		cache:          map[driverSig]*mcp.Server{},
	}
	s.tasks = newBatchTaskManager(manager, s.bump)
	return s
}

// Handler 返回可挂载到任意 HTTP 路由的 streamable HTTP 处理器。
// 采用 stateless + JSON 响应：本服务只提供工具调用、无服务端主动通知，
// 无会话握手对简单客户端与调试最友好（GET 长连接 / DELETE 会话返回 405 属预期）。
// 工具清单随当前下载器自适应，而 stateless 模式下 SDK 每个请求都要向工厂取一次
// 实例，故这里走 server() 取实例而不是复用固定的一份
func (s *Server) Handler() http.Handler {
	base := mcp.NewStreamableHTTPHandler(func(*http.Request) *mcp.Server { return s.server() }, &mcp.StreamableHTTPOptions{
		Stateless:    true,
		JSONResponse: true,
	})
	return mcpUnknownMethodHandler(base)
}

// mcpCallMethods 本服务允许调用的标准 MCP 方法（请求带 id）。
// 其余带 id 的未知方法按 JSON-RPC 规范返回 -32601；通知类（notifications/ 前缀）
// 与解析失败的消息交由 SDK 按既有规则处理。
var mcpCallMethods = map[string]bool{
	"initialize":               true,
	"ping":                     true,
	"tools/list":               true,
	"tools/call":               true,
	"resources/list":           true,
	"resources/templates/list": true,
	"resources/read":           true,
	"resources/subscribe":      true,
	"resources/unsubscribe":    true,
	"prompts/list":             true,
	"prompts/get":              true,
	"logging/setLevel":         true,
	"subscriptions/listen":     true,
	"completion/complete":      true,
	"server/discover":          true,
	"elicitation/create":       true,
}

// mcpUnknownMethodHandler 包装 SDK 的 streamable 处理器：
// SDK 对未知 JSON-RPC 方法默认返回 400 纯文本，这里在 MCP 层拦截，改为按
// JSON-RPC 规范返回 -32601 错误对象（HTTP 200）。其余方法（initialize/tools/list/
// tools/call/通知/会话 GET/DELETE/SSE 等）一律透传，行为不变。
func mcpUnknownMethodHandler(base http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		if req.Method != http.MethodPost {
			base.ServeHTTP(w, req)
			return
		}
		body, err := io.ReadAll(req.Body)
		if err != nil {
			base.ServeHTTP(w, req)
			return
		}
		req.Body = io.NopCloser(bytes.NewReader(body))

		var raw struct {
			ID     json.RawMessage `json:"id"`
			Method string          `json:"method"`
		}
		if err := json.Unmarshal(body, &raw); err != nil || raw.Method == "" {
			base.ServeHTTP(w, req)
			return
		}
		// 通知类消息没有 id，由 SDK 按既有规则处理
		if len(raw.ID) == 0 || string(raw.ID) == "null" ||
			mcpCallMethods[raw.Method] || strings.HasPrefix(raw.Method, "notifications/") {
			base.ServeHTTP(w, req)
			return
		}
		id, _ := jsonrpc.MakeID(idValue(raw.ID))
		msg := fmt.Sprintf("method not found: %q", raw.Method)
		resp := &jsonrpc.Response{ID: id, Error: &jsonrpc.Error{
			Code:    jsonrpc.CodeMethodNotFound,
			Message: msg,
		}}
		data, err := jsonrpc.EncodeMessage(resp)
		if err != nil {
			http.Error(w, "failed to encode JSON-RPC response", http.StatusInternalServerError)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write(data)
	})
}

// idValue 从原始 JSON 中取出 id 值，供 jsonrpc.MakeID 解析（number/string/null）。
func idValue(raw json.RawMessage) any {
	if len(raw) == 0 || string(raw) == "null" {
		return nil
	}
	var v any
	if err := json.Unmarshal(raw, &v); err != nil {
		return nil
	}
	return v
}

// driverSig 工具注册依赖的驱动特征：下载器类型 + 能力自述（均为可比较值，直接作缓存键）
type driverSig struct {
	kind driver.Kind
	caps driver.Capabilities
}

// server 取当前驱动对应的工具服务实例。
// 注册工具要为每个入参结构体反射生成 JSON Schema，而 stateless 模式下每次请求都会
// 重新取实例，不缓存等于每次工具调用都重算一遍全量工具定义；切换下载器后签名变化，
// 自动按新驱动的能力重建清单
func (s *Server) server() *mcp.Server {
	sig := driverSig{kind: s.manager.Kind(), caps: s.manager.Capabilities()}
	s.mu.Lock()
	defer s.mu.Unlock()
	if srv, ok := s.cache[sig]; ok {
		return srv
	}
	srv := mcp.NewServer(&mcp.Implementation{Name: "SeedArk", Version: version()}, nil)
	registerTools(srv, s, sig)
	s.cache[sig] = srv
	return srv
}

// bump 通知前端立即刷新（写操作之后）
func (s *Server) bump() {
	if s.onMutation != nil {
		s.onMutation()
	}
}

// version 取模块版本（go build 携带模块信息时有效），兜底 dev
func version() string {
	if info, ok := debug.ReadBuildInfo(); ok && info.Main.Version != "" && info.Main.Version != "(devel)" {
		return info.Main.Version
	}
	return "dev"
}
