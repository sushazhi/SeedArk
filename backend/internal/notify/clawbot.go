package notify

import (
	"context"
	"crypto/rand"
	"encoding/base64"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"time"
)

const (
	defaultClawBotBase    = "https://ilinkai.weixin.qq.com"
	clawBotChannelVersion = "1.0.2"
	clawBotRequestTimeout = 20 * time.Second
	clawBotPollTimeout    = 40 * time.Second
)

type clawBotTargetState struct {
	UserID     string `json:"userId"`
	Username   string `json:"username,omitempty"`
	LastActive int64  `json:"lastActive"`
}

type clawBotState struct {
	QRCode          string                        `json:"qrcode,omitempty"`
	QRCodeURL       string                        `json:"qrcodeUrl,omitempty"`
	QRCodeStatus    string                        `json:"qrcodeStatus,omitempty"`
	QRCodeUpdatedAt int64                         `json:"qrcodeUpdatedAt,omitempty"`
	SyncBuf         string                        `json:"syncBuf,omitempty"`
	KnownTargets    map[string]clawBotTargetState `json:"knownTargets,omitempty"`
	ContextTokens   map[string]string             `json:"contextTokens,omitempty"`
}

// ClawBotTarget 微信 ClawBot 曾互动的接收用户。
type ClawBotTarget struct {
	UserID     string `json:"userId"`
	Username   string `json:"username,omitempty"`
	LastActive int64  `json:"lastActive"`
}

// ClawBotStatus 微信 ClawBot 扫码登录与接收目标状态。
type ClawBotStatus struct {
	Connected       bool            `json:"connected"`
	AccountID       string          `json:"accountId,omitempty"`
	QRCode          string          `json:"qrcode,omitempty"`
	QRCodeURL       string          `json:"qrcodeUrl,omitempty"`
	QRCodeStatus    string          `json:"qrcodeStatus,omitempty"`
	QRCodeUpdatedAt int64           `json:"qrcodeUpdatedAt,omitempty"`
	KnownTargets    []ClawBotTarget `json:"knownTargets"`
	DefaultTarget   string          `json:"defaultTarget,omitempty"`
	BaseURL         string          `json:"baseUrl"`
	Message         string          `json:"message,omitempty"`
}

func (s *Service) loadClawBotState() {
	s.clawMu.Lock()
	defer s.clawMu.Unlock()
	if s.clawState.KnownTargets == nil {
		s.clawState.KnownTargets = map[string]clawBotTargetState{}
	}
	if s.clawState.ContextTokens == nil {
		s.clawState.ContextTokens = map[string]string{}
	}
	if s.clawPath == "" {
		return
	}
	data, err := os.ReadFile(s.clawPath)
	if err != nil {
		if !os.IsNotExist(err) {
			slog.Warn("通知：读取微信 ClawBot 状态失败", "err", err)
		}
		return
	}
	var st clawBotState
	if err := json.Unmarshal(data, &st); err != nil {
		slog.Warn("通知：微信 ClawBot 状态解析失败，已重置", "err", err)
		return
	}
	if st.KnownTargets == nil {
		st.KnownTargets = map[string]clawBotTargetState{}
	}
	if st.ContextTokens == nil {
		st.ContextTokens = map[string]string{}
	}
	s.clawState = st
}

func (s *Service) persistClawBotStateLocked() {
	if s.clawPath == "" {
		return
	}
	data, err := json.Marshal(s.clawState)
	if err != nil {
		slog.Warn("通知：序列化微信 ClawBot 状态失败", "err", err)
		return
	}
	dir := filepath.Dir(s.clawPath)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		slog.Warn("通知：创建数据目录失败", "err", err)
		return
	}
	tmp, err := os.CreateTemp(dir, "clawbot-*.tmp")
	if err != nil {
		slog.Warn("通知：写入微信 ClawBot 状态失败", "err", err)
		return
	}
	tmpName := tmp.Name()
	_ = tmp.Chmod(0o600)
	if _, err := tmp.Write(data); err != nil {
		tmp.Close()
		os.Remove(tmpName)
		slog.Warn("通知：写入微信 ClawBot 状态失败", "err", err)
		return
	}
	if err := tmp.Close(); err != nil {
		os.Remove(tmpName)
		slog.Warn("通知：写入微信 ClawBot 状态失败", "err", err)
		return
	}
	if err := os.Rename(tmpName, s.clawPath); err != nil {
		// 部分 Windows 环境（目录 ACL 限制删除/替换）下 Rename 会返回 Access denied，
		// 退化为直接覆盖写入，避免状态（接收用户与 context_token）丢失。
		if writeErr := os.WriteFile(s.clawPath, data, 0o600); writeErr != nil {
			os.Remove(tmpName)
			slog.Warn("通知：写入微信 ClawBot 状态失败", "err", err, "fallbackErr", writeErr)
		}
	}
}

