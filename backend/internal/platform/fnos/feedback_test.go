package fnos

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/platform"
)

func TestFeedbackLinksRoute(t *testing.T) {
	gin.SetMode(gin.TestMode)
	p := New(platform.Config{FeedbackLinks: []platform.FeedbackLink{
		{Label: "应用仓库", LabelEn: "App repo", URL: "https://example.com/issues"},
		{Label: "坏链接", URL: "javascript:alert(1)"},
	}}).(*Platform)

	r := gin.New()
	p.RegisterRoutes(r.Group("/api"))

	w := httptest.NewRecorder()
	r.ServeHTTP(w, httptest.NewRequest(http.MethodGet, "/api/platform/feedback", nil))
	if w.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", w.Code, w.Body.String())
	}
	var resp struct {
		Code int `json:"code"`
		Data struct {
			Links []platform.FeedbackLink `json:"links"`
		} `json:"data"`
	}
	if err := json.Unmarshal(w.Body.Bytes(), &resp); err != nil {
		t.Fatalf("解析响应失败: %v", err)
	}
	if resp.Code != 0 || len(resp.Data.Links) != 1 {
		t.Fatalf("应只返回清洗后的 1 条入口，实际 %s", w.Body.String())
	}
	if got := resp.Data.Links[0]; got.Label != "应用仓库" || got.LabelEn != "App repo" || got.URL != "https://example.com/issues" {
		t.Fatalf("入口内容异常: %+v", got)
	}
}

// 未注入反馈入口时返回空数组（而非 null），前端按空列表隐藏额外渠道。
func TestFeedbackLinksRouteEmpty(t *testing.T) {
	gin.SetMode(gin.TestMode)
	p := New(platform.Config{}).(*Platform)

	r := gin.New()
	p.RegisterRoutes(r.Group("/api"))

	w := httptest.NewRecorder()
	r.ServeHTTP(w, httptest.NewRequest(http.MethodGet, "/api/platform/feedback", nil))
	if w.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", w.Code, w.Body.String())
	}
	var resp struct {
		Data struct {
			Links []platform.FeedbackLink `json:"links"`
		} `json:"data"`
	}
	if err := json.Unmarshal(w.Body.Bytes(), &resp); err != nil {
		t.Fatalf("解析响应失败: %v", err)
	}
	if resp.Data.Links == nil || len(resp.Data.Links) != 0 {
		t.Fatalf("未注入时应返回空数组，实际 %s", w.Body.String())
	}
}
