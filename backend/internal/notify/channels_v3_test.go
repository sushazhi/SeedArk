package notify

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestClawBotAndQQValidation(t *testing.T) {
	svc, _ := New("")
	// 微信 ClawBot 启用前必须扫码登录
	if err := svc.SaveChannels([]Channel{{Type: ChannelWeChatClawBot, Enabled: true, Config: map[string]string{"toUser": "wx_u1"}}}); err == nil {
		t.Fatal("wechatclawbot enabled without botToken should fail")
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelWeChatClawBot, Enabled: true, Config: map[string]string{"botToken": "tok", "baseUrl": "ftp://bad"}}}); err == nil {
		t.Fatal("wechatclawbot invalid baseUrl should fail")
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelWeChatClawBot, Enabled: true, Config: map[string]string{
		"botToken": "tok", "accountId": "acc", "toUser": "wx_u1", "baseUrl": "https://ilinkai.weixin.qq.com/",
	}}}); err != nil {
		t.Fatalf("valid wechatclawbot should pass: %v", err)
	}
	st := channelStatusOf(svc.Channels(), ChannelWeChatClawBot)
	if st.Config["baseUrl"] != "https://ilinkai.weixin.qq.com" ||
		st.Config["botToken"] != MaskedCredential || !st.Configured["botToken"] {
		t.Fatalf("unexpected wechatclawbot config: %+v", st)
	}

	// QQ 机器人：必须提供应用凭据和至少一个接收目标
	if err := svc.SaveChannels([]Channel{{Type: ChannelQQBot, Enabled: true, Config: map[string]string{"appId": "1024"}}}); err == nil {
		t.Fatal("qqbot without appSecret should fail")
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelQQBot, Enabled: true, Config: map[string]string{"appId": "1024", "appSecret": "sec"}}}); err == nil {
		t.Fatal("qqbot without openId or groupOpenId should fail")
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelQQBot, Enabled: true, Config: map[string]string{
		"appId": "1024", "appSecret": "sec", "openId": "U1", "targetType": "private", "junk": "x",
	}}}); err != nil {
		t.Fatalf("valid qqbot private should pass: %v", err)
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelQQBot, Enabled: true, Config: map[string]string{
		"appId": "1024", "appSecret": "sec", "groupOpenId": "G1", "targetType": "group",
	}}}); err != nil {
		t.Fatalf("valid qqbot group should pass: %v", err)
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelQQBot, Enabled: true, Config: map[string]string{
		"appId": "1024", "appSecret": "sec", "openId": "U1", "targetType": "group",
	}}}); err == nil {
		t.Fatal("qqbot group target without groupOpenId should fail")
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelQQBot, Enabled: true, Config: map[string]string{
		"appId": "1024", "appSecret": "sec", "openId": "U1", "targetType": "channel",
	}}}); err == nil {
		t.Fatal("qqbot invalid targetType should fail")
	}
}

func TestClawBotSavePreservesManagedCredentials(t *testing.T) {
	svc, _ := New("")
	svc.saveClawBotLogin("claw-token", "claw-account", "https://ilinkai.weixin.qq.com")
	if err := svc.SaveChannels([]Channel{{Type: ChannelWeChatClawBot, Enabled: true, Config: map[string]string{
		"toUser": "wx_explicit",
	}}}); err != nil {
		t.Fatalf("save should preserve managed credentials: %v", err)
	}
	st := channelStatusOf(svc.Channels(), ChannelWeChatClawBot)
	if st.Config["botToken"] != MaskedCredential || !st.Configured["botToken"] ||
		st.Config["accountId"] != "claw-account" || st.Config["toUser"] != "wx_explicit" {
		t.Fatalf("managed credentials were not preserved: %+v", st.Config)
	}
	if internal := internalChannelConfig(svc, ChannelWeChatClawBot); internal["botToken"] != "claw-token" {
		t.Fatalf("managed botToken was not retained in internal config: %+v", internal)
	}
}

