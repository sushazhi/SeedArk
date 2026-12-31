package notify

import (
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"
	"unicode/utf8"
)

func TestAddListPersistence(t *testing.T) {
	dir := t.TempDir()
	svc, err := New(dir)
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	first := svc.Add(Notification{Level: LevelInfo, Category: CategorySystem, Title: "first", Message: "m1"})
	if first == nil || first.ID == "" {
		t.Fatalf("Add returned %#v", first)
	}
	second := svc.Add(Notification{Level: LevelWarning, Category: CategoryPolicy, Title: "second", Message: "m2", Params: map[string]string{"rule": "r1"}})

	res := svc.List(ListQuery{})
	if len(res.Items) != 2 || res.Unread != 2 || res.Total != 2 {
		t.Fatalf("unexpected list: %+v", res)
	}
	if res.Items[0].ID != second.ID || res.Items[1].ID != first.ID {
		t.Fatalf("expected newest first, got %s then %s", res.Items[0].ID, res.Items[1].ID)
	}
	if res.Items[0].Params["rule"] != "r1" {
		t.Fatalf("params not persisted in result: %+v", res.Items[0])
	}

	if n := svc.SetRead([]string{first.ID}, true); n != 1 {
		t.Fatalf("expected 1 marked read, got %d", n)
	}
	res = svc.List(ListQuery{Filter: "unread"})
	if len(res.Items) != 1 || res.Items[0].ID != second.ID || res.Unread != 1 || res.Total != 1 {
		t.Fatalf("unread filter failed: %+v", res)
	}
	if cat := svc.List(ListQuery{Category: CategoryPolicy}); len(cat.Items) != 1 || cat.Items[0].ID != second.ID || cat.Unread != 1 {
		t.Fatalf("category filter failed: %+v", cat)
	}

	// 重新加载验证持久化（读状态、参数、分类）
	reloaded, err := New(dir)
	if err != nil {
		t.Fatalf("reload: %v", err)
	}
	r2 := reloaded.List(ListQuery{})
	if len(r2.Items) != 2 || r2.Unread != 1 || r2.Items[1].Read != true || r2.Items[1].ID != first.ID {
		t.Fatalf("reloaded state mismatch: %+v", r2)
	}
}

func TestMaxItemsTrimmed(t *testing.T) {
	svc, _ := New("")
	svc.max = 2
	a := svc.Add(Notification{Title: "a"})
	b := svc.Add(Notification{Title: "b"})
	c := svc.Add(Notification{Title: "c"})
	res := svc.List(ListQuery{})
	if len(res.Items) != 2 || res.Items[0].ID != c.ID || res.Items[1].ID != b.ID {
		t.Fatalf("expected latest two (c,b), got %+v", res.Items)
	}
	if svc.Delete(a.ID) {
		t.Fatalf("trimmed notification should not exist")
	}
}

func TestDuplicateSuppressed(t *testing.T) {
	svc, _ := New("")
	n1 := svc.Add(Notification{Title: "first", DedupeKey: "k", DedupeWindow: time.Hour})
	if n1 == nil {
		t.Fatal("first add should succeed")
	}
	if n2 := svc.Add(Notification{Title: "second", DedupeKey: "k", DedupeWindow: time.Hour}); n2 != nil {
		t.Fatal("duplicate within window should be suppressed")
	}
	if n3 := svc.Add(Notification{Title: "other", DedupeKey: "k2", DedupeWindow: time.Hour}); n3 == nil {
		t.Fatal("different key should succeed")
	}
	if n4 := svc.Add(Notification{Title: "no window", DedupeKey: "k"}); n4 == nil {
		t.Fatal("empty window should not suppress")
	}
}

// 高基数 DedupeKey 必须受上限约束：只删 24h 前的条目时，一天内不断新增的 key
// 一条也删不掉，去重表会无界增长。超限后应淘汰最旧条目，保留最新的 key 仍能去重。
func TestDedupeMapIsBounded(t *testing.T) {
	svc, _ := New("")
	for i := 0; i < dedupeMaxEntries*3; i++ {
		svc.Add(Notification{Title: "err", DedupeKey: fmt.Sprintf("torrent-error:%d", i), DedupeWindow: time.Hour})
	}
	svc.mu.Lock()
	size := len(svc.dedupe)
	svc.mu.Unlock()
	if size > dedupeMaxEntries {
		t.Fatalf("去重表超出上限: want<=%d got=%d", dedupeMaxEntries, size)
	}
	// 最新的 key 仍应处于去重窗口内
	latest := fmt.Sprintf("torrent-error:%d", dedupeMaxEntries*3-1)
	svc.mu.Lock()
	_, kept := svc.dedupe[latest]
	svc.mu.Unlock()
	if !kept {
		t.Fatal("最新 key 不应被淘汰")
	}
	if n := svc.Add(Notification{Title: "err again", DedupeKey: latest, DedupeWindow: time.Hour}); n != nil {
		t.Fatal("最新 key 应仍在去重窗口内")
	}
}