func (s *Service) clawbotConfig() map[string]string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return cloneStringMap(s.channels[ChannelWeChatClawBot].Config)
}

func (s *Service) clawbotBaseURL(configured string) string {
	base := strings.TrimRight(strings.TrimSpace(configured), "/")
	if base != "" {
		return base
	}
	base = strings.TrimRight(strings.TrimSpace(s.clawbotBase), "/")
	if base != "" {
		return base
	}
	return defaultClawBotBase
}

func (s *Service) saveClawBotLogin(token, accountID, baseURL string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	ch := s.channels[ChannelWeChatClawBot]
	ch.Type = ChannelWeChatClawBot
	if ch.Config == nil {
		ch.Config = map[string]string{}
	}
	ch.Config["botToken"] = token
	if accountID != "" {
		ch.Config["accountId"] = accountID
	}
	if baseURL != "" {
		ch.Config["baseUrl"] = strings.TrimRight(baseURL, "/")
	}
	s.channels[ChannelWeChatClawBot] = ch
	s.persistLocked()
}

func (s *Service) clearClawBotCredentials() {
	s.mu.Lock()
	defer s.mu.Unlock()
	ch, ok := s.channels[ChannelWeChatClawBot]
	if !ok {
		return
	}
	delete(ch.Config, "botToken")
	delete(ch.Config, "accountId")
	delete(ch.Config, "contextToken")
	s.channels[ChannelWeChatClawBot] = ch
	s.persistLocked()
}

// StartClawBotPolling 在服务启动后为已登录的微信 ClawBot 启动长轮询，
// 持续记录给机器人发消息的用户与 context_token，供主动通知使用。
func (s *Service) StartClawBotPolling() {
	if s == nil || s.clawPollDisabled {
		return
	}
	cfg := s.clawbotConfig()
	if strings.TrimSpace(cfg["botToken"]) == "" {
		return
	}
	s.startClawBotPoller()
}

// StopClawBotPolling 停止微信 ClawBot 长轮询。
func (s *Service) StopClawBotPolling() {
	if s == nil {
		return
	}
	s.stopClawBotPoller()
}

func (s *Service) startClawBotPoller() {
	s.stopClawBotPoller()
	cfg := s.clawbotConfig()
	if strings.TrimSpace(cfg["botToken"]) == "" {
		return
	}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	s.clawMu.Lock()
	s.clawPollCancel = cancel
	s.clawPollDone = done
	s.clawMu.Unlock()
	go s.clawBotPollLoop(ctx, done)
}

func (s *Service) stopClawBotPoller() {
	s.clawMu.Lock()
	cancel := s.clawPollCancel
	done := s.clawPollDone
	s.clawPollCancel = nil
	s.clawPollDone = nil
	s.clawMu.Unlock()
	if cancel == nil {
		return
	}
	cancel()
	if done == nil {
		return
	}
	select {
	case <-done:
	case <-time.After(2 * time.Second):
	}
}