func TestQQBotSender(t *testing.T) {
	var tokenBody map[string]string
	var gotPath, gotAuth string
	var sendBody map[string]any
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/app/getAppAccessToken":
			_ = json.NewDecoder(r.Body).Decode(&tokenBody)
			_, _ = w.Write([]byte(`{"access_token":"qq-token-1","expires_in":"7200"}`))
		case "/v2/groups/G123/messages":
			gotPath = r.URL.Path
			gotAuth = r.Header.Get("Authorization")
			_ = json.NewDecoder(r.Body).Decode(&sendBody)
			_, _ = w.Write([]byte(`{"id":"msg-1"}`))
		default:
			http.NotFound(w, r)
		}
	}))
	defer srv.Close()

	svc, _ := New("")
	svc.qqTokenBase = srv.URL
	svc.qqAPIBase = srv.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelQQBot, Enabled: true, Config: map[string]string{
		"appId": "1024", "appSecret": "sec", "openId": "U123", "groupOpenId": "G123",
	}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	if err := svc.TestChannel(ChannelQQBot); err != nil {
		t.Fatalf("test channel: %v", err)
	}
	if tokenBody["appId"] != "1024" || tokenBody["clientSecret"] != "sec" {
		t.Fatalf("unexpected QQ token request: %+v", tokenBody)
	}
	if gotPath != "/v2/groups/G123/messages" || gotAuth != "QQBot qq-token-1" {
		t.Fatalf("unexpected QQ send request: path=%s auth=%q", gotPath, gotAuth)
	}
	if content, _ := sendBody["content"].(string); !strings.Contains(content, "SeedArk 测试通知") {
		t.Fatalf("unexpected QQ content: %q", content)
	}
	if mt, _ := sendBody["msg_type"].(float64); mt != 0 {
		t.Fatalf("expected msg_type=0, got %v", sendBody["msg_type"])
	}

	// 显式选择单聊时即使填了群 OpenID 也走单聊接口
	var privatePath string
	srv2 := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/app/getAppAccessToken" {
			_, _ = w.Write([]byte(`{"access_token":"qq-token-2"}`))
			return
		}
		privatePath = r.URL.Path
		_, _ = w.Write([]byte(`{"id":"msg-2"}`))
	}))
	defer srv2.Close()
	svc.qqTokenBase = srv2.URL
	svc.qqAPIBase = srv2.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelQQBot, Enabled: true, Config: map[string]string{
		"appId": "1024", "appSecret": "sec", "openId": "U123", "groupOpenId": "G123", "targetType": "private",
	}}}); err != nil {
		t.Fatalf("save private: %v", err)
	}
	if err := svc.TestChannel(ChannelQQBot); err != nil {
		t.Fatalf("test private: %v", err)
	}
	if privatePath != "/v2/users/U123/messages" {
		t.Fatalf("expected private endpoint, got %q", privatePath)
	}
}

func TestWeChatClawBotSender(t *testing.T) {
	var gotPath, gotAuthType, gotAuth, gotUIN string
	var sendBody map[string]any
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/ilink/bot/sendmessage" {
			http.NotFound(w, r)
			return
		}
		gotPath = r.URL.Path
		gotAuthType = r.Header.Get("AuthorizationType")
		gotAuth = r.Header.Get("Authorization")
		gotUIN = r.Header.Get("X-WECHAT-UIN")
		_ = json.NewDecoder(r.Body).Decode(&sendBody)
		_, _ = w.Write([]byte(`{"message_id":7541515282856155784}`))
	}))
	defer srv.Close()

	svc, _ := New("")
	svc.clawbotBase = srv.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelWeChatClawBot, Enabled: true, Config: map[string]string{
		"botToken": "claw-token", "accountId": "acc-1", "toUser": "wx_user@im.wechat", "contextToken": "ctx-explicit",
	}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	if err := svc.TestChannel(ChannelWeChatClawBot); err != nil {
		t.Fatalf("test channel: %v", err)
	}
	if gotPath != "/ilink/bot/sendmessage" || gotAuthType != "ilink_bot_token" || gotAuth != "Bearer claw-token" || gotUIN == "" {
		t.Fatalf("unexpected clawbot headers: path=%s type=%q auth=%q uin=%q", gotPath, gotAuthType, gotAuth, gotUIN)
	}
	msg, _ := sendBody["msg"].(map[string]any)
	if msg["from_user_id"] != "" || msg["to_user_id"] != "wx_user@im.wechat" || msg["context_token"] != "ctx-explicit" {
		t.Fatalf("unexpected clawbot msg: %+v", msg)
	}
	if mt, _ := msg["message_type"].(float64); mt != 2 {
		t.Fatalf("expected message_type=2, got %v", msg["message_type"])
	}
	items, _ := msg["item_list"].([]any)
	if len(items) != 1 {
		t.Fatalf("unexpected item_list: %+v", msg["item_list"])
	}
	item, _ := items[0].(map[string]any)
	textItem, _ := item["text_item"].(map[string]any)
	if text, _ := textItem["text"].(string); !strings.Contains(text, "SeedArk 测试通知") {
		t.Fatalf("unexpected clawbot text: %q", text)
	}
	baseInfo, _ := sendBody["base_info"].(map[string]any)
	if baseInfo["channel_version"] != clawBotChannelVersion {
		t.Fatalf("unexpected base_info: %+v", baseInfo)
	}

	// 未显式配置接收用户时，自动使用轮询记录的最近互动用户及 context_token
	svc.clawMu.Lock()
	svc.clawState.KnownTargets["wx_polled"] = clawBotTargetState{UserID: "wx_polled", LastActive: time.Now().Unix()}
	svc.clawState.ContextTokens["wx_polled"] = "ctx-polled"
	svc.clawMu.Unlock()
	if err := svc.SaveChannels([]Channel{{Type: ChannelWeChatClawBot, Enabled: true, Config: map[string]string{
		"botToken": "claw-token", "accountId": "acc-1",
	}}}); err != nil {
		t.Fatalf("save without target: %v", err)
	}
	sendBody = nil
	if err := svc.TestChannel(ChannelWeChatClawBot); err != nil {
		t.Fatalf("test with polled target: %v", err)
	}
	msg, _ = sendBody["msg"].(map[string]any)
	if msg["to_user_id"] != "wx_polled" || msg["context_token"] != "ctx-polled" {
		t.Fatalf("expected polled target and context token, got %+v", msg)
	}
}

