package notify

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"sync"
	"testing"
)

func TestDingTalkQRCodeBindFlow(t *testing.T) {
	var mu sync.Mutex
	pollCount := 0

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		switch r.URL.Path {
		case "/app/registration/init":
			var body map[string]string
			_ = json.NewDecoder(r.Body).Decode(&body)
			if body["source"] != dingTalkRegistrationSource {
				http.Error(w, "bad source", http.StatusBadRequest)
				return
			}
			_, _ = w.Write([]byte(`{"errcode":0,"nonce":"dt-nonce-1"}`))
		case "/app/registration/begin":
			var body map[string]string
			_ = json.NewDecoder(r.Body).Decode(&body)
			if body["nonce"] != "dt-nonce-1" {
				http.Error(w, "bad nonce", http.StatusBadRequest)
				return
			}
			_, _ = w.Write([]byte(`{"errcode":0,"device_code":"dt-device-1","verification_uri_complete":"https://open.dingtalk.com/scan?code=abc","interval":5,"expires_in":7200}`))
		case "/app/registration/poll":
			var body map[string]string
			_ = json.NewDecoder(r.Body).Decode(&body)
			if body["device_code"] != "dt-device-1" {
				http.Error(w, "bad device code", http.StatusBadRequest)
				return
			}
			mu.Lock()
			pollCount++
			count := pollCount
			mu.Unlock()
			if count == 1 {
				_, _ = w.Write([]byte(`{"errcode":0,"status":"WAITING"}`))
				return
			}
			_, _ = w.Write([]byte(`{"errcode":0,"status":"SUCCESS","client_id":"ding-client-1","client_secret":"ding-secret-1"}`))
		default:
			http.NotFound(w, r)
		}
	}))
	defer srv.Close()

	dir := t.TempDir()
	svc, err := New(dir)
	if err != nil {
		t.Fatalf("new: %v", err)
	}
	svc.dingtalkAuthBase = srv.URL

	qrStatus, err := svc.DingTalkAuthRefreshQRCode()
	if err != nil {
		t.Fatalf("refresh qr: %v", err)
	}
	if qrStatus.Connected || qrStatus.QRCodeStatus != dingTalkQRCodeStatusWaiting || qrStatus.QRCodeURL != "https://open.dingtalk.com/scan?code=abc" {
		t.Fatalf("unexpected qr status: %+v", qrStatus)
	}
	pending := svc.DingTalkAuthStatus(true)
	if pending.Connected || pending.QRCodeStatus != dingTalkQRCodeStatusWaiting || pending.Message != "" {
		t.Fatalf("unexpected pending status: %+v", pending)
	}
	svc.dingtalkMu.Lock()
	svc.dingtalkState.NextPollAt = 0
	svc.dingtalkMu.Unlock()
	done := svc.DingTalkAuthStatus(true)
	if !done.Connected || done.ClientID != "ding-client-1" || done.QRCodeURL != "" {
		t.Fatalf("unexpected connected status: %+v", done)
	}
	cfg := svc.dingtalkConfig()
	if cfg["clientId"] != "ding-client-1" || cfg["clientSecret"] != "ding-secret-1" {
		t.Fatalf("unexpected dingtalk config: %+v", cfg)
	}

	reloaded, err := New(dir)
	if err != nil {
		t.Fatalf("reload: %v", err)
	}
	if got := reloaded.DingTalkAuthStatus(false); !got.Connected || got.ClientID != "ding-client-1" {
		t.Fatalf("dingtalk qr login was not persisted: %+v", got)
	}
	// 启用应用机器人时必须提供接收目标。
	if err := reloaded.SaveChannels([]Channel{{Type: ChannelDingTalk, Enabled: true, Config: map[string]string{}}}); err == nil {
		t.Fatal("enabled dingtalk app mode should require a delivery target")
	}
	if err := reloaded.SaveChannels([]Channel{{Type: ChannelDingTalk, Enabled: true, Config: map[string]string{"userId": "staff-1"}}}); err != nil {
		t.Fatalf("save with preserved dingtalk credentials: %v", err)
	}
	saved := channelStatusOf(reloaded.Channels(), ChannelDingTalk)
	if saved.Config["clientId"] != "ding-client-1" ||
		saved.Config["clientSecret"] != MaskedCredential || !saved.Configured["clientSecret"] ||
		saved.Config["userId"] != "staff-1" {
		t.Fatalf("managed dingtalk credentials were not preserved: %+v", saved.Config)
	}
	if internal := internalChannelConfig(reloaded, ChannelDingTalk); internal["clientSecret"] != "ding-secret-1" {
		t.Fatalf("managed dingtalk clientSecret was not retained in internal config: %+v", internal)
	}

	out := reloaded.DingTalkAuthLogout()
	if out.Connected || out.ClientID != "" || out.UserID != "staff-1" {
		t.Fatalf("unexpected logout status: %+v", out)
	}
	if err := reloaded.SaveChannels([]Channel{{Type: ChannelDingTalk, Enabled: true, Config: map[string]string{"userId": "staff-1"}}}); err == nil {
		t.Fatal("after logout dingtalk webhook should be required again")
	}
}

