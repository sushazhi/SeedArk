package notify

import (
	"bytes"
	"compress/gzip"
	"crypto/aes"
	"crypto/cipher"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"sync"
	"testing"
)

func TestQQBotQRCodeBindFlow(t *testing.T) {
	var mu sync.Mutex
	var taskKey string
	pollCount := 0

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/lite/create_bind_task":
			var body struct {
				Key string `json:"key"`
			}
			_ = json.NewDecoder(r.Body).Decode(&body)
			keyBytes, err := base64.StdEncoding.DecodeString(body.Key)
			if err != nil || len(keyBytes) != 32 {
				http.Error(w, "bad key", http.StatusBadRequest)
				return
			}
			mu.Lock()
			taskKey = body.Key
			mu.Unlock()
			_, _ = w.Write([]byte(`{"retcode":0,"msg":"ok","data":{"task_id":"bind-task-1"}}`))
		case "/lite/poll_bind_result":
			var body struct {
				TaskID string `json:"task_id"`
			}
			_ = json.NewDecoder(r.Body).Decode(&body)
			if body.TaskID != "bind-task-1" {
				http.Error(w, "bad task", http.StatusBadRequest)
				return
			}
			mu.Lock()
			pollCount++
			count := pollCount
			key := taskKey
			mu.Unlock()
			if count == 1 {
				_, _ = w.Write([]byte(`{"retcode":0,"data":{"status":1}}`))
				return
			}
			keyBytes, _ := base64.StdEncoding.DecodeString(key)
			block, err := aes.NewCipher(keyBytes)
			if err != nil {
				http.Error(w, err.Error(), http.StatusInternalServerError)
				return
			}
			gcm, _ := cipher.NewGCM(block)
			nonce := []byte("0123456789ab")
			sealed := gcm.Seal(nil, nonce, []byte("qq-secret-xyz"), nil)
			blob := append(append([]byte{}, nonce...), sealed...)
			resp := map[string]any{
				"retcode": 0,
				"data": map[string]any{
					"status":             2,
					"bot_appid":          102456789,
					"bot_encrypt_secret": base64.StdEncoding.EncodeToString(blob),
					"user_openid":        "QQ_OPENID_1",
				},
			}
			_ = json.NewEncoder(w).Encode(resp)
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
	svc.qqBindBase = srv.URL

	qrStatus, err := svc.QQBotRefreshQRCode()
	if err != nil {
		t.Fatalf("refresh qrcode: %v", err)
	}
	if qrStatus.Connected || qrStatus.QRCodeStatus != qqBotQRCodeStatusWaiting || qrStatus.QRCodeURL == "" {
		t.Fatalf("unexpected qr status: %+v", qrStatus)
	}
	u, err := url.Parse(qrStatus.QRCodeURL)
	if err != nil {
		t.Fatalf("parse qr url: %v", err)
	}
	if u.Path != qqBotOpenClawConnectPagePath || u.Query().Get("task_id") != "bind-task-1" || u.Query().Get("source") != "seedark" {
		t.Fatalf("unexpected qr url: %s", qrStatus.QRCodeURL)
	}

	pending := svc.QQBotStatus(true)
	if pending.Connected || pending.QRCodeStatus != qqBotQRCodeStatusWaiting || pending.Message != "" {
		t.Fatalf("unexpected pending status: %+v", pending)
	}
	done := svc.QQBotStatus(true)
	if !done.Connected || done.AppID != "102456789" || done.OpenID != "QQ_OPENID_1" || done.QRCodeURL != "" {
		t.Fatalf("unexpected connected status: %+v", done)
	}
	cfg := svc.qqBotConfig()
	if cfg["appId"] != "102456789" || cfg["appSecret"] != "qq-secret-xyz" || cfg["openId"] != "QQ_OPENID_1" {
		t.Fatalf("unexpected qq config: %+v", cfg)
	}

	// 凭据与托管标记应持久化。
	reloaded, err := New(dir)
	if err != nil {
		t.Fatalf("reload: %v", err)
	}
	if got := reloaded.QQBotStatus(false); !got.Connected || got.AppID != "102456789" || got.OpenID != "QQ_OPENID_1" {
		t.Fatalf("qr login was not persisted: %+v", got)
	}
	if !reloaded.qqState.Managed {
		t.Fatal("qq managed flag was not persisted")
	}

	// 已保存的扫码凭据在前端只回传接收目标时应被保留。
	if err := reloaded.SaveChannels([]Channel{{Type: ChannelQQBot, Enabled: true, Config: map[string]string{"openId": "QQ_OPENID_1"}}}); err != nil {
		t.Fatalf("save with preserved credentials: %v", err)
	}
	saved := channelStatusOf(reloaded.Channels(), ChannelQQBot)
	if saved.Config["appId"] != "102456789" ||
		saved.Config["appSecret"] != MaskedCredential || !saved.Configured["appSecret"] {
		t.Fatalf("managed qq credentials were not preserved: %+v", saved.Config)
	}
	if internal := internalChannelConfig(reloaded, ChannelQQBot); internal["appSecret"] != "qq-secret-xyz" {
		t.Fatalf("managed qq appSecret was not retained in internal config: %+v", internal)
	}

	out := reloaded.QQBotLogout()
	if out.Connected || out.AppID != "" || out.OpenID != "QQ_OPENID_1" {
		t.Fatalf("unexpected logout status: %+v", out)
	}
	if err := reloaded.SaveChannels([]Channel{{Type: ChannelQQBot, Enabled: true, Config: map[string]string{"openId": "QQ_OPENID_1"}}}); err == nil {
		t.Fatal("after logout qqbot should require credentials again")
	}
}

