package notify

import (
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

func shrinkClawBotTimings(t *testing.T) {
	t.Helper()
	prevWindow, prevGap, prevDelays := clawBotBatchWindow, clawBotMinSendGap, clawBotRetryDelays
	clawBotBatchWindow = 20 * time.Millisecond
	clawBotMinSendGap = 10 * time.Millisecond
	clawBotRetryDelays = []time.Duration{10 * time.Millisecond}
	t.Cleanup(func() {
		clawBotBatchWindow, clawBotMinSendGap, clawBotRetryDelays = prevWindow, prevGap, prevDelays
	})
}

// 同一突发窗口内的多条通知应合并成一条消息发送；首次 5xx 后应自动重试并成功。
func TestClawBotBatchDeliveryMergesAndRetries(t *testing.T) {
	shrinkClawBotTimings(t)

	var mu sync.Mutex
	var texts []string
	var attempts atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/ilink/bot/sendmessage" {
			http.NotFound(w, r)
			return
		}
		body, _ := io.ReadAll(r.Body)
		var payload struct {
			Msg struct {
				ItemList []struct {
					TextItem struct {
						Text string `json:"text"`
					} `json:"text_item"`
				} `json:"item_list"`
			} `json:"msg"`
		}
		_ = json.Unmarshal(body, &payload)
		mu.Lock()
		if len(payload.Msg.ItemList) > 0 {
			texts = append(texts, payload.Msg.ItemList[0].TextItem.Text)
		}
		mu.Unlock()
		if attempts.Add(1) == 1 {
			http.Error(w, `{"errmsg":"busy"}`, http.StatusBadGateway)
			return
		}
		_, _ = w.Write([]byte(`{"message_id":7541515282856155784}`))
	}))
	defer srv.Close()

	svc, _ := New("")
	svc.clawbotBase = srv.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelWeChatClawBot, Enabled: true, Config: map[string]string{
		"botToken": "claw-token", "accountId": "acc-1", "toUser": "wx_user@im.wechat",
	}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	for _, title := range []string{"下载完成 A", "下载完成 B", "任务出错 C"} {
		svc.Add(Notification{
			Level:   LevelInfo,
			Title:   title,
			Message: title + " 的详情",
		})
	}
	waitChannelStatus(t, svc, ChannelWeChatClawBot, func(st ChannelStatus) bool {
		return st.LastDeliveredAt > 0 && st.LastError == ""
	})
	if got := attempts.Load(); got != 2 {
		messages := map[string]any{"attempts": got, "texts": texts}
		t.Fatalf("expected one merged send plus one retry, got %+v", messages)
	}
	mu.Lock()
	defer mu.Unlock()
	if len(texts) != 2 {
		t.Fatalf("expected 2 recorded texts, got %d", len(texts))
	}
	merged := texts[1]
	if !strings.Contains(merged, "SeedArk 通知（3 条）") ||
		!strings.Contains(merged, "下载完成 A") || !strings.Contains(merged, "下载完成 B") || !strings.Contains(merged, "任务出错 C") {
		t.Fatalf("expected merged notification text, got %q", merged)
	}
}

// ret=-2 同时表示令牌过期与配额/限流：按令牌年龄给出不同提示，且不重试；
// 轮询记录的新令牌优先于配置里残留的旧令牌。
func TestClawBotRet2MessageHintsAndFreshTokenPreference(t *testing.T) {
	var gotContextToken atomic.Value
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		var payload struct {
			Msg map[string]any `json:"msg"`
		}
		_ = json.Unmarshal(body, &payload)
		if tok, _ := payload.Msg["context_token"].(string); tok != "" {
			gotContextToken.Store(tok)
		}
		_, _ = w.Write([]byte(`{"ret":-2,"errmsg":"prepare failed"}`))
	}))
	defer srv.Close()

	svc, _ := New("")
	svc.clawbotBase = srv.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelWeChatClawBot, Enabled: true, Config: map[string]string{
		"botToken": "claw-token", "accountId": "acc-1", "toUser": "wx_user@im.wechat", "contextToken": "ctx-config-old",
	}}}); err != nil {
		t.Fatalf("save: %v", err)
	}

	// 令牌已超过 stale 阈值：提示会话令牌可能过期。
	svc.clawMu.Lock()
	svc.clawState.ContextTokens["wx_user@im.wechat"] = "ctx-stale"
	svc.clawState.ContextUpdatedAt["wx_user@im.wechat"] = time.Now().Add(-24 * time.Hour).Unix()
	svc.clawMu.Unlock()
	err := svc.TestChannel(ChannelWeChatClawBot)
	if err == nil || !strings.Contains(err.Error(), "过期") {
		t.Fatalf("expected stale token hint, got %v", err)
	}
	if clawBotRetryable(err) {
		t.Fatalf("ret=-2 should not be retried: %v", err)
	}
	if tok, _ := gotContextToken.Load().(string); tok != "ctx-stale" {
		t.Fatalf("expected poller token to take precedence over config, got %q", tok)
	}

	// 令牌来自最近互动：提示 24 小时配额/限流。
	svc.clawMu.Lock()
	svc.clawState.ContextTokens["wx_user@im.wechat"] = "ctx-fresh"
	svc.clawState.ContextUpdatedAt["wx_user@im.wechat"] = time.Now().Unix()
	svc.clawMu.Unlock()
	err = svc.TestChannel(ChannelWeChatClawBot)
	if err == nil || !strings.Contains(err.Error(), "10 条") || strings.Contains(err.Error(), "可能已过期") {
		t.Fatalf("expected quota/rate limit hint, got %v", err)
	}
}

// 长轮询返回 401 时应识别为登录过期：停止轮询、清理凭据并在状态里提示重新扫码。
func TestClawBotPollSessionExpiredStopsAndPromptsRelogin(t *testing.T) {
	var calls atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		calls.Add(1)
		http.Error(w, `{"ret":-14,"errmsg":"session expired"}`, http.StatusUnauthorized)
	}))
	defer srv.Close()

	svc, _ := New(t.TempDir())
	svc.clawbotBase = srv.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelWeChatClawBot, Enabled: true, Config: map[string]string{
		"botToken": "expired-token", "accountId": "acc-1", "baseUrl": srv.URL,
	}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	svc.StartClawBotPolling()
	defer svc.StopClawBotPolling()

	deadline := time.Now().Add(3 * time.Second)
	var st ClawBotStatus
	for {
		st = svc.ClawBotStatus(false)
		if !st.Connected && strings.Contains(st.Message, "过期") {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("expected session expired status, got %+v", st)
		}
		time.Sleep(10 * time.Millisecond)
	}
	if cfg := internalChannelConfig(svc, ChannelWeChatClawBot); cfg["botToken"] != "" {
		t.Fatalf("expired botToken should be cleared, got %q", cfg["botToken"])
	}
	after := calls.Load()
	time.Sleep(200 * time.Millisecond)
	if got := calls.Load(); got != after {
		t.Fatalf("polling should stop after session expiry: before=%d after=%d", after, got)
	}
}
