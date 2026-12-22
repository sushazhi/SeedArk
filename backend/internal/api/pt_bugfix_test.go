package api

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"testing"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/pt"
	"github.com/sushazhi/seedark/backend/internal/state"
)

// 本文件对应 Bug 报告 #8 / #9 / #10 的接口层回归测试：
//   - 保存数据源省略 baseUrl 时沿用旧地址；
//   - 复活不存在的档案返回 404（不是 502）；
//   - 编辑/删除不存在的快照统一返回 404。

type ptBugfixFixture struct {
	handler *Handler
	engine  *gin.Engine
}

func newPTBugfixFixture(t *testing.T) *ptBugfixFixture {
	t.Helper()
	dir := t.TempDir()
	st, err := state.Load(filepath.Join(dir, "sa-state.json"))
	if err != nil {
		t.Fatalf("加载状态文件失败: %v", err)
	}
	// manager 传 nil：快照编辑/删除与档案复活的 not-found 路径都不触碰下载器。
	ptSvc, err := pt.New(nil, st, dir)
	if err != nil {
		t.Fatalf("创建 PT 服务失败: %v", err)
	}
	h := &Handler{state: st, ptSvc: ptSvc}
	gin.SetMode(gin.TestMode)
	r := gin.New()
	r.PUT("/api/pt/snapshots/id/:id", h.ptUpdateSnapshot)
	r.DELETE("/api/pt/snapshots/id/:id", h.ptDeleteSnapshot)
	r.POST("/api/pt/vault/:id/revive", h.ptVaultRevive)
	r.POST("/api/pt/source", h.ptSaveSource)
	r.GET("/api/pt/source", h.ptSourceStatus)
	return &ptBugfixFixture{handler: h, engine: r}
}

// doJSON 发一次请求并返回状态码与解析后的响应体。
func (f *ptBugfixFixture) doJSON(t *testing.T, method, path, body string) (int, map[string]any) {
	t.Helper()
	reader := strings.NewReader(body)
	req := httptest.NewRequest(method, path, reader)
	if body != "" {
		req.Header.Set("Content-Type", "application/json")
	}
	w := httptest.NewRecorder()
	f.engine.ServeHTTP(w, req)

	var out map[string]any
	if w.Body.Len() > 0 {
		if err := json.Unmarshal(w.Body.Bytes(), &out); err != nil {
			t.Fatalf("响应不是 JSON: %v (%s)", err, w.Body.String())
		}
	}
	return w.Code, out
}

// TestPTUpdateSnapshotNotFoundReturns404 编辑不存在的快照必须返回 404，
// 与删除路径口径一致（旧实现误返回 400）。
func TestPTUpdateSnapshotNotFoundReturns404(t *testing.T) {
	f := newPTBugfixFixture(t)
	code, resp := f.doJSON(t, "PUT", "/api/pt/snapshots/id/nope", `{"site":"x"}`)
	if code != http.StatusNotFound {
		t.Fatalf("状态码 = %d，期望 404（响应 %v）", code, resp)
	}
	if msg, _ := resp["message"].(string); !strings.Contains(msg, "快照不存在") {
		t.Errorf("message = %q，期望包含「快照不存在」", msg)
	}
}

// TestPTDeleteSnapshotNotFoundReturns404 删除不存在的快照返回 404。
func TestPTDeleteSnapshotNotFoundReturns404(t *testing.T) {
	f := newPTBugfixFixture(t)
	code, resp := f.doJSON(t, "DELETE", "/api/pt/snapshots/id/nope", "")
	if code != http.StatusNotFound {
		t.Fatalf("状态码 = %d，期望 404（响应 %v）", code, resp)
	}
}

// TestPTReviveVaultNotFoundReturns404 复活不存在的档案返回 404，
// 不得把资源不存在误报成上游故障 502。
func TestPTReviveVaultNotFoundReturns404(t *testing.T) {
	f := newPTBugfixFixture(t)
	code, resp := f.doJSON(t, "POST", "/api/pt/vault/nope/revive", "")
	if code != http.StatusNotFound {
		t.Fatalf("状态码 = %d，期望 404（响应 %v）", code, resp)
	}
	if msg, _ := resp["message"].(string); !strings.Contains(msg, "档案不存在") {
		t.Errorf("message = %q，期望包含「档案不存在」", msg)
	}
}

// TestPTSourcePartialSaveKeepsBaseURL 二次保存省略 baseUrl/token 时，
// 已存地址与令牌沿用旧值，不被空值清空。
func TestPTSourcePartialSaveKeepsBaseURL(t *testing.T) {
	f := newPTBugfixFixture(t)

	// 先保存完整配置。
	code, resp := f.doJSON(t, "POST", "/api/pt/source",
		`{"enabled":true,"baseUrl":"http://127.0.0.1:22152/api/v1/mcp","token":"t"}`)
	if code != http.StatusOK {
		t.Fatalf("首次保存数据源失败: %d %v", code, resp)
	}

	// 只提交开关，不带地址与令牌。
	code, resp = f.doJSON(t, "POST", "/api/pt/source", `{"enabled":false}`)
	if code != http.StatusOK {
		t.Fatalf("省略地址二次保存失败: %d %v", code, resp)
	}

	// 回读状态：地址与令牌都必须沿用旧值。
	code, resp = f.doJSON(t, "GET", "/api/pt/source", "")
	if code != http.StatusOK {
		t.Fatalf("读取数据源状态失败: %d %v", code, resp)
	}
	data, _ := resp["data"].(map[string]any)
	if got, _ := data["baseUrl"].(string); got != "http://127.0.0.1:22152" {
		t.Errorf("baseUrl 被清空: %q", got)
	}
	if got, _ := data["tokenSet"].(bool); !got {
		t.Error("tokenSet = false，令牌应沿用旧值")
	}
}