func (s *Service) clawBotPollLoop(ctx context.Context, done chan struct{}) {
	defer close(done)
	backoff := time.Second
	for {
		select {
		case <-ctx.Done():
			return
		default:
		}
		cfg := s.clawbotConfig()
		token := strings.TrimSpace(cfg["botToken"])
		if token == "" {
			return
		}
		base := s.clawbotBaseURL(cfg["baseUrl"])
		s.clawMu.Lock()
		syncBuf := s.clawState.SyncBuf
		s.clawMu.Unlock()

		updates, nextBuf, hasNext, err := s.clawbotPollOnce(ctx, base, token, syncBuf)
		if ctx.Err() != nil {
			return
		}
		if err != nil {
			slog.Debug("通知：微信 ClawBot 轮询失败", "err", err)
			select {
			case <-ctx.Done():
				return
			case <-time.After(backoff):
			}
			if backoff < 10*time.Second {
				backoff *= 2
			}
			continue
		}
		backoff = time.Second

		changed := false
		s.clawMu.Lock()
		if hasNext && s.clawState.SyncBuf != nextBuf {
			s.clawState.SyncBuf = nextBuf
			changed = true
		}
		nowSec := time.Now().Unix()
		for _, u := range updates {
			t, existed := s.clawState.KnownTargets[u.UserID]
			name := u.Username
			if name == "" {
				if existed && t.Username != "" {
					name = t.Username
				} else {
					name = u.UserID
				}
			}
			s.clawState.KnownTargets[u.UserID] = clawBotTargetState{
				UserID:     u.UserID,
				Username:   name,
				LastActive: nowSec,
			}
			if u.ContextToken != "" {
				s.clawState.ContextTokens[u.UserID] = u.ContextToken
			}
			if !existed {
				slog.Info("通知：微信 ClawBot 记录到新的接收用户", "userId", u.UserID)
			}
			changed = true
		}
		if changed {
			s.persistClawBotStateLocked()
		}
		s.clawMu.Unlock()
	}
}

type clawBotInbound struct {
	UserID       string
	Username     string
	ContextToken string
}

func (s *Service) clawbotPollOnce(ctx context.Context, base, token, syncBuf string) ([]clawBotInbound, string, bool, error) {
	client := &http.Client{Timeout: clawBotPollTimeout}
	body := map[string]any{
		"get_updates_buf": syncBuf,
		"base_info": map[string]string{
			"channel_version": clawBotChannelVersion,
		},
	}
	raw, status, reqErr := s.postJSON(ctx, client, base+"/ilink/bot/getupdates", clawBotHeaders(token, true), body)
	payload := parseJSONObject(raw)
	canonical := false
	if _, ok := payload["msgs"].([]any); ok {
		canonical = true
	}
	explicit := clawBotExplicitSuccess(payload)
	success := len(payload) > 0 && (explicit == nil && canonical || explicit != nil && *explicit && (canonical || reqErr == nil))
	if !success {
		if reqErr != nil {
			return nil, syncBuf, false, reqErr
		}
		if status < 200 || status >= 300 {
			return nil, syncBuf, false, fmt.Errorf("HTTP %d：%s", status, clawBotErrMessage(payload, raw))
		}
		return nil, syncBuf, false, fmt.Errorf("getupdates 失败：%s", clawBotErrMessage(payload, raw))
	}
	msgs, _ := payload["msgs"].([]any)
	var updates []clawBotInbound
	for _, one := range msgs {
		item, ok := one.(map[string]any)
		if !ok {
			continue
		}
		userID, username, contextToken := parseClawBotIncoming(item)
		if userID == "" {
			continue
		}
		updates = append(updates, clawBotInbound{UserID: userID, Username: username, ContextToken: contextToken})
	}
	nextBuf := syncBuf
	hasNext := false
	for _, key := range []string{"get_updates_buf", "sync_buf", "syncBuf"} {
		if v, ok := payload[key]; ok && v != nil {
			nextBuf = scalarString(v)
			hasNext = true
			break
		}
	}
	return updates, nextBuf, hasNext, nil
}

