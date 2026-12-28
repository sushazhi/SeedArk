package notify

import (
	"bytes"
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"
)

// 推送渠道类型（参考 MoviePilot v3 内置通知渠道：企业微信、微信 ClawBot、QQ 机器人、
// 飞书、Telegram、钉钉、Slack、Discord、Synology Chat、VoceChat；通用 Webhook 作为扩展入口）。
const (
	ChannelWeChat        = "wechat"
	ChannelWeChatClawBot = "wechatclawbot"
	ChannelQQBot         = "qqbot"
	ChannelFeishu        = "feishu"
	ChannelTelegram      = "telegram"
	ChannelDingTalk      = "dingtalk"
	ChannelSlack         = "slack"
	ChannelDiscord       = "discord"
	ChannelSynologyChat  = "synologychat"
	ChannelVoceChat      = "vocechat"
	ChannelWebhook       = "webhook"
)

var channelOrder = []string{
	ChannelWeChat,
	ChannelWeChatClawBot,
	ChannelQQBot,
	ChannelFeishu,
	ChannelTelegram,
	ChannelDingTalk,
	ChannelSlack,
	ChannelDiscord,
	ChannelSynologyChat,
	ChannelVoceChat,
	ChannelWebhook,
}

var channelNames = map[string]string{
	ChannelWeChat:        "企业微信",
	ChannelWeChatClawBot: "微信 ClawBot",
	ChannelQQBot:         "QQ 机器人",
	ChannelFeishu:        "飞书",
	ChannelTelegram:      "Telegram",
	ChannelDingTalk:      "钉钉机器人",
	ChannelSlack:         "Slack",
	ChannelDiscord:       "Discord",
	ChannelSynologyChat:  "Synology Chat",
	ChannelVoceChat:      "VoceChat",
	ChannelWebhook:       "Webhook",
}

// channelFields 各渠道允许保存的配置字段（避免把任意键写入配置文件）。
var channelFields = map[string][]string{
	ChannelWeChat:        {"corpId", "agentId", "appSecret", "toUser", "proxy"},
	ChannelWeChatClawBot: {"baseUrl", "botToken", "accountId", "toUser", "contextToken"},
	ChannelQQBot:         {"appId", "appSecret", "openId", "groupOpenId", "targetType"},
	ChannelFeishu:        {"appId", "appSecret", "openId", "chatId", "baseUrl"},
	ChannelTelegram:      {"botToken", "chatId", "topicId", "apiUrl", "proxy"},
	ChannelDingTalk:      {"webhook", "secret", "clientId", "clientSecret", "targetType", "userId", "openConversationId"},
	ChannelSlack:         {"botToken", "channel"},
	ChannelDiscord:       {"botToken", "channelId"},
	ChannelSynologyChat:  {"webhook"},
	ChannelVoceChat:      {"host", "apiKey", "channelId"},
	ChannelWebhook:       {"url", "secret"},
}

// MaskedCredential 设置接口回显敏感凭据时使用的固定掩码；保存时若收到该掩码视为
// 「沿用旧值」，不得把掩码写回成真实凭据。
const MaskedCredential = "********"

// sensitiveConfigKeys 各渠道中的凭据类字段：GET 回显时掩码并标示是否已配置。
var sensitiveConfigKeys = map[string]bool{
	"botToken":     true,
	"appSecret":    true,
	"secret":       true,
	"apiKey":       true,
	"clientSecret": true,
	"contextToken": true,
}

// preserveConfigKeys 保存时缺省、空值或掩码提交沿用旧值的敏感字段。
// contextToken 不纳入：它需要保留「省略即清空、回退轮询记录的最近会话」语义，
// 仅对回显掩码做沿用旧值处理（见 preserveManagedChannelConfig）。
var preserveConfigKeys = map[string]bool{
	"botToken":     true,
	"appSecret":    true,
	"secret":       true,
	"apiKey":       true,
	"clientSecret": true,
}

// Channel 一个外部推送渠道的配置（按类型唯一，持久化到 notifications.json）。
// Categories 为空表示接收全部通知分类；MinLevel 为空或 info 表示不限制级别。
type Channel struct {
	Type       string            `json:"type"`
	Enabled    bool              `json:"enabled"`
	Config     map[string]string `json:"config,omitempty"`
	Categories []string          `json:"categories,omitempty"`
	MinLevel   string            `json:"minLevel,omitempty"`
}

// ChannelStatus 设置接口返回的渠道配置与最近投递状态。
type ChannelStatus struct {
	Type    string            `json:"type"`
	Enabled bool              `json:"enabled"`
	Config  map[string]string `json:"config"`
	// Configured 标示敏感凭据字段是否已配置（Config 中对应值为掩码，不回显明文）。
	Configured      map[string]bool `json:"configured,omitempty"`
	Categories      []string        `json:"categories,omitempty"`
	MinLevel        string          `json:"minLevel,omitempty"`
	LastDeliveredAt int64           `json:"lastDeliveredAt"`
	LastError       string          `json:"lastError"`
}

// notifyCategoryOrder 是后端允许订阅的通知分类（与前端筛选项保持一致）。
var notifyCategoryOrder = []string{
	CategorySystem,
	CategoryConnection,
	CategoryTorrent,
	CategoryPolicy,
	CategoryAutoMove,
}