func TestReadDeleteClear(t *testing.T) {
	svc, _ := New("")
	a := svc.Add(Notification{Title: "a"})
	b := svc.Add(Notification{Title: "b"})
	c := svc.Add(Notification{Title: "c"})

	if n := svc.SetRead([]string{a.ID, b.ID}, true); n != 2 {
		t.Fatalf("expected 2 updated, got %d", n)
	}
	if n := svc.SetRead([]string{a.ID}, false); n != 1 {
		t.Fatalf("expected 1 unmark, got %d", n)
	}
	if sum := svc.Summary(); sum.Unread != 2 || sum.Total != 3 {
		t.Fatalf("summary mismatch: %+v", sum)
	}
	if n := svc.MarkAllRead(); n != 2 {
		t.Fatalf("expected 2 marked, got %d", n)
	}
	if sum := svc.Summary(); sum.Unread != 0 {
		t.Fatalf("expected 0 unread, got %d", sum.Unread)
	}
	svc.SetRead([]string{c.ID}, false)
	if n := svc.Clear("read"); n != 2 {
		t.Fatalf("expected 2 read cleared, got %d", n)
	}
	if res := svc.List(ListQuery{}); len(res.Items) != 1 || res.Items[0].ID != c.ID {
		t.Fatalf("remaining should be c: %+v", res.Items)
	}
	if n := svc.Clear("all"); n != 1 {
		t.Fatalf("expected 1 cleared, got %d", n)
	}
	if res := svc.List(ListQuery{}); len(res.Items) != 0 || res.Items == nil {
		t.Fatalf("expected empty non-nil list, got %#v", res.Items)
	}
}

func channelStatusOf(settings Settings, typ string) ChannelStatus {
	for _, ch := range settings.Channels {
		if ch.Type == typ {
			return ch
		}
	}
	return ChannelStatus{}
}

// internalChannelConfig 直接读取内存中存储的渠道配置（含真实凭据），
// 用于校验重启持久化与凭据沿用是否落到内部存储，而不是公开回显的掩码视图。
func internalChannelConfig(svc *Service, typ string) map[string]string {
	svc.mu.Lock()
	defer svc.mu.Unlock()
	return cloneStringMap(svc.channels[typ].Config)
}