func parseClawBotIncoming(item map[string]any) (userID, username, contextToken string) {
	message := item
	for _, key := range []string{"message", "msg", "event", "payload", "data", "body"} {
		if child, ok := item[key].(map[string]any); ok {
			message = child
			break
		}
	}
	var sender map[string]any
	for _, key := range []string{"from", "sender", "user", "from_user"} {
		if child, ok := message[key].(map[string]any); ok {
			sender = child
			break
		}
	}
	if sender != nil {
		userID = pickString(sender, "user_id", "id", "wxid", "uid")
		username = pickString(sender, "name", "nickname", "username", "remark")
	}
	if userID == "" {
		userID = pickString(message,
			"from_user_id", "from_user", "user_id", "uid", "wxid", "from_uid",
			"fromUser", "fromUserId", "openid",
		)
	}
	if userID == "" {
		userID = pickString(item,
			"from_user_id", "from_user", "user_id", "uid", "wxid", "from_uid",
			"fromUser", "fromUserId", "openid",
		)
	}
	if username == "" {
		username = pickString(message, "username", "nickname", "from_name", "fromNick", "sender_name")
	}
	contextToken = pickString(message, "context_token", "contextToken")
	if contextToken == "" {
		contextToken = pickString(item, "context_token", "contextToken")
	}
	return strings.TrimSpace(userID), strings.TrimSpace(username), strings.TrimSpace(contextToken)
}

// ClawBotStatus 返回扫码登录与接收目标状态；refreshRemote 为 true 时会查询二维码扫码结果。
func (s *Service) ClawBotStatus(refreshRemote bool) ClawBotStatus {
	return s.clawBotStatusWithOptions(refreshRemote, true)
}

func (s *Service) clawBotStatusWithOptions(refreshRemote, autoPoll bool) ClawBotStatus {
	if s == nil {
		return ClawBotStatus{KnownTargets: []ClawBotTarget{}}
	}
	cfg := s.clawbotConfig()
	base := s.clawbotBaseURL(cfg["baseUrl"])
	connected := strings.TrimSpace(cfg["botToken"]) != ""
	message := ""

	if !connected && refreshRemote {
		s.clawMu.Lock()
		qrcode := s.clawState.QRCode
		s.clawMu.Unlock()
		if qrcode != "" {
			ctx, cancel := context.WithTimeout(context.Background(), clawBotRequestTimeout)
			res, err := s.clawbotFetchQRStatus(ctx, base, qrcode)
			cancel()
			if err != nil {
				message = err.Error()
			} else {
				s.clawMu.Lock()
				if s.clawState.QRCode == qrcode {
					s.clawState.QRCodeStatus = res.Status
					s.clawState.QRCodeUpdatedAt = time.Now().Unix()
					if res.QRCodeURL != "" {
						s.clawState.QRCodeURL = res.QRCodeURL
					}
					if res.Token != "" {
						s.clawState.QRCode = ""
						s.clawState.QRCodeURL = ""
						s.clawState.QRCodeStatus = ""
						s.clawState.QRCodeUpdatedAt = 0
						s.clawState.SyncBuf = ""
						s.clawState.ContextTokens = map[string]string{}
					}
					s.persistClawBotStateLocked()
				}
				s.clawMu.Unlock()
				if res.Token != "" {
					s.saveClawBotLogin(res.Token, res.AccountID, res.BaseURL)
					if autoPoll && !s.clawPollDisabled {
						s.startClawBotPoller()
					}
					cfg = s.clawbotConfig()
					connected = true
					base = s.clawbotBaseURL(cfg["baseUrl"])
					message = ""
				}
			}
		}
	}

	status := ClawBotStatus{
		Connected:     connected,
		AccountID:     cfg["accountId"],
		KnownTargets:  []ClawBotTarget{},
		DefaultTarget: cfg["toUser"],
		BaseURL:       base,
		Message:       message,
	}
	s.clawMu.Lock()
	if !connected {
		status.QRCode = s.clawState.QRCode
		status.QRCodeURL = s.clawState.QRCodeURL
		status.QRCodeStatus = s.clawState.QRCodeStatus
		status.QRCodeUpdatedAt = s.clawState.QRCodeUpdatedAt
	}
	targets := make([]ClawBotTarget, 0, len(s.clawState.KnownTargets))
	for _, t := range s.clawState.KnownTargets {
		targets = append(targets, ClawBotTarget{UserID: t.UserID, Username: t.Username, LastActive: t.LastActive})
	}
	s.clawMu.Unlock()
	sort.Slice(targets, func(i, j int) bool {
		if targets[i].LastActive != targets[j].LastActive {
			return targets[i].LastActive > targets[j].LastActive
		}
		return targets[i].UserID < targets[j].UserID
	})
	status.KnownTargets = targets
	if status.DefaultTarget == "" && len(targets) > 0 {
		status.DefaultTarget = targets[0].UserID
	}
	return status
}