// Settings 通知推送设置响应。
type Settings struct {
	Channels []ChannelStatus `json:"channels"`
}

type channelState struct {
	lastDeliveredAt int64
	lastError       string
}

func cloneStringMap(in map[string]string) map[string]string {
	out := make(map[string]string, len(in))
	for k, v := range in {
		out[k] = v
	}
	return out
}

func cloneChannel(ch Channel) Channel {
	categories := make([]string, len(ch.Categories))
	copy(categories, ch.Categories)
	return Channel{
		Type:       ch.Type,
		Enabled:    ch.Enabled,
		Config:     cloneStringMap(ch.Config),
		Categories: categories,
		MinLevel:   ch.MinLevel,
	}
}

func stringSlicesEqual(a, b []string) bool {
	if len(a) != len(b) {
		return false
	}
	for i := range a {
		if a[i] != b[i] {
			return false
		}
	}
	return true
}

func notifyLevelRank(level string) int {
	switch strings.ToLower(strings.TrimSpace(level)) {
	case LevelError:
		return 2
	case LevelWarning:
		return 1
	default:
		return 0
	}
}

func normalizeNotifyCategories(raw []string) ([]string, error) {
	if len(raw) == 0 {
		return nil, nil
	}
	seen := make(map[string]bool, len(raw))
	out := make([]string, 0, len(raw))
	for _, item := range raw {
		cat := strings.ToLower(strings.TrimSpace(item))
		if cat == "" || seen[cat] {
			continue
		}
		valid := false
		for _, known := range notifyCategoryOrder {
			if cat == known {
				valid = true
				break
			}
		}
		if !valid {
			return nil, fmt.Errorf("不支持的推送分类：%s", item)
		}
		seen[cat] = true
		out = append(out, cat)
	}
	if len(out) == len(notifyCategoryOrder) {
		// 选中全部分类等价于不限制分类，保持存储精简。
		return nil, nil
	}
	return out, nil
}

func normalizeNotifyMinLevel(raw string) (string, error) {
	level := strings.ToLower(strings.TrimSpace(raw))
	switch level {
	case "", LevelInfo:
		return "", nil
	case LevelWarning, LevelError:
		return level, nil
	case "warn":
		return LevelWarning, nil
	default:
		return "", errors.New("推送级别仅支持 info、warning 或 error")
	}
}

// channelMatchesNotification 判断通知是否满足渠道的订阅筛选条件。
func channelMatchesNotification(ch Channel, n Notification) bool {
	if len(ch.Categories) > 0 {
		matched := false
		for _, cat := range ch.Categories {
			if strings.EqualFold(cat, n.Category) {
				matched = true
				break
			}
		}
		if !matched {
			return false
		}
	}
	if ch.MinLevel != "" && notifyLevelRank(n.Level) < notifyLevelRank(ch.MinLevel) {
		return false
	}
	return true
}

func isSupportedChannel(typ string) bool {
	_, ok := channelNames[typ]
	return ok
}

func (s *Service) channelListLocked() []Channel {
	out := make([]Channel, 0, len(s.channels))
	for _, typ := range channelOrder {
		if ch, ok := s.channels[typ]; ok {
			out = append(out, cloneChannel(ch))
		}
	}
	return out
}

func (s *Service) enabledChannelsLocked() []Channel {
	out := make([]Channel, 0, len(s.channels))
	for _, typ := range channelOrder {
		if ch, ok := s.channels[typ]; ok && ch.Enabled {
			out = append(out, cloneChannel(ch))
		}
	}
	return out
}