func TestDingTalkAppRobotSend(t *testing.T) {
	var mu sync.Mutex
	paths := []string{}
	var tokenBody map[string]string
	var robotPayload map[string]any
	var tokenHeader string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		mu.Lock()
		paths = append(paths, r.URL.Path)
		mu.Unlock()
		switch r.URL.Path {
		case "/v1.0/oauth2/accessToken":
			_ = json.NewDecoder(r.Body).Decode(&tokenBody)
			_, _ = w.Write([]byte(`{"accessToken":"ding-token-1","expireIn":7200}`))
		case "/v1.0/robot/oToMessages/batchSend", "/v1.0/robot/groupMessages/send":
			tokenHeader = r.Header.Get("x-acs-dingtalk-access-token")
			_ = json.NewDecoder(r.Body).Decode(&robotPayload)
			_, _ = w.Write([]byte(`{"processQueryKey":"pq-1"}`))
		default:
			http.NotFound(w, r)
		}
	}))
	defer srv.Close()

	svc, _ := New("")
	svc.dingtalkAPIBase = srv.URL
	n := Notification{ID: "n1", Title: "下载完成", Message: "任务已下载完成", Time: 1700000000}

	if err := svc.sendDingTalk(context.Background(), map[string]string{
		"clientId":     "ding-client-1",
		"clientSecret": "ding-secret-1",
		"userId":       "staff-1",
	}, n); err != nil {
		t.Fatalf("send user robot message: %v", err)
	}
	if tokenBody["appKey"] != "ding-client-1" || tokenBody["appSecret"] != "ding-secret-1" {
		t.Fatalf("unexpected token body: %+v", tokenBody)
	}
	if tokenHeader != "ding-token-1" || robotPayload["robotCode"] != "ding-client-1" || robotPayload["msgKey"] != "sampleMarkdown" {
		t.Fatalf("unexpected robot payload: header=%q payload=%+v", tokenHeader, robotPayload)
	}
	userIDs, _ := robotPayload["userIds"].([]any)
	if len(userIDs) != 1 || userIDs[0] != "staff-1" {
		t.Fatalf("unexpected userIds: %+v", robotPayload)
	}
	if _, ok := robotPayload["openConversationId"]; ok {
		t.Fatalf("user send should not include openConversationId: %+v", robotPayload)
	}

	robotPayload = nil
	if err := svc.sendDingTalk(context.Background(), map[string]string{
		"clientId":           "ding-client-1",
		"clientSecret":       "ding-secret-1",
		"targetType":         "group",
		"openConversationId": "cid-group-1",
	}, n); err != nil {
		t.Fatalf("send group robot message: %v", err)
	}
	if robotPayload["openConversationId"] != "cid-group-1" {
		t.Fatalf("unexpected group payload: %+v", robotPayload)
	}
	if _, ok := robotPayload["userIds"]; ok {
		t.Fatalf("group send should not include userIds: %+v", robotPayload)
	}
	mu.Lock()
	defer mu.Unlock()
	if len(paths) != 4 || paths[0] != "/v1.0/oauth2/accessToken" || paths[1] != "/v1.0/robot/oToMessages/batchSend" || paths[3] != "/v1.0/robot/groupMessages/send" {
		t.Fatalf("unexpected request paths: %+v", paths)
	}
}