func waitChannelStatus(t *testing.T, svc *Service, typ string, ok func(ChannelStatus) bool) ChannelStatus {
	t.Helper()
	deadline := time.Now().Add(3 * time.Second)
	for {
		st := channelStatusOf(svc.Channels(), typ)
		if ok(st) {
			return st
		}
		if time.Now().After(deadline) {
			t.Fatalf("channel %s status not updated in time: %+v", typ, st)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

func TestChannelValidationAndPersistence(t *testing.T) {
	dir := t.TempDir()
	svc, err := New(dir)
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	if got := len(svc.Channels().Channels); got != len(channelOrder) {
		t.Fatalf("expected %d supported channels, got %d", len(channelOrder), got)
	}
	if err := svc.SaveChannels([]Channel{{Type: "unknown", Enabled: true}}); err == nil {
		t.Fatal("unknown channel type should fail")
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelWebhook, Enabled: true}}); err == nil {
		t.Fatal("enabled webhook without URL should fail")
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelWebhook, Enabled: false}}); err != nil {
		t.Fatalf("disabled empty webhook should be allowed: %v", err)
	}
	for _, bad := range []string{"ftp://example.com", "not a url"} {
		if err := svc.SaveChannels([]Channel{{Type: ChannelWebhook, Enabled: true, Config: map[string]string{"url": bad}}}); err == nil {
			t.Fatalf("invalid webhook URL %q should fail", bad)
		}
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelTelegram, Enabled: true, Config: map[string]string{"botToken": "1:abc"}}}); err == nil {
		t.Fatal("telegram without chat id should fail")
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelTelegram, Enabled: true, Config: map[string]string{"botToken": "1:abc", "chatId": "42", "proxy": "ftp://127.0.0.1:21"}}}); err == nil {
		t.Fatal("invalid telegram proxy should fail")
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelTelegram, Enabled: true, Config: map[string]string{"botToken": "1:abc", "chatId": "42", "topicId": "abc"}}}); err == nil {
		t.Fatal("non-numeric telegram topic id should fail")
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelFeishu, Enabled: true, Config: map[string]string{"appId": "cli_1", "appSecret": "sec"}}}); err == nil {
		t.Fatal("feishu without openId or chatId should fail")
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelWeChat, Enabled: true, Config: map[string]string{"corpId": "corp", "agentId": "abc", "appSecret": "sec"}}}); err == nil {
		t.Fatal("non-numeric wechat agent id should fail")
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelSlack, Enabled: true, Config: map[string]string{"botToken": "xoxb-1"}}}); err == nil {
		t.Fatal("slack without channel should fail")
	}
	if err := svc.SaveChannels([]Channel{{Type: ChannelVoceChat, Enabled: true, Config: map[string]string{"host": "https://voce.example.com", "apiKey": "k", "channelId": "abc"}}}); err == nil {
		t.Fatal("non-numeric vocechat channel id should fail")
	}

	valid := []Channel{
		{Type: ChannelWebhook, Enabled: true, Config: map[string]string{"url": "https://example.com/hook", "secret": " s ", "junk": "drop-me"}},
		{Type: ChannelTelegram, Enabled: true, Config: map[string]string{"botToken": "123:abc", "chatId": "42", "topicId": "7", "apiUrl": "https://tg.example.com/", "proxy": "socks5://127.0.0.1:1080"}},
		{Type: ChannelFeishu, Enabled: true, Config: map[string]string{"appId": "cli_1", "appSecret": "sec", "openId": "ou_1", "baseUrl": "https://open.feishu.cn/"}},
		{Type: ChannelWeChat, Enabled: true, Config: map[string]string{"corpId": "corp", "agentId": "1000002", "appSecret": "sec", "toUser": "@all"}},
		{Type: ChannelDingTalk, Enabled: true, Config: map[string]string{"webhook": "https://oapi.dingtalk.com/robot/send?access_token=abc", "secret": "SECx"}},
		{Type: ChannelSlack, Enabled: true, Config: map[string]string{"botToken": "xoxb-1", "channel": "C123"}},
		{Type: ChannelDiscord, Enabled: true, Config: map[string]string{"botToken": "discord-token", "channelId": "123456"}},
		{Type: ChannelSynologyChat, Enabled: true, Config: map[string]string{"webhook": "https://nas.example.com/webapi/entry.cgi?api=SYNO.Chat.External"}},
		{Type: ChannelVoceChat, Enabled: true, Config: map[string]string{"host": "https://voce.example.com/", "apiKey": "voce-key", "channelId": "12"}},
	}
	if err := svc.SaveChannels(valid); err != nil {
		t.Fatalf("save valid channels: %v", err)
	}
	settings := svc.Channels()
	webhook := channelStatusOf(settings, ChannelWebhook)
	if !webhook.Enabled || webhook.Config["url"] != "https://example.com/hook" ||
		webhook.Config["secret"] != MaskedCredential || !webhook.Configured["secret"] {
		t.Fatalf("unexpected webhook status: %+v", webhook)
	}
	if _, exists := webhook.Config["junk"]; exists {
		t.Fatalf("unknown config key should be dropped: %+v", webhook.Config)
	}
	tg := channelStatusOf(settings, ChannelTelegram)
	if tg.Config["apiUrl"] != "https://tg.example.com" || tg.Config["topicId"] != "7" {
		t.Fatalf("unexpected telegram config: %+v", tg)
	}
	feishu := channelStatusOf(settings, ChannelFeishu)
	if feishu.Config["baseUrl"] != "https://open.feishu.cn" {
		t.Fatalf("feishu baseUrl should trim trailing slash, got %q", feishu.Config["baseUrl"])
	}
	voce := channelStatusOf(settings, ChannelVoceChat)
	if voce.Config["host"] != "https://voce.example.com" {
		t.Fatalf("vocechat host should trim trailing slash, got %q", voce.Config["host"])
	}

	// 重新加载验证渠道配置持久化
	reloaded, err := New(dir)
	if err != nil {
		t.Fatalf("reload: %v", err)
	}
	r := channelStatusOf(reloaded.Channels(), ChannelTelegram)
	if !r.Enabled || r.Config["botToken"] != MaskedCredential || !r.Configured["botToken"] ||
		r.Config["chatId"] != "42" || r.Config["proxy"] != "socks5://127.0.0.1:1080" {
		t.Fatalf("telegram config not persisted: %+v", r)
	}
	if r2 := channelStatusOf(reloaded.Channels(), ChannelWebhook); !r2.Enabled || r2.Config["url"] != "https://example.com/hook" {
		t.Fatalf("webhook config not persisted: %+v", r2)
	}
}