// ClawBotRefreshQRCode 未登录时向 iLink 申请新的登录二维码并记录到本地状态。
func (s *Service) ClawBotRefreshQRCode() (ClawBotStatus, error) {
	if s == nil {
		return ClawBotStatus{}, errors.New("通知服务未启用")
	}
	cfg := s.clawbotConfig()
	if strings.TrimSpace(cfg["botToken"]) != "" {
		return s.clawBotStatusWithOptions(false, true), nil
	}
	base := s.clawbotBaseURL(cfg["baseUrl"])
	ctx, cancel := context.WithTimeout(context.Background(), clawBotRequestTimeout)
	defer cancel()
	qrcode, qrURL, err := s.clawbotFetchQRCode(ctx, base)
	if err != nil {
		return ClawBotStatus{}, err
	}
	s.clawMu.Lock()
	s.clawState.QRCode = qrcode
	s.clawState.QRCodeURL = qrURL
	s.clawState.QRCodeStatus = "waiting"
	s.clawState.QRCodeUpdatedAt = time.Now().Unix()
	s.persistClawBotStateLocked()
	s.clawMu.Unlock()
	return s.clawBotStatusWithOptions(false, true), nil
}

// ClawBotLogout 退出微信 ClawBot 登录并停止长轮询。
func (s *Service) ClawBotLogout() ClawBotStatus {
	if s == nil {
		return ClawBotStatus{KnownTargets: []ClawBotTarget{}}
	}
	s.stopClawBotPoller()
	s.clearClawBotCredentials()
	s.clawMu.Lock()
	s.clawState = clawBotState{
		KnownTargets:  map[string]clawBotTargetState{},
		ContextTokens: map[string]string{},
	}
	s.persistClawBotStateLocked()
	s.clawMu.Unlock()
	return s.clawBotStatusWithOptions(false, false)
}

type clawBotQRStatusResult struct {
	Token     string
	AccountID string
	BaseURL   string
	Status    string
	QRCodeURL string
}

func (s *Service) clawbotFetchQRCode(ctx context.Context, base string) (string, string, error) {
	client := &http.Client{Timeout: clawBotRequestTimeout}
	raw, _, err := s.getJSON(ctx, client, base+"/ilink/bot/get_bot_qrcode?bot_type=3", clawBotHeaders("", false))
	if err != nil {
		return "", "", fmt.Errorf("获取微信 ClawBot 二维码失败：%w", err)
	}
	payload := parseJSONObject(raw)
	if len(payload) == 0 || !clawBotPayloadOK(payload, raw) {
		return "", "", fmt.Errorf("获取微信 ClawBot 二维码失败：%s", clawBotErrMessage(payload, raw))
	}
	qrcode := findFirstString(payload, "qrcode", "qr_code", "qrcode_id", "ticket")
	qrURL := normalizeClawBotQRCodeURL(findFirstString(payload,
		"qrcode_url", "url", "qrcodeUrl", "qr_url", "qrcode_img_content", "qrcode_img_url", "qr_img",
	))
	if qrcode == "" && qrURL == "" {
		return "", "", errors.New("获取微信 ClawBot 二维码失败：响应缺少 qrcode")
	}
	if qrURL == "" {
		qrURL = "https://liteapp.weixin.qq.com/q/7GiQu1?qrcode=" + url.QueryEscape(qrcode) + "&bot_type=3"
	}
	return qrcode, qrURL, nil
}

