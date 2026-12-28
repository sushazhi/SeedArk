package notify

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// TestChannelSettingsMaskSensitiveCredentials 校验设置接口不回显凭据明文：
// botToken/appSecret/secret/apiKey/clientSecret/contextToken 等敏感字段返回掩码，
// 并通过 configured 标示是否已配置；公开序列化结果中不得出现原始凭据。
func TestChannelSettingsMaskSensitiveCredentials(t *testing.T) {
	svc, _ := New("")
	channels := []Channel{
		{Type: ChannelTelegram, Enabled: true, Config: map[string]string{"botToken": "tg-token-123", "chatId": "42"}},
		{Type: ChannelWebhook, Enabled: true, Config: map[string]string{"url": "https://example.com/hook", "secret": "hook-secret-abc"}},
		{Type: ChannelVoceChat, Enabled: true, Config: map[string]string{"host": "https://voce.example.com", "apiKey": "voce-key-9", "channelId": "12"}},
	}
	if err := svc.SaveChannels(channels); err != nil {
		t.Fatalf("save channels: %v", err)
	}

	settings := svc.Channels()
	payload, err := json.Marshal(settings)
	if err != nil {
		t.Fatalf("marshal settings: %v", err)
	}
	body := string(payload)
	for _, secret := range []string{"tg-token-123", "hook-secret-abc", "voce-key-9"} {
		if strings.Contains(body, secret) {
			t.Fatalf("公开回显包含原始凭据 %q: %s", secret, body)
		}
	}

	tg := channelStatusOf(settings, ChannelTelegram)
	if tg.Config["botToken"] != MaskedCredential || !tg.Configured["botToken"] {
		t.Fatalf("telegram botToken 应掩码并标示已配置: %+v", tg)
	}
	if tg.Config["chatId"] != "42" {
		t.Fatalf("非敏感字段应原样回显: %+v", tg.Config)
	}
	hook := channelStatusOf(settings, ChannelWebhook)
	if hook.Config["secret"] != MaskedCredential || !hook.Configured["secret"] {
		t.Fatalf("webhook secret 应掩码并标示已配置: %+v", hook)
	}
	voce := channelStatusOf(settings, ChannelVoceChat)
	if voce.Config["apiKey"] != MaskedCredential || !voce.Configured["apiKey"] {
		t.Fatalf("vocechat apiKey 应掩码并标示已配置: %+v", voce)
	}

	// 内部存储仍保留真实凭据，供后续推送使用。
	if internal := internalChannelConfig(svc, ChannelTelegram); internal["botToken"] != "tg-token-123" {
		t.Fatalf("内部 botToken 未保留: %+v", internal)
	}
}

// TestSaveChannelsPreservesSecretOnOmission 校验省略敏感字段不清空旧密钥：
// 第二次保存只提交 url 时，旧 secret 沿用，后续推送仍携带 X-SeedArk-Secret。
func TestSaveChannelsPreservesSecretOnOmission(t *testing.T) {
	var gotHeader string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotHeader = r.Header.Get("X-SeedArk-Secret")
		_, _ = io.Copy(io.Discard, r.Body)
		w.WriteHeader(http.StatusNoContent)
	}))
	defer srv.Close()

	svc, _ := New("")
	if err := svc.SaveChannels([]Channel{{
		Type: ChannelWebhook, Enabled: true,
		Config: map[string]string{"url": srv.URL, "secret": "abc123"},
	}}); err != nil {
		t.Fatalf("save first: %v", err)
	}

	// 再次保存仅提交 url，省略 secret：旧密钥应沿用，不得被清空。
	if err := svc.SaveChannels([]Channel{{
		Type: ChannelWebhook, Enabled: true,
		Config: map[string]string{"url": srv.URL},
	}}); err != nil {
		t.Fatalf("save without secret: %v", err)
	}
	if internal := internalChannelConfig(svc, ChannelWebhook); internal["secret"] != "abc123" {
		t.Fatalf("省略 secret 后旧密钥被清空: %+v", internal)
	}

	st := channelStatusOf(svc.Channels(), ChannelWebhook)
	if st.Config["secret"] != MaskedCredential || !st.Configured["secret"] {
		t.Fatalf("回显应掩码并标示已配置: %+v", st)
	}

	// 推送仍携带旧签名密钥。
	if err := svc.sendWebhook(context.Background(), internalChannelConfig(svc, ChannelWebhook), Notification{
		Level: LevelInfo, Category: CategorySystem, Title: "t", Message: "m",
	}); err != nil {
		t.Fatalf("send webhook: %v", err)
	}
	if gotHeader != "abc123" {
		t.Fatalf("推送未携带保留的旧密钥，X-SeedArk-Secret=%q", gotHeader)
	}
}