func TestFeishuQRCodeCreateFlow(t *testing.T) {
	var mu sync.Mutex
	pollCount := 0
	var beginSeen url.Values

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != feishuRegistrationEndpoint {
			http.NotFound(w, r)
			return
		}
		if err := r.ParseForm(); err != nil {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
		}
		switch r.PostForm.Get("action") {
		case "begin":
			mu.Lock()
			beginSeen = r.PostForm
			mu.Unlock()
			w.Header().Set("Content-Type", "application/json")
			_, _ = w.Write([]byte(`{"device_code":"fs-device-1","verification_uri_complete":"https://accounts.feishu.cn/oauth/v1/app/registration?device_code=fs-device-1&foo=bar","interval":5,"expires_in":600}`))
		case "poll":
			if r.PostForm.Get("device_code") != "fs-device-1" {
				http.Error(w, "bad device code", http.StatusBadRequest)
				return
			}
			mu.Lock()
			pollCount++
			count := pollCount
			mu.Unlock()
			w.Header().Set("Content-Type", "application/json")
			if count == 1 {
				w.WriteHeader(http.StatusBadRequest)
				_, _ = w.Write([]byte(`{"error":"authorization_pending"}`))
				return
			}
			_, _ = w.Write([]byte(`{"client_id":"cli_app_1","client_secret":"fs-secret-1","user_info":{"open_id":"ou_owner_1","tenant_brand":"feishu"}}`))
		default:
			http.Error(w, "unknown action", http.StatusBadRequest)
		}
	}))
	defer srv.Close()

	dir := t.TempDir()
	svc, err := New(dir)
	if err != nil {
		t.Fatalf("new: %v", err)
	}
	svc.feishuAuthBase = srv.URL
	svc.feishuLarkAuthBase = srv.URL

	qrStatus, err := svc.FeishuAuthRefreshQRCode()
	if err != nil {
		t.Fatalf("refresh qr: %v", err)
	}
	if qrStatus.Connected || qrStatus.QRCodeStatus != feishuQRCodeStatusWaiting || qrStatus.QRCodeURL == "" {
		t.Fatalf("unexpected qr status: %+v", qrStatus)
	}
	if beginSeen.Get("archetype") != "PersonalAgent" || beginSeen.Get("auth_method") != "client_secret" || beginSeen.Get("request_user_info") != "open_id" {
		t.Fatalf("unexpected begin form: %+v", beginSeen)
	}
	qrURL, err := url.Parse(qrStatus.QRCodeURL)
	if err != nil {
		t.Fatalf("parse qr url: %v", err)
	}
	q := qrURL.Query()
	if q.Get("from") != "sdk" || q.Get("source") != "node-sdk/seedark" || q.Get("tp") != "sdk" || q.Get("createOnly") != "true" || q.Get("foo") != "bar" {
		t.Fatalf("unexpected qr query: %s", qrURL.RawQuery)
	}
	decoded, err := decodeFeishuAddons(q.Get("addons"))
	if err != nil {
		t.Fatalf("decode addons: %v", err)
	}
	if decoded["preset"] != false {
		t.Fatalf("unexpected addons preset: %+v", decoded)
	}
	scopes, _ := decoded["scopes"].(map[string]any)
	tenant, _ := scopes["tenant"].([]any)
	if len(tenant) != 1 || tenant[0] != "im:message:send_as_bot" {
		t.Fatalf("unexpected addons scopes: %+v", decoded)
	}

	pending := svc.FeishuAuthStatus(true)
	if pending.Connected || pending.QRCodeStatus != feishuQRCodeStatusWaiting || pending.Message != "" {
		t.Fatalf("unexpected pending status: %+v", pending)
	}
	// 服务端轮询间隔未到时不重复请求飞书。
	throttled := svc.FeishuAuthStatus(true)
	mu.Lock()
	countAfterThrottle := pollCount
	mu.Unlock()
	if throttled.Connected || countAfterThrottle != 1 {
		t.Fatalf("expected throttled poll without remote request: status=%+v pollCount=%d", throttled, countAfterThrottle)
	}
	svc.feishuMu.Lock()
	svc.feishuState.NextPollAt = 0
	svc.feishuMu.Unlock()
	done := svc.FeishuAuthStatus(true)
	if !done.Connected || done.AppID != "cli_app_1" || done.OpenID != "ou_owner_1" || done.QRCodeURL != "" {
		t.Fatalf("unexpected connected status: %+v", done)
	}
	cfg := svc.feishuConfig()
	if cfg["appId"] != "cli_app_1" || cfg["appSecret"] != "fs-secret-1" || cfg["openId"] != "ou_owner_1" {
		t.Fatalf("unexpected feishu config: %+v", cfg)
	}

	reloaded, err := New(dir)
	if err != nil {
		t.Fatalf("reload: %v", err)
	}
	if got := reloaded.FeishuAuthStatus(false); !got.Connected || got.AppID != "cli_app_1" || got.OpenID != "ou_owner_1" {
		t.Fatalf("feishu qr login was not persisted: %+v", got)
	}
	if err := reloaded.SaveChannels([]Channel{{Type: ChannelFeishu, Enabled: true, Config: map[string]string{"openId": "ou_owner_1"}}}); err != nil {
		t.Fatalf("save with preserved feishu credentials: %v", err)
	}
	saved := channelStatusOf(reloaded.Channels(), ChannelFeishu)
	if saved.Config["appId"] != "cli_app_1" ||
		saved.Config["appSecret"] != MaskedCredential || !saved.Configured["appSecret"] {
		t.Fatalf("managed feishu credentials were not preserved: %+v", saved.Config)
	}
	if internal := internalChannelConfig(reloaded, ChannelFeishu); internal["appSecret"] != "fs-secret-1" {
		t.Fatalf("managed feishu appSecret was not retained in internal config: %+v", internal)
	}

	out := reloaded.FeishuAuthLogout()
	if out.Connected || out.AppID != "" || out.OpenID != "ou_owner_1" {
		t.Fatalf("unexpected logout status: %+v", out)
	}
	if err := reloaded.SaveChannels([]Channel{{Type: ChannelFeishu, Enabled: true, Config: map[string]string{"openId": "ou_owner_1"}}}); err == nil {
		t.Fatal("after logout feishu should require credentials again")
	}
}