func (s *Service) clawbotFetchQRStatus(ctx context.Context, base, qrcode string) (clawBotQRStatusResult, error) {
	client := &http.Client{Timeout: clawBotRequestTimeout}
	endpoint := base + "/ilink/bot/get_qrcode_status?qrcode=" + url.QueryEscape(qrcode)
	raw, _, err := s.getJSON(ctx, client, endpoint, clawBotHeaders("", false))
	if err != nil {
		return clawBotQRStatusResult{}, fmt.Errorf("查询微信 ClawBot 扫码状态失败：%w", err)
	}
	payload := parseJSONObject(raw)
	if len(payload) == 0 {
		return clawBotQRStatusResult{}, errors.New("查询微信 ClawBot 扫码状态失败：空响应")
	}
	res := clawBotQRStatusResult{
		Token:     findFirstString(payload, "bot_token", "token", "access_token", "jwt", "auth_token"),
		AccountID: findFirstString(payload, "account_id", "ilink_bot_id", "wxid", "uid", "user_id"),
		BaseURL:   findFirstString(payload, "baseurl", "base_url"),
		Status:    strings.ToLower(findFirstString(payload, "status", "state", "scan_status")),
		QRCodeURL: normalizeClawBotQRCodeURL(findFirstString(payload,
			"qrcode_url", "url", "qrcodeUrl", "qr_url", "qrcode_img_content", "qrcode_img_url", "qr_img",
		)),
	}
	if res.Status == "" {
		res.Status = "waiting"
	}
	if res.Token == "" && !clawBotPayloadOK(payload, raw) {
		return clawBotQRStatusResult{}, fmt.Errorf("查询微信 ClawBot 扫码状态失败：%s", clawBotErrMessage(payload, raw))
	}
	return res, nil
}

// sendWeChatClawBot 按 iLink Bot 协议发送标准文本消息。
func (s *Service) sendWeChatClawBot(ctx context.Context, cfg map[string]string, n Notification) error {
	token := strings.TrimSpace(cfg["botToken"])
	if token == "" {
		return errors.New("微信 ClawBot：请先扫码登录")
	}
	target, contextToken := s.resolveClawBotTarget(cfg)
	if target == "" {
		return errors.New("微信 ClawBot：请先让管理员在微信中向机器人发送一条消息，或在配置中填写接收用户 ID")
	}
	base := s.clawbotBaseURL(cfg["baseUrl"])
	text := truncateUTF8(renderText(n), 3000)

	msg := map[string]any{
		// iLink 协议要求出站消息的 from_user_id 必须为空，由服务端根据 token 填充。
		"from_user_id":  "",
		"to_user_id":    target,
		"client_id":     "seedark-" + randomHex(16),
		"message_type":  2,
		"message_state": 2,
		"item_list": []map[string]any{
			{"type": 1, "text_item": map[string]string{"text": text}},
		},
	}
	if contextToken != "" {
		msg["context_token"] = contextToken
	}
	body := map[string]any{
		"msg": msg,
		"base_info": map[string]string{
			"channel_version": clawBotChannelVersion,
		},
	}
	endpoint := base + "/ilink/bot/sendmessage"
	raw, status, err := s.postJSON(ctx, s.client, endpoint, clawBotHeaders(token, true), body)
	if err != nil {
		slog.Warn("通知：微信 ClawBot 发送失败", "endpoint", endpoint, "toUser", target,
			"hasContextToken", contextToken != "", "err", err)
		return fmt.Errorf("微信 ClawBot 发送失败：%w", err)
	}
	payload := parseJSONObject(raw)
	if !clawBotPayloadIsFailure(payload) {
		return nil
	}
	errMsg := clawBotErrMessage(payload, raw)
	slog.Warn("通知：微信 ClawBot 被服务端拒绝", "endpoint", endpoint, "toUser", target,
		"hasContextToken", contextToken != "", "status", status,
		"response", truncateRunes(strings.TrimSpace(string(raw)), 300))
	lowerMsg := strings.ToLower(strings.TrimSpace(errMsg))
	if lowerMsg == "prepare failed" {
		// iLink 对同一 Bot 向同一用户的连续下行有频率/条数窗口限制，触发后短时间内所有发送都会被拒。
		return errors.New("微信 ClawBot 发送失败：prepare failed（服务端限流，请等待几分钟并在微信中向机器人发送一条消息后重试）")
	}
	if contextToken == "" && lowerMsg == "invalid arguments" {
		return fmt.Errorf("微信 ClawBot 发送失败：%s（缺少会话令牌，请先在微信中向机器人发送一条消息后重试）", errMsg)
	}
	return fmt.Errorf("微信 ClawBot 发送失败：%s", errMsg)
}