func TestClawBotQRLoginAndLogout(t *testing.T) {
	var confirmed atomic.Bool
	var qrURL, baseURL string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/ilink/bot/get_bot_qrcode" {
			if r.URL.Query().Get("bot_type") != "3" {
				t.Errorf("expected bot_type=3, got %q", r.URL.RawQuery)
			}
			if r.Header.Get("Authorization") != "" {
				t.Errorf("qrcode request should not be authenticated")
			}
			_, _ = w.Write([]byte(`{"ret":0,"qrcode":"qr-1","qrcode_url":"https://liteapp.weixin.qq.com/q/x?qrcode=qr-1"}`))
			return
		}
		if r.URL.Path == "/ilink/bot/get_qrcode_status" {
			if r.URL.Query().Get("qrcode") != "qr-1" {
				t.Errorf("unexpected qrcode query: %q", r.URL.RawQuery)
			}
			if confirmed.Load() {
				_ = json.NewEncoder(w).Encode(map[string]any{
					"status": "confirmed", "bot_token": "qr-token", "account_id": "qr-account", "baseurl": baseURL,
				})
			} else {
				_, _ = w.Write([]byte(`{"status":"waiting"}`))
			}
			return
		}
		http.NotFound(w, r)
	}))
	defer srv.Close()
	baseURL = srv.URL
	qrURL = "https://liteapp.weixin.qq.com/q/x?qrcode=qr-1"

	dir := t.TempDir()
	svc, err := New(dir)
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	svc.clawPollDisabled = true
	svc.clawbotBase = srv.URL

	st, err := svc.ClawBotRefreshQRCode()
	if err != nil {
		t.Fatalf("refresh qrcode: %v", err)
	}
	if st.Connected || st.QRCode != "qr-1" || st.QRCodeURL != qrURL || st.QRCodeStatus != "waiting" {
		t.Fatalf("unexpected qrcode status: %+v", st)
	}
	st = svc.ClawBotStatus(true)
	if st.Connected || st.QRCodeStatus != "waiting" {
		t.Fatalf("waiting status mismatch: %+v", st)
	}

	confirmed.Store(true)
	st = svc.ClawBotStatus(true)
	if !st.Connected || st.AccountID != "qr-account" || st.BaseURL != srv.URL {
		t.Fatalf("expected connected after scan, got %+v", st)
	}
	if st.QRCode != "" || st.QRCodeURL != "" {
		t.Fatalf("qrcode should clear after login: %+v", st)
	}
	cfg := channelStatusOf(svc.Channels(), ChannelWeChatClawBot)
	if cfg.Config["botToken"] != MaskedCredential || !cfg.Configured["botToken"] ||
		cfg.Config["accountId"] != "qr-account" || cfg.Config["baseUrl"] != srv.URL {
		t.Fatalf("login credentials not saved: %+v", cfg.Config)
	}
	if internal := internalChannelConfig(svc, ChannelWeChatClawBot); internal["botToken"] != "qr-token" {
		t.Fatalf("login botToken not retained in internal config: %+v", internal)
	}
	// 重新加载确认登录状态持久化
	reloaded, err := New(dir)
	if err != nil {
		t.Fatalf("reload: %v", err)
	}
	rCfg := internalChannelConfig(reloaded, ChannelWeChatClawBot)
	if rCfg["botToken"] != "qr-token" || rCfg["accountId"] != "qr-account" {
		t.Fatalf("credentials not persisted across restart: %+v", rCfg)
	}

	loggedOut := svc.ClawBotLogout()
	if loggedOut.Connected {
		t.Fatalf("logout should clear connection: %+v", loggedOut)
	}
	loggedOutStatus := channelStatusOf(svc.Channels(), ChannelWeChatClawBot)
	if loggedOutStatus.Config["botToken"] != "" || loggedOutStatus.Config["accountId"] != "" {
		t.Fatalf("logout should clear credentials: %+v", loggedOutStatus.Config)
	}
}