// TestSaveChannelsPreservesOtherSensitiveFields 校验各渠道敏感字段的保留语义：
// 第二次保存省略 botToken/appSecret/apiKey/clientSecret 时沿用旧值。
func TestSaveChannelsPreservesOtherSensitiveFields(t *testing.T) {
	svc, _ := New("")
	first := []Channel{
		{Type: ChannelTelegram, Enabled: true, Config: map[string]string{"botToken": "tg-token", "chatId": "42"}},
		{Type: ChannelSlack, Enabled: true, Config: map[string]string{"botToken": "xoxb-old", "channel": "C1"}},
		{Type: ChannelVoceChat, Enabled: true, Config: map[string]string{"host": "https://voce.example.com", "apiKey": "voce-old", "channelId": "12"}},
	}
	if err := svc.SaveChannels(first); err != nil {
		t.Fatalf("save first: %v", err)
	}

	// 第二次保存均省略敏感字段，仅保留非敏感配置。
	second := []Channel{
		{Type: ChannelTelegram, Enabled: true, Config: map[string]string{"chatId": "42"}},
		{Type: ChannelSlack, Enabled: true, Config: map[string]string{"channel": "C1"}},
		{Type: ChannelVoceChat, Enabled: true, Config: map[string]string{"host": "https://voce.example.com", "channelId": "12"}},
	}
	if err := svc.SaveChannels(second); err != nil {
		t.Fatalf("save second: %v", err)
	}

	cases := map[string]string{
		ChannelTelegram: "botToken",
		ChannelSlack:    "botToken",
		ChannelVoceChat: "apiKey",
	}
	want := map[string]string{
		ChannelTelegram: "tg-token",
		ChannelSlack:    "xoxb-old",
		ChannelVoceChat: "voce-old",
	}
	for typ, key := range cases {
		if internal := internalChannelConfig(svc, typ); internal[key] != want[typ] {
			t.Fatalf("%s 敏感字段 %s 未沿用旧值: %+v", typ, key, internal)
		}
		st := channelStatusOf(svc.Channels(), typ)
		if st.Config[key] != MaskedCredential || !st.Configured[key] {
			t.Fatalf("%s %s 回显应掩码并标示已配置: %+v", typ, key, st)
		}
	}
}

// TestSaveChannelsDoesNotStoreMaskAsCredential 校验前端把掩码原样回传时，
// 后端不会把掩码写入存储当作真实凭据；无旧值时该敏感字段保持未配置。
func TestSaveChannelsDoesNotStoreMaskAsCredential(t *testing.T) {
	svc, _ := New("")
	if err := svc.SaveChannels([]Channel{{
		Type: ChannelWebhook, Enabled: true,
		Config: map[string]string{"url": "https://example.com/hook", "secret": MaskedCredential},
	}}); err != nil {
		t.Fatalf("save with mask: %v", err)
	}
	internal := internalChannelConfig(svc, ChannelWebhook)
	if internal["secret"] == MaskedCredential {
		t.Fatalf("掩码被当作真实凭据写入: %+v", internal)
	}
	if _, ok := internal["secret"]; ok {
		t.Fatalf("无旧值时掩码字段应丢弃: %+v", internal)
	}
	st := channelStatusOf(svc.Channels(), ChannelWebhook)
	if _, configured := st.Configured["secret"]; configured {
		t.Fatalf("未配置的 secret 不应标示为已配置: %+v", st)
	}

	// 已有旧值时回传掩码应沿用旧值，而不是覆盖成掩码。
	if err := svc.SaveChannels([]Channel{{
		Type: ChannelWebhook, Enabled: true,
		Config: map[string]string{"url": "https://example.com/hook", "secret": "real-old"},
	}}); err != nil {
		t.Fatalf("save real secret: %v", err)
	}
	if err := svc.SaveChannels([]Channel{{
		Type: ChannelWebhook, Enabled: true,
		Config: map[string]string{"url": "https://example.com/hook", "secret": MaskedCredential},
	}}); err != nil {
		t.Fatalf("save mask again: %v", err)
	}
	if internal := internalChannelConfig(svc, ChannelWebhook); internal["secret"] != "real-old" {
		t.Fatalf("回传掩码未沿用旧值: %+v", internal)
	}
}