// Channels 返回全部支持渠道的配置与最近投递状态。
func (s *Service) Channels() Settings {
	res := Settings{Channels: make([]ChannelStatus, 0, len(channelOrder))}
	if s == nil {
		return res
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, typ := range channelOrder {
		ch := s.channels[typ]
		st := s.states[typ]
		cfg := cloneStringMap(ch.Config)
		configured := make(map[string]bool)
		for key := range sensitiveConfigKeys {
			if val, ok := cfg[key]; ok && strings.TrimSpace(val) != "" {
				configured[key] = true
				cfg[key] = MaskedCredential
			} else {
				delete(cfg, key)
			}
		}
		res.Channels = append(res.Channels, ChannelStatus{
			Type:            typ,
			Enabled:         ch.Enabled,
			Config:          cfg,
			Configured:      configured,
			Categories:      ch.Categories,
			MinLevel:        ch.MinLevel,
			LastDeliveredAt: st.lastDeliveredAt,
			LastError:       st.lastError,
		})
	}
	return res
}

// SaveChannels 校验并整体保存推送渠道配置。
func (s *Service) SaveChannels(channels []Channel) error {
	if s == nil {
		return errors.New("通知服务未启用")
	}
	next := make(map[string]Channel, len(channels))
	for _, raw := range channels {
		raw = s.preserveManagedChannelConfig(raw)
		ch, err := normalizeChannel(raw)
		if err != nil {
			return err
		}
		if _, dup := next[ch.Type]; dup {
			return fmt.Errorf("%s：渠道重复", channelNames[ch.Type])
		}
		next[ch.Type] = ch
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.states == nil {
		s.states = make(map[string]channelState)
	}
	for typ, ch := range next {
		prev, existed := s.channels[typ]
		if existed && prev.Enabled == ch.Enabled && mapsEqual(prev.Config, ch.Config) &&
			stringSlicesEqual(prev.Categories, ch.Categories) && prev.MinLevel == ch.MinLevel {
			continue
		}
		st := s.states[typ]
		st.lastError = ""
		s.states[typ] = st
	}
	s.channels = next
	s.persistLocked()
	return nil
}

func mapsEqual(a, b map[string]string) bool {
	if len(a) != len(b) {
		return false
	}
	for k, v := range a {
		if b[k] != v {
			return false
		}
	}
	return true
}

func normalizeChannel(raw Channel) (Channel, error) {
	typ := strings.ToLower(strings.TrimSpace(raw.Type))
	name, ok := channelNames[typ]
	if !ok {
		return Channel{}, fmt.Errorf("不支持的通知渠道：%s", raw.Type)
	}
	clean := make(map[string]string, len(channelFields[typ]))
	for _, key := range channelFields[typ] {
		if v, exists := raw.Config[key]; exists {
			v = strings.TrimSpace(v)
			switch key {
			case "baseUrl", "apiUrl", "host":
				v = strings.TrimRight(v, "/")
			}
			if v != "" {
				clean[key] = v
			}
		}
	}
	categories, err := normalizeNotifyCategories(raw.Categories)
	if err != nil {
		return Channel{}, fmt.Errorf("%s：%w", name, err)
	}
	minLevel, err := normalizeNotifyMinLevel(raw.MinLevel)
	if err != nil {
		return Channel{}, fmt.Errorf("%s：%w", name, err)
	}
	ch := Channel{Type: typ, Enabled: raw.Enabled, Config: clean, Categories: categories, MinLevel: minLevel}
	if err := validateChannelConfig(typ, clean, raw.Enabled); err != nil {
		return Channel{}, fmt.Errorf("%s：%w", name, err)
	}
	return ch, nil
}

func isDigits(s string) bool {
	if s == "" {
		return false
	}
	for _, r := range s {
		if r < '0' || r > '9' {
			return false
		}
	}
	return true
}

func validateChannelConfig(typ string, cfg map[string]string, enabled bool) error {
	require := func(label string, keys ...string) error {
		if !enabled {
			return nil
		}
		for _, key := range keys {
			if cfg[key] == "" {
				return fmt.Errorf("%s不能为空", label)
			}
		}
		return nil
	}
	checkURL := func(key, label string, required bool) error {
		v := cfg[key]
		if v == "" {
			if enabled && required {
				return fmt.Errorf("%s不能为空", label)
			}
			return nil
		}
		if err := validateHTTPURL(v); err != nil {
			return fmt.Errorf("%s必须是有效的 http(s) URL", label)
		}
		return nil
	}
	checkOptionalDigits := func(key, label string) error {
		if v := cfg[key]; v != "" && !isDigits(v) {
			return fmt.Errorf("%s必须是数字", label)
		}
		return nil
	}
	switch typ {
	case ChannelWebhook:
		return checkURL("url", "推送地址", true)
	case ChannelTelegram:
		if err := require("Telegram Bot Token 和 Chat ID", "botToken", "chatId"); err != nil {
			return err
		}
		if err := checkOptionalDigits("topicId", "Topic ID"); err != nil {
			return err
		}
		if err := checkURL("apiUrl", "API 地址", false); err != nil {
			return err
		}
		if p := cfg["proxy"]; p != "" {
			if err := validateProxyURL(p); err != nil {
				return err
			}
		}
	case ChannelFeishu:
		if err := require("App ID 和 App Secret", "appId", "appSecret"); err != nil {
			return err
		}
		if enabled && cfg["openId"] == "" && cfg["chatId"] == "" {
			return errors.New("Open ID 和 Chat ID 至少填写一项")
		}
		return checkURL("baseUrl", "服务地址", false)
	case ChannelWeChatClawBot:
		if enabled && cfg["botToken"] == "" {
			return errors.New("请先扫码登录微信 ClawBot")
		}
		return checkURL("baseUrl", "服务地址", false)
	case ChannelQQBot:
		targetType := strings.ToLower(cfg["targetType"])
		if targetType != "" && targetType != "private" && targetType != "group" {
			return errors.New("发送目标类型仅支持 private 或 group")
		}
		if !enabled {
			return nil
		}
		if cfg["appId"] == "" || cfg["appSecret"] == "" {
			return errors.New("App ID 和 App Secret 不能为空")
		}
		if cfg["openId"] == "" && cfg["groupOpenId"] == "" {
			return errors.New("单聊 OpenID 和群聊 Group OpenID 至少填写一项")
		}
		if targetType == "private" && cfg["openId"] == "" {
			return errors.New("选择单聊时需填写单聊 OpenID")
		}
		if targetType == "group" && cfg["groupOpenId"] == "" {
			return errors.New("选择群聊时需填写群聊 Group OpenID")
		}
	case ChannelWeChat:
		if err := require("CorpID、AgentID 和 App Secret", "corpId", "agentId", "appSecret"); err != nil {
			return err
		}
		if cfg["agentId"] != "" && !isDigits(cfg["agentId"]) {
			return errors.New("AgentID 必须是数字")
		}
		if p := cfg["proxy"]; p != "" {
			if err := validateProxyURL(p); err != nil {
				return err
			}
		}
	case ChannelDingTalk:
		clientID := strings.TrimSpace(cfg["clientId"])
		clientSecret := strings.TrimSpace(cfg["clientSecret"])
		// 填了 Client ID / Client Secret 即使用应用机器人主动消息，否则沿用群自定义机器人 Webhook。
		if clientID != "" || clientSecret != "" {
			targetType := strings.ToLower(strings.TrimSpace(cfg["targetType"]))
			if targetType != "" && targetType != "user" && targetType != "private" && targetType != "group" {
				return errors.New("接收目标类型仅支持 user 或 group")
			}
			if targetType == "private" {
				targetType = "user"
			}
			if !enabled {
				return nil
			}
			if clientID == "" || clientSecret == "" {
				return errors.New("钉钉 Client ID 和 Client Secret 不能为空")
			}
			userID := strings.TrimSpace(cfg["userId"])
			conversationID := strings.TrimSpace(cfg["openConversationId"])
			if targetType == "" {
				if conversationID != "" && userID == "" {
					targetType = "group"
				} else {
					targetType = "user"
				}
			}
			if targetType == "user" && userID == "" {
				return errors.New("选择单聊时需填写接收用户 userId")
			}
			if targetType == "group" && conversationID == "" {
				return errors.New("选择群聊时需填写群 openConversationId")
			}
			return nil
		}
		if !enabled {
			return nil
		}
		return checkURL("webhook", "Webhook 地址", true)
	case ChannelSlack:
		return require("Bot Token 和频道", "botToken", "channel")
	case ChannelDiscord:
		return require("Bot Token 和频道 ID", "botToken", "channelId")
	case ChannelSynologyChat:
		return checkURL("webhook", "Webhook 地址", true)
	case ChannelVoceChat:
		if err := checkURL("host", "服务地址", true); err != nil {
			return err
		}
		if err := require("API Key 和频道 ID", "apiKey", "channelId"); err != nil {
			return err
		}
		if cfg["channelId"] != "" && !isDigits(cfg["channelId"]) {
			return errors.New("频道 ID 必须是数字")
		}
	}
	return nil
}

func validateHTTPURL(raw string) error {
	u, err := url.Parse(raw)
	if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Host == "" {
		return errors.New("invalid url")
	}
	return nil
}

func validateProxyURL(raw string) error {
	u, err := url.Parse(raw)
	if err != nil || u.Host == "" {
		return errors.New("代理地址必须是有效的 http/https/socks5 URL")
	}
	switch strings.ToLower(u.Scheme) {
	case "http", "https", "socks5", "socks5h":
		return nil
	default:
		return errors.New("代理地址必须是有效的 http/https/socks5 URL")
	}
}

// TestChannel 使用已保存的配置向指定渠道同步发送一条测试消息。
func (s *Service) TestChannel(typ string) error {
	if s == nil {
		return errors.New("通知服务未启用")
	}
	typ = strings.ToLower(strings.TrimSpace(typ))
	if !isSupportedChannel(typ) {
		return fmt.Errorf("不支持的通知渠道：%s", typ)
	}
	s.mu.Lock()
	ch, ok := s.channels[typ]
	s.mu.Unlock()
	if !ok || len(ch.Config) == 0 {
		return fmt.Errorf("%s：请先保存渠道配置", channelNames[typ])
	}
	ch.Enabled = true
	norm, err := normalizeChannel(ch)
	if err != nil {
		return err
	}
	item := Notification{
		ID:       "test-" + strconv.FormatInt(time.Now().UnixMilli(), 10),
		Time:     time.Now().Unix(),
		Level:    LevelInfo,
		Category: CategorySystem,
		Event:    "notify.test",
		Title:    "SeedArk 测试通知",
		Message:  "这是一条测试通知，用于验证推送渠道是否配置正确。",
	}
	if err := s.sendChannel(context.Background(), norm, item); err != nil {
		s.recordChannelResult(norm.Type, err)
		return err
	}
	s.recordChannelResult(norm.Type, nil)
	return nil
}

func (s *Service) deliverOne(ch Channel, n Notification) {
	err := s.sendChannel(context.Background(), ch, n)
	s.recordChannelResult(ch.Type, err)
	if err != nil {
		slog.Warn("通知：推送失败", "channel", ch.Type, "err", err)
	}
}

func (s *Service) recordChannelResult(typ string, err error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.states == nil {
		s.states = make(map[string]channelState)
	}
	st := s.states[typ]
	if err != nil {
		st.lastError = err.Error()
	} else {
		st.lastDeliveredAt = time.Now().Unix()
		st.lastError = ""
	}
	s.states[typ] = st
}

const notifyUserAgent = "SeedArk-Notify/1.0"

func (s *Service) sendChannel(ctx context.Context, ch Channel, n Notification) error {
	timeout := 8 * time.Second
	if ch.Type == ChannelWeChatClawBot {
		timeout = clawBotSendTimeout
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	switch ch.Type {
	case ChannelWebhook:
		return s.sendWebhook(ctx, ch.Config, n)
	case ChannelTelegram:
		return s.sendTelegram(ctx, ch.Config, n)
	case ChannelFeishu:
		return s.sendFeishu(ctx, ch.Config, n)
	case ChannelWeChat:
		return s.sendWeChat(ctx, ch.Config, n)
	case ChannelWeChatClawBot:
		return s.sendWeChatClawBot(ctx, ch.Config, n)
	case ChannelQQBot:
		return s.sendQQBot(ctx, ch.Config, n)
	case ChannelDingTalk:
		return s.sendDingTalk(ctx, ch.Config, n)
	case ChannelSlack:
		return s.sendSlack(ctx, ch.Config, n)
	case ChannelDiscord:
		return s.sendDiscord(ctx, ch.Config, n)
	case ChannelSynologyChat:
		return s.sendSynologyChat(ctx, ch.Config, n)
	case ChannelVoceChat:
		return s.sendVoceChat(ctx, ch.Config, n)
	default:
		return fmt.Errorf("不支持的推送渠道：%s", ch.Type)
	}
}

type webhookPayload struct {
	ID       string            `json:"id"`
	Time     int64             `json:"time"`
	Level    string            `json:"level"`
	Category string            `json:"category"`
	Event    string            `json:"event,omitempty"`
	Title    string            `json:"title"`
	Message  string            `json:"message"`
	Params   map[string]string `json:"params,omitempty"`
}

func (s *Service) sendWebhook(ctx context.Context, cfg map[string]string, n Notification) error {
	payload := webhookPayload{
		ID: n.ID, Time: n.Time, Level: n.Level, Category: n.Category,
		Event: n.Event, Title: n.Title, Message: n.Message, Params: n.Params,
	}
	headers := map[string]string{}
	if n.Event != "" {
		headers["X-SeedArk-Event"] = n.Event
	}
	if cfg["secret"] != "" {
		headers["X-SeedArk-Secret"] = cfg["secret"]
	}
	_, _, err := s.postJSON(ctx, s.client, cfg["url"], headers, payload)
	return err
}

func (s *Service) sendTelegram(ctx context.Context, cfg map[string]string, n Notification) error {
	client, closeFn, err := s.clientWithProxy(cfg["proxy"])
	if err != nil {
		return err
	}
	defer closeFn()
	base := strings.TrimRight(cfg["apiUrl"], "/")
	if base == "" {
		base = strings.TrimRight(s.telegramBase, "/")
	}
	if base == "" {
		base = "https://api.telegram.org"
	}
	endpoint := base + "/bot" + cfg["botToken"] + "/sendMessage"
	payload := map[string]any{
		"chat_id":                  cfg["chatId"],
		"text":                     truncateRunes(renderText(n), 3800),
		"disable_web_page_preview": true,
	}
	if topicID, err := strconv.Atoi(cfg["topicId"]); err == nil && topicID > 0 {
		payload["message_thread_id"] = topicID
	}
	raw, _, err := s.postJSON(ctx, client, endpoint, nil, payload)
	if err != nil {
		return err
	}
	var res struct {
		OK          bool   `json:"ok"`
		Description string `json:"description"`
	}
	if json.Unmarshal(raw, &res) == nil && !res.OK {
		if res.Description != "" {
			return errors.New(res.Description)
		}
		return errors.New("Telegram 返回失败")
	}
	return nil
}

func (s *Service) sendFeishu(ctx context.Context, cfg map[string]string, n Notification) error {
	base := strings.TrimRight(cfg["baseUrl"], "/")
	if base == "" {
		base = strings.TrimRight(s.feishuBase, "/")
	}
	if base == "" {
		base = "https://open.feishu.cn"
	}
	tokenRaw, _, err := s.postJSON(ctx, s.client, base+"/open-apis/auth/v3/tenant_access_token/internal", nil, map[string]string{
		"app_id":     cfg["appId"],
		"app_secret": cfg["appSecret"],
	})
	if err != nil {
		return err
	}
	var tokenRes struct {
		Code   int    `json:"code"`
		Msg    string `json:"msg"`
		Token  string `json:"tenant_access_token"`
		Expire int    `json:"expire"`
	}
	if err := json.Unmarshal(tokenRaw, &tokenRes); err != nil {
		return errors.New("飞书返回无法解析")
	}
	if tokenRes.Code != 0 || tokenRes.Token == "" {
		if tokenRes.Msg != "" {
			return fmt.Errorf("飞书获取访问令牌失败 %d：%s", tokenRes.Code, tokenRes.Msg)
		}
		return fmt.Errorf("飞书获取访问令牌失败 %d", tokenRes.Code)
	}

	receiveType, receiveID := "open_id", cfg["openId"]
	if cfg["chatId"] != "" {
		receiveType, receiveID = "chat_id", cfg["chatId"]
	}
	content, _ := json.Marshal(map[string]string{"text": truncateRunes(renderText(n), 4000)})
	endpoint := base + "/open-apis/im/v1/messages?receive_id_type=" + url.QueryEscape(receiveType)
	payload := map[string]string{
		"receive_id": receiveID,
		"msg_type":   "text",
		"content":    string(content),
	}
	raw, _, err := s.postJSON(ctx, s.client, endpoint, map[string]string{
		"Authorization": "Bearer " + tokenRes.Token,
	}, payload)
	if err != nil {
		return err
	}
	var res struct {
		Code int    `json:"code"`
		Msg  string `json:"msg"`
	}
	if json.Unmarshal(raw, &res) == nil && res.Code != 0 {
		if res.Msg != "" {
			return fmt.Errorf("飞书返回错误 %d：%s", res.Code, res.Msg)
		}
		return fmt.Errorf("飞书返回错误 %d", res.Code)
	}
	return nil
}

func (s *Service) sendWeChat(ctx context.Context, cfg map[string]string, n Notification) error {
	client, closeFn, err := s.clientWithProxy(cfg["proxy"])
	if err != nil {
		return err
	}
	defer closeFn()
	base := strings.TrimRight(s.wechatBase, "/")
	if base == "" {
		base = "https://qyapi.weixin.qq.com"
	}
	tokenQuery := url.Values{}
	tokenQuery.Set("corpid", cfg["corpId"])
	tokenQuery.Set("corpsecret", cfg["appSecret"])
	tokenRaw, _, err := s.getJSON(ctx, client, base+"/cgi-bin/gettoken?"+tokenQuery.Encode(), nil)
	if err != nil {
		return err
	}
	var tokenRes struct {
		ErrCode     int    `json:"errcode"`
		ErrMsg      string `json:"errmsg"`
		AccessToken string `json:"access_token"`
	}
	if err := json.Unmarshal(tokenRaw, &tokenRes); err != nil {
		return errors.New("企业微信返回无法解析")
	}
	if tokenRes.ErrCode != 0 || tokenRes.AccessToken == "" {
		if tokenRes.ErrMsg != "" {
			return fmt.Errorf("企业微信获取访问令牌失败 %d：%s", tokenRes.ErrCode, tokenRes.ErrMsg)
		}
		return fmt.Errorf("企业微信获取访问令牌失败 %d", tokenRes.ErrCode)
	}

	agentID, _ := strconv.Atoi(cfg["agentId"])
	toUser := cfg["toUser"]
	if toUser == "" {
		toUser = "@all"
	}
	payload := map[string]any{
		"touser":  toUser,
		"msgtype": "text",
		"agentid": agentID,
		"text": map[string]string{
			"content": truncateUTF8(renderText(n), 2000),
		},
		"safe": 0,
	}
	msgQuery := url.Values{}
	msgQuery.Set("access_token", tokenRes.AccessToken)
	raw, _, err := s.postJSON(ctx, client, base+"/cgi-bin/message/send?"+msgQuery.Encode(), nil, payload)
	if err != nil {
		return err
	}
	return checkErrCode(raw)
}

func (s *Service) sendDingTalk(ctx context.Context, cfg map[string]string, n Notification) error {
	if strings.TrimSpace(cfg["clientId"]) != "" || strings.TrimSpace(cfg["clientSecret"]) != "" {
		return s.sendDingTalkRobot(ctx, cfg, n)
	}
	endpoint := cfg["webhook"]
	if secret := cfg["secret"]; secret != "" {
		u, err := url.Parse(endpoint)
		if err != nil {
			return errors.New("钉钉 Webhook 地址无效")
		}
		ts := strconv.FormatInt(time.Now().UnixMilli(), 10)
		sign := dingTalkSign(secret, ts)
		q := u.Query()
		q.Set("timestamp", ts)
		q.Set("sign", sign)
		u.RawQuery = q.Encode()
		endpoint = u.String()
	}
	title := singleLine(n.Title)
	if title == "" {
		title = "SeedArk 通知"
	}
	payload := map[string]any{
		"msgtype": "markdown",
		"markdown": map[string]string{
			"title": title,
			"text":  truncateUTF8(renderMarkdown(n), 18000),
		},
	}
	raw, _, err := s.postJSON(ctx, s.client, endpoint, nil, payload)
	if err != nil {
		return err
	}
	return checkErrCode(raw)
}

func dingTalkSign(secret, timestamp string) string {
	mac := hmac.New(sha256.New, []byte(secret))
	mac.Write([]byte(timestamp + "\n" + secret))
	return base64.StdEncoding.EncodeToString(mac.Sum(nil))
}

// sendDingTalkRobot 通过钉钉开放平台发送应用机器人主动消息。
// 协议参考 dsh-im src/channels/dingtalk/dingtalk-api.mjs：
// 先用 clientId/clientSecret 换取 accessToken，再按 userId 或 openConversationId 调用机器人消息接口。
func (s *Service) sendDingTalkRobot(ctx context.Context, cfg map[string]string, n Notification) error {
	clientID := strings.TrimSpace(cfg["clientId"])
	clientSecret := strings.TrimSpace(cfg["clientSecret"])
	if clientID == "" || clientSecret == "" {
		return errors.New("钉钉 Client ID 和 Client Secret 不能为空")
	}
	apiBase := s.dingtalkAPIClientBaseURL()
	raw, _, err := s.postJSON(ctx, s.client, apiBase+"/v1.0/oauth2/accessToken", nil, map[string]string{
		"appKey":    clientID,
		"appSecret": clientSecret,
	})
	if err != nil {
		return fmt.Errorf("钉钉获取访问令牌失败：%w", err)
	}
	var tokenRes struct {
		AccessToken string `json:"accessToken"`
		ExpireIn    int    `json:"expireIn"`
		ErrCode     int    `json:"errcode"`
		ErrMsg      string `json:"errmsg"`
		Code        string `json:"code"`
		Message     string `json:"message"`
	}
	if err := json.Unmarshal(raw, &tokenRes); err != nil {
		return errors.New("钉钉访问令牌返回无法解析")
	}
	if tokenRes.AccessToken == "" {
		msg := strings.TrimSpace(tokenRes.ErrMsg)
		if msg == "" {
			msg = strings.TrimSpace(tokenRes.Message)
		}
		if msg == "" {
			msg = "响应缺少 accessToken"
		}
		return errors.New("钉钉获取访问令牌失败：" + msg)
	}

	targetType := strings.ToLower(strings.TrimSpace(cfg["targetType"]))
	if targetType == "private" {
		targetType = "user"
	}
	userID := strings.TrimSpace(cfg["userId"])
	conversationID := strings.TrimSpace(cfg["openConversationId"])
	if targetType == "" {
		if conversationID != "" && userID == "" {
			targetType = "group"
		} else {
			targetType = "user"
		}
	}
	title := singleLine(n.Title)
	if title == "" {
		title = "SeedArk 通知"
	}
	msgParam, err := json.Marshal(map[string]string{
		"title": title,
		"text":  truncateUTF8(renderMarkdown(n), 18000),
	})
	if err != nil {
		return err
	}
	payload := map[string]any{
		"robotCode": clientID,
		"msgKey":    "sampleMarkdown",
		"msgParam":  string(msgParam),
	}
	endpoint := apiBase + "/v1.0/robot/oToMessages/batchSend"
	if targetType == "group" {
		if conversationID == "" {
			return errors.New("钉钉群 openConversationId 不能为空")
		}
		payload["openConversationId"] = conversationID
		endpoint = apiBase + "/v1.0/robot/groupMessages/send"
	} else {
		if userID == "" {
			return errors.New("钉钉接收用户 userId 不能为空")
		}
		payload["userIds"] = []string{userID}
	}
	raw, _, err = s.postJSON(ctx, s.client, endpoint, map[string]string{
		"x-acs-dingtalk-access-token": tokenRes.AccessToken,
	}, payload)
	if err != nil {
		return fmt.Errorf("钉钉应用机器人发送失败：%w", err)
	}
	var sendRes struct {
		ProcessQueryKey string `json:"processQueryKey"`
		Code            string `json:"code"`
		Message         string `json:"message"`
	}
	if err := json.Unmarshal(raw, &sendRes); err == nil && sendRes.Code != "" && sendRes.ProcessQueryKey == "" {
		msg := strings.TrimSpace(sendRes.Message)
		if msg == "" {
			msg = sendRes.Code
		}
		return errors.New("钉钉应用机器人返回错误：" + msg)
	}
	return nil
}

func (s *Service) sendSlack(ctx context.Context, cfg map[string]string, n Notification) error {
	base := strings.TrimRight(s.slackBase, "/")
	if base == "" {
		base = "https://slack.com"
	}
	payload := map[string]any{
		"channel": cfg["channel"],
		"text":    truncateRunes(renderText(n), 3900),
	}
	raw, _, err := s.postJSON(ctx, s.client, base+"/api/chat.postMessage", map[string]string{
		"Authorization": "Bearer " + cfg["botToken"],
	}, payload)
	if err != nil {
		return err
	}
	var res struct {
		OK    bool   `json:"ok"`
		Error string `json:"error"`
	}
	if json.Unmarshal(raw, &res) == nil && !res.OK {
		if res.Error != "" {
			return errors.New("Slack 返回错误：" + res.Error)
		}
		return errors.New("Slack 返回失败")
	}
	return nil
}

func (s *Service) sendDiscord(ctx context.Context, cfg map[string]string, n Notification) error {
	base := strings.TrimRight(s.discordBase, "/")
	if base == "" {
		base = "https://discord.com/api/v10"
	}
	endpoint := base + "/channels/" + url.PathEscape(cfg["channelId"]) + "/messages"
	payload := map[string]string{
		"content": truncateRunes(renderText(n), 1900),
	}
	_, _, err := s.postJSON(ctx, s.client, endpoint, map[string]string{
		"Authorization": "Bot " + cfg["botToken"],
	}, payload)
	return err
}

func quoteSynologyText(s string) string {
	return strings.ReplaceAll(url.QueryEscape(s), "+", "%20")
}

func (s *Service) sendSynologyChat(ctx context.Context, cfg map[string]string, n Notification) error {
	payload, err := json.Marshal(map[string]string{
		"text": quoteSynologyText(truncateRunes(renderText(n), 4000)),
	})
	if err != nil {
		return err
	}
	form := url.Values{}
	form.Set("payload", string(payload))
	raw, _, err := s.postRaw(ctx, s.client, cfg["webhook"], nil, "application/x-www-form-urlencoded", []byte(form.Encode()))
	if err != nil {
		return err
	}
	var res struct {
		Success *bool           `json:"success"`
		Error   json.RawMessage `json:"error"`
	}
	if json.Unmarshal(raw, &res) == nil {
		if res.Success != nil && !*res.Success {
			return errors.New("Synology Chat 返回失败")
		}
		if errText := strings.TrimSpace(string(res.Error)); errText != "" && errText != "null" && errText != "{}" {
			return fmt.Errorf("Synology Chat 返回错误：%s", truncateRunes(errText, 160))
		}
	}
	return nil
}

func (s *Service) sendVoceChat(ctx context.Context, cfg map[string]string, n Notification) error {
	host := strings.TrimRight(cfg["host"], "/")
	endpoint := host + "/api/bot/send_to_group/" + url.PathEscape(cfg["channelId"])
	title := singleLine(n.Title)
	message := strings.TrimSpace(n.Message)
	body := message
	switch {
	case title != "" && message != "":
		body = "**" + title + "**\n" + message
	case title != "":
		body = "**" + title + "**"
	}
	_, _, err := s.postRaw(ctx, s.client, endpoint, map[string]string{
		"x-api-key": cfg["apiKey"],
	}, "text/markdown; charset=utf-8", []byte(truncateUTF8(body, 4000)))
	return err
}

func (s *Service) clientWithProxy(proxy string) (*http.Client, func(), error) {
	if proxy == "" {
		return s.client, func() {}, nil
	}
	pu, err := url.Parse(proxy)
	if err != nil || pu.Host == "" {
		return nil, nil, errors.New("代理地址必须是有效的 http/https/socks5 URL")
	}
	tr := http.DefaultTransport.(*http.Transport).Clone()
	tr.Proxy = http.ProxyURL(pu)
	client := &http.Client{Timeout: 8 * time.Second, Transport: tr}
	return client, tr.CloseIdleConnections, nil
}

func (s *Service) getJSON(ctx context.Context, client *http.Client, endpoint string, headers map[string]string) ([]byte, int, error) {
	return s.doRequest(ctx, client, http.MethodGet, endpoint, headers, "", nil)
}

func (s *Service) postJSON(ctx context.Context, client *http.Client, endpoint string, headers map[string]string, payload any) ([]byte, int, error) {
	body, err := json.Marshal(payload)
	if err != nil {
		return nil, 0, err
	}
	return s.postRaw(ctx, client, endpoint, headers, "application/json; charset=utf-8", body)
}

func (s *Service) postRaw(ctx context.Context, client *http.Client, endpoint string, headers map[string]string, contentType string, body []byte) ([]byte, int, error) {
	return s.doRequest(ctx, client, http.MethodPost, endpoint, headers, contentType, body)
}

func (s *Service) doRequest(ctx context.Context, client *http.Client, method, endpoint string, headers map[string]string, contentType string, body []byte) ([]byte, int, error) {
	if client == nil {
		client = s.client
	}
	var reader io.Reader
	if body != nil {
		reader = bytes.NewReader(body)
	}
	req, err := http.NewRequestWithContext(ctx, method, endpoint, reader)
	if err != nil {
		return nil, 0, err
	}
	if contentType != "" {
		req.Header.Set("Content-Type", contentType)
	}
	req.Header.Set("User-Agent", notifyUserAgent)
	for k, v := range headers {
		req.Header.Set(k, v)
	}
	resp, err := client.Do(req)
	if err != nil {
		return nil, 0, err
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(io.LimitReader(resp.Body, 16<<10))
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return raw, resp.StatusCode, responseError(raw, resp.StatusCode)
	}
	return raw, resp.StatusCode, nil
}

func responseError(raw []byte, status int) error {
	var obj map[string]any
	if json.Unmarshal(raw, &obj) == nil {
		for _, key := range []string{"description", "errmsg", "msg", "message", "error"} {
			if msg, ok := obj[key].(string); ok && strings.TrimSpace(msg) != "" {
				return fmt.Errorf("HTTP %d：%s", status, strings.TrimSpace(msg))
			}
		}
	}
	msg := strings.TrimSpace(string(raw))
	if msg == "" {
		return fmt.Errorf("HTTP %d", status)
	}
	return fmt.Errorf("HTTP %d：%s", status, truncateRunes(msg, 160))
}

func checkErrCode(raw []byte) error {
	var res struct {
		ErrCode int    `json:"errcode"`
		ErrMsg  string `json:"errmsg"`
	}
	if json.Unmarshal(raw, &res) == nil && res.ErrCode != 0 {
		if res.ErrMsg != "" {
			return fmt.Errorf("返回错误 %d：%s", res.ErrCode, res.ErrMsg)
		}
		return fmt.Errorf("返回错误 %d", res.ErrCode)
	}
	return nil
}

func renderText(n Notification) string {
	title := strings.TrimSpace(n.Title)
	message := strings.TrimSpace(n.Message)
	if title == "" {
		return message
	}
	if message == "" {
		return title
	}
	return title + "\n\n" + message
}

func renderMarkdown(n Notification) string {
	title := singleLine(n.Title)
	message := strings.TrimSpace(n.Message)
	if title == "" {
		return message
	}
	if message == "" {
		return "### " + title
	}
	return "### " + title + "\n\n" + message
}

func singleLine(s string) string {
	return strings.Join(strings.Fields(s), " ")
}

func firstNonEmpty(values ...string) string {
	for _, v := range values {
		if strings.TrimSpace(v) != "" {
			return v
		}
	}
	return ""
}

func truncateRunes(s string, max int) string {
	if max <= 0 {
		return ""
	}
	runes := []rune(s)
	if len(runes) <= max {
		return s
	}
	return string(runes[:max]) + "…"
}

func truncateUTF8(s string, maxBytes int) string {
	if maxBytes <= 0 || len(s) <= maxBytes {
		return s
	}
	// 预留省略号空间，避免截断在 UTF-8 多字节字符中间。
	const ellipsis = "…"
	limit := maxBytes - len(ellipsis)
	if limit < 0 {
		limit = maxBytes
	}
	cut := 0
	for i := range s {
		if i > limit {
			break
		}
		cut = i
	}
	return s[:cut] + ellipsis
}
