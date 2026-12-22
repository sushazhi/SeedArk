package qbittorrent

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/driver"
)

// sessionPrefRecorder 记录 setPreferences 请求体的假下载器：
// 按路径回固定偏好，写请求把表单存下来供断言。
type sessionPrefRecorder struct {
	server   *httptest.Server
	lastBody map[string]any
}

func newSessionPrefRecorder(t *testing.T, prefs string) *sessionPrefRecorder {
	t.Helper()
	r := &sessionPrefRecorder{}
	r.server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		switch req.URL.Path {
		case "/api/v2/app/preferences":
			w.Header().Set("Content-Type", "application/json")
			_, _ = w.Write([]byte(prefs))
		case "/api/v2/transfer/info":
			w.Header().Set("Content-Type", "application/json")
			_, _ = w.Write([]byte(`{}`))
		case "/api/v2/app/version":
			_, _ = w.Write([]byte("v5.0.0"))
		case "/api/v2/app/setPreferences":
			_ = req.ParseForm()
			raw := req.FormValue("json")
			body := map[string]any{}
			if raw != "" {
				if err := json.Unmarshal([]byte(raw), &body); err != nil {
					t.Fatalf("setPreferences 提交体不是合法 JSON: %v", err)
				}
			}
			r.lastBody = body
			_, _ = w.Write([]byte("Ok."))
		default:
			http.NotFound(w, req)
		}
	}))
	t.Cleanup(r.server.Close)
	return r
}

// TestSessionIdleSeedingLimitReadsInactiveKey 回归 #1：
// 面板的「闲置做种上限」必须读写 max_inactive_seeding_time(_enabled)，
// 而不是总做种时长 max_seeding_time(_enabled)。
func TestSessionIdleSeedingLimitReadsInactiveKey(t *testing.T) {
	rec := newSessionPrefRecorder(t, `{
		"max_inactive_seeding_time": 20,
		"max_inactive_seeding_time_enabled": true,
		"max_seeding_time": 90,
		"max_seeding_time_enabled": false
	}`)
	c, err := New(rec.server.URL, "", "")
	if err != nil {
		t.Fatalf("创建客户端失败: %v", err)
	}

	sess, err := c.GetSession(context.Background())
	if err != nil {
		t.Fatalf("GetSession 失败: %v", err)
	}
	if sess.IdleSeedingLimit != 20 {
		t.Errorf("IdleSeedingLimit = %d，期望读取 max_inactive_seeding_time=20（而非 max_seeding_time=90）", sess.IdleSeedingLimit)
	}
	if !sess.IdleSeedingLimitEnabled {
		t.Error("IdleSeedingLimitEnabled = false，期望读取 max_inactive_seeding_time_enabled=true")
	}

	limit := int64(45)
	enabled := true
	err = c.SetSession(context.Background(), driver.SessionPatch{
		IdleSeedingLimit:        &limit,
		IdleSeedingLimitEnabled: &enabled,
	})
	if err != nil {
		t.Fatalf("SetSession 失败: %v", err)
	}
	if rec.lastBody == nil {
		t.Fatal("未捕获到 setPreferences 写请求")
	}
	if got, ok := rec.lastBody["max_inactive_seeding_time"]; !ok || got != float64(45) {
		t.Errorf("max_inactive_seeding_time = %v，期望 45", rec.lastBody["max_inactive_seeding_time"])
	}
	if got, ok := rec.lastBody["max_inactive_seeding_time_enabled"]; !ok || got != true {
		t.Errorf("max_inactive_seeding_time_enabled = %v，期望 true", rec.lastBody["max_inactive_seeding_time_enabled"])
	}
	// 总做种时长键不得被本次改动顺带写入
	if _, leaked := rec.lastBody["max_seeding_time"]; leaked {
		t.Errorf("误写 max_seeding_time=%v，应只写 max_inactive_seeding_time", rec.lastBody["max_seeding_time"])
	}
	if _, leaked := rec.lastBody["max_seeding_time_enabled"]; leaked {
		t.Errorf("误写 max_seeding_time_enabled=%v，应只写 max_inactive_seeding_time_enabled", rec.lastBody["max_seeding_time_enabled"])
	}
}

// TestEncryptionMapping 回归 #6：加密枚举语义不得倒置。
// qB 0=允许 / 1=强制 / 2=禁用；Transmission 侧 required / preferred / tolerated。
// tolerated 写 0（Prefer）；2（禁用）与 tolerated 不等价，读回取最接近的 preferred。
func TestEncryptionMapping(t *testing.T) {
	readCases := map[int64]string{
		0: "preferred", // 允许加密 ≈ preferred
		1: "required",
		2: "preferred", // 禁用加密不归入 tolerated，退化为最接近的允许档
	}
	for qb, want := range readCases {
		if got := mapEncryption(qb); got != want {
			t.Errorf("mapEncryption(%d) = %q，期望 %q", qb, got, want)
		}
	}
	if got := mapEncryption(2); got == "tolerated" {
		t.Error("qB 2（禁用加密）不得读成 tolerated")
	}

	writeCases := map[string]int64{
		"required":  1,
		"tolerated": 0, // 允许加密+明文 → Prefer(0)
		"preferred": 0,
		"":          0,
	}
	for tr, want := range writeCases {
		if got := unmapEncryption(tr); got != want {
			t.Errorf("unmapEncryption(%q) = %d，期望 %d", tr, got, want)
		}
	}
	// 写侧任何语义都不得产出 2（禁用加密）
	for _, tr := range []string{"required", "preferred", "tolerated", ""} {
		if got := unmapEncryption(tr); got == 2 {
			t.Errorf("unmapEncryption(%q) 不得返回 2", tr)
		}
	}

	// 读回一致：写出去的值再读回来，必须仍是同一个 Transmission 语义档位
	for _, tr := range []string{"required", "preferred", "tolerated"} {
		back := mapEncryption(unmapEncryption(tr))
		if tr == "tolerated" {
			// tolerated 无 qB 对应档，写 0 后读回为 preferred（已知差异，见注释）
			if back != "preferred" {
				t.Errorf("tolerated 往返后 = %q，期望退化为 preferred", back)
			}
			continue
		}
		if back != tr {
			t.Errorf("加密语义 %q 往返后 = %q，期望保持 %q", tr, back, tr)
		}
	}
}