// TestSaveChannelsContextTokenMaskPreservesAndOmissionClears 校验 ClawBot 的 contextToken：
// 保存设置时回显掩码原样提交必须沿用旧值；省略或显式空串仍清空以回退轮询会话；
// 无旧值时掩码不得被当作真实凭据写入。
func TestSaveChannelsContextTokenMaskPreservesAndOmissionClears(t *testing.T) {
	svc, _ := New("")
	base := func(extra map[string]string) []Channel {
		cfg := map[string]string{"botToken": "claw-token", "accountId": "acc-1", "toUser": "wx_user@im.wechat"}
		for k, v := range extra {
			cfg[k] = v
		}
		return []Channel{{Type: ChannelWeChatClawBot, Enabled: true, Config: cfg}}
	}
	if err := svc.SaveChannels(base(map[string]string{"contextToken": "ctx-real"})); err != nil {
		t.Fatalf("save real token: %v", err)
	}
	st := channelStatusOf(svc.Channels(), ChannelWeChatClawBot)
	if st.Config["contextToken"] != MaskedCredential {
		t.Fatalf("GET 回显 contextToken 应为掩码: %+v", st.Config)
	}

	// 模拟前端保存设置：掩码原样回传（其它配置可能同时被修改）→ 沿用旧值。
	if err := svc.SaveChannels(base(map[string]string{"contextToken": MaskedCredential})); err != nil {
		t.Fatalf("save mask: %v", err)
	}
	if got := internalChannelConfig(svc, ChannelWeChatClawBot)["contextToken"]; got != "ctx-real" {
		t.Fatalf("回传掩码后 contextToken 应沿用旧值，得到 %q", got)
	}

	// 显式清空（空串）→ 清空，不残留旧令牌。
	if err := svc.SaveChannels(base(map[string]string{"contextToken": ""})); err != nil {
		t.Fatalf("save empty token: %v", err)
	}
	if got := internalChannelConfig(svc, ChannelWeChatClawBot)["contextToken"]; got != "" {
		t.Fatalf("显式清空后 contextToken 应被清除，得到 %q", got)
	}

	// 省略 → 同样清空（保持轮询回退语义）。
	if err := svc.SaveChannels(base(map[string]string{"contextToken": "ctx-again"})); err != nil {
		t.Fatalf("save token again: %v", err)
	}
	if err := svc.SaveChannels(base(nil)); err != nil {
		t.Fatalf("save without token: %v", err)
	}
	if got := internalChannelConfig(svc, ChannelWeChatClawBot)["contextToken"]; got != "" {
		t.Fatalf("省略 contextToken 应清空，得到 %q", got)
	}

	// 无旧值时回传掩码不得把掩码写入存储。
	svc2, _ := New("")
	if err := svc2.SaveChannels(base(map[string]string{"contextToken": MaskedCredential})); err != nil {
		t.Fatalf("save mask without old: %v", err)
	}
	if got := internalChannelConfig(svc2, ChannelWeChatClawBot)["contextToken"]; got != "" {
		t.Fatalf("无旧值时掩码不应写入存储，得到 %q", got)
	}
}