func TestClawBotPollingDiscoversTargetAndContext(t *testing.T) {
	var calls atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/ilink/bot/getupdates" {
			http.NotFound(w, r)
			return
		}
		if r.Header.Get("Authorization") != "Bearer poll-token" {
			t.Errorf("unexpected poll auth: %q", r.Header.Get("Authorization"))
		}
		var body map[string]any
		_ = json.NewDecoder(r.Body).Decode(&body)
		if calls.Add(1) == 1 {
			_, _ = w.Write([]byte(`{"ret":0,"get_updates_buf":"buf-1","msgs":[{"msg_id":"m1","from_user":{"user_id":"wx_from","name":"小明"},"context_token":"ctx-1"}]}`))
			return
		}
		// 第二轮长轮询等待客户端取消，便于测试结束停止轮询
		<-r.Context().Done()
	}))
	defer srv.Close()

	svc, _ := New("")
	svc.clawbotBase = srv.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelWeChatClawBot, Enabled: false, Config: map[string]string{
		"botToken": "poll-token", "accountId": "acc-1", "baseUrl": srv.URL,
	}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	svc.StartClawBotPolling()
	defer svc.StopClawBotPolling()

	deadline := time.Now().Add(3 * time.Second)
	var st ClawBotStatus
	for {
		st = svc.ClawBotStatus(false)
		if len(st.KnownTargets) == 1 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("known target not discovered in time: %+v", st)
		}
		time.Sleep(15 * time.Millisecond)
	}
	if st.KnownTargets[0].UserID != "wx_from" || st.KnownTargets[0].Username != "小明" {
		t.Fatalf("unexpected known target: %+v", st.KnownTargets)
	}
	if st.DefaultTarget != "wx_from" {
		t.Fatalf("expected default target fallback to known target, got %q", st.DefaultTarget)
	}
	target, contextToken := svc.resolveClawBotTarget(map[string]string{})
	if target != "wx_from" || contextToken != "ctx-1" {
		t.Fatalf("unexpected resolved target: %q %q", target, contextToken)
	}
	svc.clawMu.Lock()
	syncBuf := svc.clawState.SyncBuf
	svc.clawMu.Unlock()
	if syncBuf != "buf-1" {
		t.Fatalf("expected poll cursor persisted in state, got %q", syncBuf)
	}
}

func TestClawBotPollOnceParsesNestedMessage(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		raw, _ := io.ReadAll(r.Body)
		if !strings.Contains(string(raw), `"channel_version":"`+clawBotChannelVersion+`"`) {
			t.Errorf("missing base_info channel_version: %s", raw)
		}
		_, _ = w.Write([]byte(`{"msgs":[{"message":{"from_user_id":"wx_plain","context_token":"ctx-plain"}}],"sync_buf":"buf-plain"}`))
	}))
	defer srv.Close()
	svc, _ := New("")
	updates, next, hasNext, err := svc.clawbotPollOnce(context.Background(), srv.URL, "tok", "old")
	if err != nil {
		t.Fatalf("poll once: %v", err)
	}
	if len(updates) != 1 || updates[0].UserID != "wx_plain" || updates[0].ContextToken != "ctx-plain" {
		t.Fatalf("unexpected updates: %+v", updates)
	}
	if !hasNext || next != "buf-plain" {
		t.Fatalf("unexpected cursor: hasNext=%v next=%q", hasNext, next)
	}
}