func TestLegacyWebhookMigration(t *testing.T) {
	dir := t.TempDir()
	legacy := `{"items":[],"webhook":{"enabled":true,"url":"https://example.com/hook","secret":"legacy-secret"}}`
	if err := os.WriteFile(filepath.Join(dir, "notifications.json"), []byte(legacy), 0o600); err != nil {
		t.Fatalf("write legacy file: %v", err)
	}
	svc, err := New(dir)
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	st := channelStatusOf(svc.Channels(), ChannelWebhook)
	if !st.Enabled || st.Config["url"] != "https://example.com/hook" ||
		st.Config["secret"] != MaskedCredential || !st.Configured["secret"] {
		t.Fatalf("legacy webhook not migrated: %+v", st)
	}
	if internal := internalChannelConfig(svc, ChannelWebhook); internal["secret"] != "legacy-secret" {
		t.Fatalf("legacy secret not retained in internal config: %+v", internal)
	}
}

func TestWebhookDelivery(t *testing.T) {
	type got struct {
		header http.Header
		body   map[string]any
	}
	ch := make(chan got, 1)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		raw, _ := io.ReadAll(r.Body)
		var body map[string]any
		_ = json.Unmarshal(raw, &body)
		ch <- got{header: r.Header.Clone(), body: body}
		w.WriteHeader(http.StatusNoContent)
	}))
	defer srv.Close()

	disabledHits := atomic.Int32{}
	disabledSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		disabledHits.Add(1)
		w.WriteHeader(http.StatusOK)
	}))
	defer disabledSrv.Close()

	svc, _ := New(t.TempDir())
	err := svc.SaveChannels([]Channel{
		{Type: ChannelWebhook, Enabled: true, Config: map[string]string{"url": srv.URL, "secret": "topsecret"}},
		{Type: ChannelSynologyChat, Enabled: false, Config: map[string]string{"webhook": disabledSrv.URL}},
	})
	if err != nil {
		t.Fatalf("save channels: %v", err)
	}
	n := svc.Add(Notification{
		Level: LevelWarning, Category: CategoryPolicy, Event: "policy.executed",
		Title: "t", Message: "m", Params: map[string]string{"count": "3"},
	})
	if n == nil {
		t.Fatal("add failed")
	}

	select {
	case g := <-ch:
		if g.header.Get("X-SeedArk-Secret") != "topsecret" || g.header.Get("X-SeedArk-Event") != "policy.executed" {
			t.Fatalf("unexpected headers: %+v", g.header)
		}
		if g.body["title"] != "t" || g.body["message"] != "m" || g.body["event"] != "policy.executed" ||
			g.body["level"] != LevelWarning || g.body["category"] != CategoryPolicy || g.body["id"] != n.ID {
			t.Fatalf("unexpected payload: %+v", g.body)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("webhook was not delivered in time")
	}

	st := waitChannelStatus(t, svc, ChannelWebhook, func(st ChannelStatus) bool {
		return st.LastDeliveredAt > 0 && st.LastError == ""
	})
	if st.LastDeliveredAt <= 0 {
		t.Fatalf("webhook status not updated: %+v", st)
	}
	if disabledHits.Load() != 0 {
		t.Fatalf("disabled channel should not receive notifications, hits=%d", disabledHits.Load())
	}
}

