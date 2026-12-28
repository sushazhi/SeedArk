package notify

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/url"
	"strings"
)

const (
	defaultQQTokenBase = "https://bots.qq.com"
	defaultQQAPIBase   = "https://api.sgroup.qq.com"
)

// preserveManagedChannelConfig 保留由扫码登录等流程托管、前端表单不直接回传的凭据字段：
// 微信 ClawBot 的 botToken / accountId，以及扫码绑定的 QQ 机器人、飞书、钉钉应用凭据。
// 对其余渠道的敏感字段（通用 Webhook secret、Telegram/Slack/Discord botToken、
// VoceChat apiKey、企业微信 appSecret），未提供、空值或回显掩码提交时同样沿用旧值，
// 避免编辑快照省略表单把旧密钥清空。
func (s *Service) preserveManagedChannelConfig(raw Channel) Channel {
	typ := strings.ToLower(strings.TrimSpace(raw.Type))
	var keys []string
	switch typ {
	case ChannelWeChatClawBot:
		keys = []string{"botToken", "accountId"}
	case ChannelQQBot:
		if s.qqBotManaged() {
			keys = []string{"appId", "appSecret"}
		}
	case ChannelFeishu:
		if s.feishuManaged() {
			keys = []string{"appId", "appSecret"}
		}
	case ChannelDingTalk:
		if s.dingtalkManaged() {
			keys = []string{"clientId", "clientSecret"}
		}
	}
	s.mu.Lock()
	prev := s.channels[typ]
	s.mu.Unlock()
	merged := cloneStringMap(raw.Config)
	for _, key := range keys {
		if strings.TrimSpace(merged[key]) == "" && prev.Config[key] != "" {
			merged[key] = prev.Config[key]
		}
	}
	// 敏感凭据字段：未提供、空值或回显掩码均沿用旧值；旧值不存在则丢弃该键，
	// 防止前端把掩码当作真实凭据写回。
	for key := range preserveConfigKeys {
		val := strings.TrimSpace(merged[key])
		if val != "" && val != MaskedCredential {
			continue
		}
		if prev.Config[key] != "" {
			merged[key] = prev.Config[key]
		} else {
			delete(merged, key)
		}
	}
	// contextToken 单独处理：GET 回显会把它替换成掩码，但省略/空串仍需保留
	// 「显式清空，回退到轮询记录的最近会话」语义。因此只在收到掩码时沿用旧值，
	// 省略或空串保持清空；旧值不存在时丢弃掩码，防止把掩码写回存储。
	if strings.TrimSpace(merged["contextToken"]) == MaskedCredential {
		if prev.Config["contextToken"] != "" {
			merged["contextToken"] = prev.Config["contextToken"]
		} else {
			delete(merged, "contextToken")
		}
	}
	raw.Config = merged
	return raw
}

// sendQQBot 通过 QQ 开放平台发送主动通知。
// 协议参考 MoviePilot v3 app/modules/qqbot/api.py：
// 先用 appId/clientSecret 换取应用访问令牌，再调用单聊或群聊主动消息接口。
func (s *Service) sendQQBot(ctx context.Context, cfg map[string]string, n Notification) error {
	tokenBase := strings.TrimRight(s.qqTokenBase, "/")
	if tokenBase == "" {
		tokenBase = defaultQQTokenBase
	}
	raw, _, err := s.postJSON(ctx, s.client, tokenBase+"/app/getAppAccessToken", nil, map[string]string{
		"appId":        cfg["appId"],
		"clientSecret": cfg["appSecret"],
	})
	if err != nil {
		return fmt.Errorf("QQ 获取访问令牌失败：%w", err)
	}
	var tokenRes struct {
		AccessToken string          `json:"access_token"`
		ExpiresIn   json.RawMessage `json:"expires_in"`
		Code        int             `json:"code"`
		Message     string          `json:"message"`
	}
	if err := json.Unmarshal(raw, &tokenRes); err != nil {
		return errors.New("QQ 访问令牌返回无法解析")
	}
	if tokenRes.AccessToken == "" {
		if tokenRes.Message != "" {
			return fmt.Errorf("QQ 获取访问令牌失败 %d：%s", tokenRes.Code, tokenRes.Message)
		}
		return errors.New("QQ 获取访问令牌失败：响应缺少 access_token")
	}

	apiBase := strings.TrimRight(s.qqAPIBase, "/")
	if apiBase == "" {
		apiBase = defaultQQAPIBase
	}
	targetType := strings.ToLower(strings.TrimSpace(cfg["targetType"]))
	useGroup := targetType == "group" || (targetType != "private" && cfg["groupOpenId"] != "")
	var endpoint, target string
	if useGroup {
		target = strings.TrimSpace(cfg["groupOpenId"])
		if target == "" {
			return errors.New("QQ 机器人：未配置群聊 Group OpenID")
		}
		endpoint = apiBase + "/v2/groups/" + url.PathEscape(target) + "/messages"
	} else {
		target = strings.TrimSpace(cfg["openId"])
		if target == "" {
			return errors.New("QQ 机器人：未配置单聊 OpenID")
		}
		endpoint = apiBase + "/v2/users/" + url.PathEscape(target) + "/messages"
	}

	payload := map[string]any{
		"content":  truncateRunes(renderText(n), 1800),
		"msg_type": 0,
	}
	raw, _, err = s.postJSON(ctx, s.client, endpoint, map[string]string{
		"Authorization": "QQBot " + tokenRes.AccessToken,
	}, payload)
	if err != nil {
		slog.Warn("通知：QQ 机器人发送失败", "err", err)
		return err
	}
	var res struct {
		ID      string `json:"id"`
		Code    int    `json:"code"`
		Message string `json:"message"`
	}
	if json.Unmarshal(raw, &res) == nil && res.Code != 0 {
		if res.Message != "" {
			return fmt.Errorf("QQ 机器人返回错误 %d：%s", res.Code, res.Message)
		}
		return fmt.Errorf("QQ 机器人返回错误 %d", res.Code)
	}
	return nil
}