func (s *Service) resolveClawBotTarget(cfg map[string]string) (string, string) {
	target := strings.TrimSpace(cfg["toUser"])
	contextToken := strings.TrimSpace(cfg["contextToken"])
	s.clawMu.Lock()
	defer s.clawMu.Unlock()
	if target == "" {
		var best clawBotTargetState
		found := false
		for _, t := range s.clawState.KnownTargets {
			if !found || t.LastActive > best.LastActive || (t.LastActive == best.LastActive && t.UserID < best.UserID) {
				best = t
				found = true
			}
		}
		if found {
			target = best.UserID
		}
	}
	if contextToken == "" && target != "" {
		for _, candidate := range clawBotUserCandidates(target) {
			if tok := s.clawState.ContextTokens[candidate]; tok != "" {
				contextToken = tok
				break
			}
		}
	}
	return target, contextToken
}

func clawBotUserCandidates(toUser string) []string {
	raw := strings.TrimSpace(toUser)
	if raw == "" {
		return nil
	}
	candidates := []string{raw}
	if strings.Contains(raw, "@") {
		candidates = append(candidates, strings.SplitN(raw, "@", 2)[0])
	}
	if strings.HasSuffix(raw, "@im.wechat") {
		candidates = append(candidates, strings.TrimSuffix(raw, "@im.wechat"))
	} else {
		candidates = append(candidates, raw+"@im.wechat")
	}
	seen := map[string]bool{}
	out := make([]string, 0, len(candidates))
	for _, c := range candidates {
		c = strings.TrimSpace(c)
		if c == "" || seen[c] {
			continue
		}
		seen[c] = true
		out = append(out, c)
	}
	return out
}

func clawBotHeaders(token string, auth bool) map[string]string {
	headers := map[string]string{
		"Content-Type": "application/json",
		"Accept":       "application/json, text/plain, */*",
		"User-Agent":   "SeedArk-WechatClawBot/1.0",
	}
	if auth && token != "" {
		headers["AuthorizationType"] = "ilink_bot_token"
		headers["Authorization"] = "Bearer " + token
		headers["X-WECHAT-UIN"] = clawBotWeChatUIN()
	}
	return headers
}

func clawBotWeChatUIN() string {
	var buf [4]byte
	if _, err := rand.Read(buf[:]); err != nil {
		return base64.StdEncoding.EncodeToString([]byte(strconv.FormatInt(time.Now().UnixNano()&0xffffffff, 10)))
	}
	n := binary.BigEndian.Uint32(buf[:])
	return base64.StdEncoding.EncodeToString([]byte(strconv.FormatUint(uint64(n), 10)))
}

func randomHex(n int) string {
	if n <= 0 {
		n = 8
	}
	buf := make([]byte, n)
	if _, err := rand.Read(buf); err != nil {
		return strconv.FormatInt(time.Now().UnixNano(), 16)
	}
	const hexChars = "0123456789abcdef"
	out := make([]byte, n*2)
	for i, b := range buf {
		out[i*2] = hexChars[b>>4]
		out[i*2+1] = hexChars[b&0x0f]
	}
	return string(out)
}

func normalizeClawBotQRCodeURL(raw string) string {
	s := strings.TrimSpace(raw)
	if s == "" {
		return ""
	}
	lower := strings.ToLower(s)
	if strings.HasPrefix(lower, "data:image/") {
		return s
	}
	if strings.HasPrefix(s, "//") {
		return "https:" + s
	}
	if len(s) >= 128 && isBase64Like(s) {
		return "data:image/png;base64," + s
	}
	return s
}