func TestChannelFailureRecorded(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusInternalServerError)
		_, _ = w.Write([]byte(`{"msg":"server exploded"}`))
	}))
	defer srv.Close()
	svc, _ := New(t.TempDir())
	if err := svc.SaveChannels([]Channel{{Type: ChannelWebhook, Enabled: true, Config: map[string]string{"url": srv.URL}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	svc.Add(Notification{Title: "boom"})
	st := waitChannelStatus(t, svc, ChannelWebhook, func(st ChannelStatus) bool {
		return st.LastError != ""
	})
	if !strings.Contains(st.LastError, "HTTP 500") || !strings.Contains(st.LastError, "server exploded") {
		t.Fatalf("unexpected last error: %q", st.LastError)
	}
}

func TestTelegramSender(t *testing.T) {
	var gotPath string
	var gotBody map[string]any
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotPath = r.URL.Path
		_ = json.NewDecoder(r.Body).Decode(&gotBody)
		_, _ = w.Write([]byte(`{"ok":true}`))
	}))
	defer srv.Close()

	svc, _ := New("")
	svc.telegramBase = srv.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelTelegram, Enabled: true, Config: map[string]string{"botToken": "123:abc", "chatId": "42", "topicId": "7"}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	if err := svc.TestChannel(ChannelTelegram); err != nil {
		t.Fatalf("test channel: %v", err)
	}
	if gotPath != "/bot123:abc/sendMessage" {
		t.Fatalf("unexpected path: %s", gotPath)
	}
	if gotBody["chat_id"] != "42" || gotBody["message_thread_id"] != float64(7) {
		t.Fatalf("unexpected chat_id/thread: %+v", gotBody)
	}
	if text, _ := gotBody["text"].(string); !strings.Contains(text, "SeedArk 测试通知") {
		t.Fatalf("unexpected text: %q", text)
	}
	st := channelStatusOf(svc.Channels(), ChannelTelegram)
	if st.LastDeliveredAt <= 0 || st.LastError != "" {
		t.Fatalf("status not updated: %+v", st)
	}
}

func TestTelegramErrorDescription(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusBadRequest)
		_, _ = w.Write([]byte(`{"ok":false,"description":"Bad Request: chat not found"}`))
	}))
	defer srv.Close()
	svc, _ := New("")
	svc.telegramBase = srv.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelTelegram, Enabled: true, Config: map[string]string{"botToken": "123:abc", "chatId": "42"}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	err := svc.TestChannel(ChannelTelegram)
	if err == nil || !strings.Contains(err.Error(), "chat not found") {
		t.Fatalf("expected chat not found error, got %v", err)
	}
	if st := channelStatusOf(svc.Channels(), ChannelTelegram); !strings.Contains(st.LastError, "chat not found") {
		t.Fatalf("last error not recorded: %+v", st)
	}
}

func TestWeChatSender(t *testing.T) {
	var tokenQuery url.Values
	var msgQuery url.Values
	var payload map[string]any
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/cgi-bin/gettoken":
			tokenQuery = r.URL.Query()
			_, _ = w.Write([]byte(`{"errcode":0,"errmsg":"ok","access_token":"wx-token","expires_in":7200}`))
		case "/cgi-bin/message/send":
			msgQuery = r.URL.Query()
			_ = json.NewDecoder(r.Body).Decode(&payload)
			_, _ = w.Write([]byte(`{"errcode":0,"errmsg":"ok"}`))
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	defer srv.Close()
	svc, _ := New("")
	svc.wechatBase = srv.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelWeChat, Enabled: true, Config: map[string]string{
		"corpId": "corp", "agentId": "1000002", "appSecret": "app-secret",
	}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	if err := svc.TestChannel(ChannelWeChat); err != nil {
		t.Fatalf("test channel: %v", err)
	}
	if tokenQuery.Get("corpid") != "corp" || tokenQuery.Get("corpsecret") != "app-secret" {
		t.Fatalf("unexpected token query: %s", tokenQuery.Encode())
	}
	if msgQuery.Get("access_token") != "wx-token" {
		t.Fatalf("access_token not passed: %s", msgQuery.Encode())
	}
	if payload["touser"] != "@all" || payload["msgtype"] != "text" || payload["agentid"] != float64(1000002) {
		t.Fatalf("unexpected payload: %+v", payload)
	}
	text, _ := payload["text"].(map[string]any)
	if content, _ := text["content"].(string); !strings.Contains(content, "SeedArk 测试通知") {
		t.Fatalf("unexpected text: %q", content)
	}
}