func TestFeishuQRCodeSwitchesToLarkDomain(t *testing.T) {
	var larkPolled bool
	feishuSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != feishuRegistrationEndpoint {
			http.NotFound(w, r)
			return
		}
		_ = r.ParseForm()
		w.Header().Set("Content-Type", "application/json")
		switch r.PostForm.Get("action") {
		case "begin":
			_, _ = w.Write([]byte(`{"device_code":"fs-device-lark","verification_uri_complete":"https://accounts.feishu.cn/oauth/v1/app/registration?device_code=fs-device-lark"}`))
		case "poll":
			_, _ = w.Write([]byte(`{"user_info":{"tenant_brand":"lark"}}`))
		default:
			http.Error(w, "unknown action", http.StatusBadRequest)
		}
	}))
	defer feishuSrv.Close()

	larkSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != feishuRegistrationEndpoint {
			http.NotFound(w, r)
			return
		}
		_ = r.ParseForm()
		if r.PostForm.Get("action") != "poll" || r.PostForm.Get("device_code") != "fs-device-lark" {
			http.Error(w, "unexpected lark request", http.StatusBadRequest)
			return
		}
		larkPolled = true
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write([]byte(`{"client_id":"cli_lark_1","client_secret":"lark-secret","user_info":{"open_id":"ou_lark_1","tenant_brand":"lark"}}`))
	}))
	defer larkSrv.Close()

	svc, _ := New("")
	svc.feishuAuthBase = feishuSrv.URL
	svc.feishuLarkAuthBase = larkSrv.URL
	if _, err := svc.FeishuAuthRefreshQRCode(); err != nil {
		t.Fatalf("refresh qr: %v", err)
	}
	status := svc.FeishuAuthStatus(true)
	if !larkPolled {
		t.Fatal("expected poll to switch to lark domain")
	}
	if !status.Connected || status.AppID != "cli_lark_1" || status.OpenID != "ou_lark_1" {
		t.Fatalf("unexpected lark status: %+v", status)
	}
	cfg := svc.feishuConfig()
	if cfg["appSecret"] != "lark-secret" {
		t.Fatalf("unexpected lark config: %+v", cfg)
	}
}

func decodeFeishuAddons(encoded string) (map[string]any, error) {
	padded := encoded
	if mod := len(padded) % 4; mod != 0 {
		padded += strings.Repeat("=", 4-mod)
	}
	raw, err := base64.URLEncoding.DecodeString(padded)
	if err != nil {
		return nil, err
	}
	zr, err := gzip.NewReader(bytes.NewReader(raw))
	if err != nil {
		return nil, err
	}
	defer zr.Close()
	data, err := io.ReadAll(zr)
	if err != nil {
		return nil, err
	}
	var out map[string]any
	if err := json.Unmarshal(data, &out); err != nil {
		return nil, fmt.Errorf("unmarshal addons: %w", err)
	}
	return out, nil
}
