package api

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/notify"
)

// newNotifyTestHandler 构造只挂载通知设置路由的 Handler，用于校验凭据掩码回显与沿用语义。
func newNotifyTestHandler(t *testing.T) (*Handler, *gin.Engine) {
	t.Helper()
	svc, err := notify.New("")
	if err != nil {
		t.Fatalf("notify.New: %v", err)
	}
	h := &Handler{notify: svc}
	gin.SetMode(gin.TestMode)
	r := gin.New()
	r.GET("/api/notifications/settings", h.getNotificationSettings)
	r.PUT("/api/notifications/settings", h.saveNotificationSettings)
	return h, r
}

func doNotifyReq(t *testing.T, r *gin.Engine, method, path, body string) (int, map[string]any) {
	t.Helper()
	req := httptest.NewRequest(method, path, strings.NewReader(body))
	if body != "" {
		req.Header.Set("Content-Type", "application/json")
	}
	w := httptest.NewRecorder()
	r.ServeHTTP(w, req)
	var out map[string]any
	if w.Body.Len() > 0 {
		if err := json.Unmarshal(w.Body.Bytes(), &out); err != nil {
			t.Fatalf("响应不是 JSON: %v (%s)", err, w.Body.String())
		}
	}
	return w.Code, out
}

func notifyChannelOf(t *testing.T, resp map[string]any, typ string) map[string]any {
	t.Helper()
	data, ok := resp["data"].(map[string]any)
	if !ok {
		t.Fatalf("响应缺少 data: %v", resp)
	}
	channels, ok := data["channels"].([]any)
	if !ok {
		t.Fatalf("响应缺少 data.channels: %v", data)
	}
	for _, item := range channels {
		ch, ok := item.(map[string]any)
		if !ok {
			continue
		}
		if ch["type"] == typ {
			return ch
		}
	}
	t.Fatalf("响应中缺少渠道 %s", typ)
	return nil
}

// TestNotificationSettingsMaskSensitiveCredentials 校验 GET 设置接口不回显凭据明文：
// 敏感字段返回掩码并标示是否已配置，响应体中不包含原始 secret/token。
func TestNotificationSettingsMaskSensitiveCredentials(t *testing.T) {
	_, r := newNotifyTestHandler(t)
	body := `{"channels":[
		{"type":"webhook","enabled":true,"config":{"url":"https://example.com/hook","secret":"hook-secret-xyz"}},
		{"type":"telegram","enabled":true,"config":{"botToken":"tg-token-xyz","chatId":"42"}}
	]}`
	code, resp := doNotifyReq(t, r, http.MethodPut, "/api/notifications/settings", body)
	if code != http.StatusOK {
		t.Fatalf("保存通知设置失败: %d %v", code, resp)
	}

	code, resp = doNotifyReq(t, r, http.MethodGet, "/api/notifications/settings", "")
	if code != http.StatusOK {
		t.Fatalf("读取通知设置失败: %d %v", code, resp)
	}
	raw, _ := json.Marshal(resp)
	for _, secret := range []string{"hook-secret-xyz", "tg-token-xyz"} {
		if strings.Contains(string(raw), secret) {
			t.Fatalf("公开回显包含原始凭据 %q: %s", secret, raw)
		}
	}

	hook := notifyChannelOf(t, resp, "webhook")
	hookCfg, _ := hook["config"].(map[string]any)
	hookConfigured, _ := hook["configured"].(map[string]any)
	if hookCfg["secret"] != notify.MaskedCredential || hookConfigured["secret"] != true {
		t.Fatalf("webhook secret 应掩码并标示已配置: %+v", hook)
	}
	if hookCfg["url"] != "https://example.com/hook" {
		t.Fatalf("非敏感字段应原样回显: %+v", hookCfg)
	}

	tg := notifyChannelOf(t, resp, "telegram")
	tgCfg, _ := tg["config"].(map[string]any)
	tgConfigured, _ := tg["configured"].(map[string]any)
	if tgCfg["botToken"] != notify.MaskedCredential || tgConfigured["botToken"] != true {
		t.Fatalf("telegram botToken 应掩码并标示已配置: %+v", tg)
	}
}

// TestNotificationSettingsPreservesSecretOnOmission 校验再次保存省略 secret 时
// 沿用旧值，GET 仍标示已配置；前端回传掩码也不会清空旧密钥。
func TestNotificationSettingsPreservesSecretOnOmission(t *testing.T) {
	_, r := newNotifyTestHandler(t)
	first := `{"channels":[{"type":"webhook","enabled":true,"config":{"url":"https://example.com/hook","secret":"abc123"}}]}`
	if code, resp := doNotifyReq(t, r, http.MethodPut, "/api/notifications/settings", first); code != http.StatusOK {
		t.Fatalf("首次保存失败: %d %v", code, resp)
	}

	// 第二次保存仅提交 url，省略 secret：旧密钥应沿用。
	second := `{"channels":[{"type":"webhook","enabled":true,"config":{"url":"https://example.com/hook"}}]}`
	code, resp := doNotifyReq(t, r, http.MethodPut, "/api/notifications/settings", second)
	if code != http.StatusOK {
		t.Fatalf("省略 secret 保存失败: %d %v", code, resp)
	}
	hook := notifyChannelOf(t, resp, "webhook")
	hookCfg, _ := hook["config"].(map[string]any)
	hookConfigured, _ := hook["configured"].(map[string]any)
	if hookCfg["secret"] != notify.MaskedCredential || hookConfigured["secret"] != true {
		t.Fatalf("省略 secret 后旧密钥应沿用并标示已配置: %+v", hook)
	}

	// 前端把掩码原样回传时，后端沿用旧值而不是覆盖成掩码。
	third := `{"channels":[{"type":"webhook","enabled":true,"config":{"url":"https://example.com/hook","secret":"********"}}]}`
	code, resp = doNotifyReq(t, r, http.MethodPut, "/api/notifications/settings", third)
	if code != http.StatusOK {
		t.Fatalf("回传掩码保存失败: %d %v", code, resp)
	}
	hook = notifyChannelOf(t, resp, "webhook")
	hookConfigured, _ = hook["configured"].(map[string]any)
	if hookConfigured["secret"] != true {
		t.Fatalf("回传掩码后旧密钥应仍被保留: %+v", hook)
	}
}