func TestDingTalkSender(t *testing.T) {
	var gotURL *url.URL
	var payload map[string]any
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotURL = r.URL
		_ = json.NewDecoder(r.Body).Decode(&payload)
		_, _ = w.Write([]byte(`{"errcode":0,"errmsg":"ok"}`))
	}))
	defer srv.Close()
	const secret = "SECtestsecret"
	svc, _ := New("")
	if err := svc.SaveChannels([]Channel{{Type: ChannelDingTalk, Enabled: true, Config: map[string]string{"webhook": srv.URL + "/robot/send?access_token=abc", "secret": secret}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	if err := svc.TestChannel(ChannelDingTalk); err != nil {
		t.Fatalf("test channel: %v", err)
	}
	q := gotURL.Query()
	if q.Get("access_token") != "abc" {
		t.Fatalf("access_token lost: %s", gotURL.RawQuery)
	}
	ts := q.Get("timestamp")
	if ts == "" || q.Get("sign") != dingTalkSign(secret, ts) {
		t.Fatalf("bad dingtalk signature: %s", gotURL.RawQuery)
	}
	if payload["msgtype"] != "markdown" {
		t.Fatalf("unexpected payload: %+v", payload)
	}
}

func TestFeishuSender(t *testing.T) {
	var tokenBody map[string]any
	var msgQuery url.Values
	var msgAuth string
	var msgBody struct {
		ReceiveID string `json:"receive_id"`
		MsgType   string `json:"msg_type"`
		Content   string `json:"content"`
	}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/open-apis/auth/v3/tenant_access_token/internal":
			_ = json.NewDecoder(r.Body).Decode(&tokenBody)
			_, _ = w.Write([]byte(`{"code":0,"msg":"ok","tenant_access_token":"t-token","expire":7200}`))
		case "/open-apis/im/v1/messages":
			msgQuery = r.URL.Query()
			msgAuth = r.Header.Get("Authorization")
			_ = json.NewDecoder(r.Body).Decode(&msgBody)
			_, _ = w.Write([]byte(`{"code":0,"msg":"success"}`))
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	defer srv.Close()
	svc, _ := New("")
	svc.feishuBase = srv.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelFeishu, Enabled: true, Config: map[string]string{
		"appId": "cli_1", "appSecret": "feishu-secret", "openId": "ou_1",
	}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	if err := svc.TestChannel(ChannelFeishu); err != nil {
		t.Fatalf("test channel: %v", err)
	}
	if tokenBody["app_id"] != "cli_1" || tokenBody["app_secret"] != "feishu-secret" {
		t.Fatalf("unexpected token body: %+v", tokenBody)
	}
	if msgAuth != "Bearer t-token" || msgQuery.Get("receive_id_type") != "open_id" {
		t.Fatalf("unexpected message request: auth=%q query=%s", msgAuth, msgQuery.Encode())
	}
	var content struct {
		Text string `json:"text"`
	}
	_ = json.Unmarshal([]byte(msgBody.Content), &content)
	if msgBody.ReceiveID != "ou_1" || msgBody.MsgType != "text" || !strings.Contains(content.Text, "SeedArk 测试通知") {
		t.Fatalf("unexpected feishu payload: %+v content=%+v", msgBody, content)
	}
}

func TestSlackSender(t *testing.T) {
	var gotPath, gotAuth string
	var payload map[string]any
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotPath = r.URL.Path
		gotAuth = r.Header.Get("Authorization")
		_ = json.NewDecoder(r.Body).Decode(&payload)
		_, _ = w.Write([]byte(`{"ok":true}`))
	}))
	defer srv.Close()
	svc, _ := New("")
	svc.slackBase = srv.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelSlack, Enabled: true, Config: map[string]string{"botToken": "xoxb-test", "channel": "C123"}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	if err := svc.TestChannel(ChannelSlack); err != nil {
		t.Fatalf("test channel: %v", err)
	}
	if gotPath != "/api/chat.postMessage" || gotAuth != "Bearer xoxb-test" || payload["channel"] != "C123" {
		t.Fatalf("unexpected slack request: path=%s auth=%q payload=%+v", gotPath, gotAuth, payload)
	}
	if text, _ := payload["text"].(string); !strings.Contains(text, "SeedArk 测试通知") {
		t.Fatalf("unexpected text: %q", text)
	}
}

