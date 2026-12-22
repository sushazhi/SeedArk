package mcpserver

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/modelcontextprotocol/go-sdk/jsonrpc"
	"github.com/modelcontextprotocol/go-sdk/mcp"
	"github.com/sushazhi/seedark/backend/internal/driver"
	"github.com/sushazhi/seedark/backend/internal/rpc"
)

func ptrI64(v int64) *int64     { return &v }
func ptrF64(v float64) *float64 { return &v }

// newTestServer 构造一个不依赖真实下载器连接的 MCP 服务实例。
func newTestServer(t *testing.T) *Server {
	t.Helper()
	m, err := rpc.NewManager(rpc.Credentials{Type: driver.KindTransmission, URL: "http://127.0.0.1:19091/transmission/rpc"})
	if err != nil {
		t.Fatalf("创建 Manager 失败: %v", err)
	}
	return New(m, nil, nil, nil, &atomic.Bool{}, &atomic.Bool{}, nil, nil)
}

// ---- #16：set_session_config 数值上下界校验 ----

func TestSetSessionConfigRejectsOutOfRange(t *testing.T) {
	s := newTestServer(t)
	cases := []struct {
		name string
		in   setSessionIn
		want string // 期望错误信息包含的字段名
	}{
		{"altSpeedTimeBegin 越界", setSessionIn{AltSpeedTimeBegin: ptrI64(9999)}, "altSpeedTimeBegin"},
		{"altSpeedTimeBegin 负数", setSessionIn{AltSpeedTimeBegin: ptrI64(-1)}, "altSpeedTimeBegin"},
		{"altSpeedTimeEnd 越界", setSessionIn{AltSpeedTimeEnd: ptrI64(1440)}, "altSpeedTimeEnd"},
		{"altSpeedTimeDay 越界", setSessionIn{AltSpeedTimeDay: ptrI64(128)}, "altSpeedTimeDay"},
		{"downloadQueueSize 负数", setSessionIn{DownloadQueueSize: ptrI64(-50)}, "downloadQueueSize"},
		{"seedQueueSize 负数", setSessionIn{SeedQueueSize: ptrI64(-1)}, "seedQueueSize"},
		{"peerLimitGlobal 负数", setSessionIn{PeerLimitGlobal: ptrI64(-7)}, "peerLimitGlobal"},
		{"peerLimitPerTorrent 负数", setSessionIn{PeerLimitPerTorrent: ptrI64(-1)}, "peerLimitPerTorrent"},
		{"speedLimitUp 负数", setSessionIn{SpeedLimitUp: ptrI64(-1)}, "speedLimitUp"},
		{"altSpeedDown 负数", setSessionIn{AltSpeedDown: ptrI64(-1)}, "altSpeedDown"},
		{"queueStalledMinutes 负数", setSessionIn{QueueStalledMinutes: ptrI64(-1)}, "queueStalledMinutes"},
		{"idleSeedingLimit 负数", setSessionIn{IdleSeedingLimit: ptrI64(-1)}, "idleSeedingLimit"},
		{"cacheSizeMB 负数", setSessionIn{CacheSizeMB: ptrI64(-1)}, "cacheSizeMB"},
		{"seedRatioLimit 负数", setSessionIn{SeedRatioLimit: ptrF64(-0.5)}, "seedRatioLimit"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			_, _, err := s.setSessionConfig(context.Background(), nil, tc.in)
			if err == nil {
				t.Fatalf("越界值应被拒绝")
			}
			if !strings.Contains(err.Error(), tc.want) {
				t.Errorf("错误信息应指向 %s，实际: %v", tc.want, err)
			}
		})
	}
}

func TestBoundedIntBounds(t *testing.T) {
	if err := boundedInt("altSpeedTimeBegin", ptrI64(1439), 0, 1439); err != nil {
		t.Errorf("1439 应在 0-1439 范围内: %v", err)
	}
	if err := boundedInt("altSpeedTimeDay", ptrI64(127), 0, 127); err != nil {
		t.Errorf("127 应在 0-127 范围内: %v", err)
	}
	if err := boundedInt("altSpeedTimeBegin", ptrI64(-1), 0, 1439); err == nil {
		t.Error("负数应被拒绝")
	}
	if err := boundedInt("altSpeedTimeBegin", ptrI64(1440), 0, 1439); err == nil {
		t.Error("1440 应被拒绝")
	}
}

// ---- #17：下载器连接失败错误收敛 ----

func TestWrapManagerErrConvergesConnectionFailure(t *testing.T) {
	s := newTestServer(t)
	raw := errors.New(`Get "http://127.0.0.1:22170/api/v2/torrents/info": dial tcp 127.0.0.1:22170: connect: connection refused`)
	err := s.wrapManagerErr(raw)
	if err == nil {
		t.Fatal("应返回错误")
	}
	msg := err.Error()
	if msg != connectionFailedMsg {
		t.Errorf("连接失败应收敛为通用提示，实际: %q", msg)
	}
	for _, leak := range []string{"127.0.0.1", "22170", "/api/v2", "dial tcp", "connection refused"} {
		if strings.Contains(msg, leak) {
			t.Errorf("收敛后仍泄露内部细节 %q: %s", leak, msg)
		}
	}

	// 业务错误（如种子不存在）必须保留原提示
	biz := s.wrapManagerErr(errors.New("种子 3 不存在"))
	if biz == nil || biz.Error() != "种子 3 不存在" {
		t.Errorf("业务错误应保留原文: %v", biz)
	}
}