func isBase64Like(s string) bool {
	for _, r := range s {
		if (r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') || (r >= '0' && r <= '9') ||
			r == '+' || r == '/' || r == '=' || r == '_' || r == '-' {
			continue
		}
		return false
	}
	return true
}

func parseJSONObject(raw []byte) map[string]any {
	if len(raw) == 0 {
		return map[string]any{}
	}
	var obj map[string]any
	if err := json.Unmarshal(raw, &obj); err != nil {
		return map[string]any{}
	}
	if obj == nil {
		return map[string]any{}
	}
	return obj
}

func scalarString(v any) string {
	switch x := v.(type) {
	case string:
		return strings.TrimSpace(x)
	case float64:
		if x == float64(int64(x)) {
			return strconv.FormatInt(int64(x), 10)
		}
		return strconv.FormatFloat(x, 'f', -1, 64)
	case bool:
		if x {
			return "true"
		}
		return "false"
	case json.Number:
		return x.String()
	default:
		return ""
	}
}

func pickString(obj map[string]any, keys ...string) string {
	for _, key := range keys {
		if val, ok := obj[key]; ok && val != nil {
			if s := scalarString(val); s != "" {
				return s
			}
		}
	}
	return ""
}

func findFirstString(data any, keys ...string) string {
	return findFirstStringDepth(data, keys, 5)
}

func findFirstStringDepth(data any, keys []string, depth int) string {
	if depth < 0 || data == nil {
		return ""
	}
	switch x := data.(type) {
	case map[string]any:
		if s := pickString(x, keys...); s != "" {
			return s
		}
		for _, key := range []string{"data", "result"} {
			if child, ok := x[key]; ok {
				if s := findFirstStringDepth(child, keys, depth-1); s != "" {
					return s
				}
			}
		}
		for k, v := range x {
			if k == "data" || k == "result" {
				continue
			}
			if s := findFirstStringDepth(v, keys, depth-1); s != "" {
				return s
			}
		}
	case []any:
		for _, v := range x {
			if s := findFirstStringDepth(v, keys, depth-1); s != "" {
				return s
			}
		}
	}
	return ""
}

func clawBotExplicitSuccess(payload map[string]any) *bool {
	if len(payload) == 0 {
		return nil
	}
	for _, key := range []string{"errcode", "code", "ret", "result_code", "status_code"} {
		if val, ok := payload[key]; ok && val != nil {
			s := strings.ToLower(scalarString(val))
			okValue := s == "0" || s == "ok" || s == "success" || s == "succeed"
			return &okValue
		}
	}
	for _, key := range []string{"success", "ok", "is_success"} {
		if val, ok := payload[key]; ok && val != nil {
			var okValue bool
			if b, isBool := val.(bool); isBool {
				okValue = b
			} else {
				s := strings.ToLower(scalarString(val))
				okValue = s == "1" || s == "true" || s == "ok" || s == "success" || s == "succeed"
			}
			return &okValue
		}
	}
	for _, key := range []string{"status", "state"} {
		if s := strings.ToLower(pickString(payload, key)); s != "" {
			if s == "ok" || s == "success" || s == "succeed" || s == "done" {
				v := true
				return &v
			}
			if s == "failed" || s == "fail" || s == "error" || s == "denied" || s == "blocked" {
				v := false
				return &v
			}
		}
	}
	return nil
}

func clawBotPayloadOK(payload map[string]any, _ []byte) bool {
	if len(payload) == 0 {
		return false
	}
	if explicit := clawBotExplicitSuccess(payload); explicit != nil {
		return *explicit
	}
	if msg := pickString(payload, "errmsg", "error", "error_msg"); msg != "" {
		lower := strings.ToLower(strings.TrimSpace(msg))
		if lower != "ok" && lower != "success" && lower != "succeed" {
			return false
		}
	}
	return true
}

func clawBotPayloadIsFailure(payload map[string]any) bool {
	if len(payload) == 0 {
		return false
	}
	if explicit := clawBotExplicitSuccess(payload); explicit != nil {
		return !*explicit
	}
	// iLink sendmessage 成功时只返回 {"message_id": ...}，不带 ret/errmsg 字段。
	if pickString(payload, "message_id", "msg_id", "messageId", "msgId") != "" {
		return false
	}
	if msg := pickString(payload, "errmsg", "error", "error_msg", "message", "detail", "msg"); msg != "" {
		lower := strings.ToLower(strings.TrimSpace(msg))
		if lower != "ok" && lower != "success" && lower != "succeed" && lower != "sent" {
			return true
		}
	}
	return false
}

func clawBotErrMessage(payload map[string]any, raw []byte) string {
	if msg := pickString(payload, "errmsg", "error", "error_msg", "message", "detail", "msg"); msg != "" {
		return msg
	}
	if len(raw) > 0 {
		return truncateRunes(strings.TrimSpace(string(raw)), 160)
	}
	return "未知错误"
}