func TestDiscordSender(t *testing.T) {
	var gotPath, gotAuth string
	var payload map[string]any
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotPath = r.URL.Path
		gotAuth = r.Header.Get("Authorization")
		_ = json.NewDecoder(r.Body).Decode(&payload)
		_, _ = w.Write([]byte(`{"id":"1"}`))
	}))
	defer srv.Close()
	svc, _ := New("")
	svc.discordBase = srv.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelDiscord, Enabled: true, Config: map[string]string{"botToken": "discord-token", "channelId": "98765"}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	if err := svc.TestChannel(ChannelDiscord); err != nil {
		t.Fatalf("test channel: %v", err)
	}
	if gotPath != "/channels/98765/messages" || gotAuth != "Bot discord-token" {
		t.Fatalf("unexpected discord request: path=%s auth=%q", gotPath, gotAuth)
	}
	if content, _ := payload["content"].(string); !strings.Contains(content, "SeedArk 测试通知") {
		t.Fatalf("unexpected content: %q", content)
	}
}

func TestSynologyChatSender(t *testing.T) {
	var gotPayload map[string]string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_ = r.ParseForm()
		_ = json.Unmarshal([]byte(r.Form.Get("payload")), &gotPayload)
		_, _ = w.Write([]byte(`{"success":true}`))
	}))
	defer srv.Close()
	svc, _ := New("")
	if err := svc.SaveChannels([]Channel{{Type: ChannelSynologyChat, Enabled: true, Config: map[string]string{"webhook": srv.URL + "/webhook"}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	if err := svc.TestChannel(ChannelSynologyChat); err != nil {
		t.Fatalf("test channel: %v", err)
	}
	decoded, _ := url.QueryUnescape(gotPayload["text"])
	if !strings.Contains(decoded, "SeedArk 测试通知") {
		t.Fatalf("unexpected synology payload: %+v decoded=%q", gotPayload, decoded)
	}
}

func TestVoceChatSender(t *testing.T) {
	var gotPath, gotKey, gotContentType, gotBody string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotPath = r.URL.Path
		gotKey = r.Header.Get("x-api-key")
		gotContentType = r.Header.Get("Content-Type")
		raw, _ := io.ReadAll(r.Body)
		gotBody = string(raw)
		_, _ = w.Write([]byte(`{"code":0}`))
	}))
	defer srv.Close()
	svc, _ := New("")
	if err := svc.SaveChannels([]Channel{{Type: ChannelVoceChat, Enabled: true, Config: map[string]string{
		"host": srv.URL + "/", "apiKey": "voce-key", "channelId": "12",
	}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	if err := svc.TestChannel(ChannelVoceChat); err != nil {
		t.Fatalf("test channel: %v", err)
	}
	if gotPath != "/api/bot/send_to_group/12" || gotKey != "voce-key" || !strings.Contains(gotContentType, "text/markdown") {
		t.Fatalf("unexpected vocechat request: path=%s key=%q ct=%q", gotPath, gotKey, gotContentType)
	}
	if !strings.Contains(gotBody, "**SeedArk 测试通知**") {
		t.Fatalf("unexpected vocechat body: %q", gotBody)
	}
}

func TestTestChannelRequiresSavedConfig(t *testing.T) {
	svc, _ := New("")
	if err := svc.TestChannel(ChannelTelegram); err == nil {
		t.Fatal("unconfigured channel should fail")
	}
	if err := svc.TestChannel("nope"); err == nil {
		t.Fatal("unknown channel should fail")
	}
}

func TestProviderBusinessError(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = w.Write([]byte(`{"ok":false,"error":"channel_not_found"}`))
	}))
	defer srv.Close()
	svc, _ := New("")
	svc.slackBase = srv.URL
	if err := svc.SaveChannels([]Channel{{Type: ChannelSlack, Enabled: true, Config: map[string]string{"botToken": "xoxb-test", "channel": "C404"}}}); err != nil {
		t.Fatalf("save: %v", err)
	}
	err := svc.TestChannel(ChannelSlack)
	if err == nil || !strings.Contains(err.Error(), "channel_not_found") {
		t.Fatalf("expected business error, got %v", err)
	}
}

func TestTruncateUTF8(t *testing.T) {
	s := strings.Repeat("中文", 20)
	got := truncateUTF8(s, 20)
	if len(got) > 20 || !strings.HasSuffix(got, "…") || !utf8.ValidString(got) {
		t.Fatalf("bad truncation: len=%d %q", len(got), got)
	}
}