// ---- #18：未知 JSON-RPC 方法返回 -32601 ----

func TestUnknownJSONRPCMethodReturnsMethodNotFound(t *testing.T) {
	s := newTestServer(t)
	h := s.Handler()

	// 未知方法（带 id）→ -32601，HTTP 200
	req := httptest.NewRequest("POST", "/mcp", strings.NewReader(`{"jsonrpc":"2.0","id":9,"method":"foo/bar"}`))
	req.Header.Set("Content-Type", "application/json")
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	if rec.Code != http.StatusOK {
		t.Fatalf("未知方法应返回 HTTP 200，实际 %d", rec.Code)
	}
	if ct := rec.Header().Get("Content-Type"); !strings.Contains(ct, "application/json") {
		t.Errorf("Content-Type 应为 JSON: %q", ct)
	}
	var body struct {
		ID    any `json:"id"`
		Error struct {
			Code    int64  `json:"code"`
			Message string `json:"message"`
		} `json:"error"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatalf("响应不是合法 JSON: %v", err)
	}
	if body.Error.Code != jsonrpc.CodeMethodNotFound {
		t.Errorf("错误码应为 -32601，实际 %d", body.Error.Code)
	}
	if body.ID != float64(9) {
		t.Errorf("请求 id 应回传 9，实际 %v", body.ID)
	}

	// 字符串 id 原样回传
	req2 := httptest.NewRequest("POST", "/mcp", strings.NewReader(`{"jsonrpc":"2.0","id":"abc","method":"foo/bar"}`))
	req2.Header.Set("Content-Type", "application/json")
	rec2 := httptest.NewRecorder()
	h.ServeHTTP(rec2, req2)
	var body2 struct {
		ID any `json:"id"`
	}
	if err := json.Unmarshal(rec2.Body.Bytes(), &body2); err != nil {
		t.Fatalf("响应不是合法 JSON: %v", err)
	}
	if body2.ID != "abc" {
		t.Errorf("字符串 id 应回传 abc，实际 %v", body2.ID)
	}
}

// TestKnownMethodsPassthrough 已知方法、通知、会话 GET/DELETE 的响应必须与 SDK
// 原始处理器一致（包装层只拦截未知调用，不改动既有行为）。
func TestKnownMethodsPassthrough(t *testing.T) {
	s := newTestServer(t)
	base := mcp.NewStreamableHTTPHandler(func(*http.Request) *mcp.Server { return s.server() }, &mcp.StreamableHTTPOptions{
		Stateless:    true,
		JSONResponse: true,
	})
	wrapped := mcpUnknownMethodHandler(base)

	requests := []struct {
		name string
		body string
	}{
		{"initialize", `{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","clientInfo":{"name":"t","version":"v"}}}`},
		{"tools/list", `{"jsonrpc":"2.0","id":2,"method":"tools/list"}`},
		{"tools/call", `{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_torrents"}}`},
		{"通知 initialized", `{"jsonrpc":"2.0","method":"notifications/initialized"}`},
		{"未知通知", `{"jsonrpc":"2.0","method":"notifications/unknown/foo"}`},
	}
	for _, r := range requests {
		bReq := httptest.NewRequest(http.MethodPost, "/mcp", strings.NewReader(r.body))
		bReq.Header.Set("Content-Type", "application/json")
		bRec := httptest.NewRecorder()
		base.ServeHTTP(bRec, bReq)

		wReq := httptest.NewRequest(http.MethodPost, "/mcp", strings.NewReader(r.body))
		wReq.Header.Set("Content-Type", "application/json")
		wRec := httptest.NewRecorder()
		wrapped.ServeHTTP(wRec, wReq)

		if bRec.Code != wRec.Code {
			t.Errorf("%s 状态码不一致：base=%d wrapped=%d", r.name, bRec.Code, wRec.Code)
		}
		if bRec.Body.String() != wRec.Body.String() {
			t.Errorf("%s 响应体不一致：base=%q wrapped=%q", r.name, bRec.Body.String(), wRec.Body.String())
		}
	}

	// GET / DELETE 会话路由透传（既有行为不变）
	for _, method := range []string{http.MethodGet, http.MethodDelete} {
		bReq := httptest.NewRequest(method, "/mcp", nil)
		bRec := httptest.NewRecorder()
		base.ServeHTTP(bRec, bReq)

		wReq := httptest.NewRequest(method, "/mcp", nil)
		wRec := httptest.NewRecorder()
		wrapped.ServeHTTP(wRec, wReq)

		if bRec.Code != wRec.Code || bRec.Body.String() != wRec.Body.String() {
			t.Errorf("%s 透传不一致：base=%d/%q wrapped=%d/%q", method, bRec.Code, bRec.Body.String(), wRec.Code, wRec.Body.String())
		}
	}
}
