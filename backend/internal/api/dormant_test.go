package api

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/rpc"
)

func newDormantAPI(t *testing.T) *gin.Engine {
	t.Helper()
	mgr, err := rpc.NewManager(rpc.Credentials{})
	if err != nil {
		t.Fatalf("未配置状态创建 Manager 不应报错: %v", err)
	}
	h := &Handler{rpc: mgr}
	gin.SetMode(gin.TestMode)
	r := gin.New()
	r.GET("/api/session", h.getSession)
	r.PUT("/api/session", h.setSession)
	r.GET("/api/session/status", h.sessionStatus)
	return r
}

// 未配置下载器时：GET /api/session 返回 data:null（不报连接错误），前端据此显示「未连接下载器」空态。
func TestDormantSessionReturnsNullData(t *testing.T) {
	r := newDormantAPI(t)
	rec := httptest.NewRecorder()
	r.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/api/session", nil))
	if rec.Code != http.StatusOK {
		t.Fatalf("GET /api/session status = %d, body = %s", rec.Code, rec.Body.String())
	}
	var body map[string]json.RawMessage
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatalf("解析响应失败: %v", err)
	}
	data, ok := body["data"]
	if !ok || strings.TrimSpace(string(data)) != "null" {
		t.Fatalf("未配置时会话应为 data:null，实际 %s", rec.Body.String())
	}
}

// 未配置下载器时：写操作返回 502 与「尚未配置下载器」提示，而不是静默成功。
func TestDormantSessionWriteRejected(t *testing.T) {
	r := newDormantAPI(t)
	req := httptest.NewRequest(http.MethodPut, "/api/session", strings.NewReader(`{"downloadDir":"/tmp"}`))
	req.Header.Set("Content-Type", "application/json")
	rec := httptest.NewRecorder()
	r.ServeHTTP(rec, req)
	if rec.Code != http.StatusBadGateway {
		t.Fatalf("PUT /api/session status = %d, body = %s", rec.Code, rec.Body.String())
	}
	if !strings.Contains(rec.Body.String(), "尚未配置下载器") {
		t.Fatalf("错误信息应提示尚未配置下载器，实际 %s", rec.Body.String())
	}
}

// 未配置下载器时：连接状态接口返回 connected=false，原因为尚未配置下载器。
func TestDormantSessionStatusNotConfigured(t *testing.T) {
	r := newDormantAPI(t)
	rec := httptest.NewRecorder()
	r.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/api/session/status", nil))
	if rec.Code != http.StatusOK {
		t.Fatalf("GET /api/session/status status = %d, body = %s", rec.Code, rec.Body.String())
	}
	var resp struct {
		Data struct {
			Connected bool   `json:"connected"`
			Error     string `json:"error"`
		} `json:"data"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &resp); err != nil {
		t.Fatalf("解析响应失败: %v", err)
	}
	if resp.Data.Connected || !strings.Contains(resp.Data.Error, "尚未配置下载器") {
		t.Fatalf("连接状态应为未连接且提示尚未配置下载器，实际 %s", rec.Body.String())
	}
}
