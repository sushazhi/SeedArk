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
	clawBotSendTimeout    = 15 * time.Second
	clawBotMaxAttempts    = 3
	// clawBotStaleTokenAge 超过该时长未收到用户新消息时，context_token 很可能已失效。
	clawBotStaleTokenAge = 6 * time.Hour
	// defaultClawBotBatchWindow 通知合并窗口：窗口内到达的多条通知合并成一条微信消息发送，
	// 减少并发推送触发的限流与 24 小时 10 条主动消息配额的消耗。
	defaultClawBotBatchWindow = 800 * time.Millisecond
	// defaultClawBotMinSendGap 相邻两次发送的最小间隔，避免短时间内连续下行被服务端拒绝。
	defaultClawBotMinSendGap = 1500 * time.Millisecond
)

// defaultClawBotRetryDelays 每次重试前的等待时长（仅针对连接失败与 5xx 等瞬时错误）。
var defaultClawBotRetryDelays = []time.Duration{1500 * time.Millisecond, 3 * time.Second}

// 投递节奏参数优先取服务实例字段（单测可缩短等待时间），未设置时回退默认值。
func (s *Service) clawBotBatchWindow() time.Duration {
	if s.clawBatchWindow > 0 {
		return s.clawBatchWindow
	}
	return defaultClawBotBatchWindow
}

func (s *Service) clawBotMinSendGap() time.Duration {
	if s.clawMinSendGap > 0 {
		return s.clawMinSendGap
	}
	return defaultClawBotMinSendGap
}

func (s *Service) clawBotRetryDelay(idx int) time.Duration {
	delays := defaultClawBotRetryDelays
	if len(s.clawRetryDelays) > 0 {
		delays = s.clawRetryDelays
	}
	if idx < 0 || len(delays) == 0 {
		return time.Second
	}
	if idx >= len(delays) {
		idx = len(delays) - 1
	}
	return delays[idx]
}

// errClawBotSessionExpired 微信侧登录会话失效（HTTP 401/403 或 ret=-14），需重新扫码登录。
var errClawBotSessionExpired = errors.New("微信 ClawBot 登录已过期")

// clawBotDeliveryError 微信 ClawBot 投递失败；retryable 标记是否值得重试。
type clawBotDeliveryError struct {
	msg       string
	retryable bool
}

func (e *clawBotDeliveryError) Error() string { return e.msg }

func clawBotRetryable(err error) bool {
	var de *clawBotDeliveryError
	return errors.As(err, &de) && de.retryable
}

type clawBotTargetState struct {
	UserID     string `json:"userId"`
	Username   string `json:"username,omitempty"`
	LastActive int64  `json:"lastActive"`
}

type clawBotState struct {
	QRCode           string                        `json:"qrcode,omitempty"`
	QRCodeURL        string                        `json:"qrcodeUrl,omitempty"`
	QRCodeStatus     string                        `json:"qrcodeStatus,omitempty"`
	QRCodeUpdatedAt  int64                         `json:"qrcodeUpdatedAt,omitempty"`
	SyncBuf          string                        `json:"syncBuf,omitempty"`
	KnownTargets     map[string]clawBotTargetState `json:"knownTargets,omitempty"`
	ContextTokens    map[string]string             `json:"contextTokens,omitempty"`
	ContextUpdatedAt map[string]int64              `json:"contextUpdatedAt,omitempty"`
	// Message 保存登录态相关的提示（如会话过期需重新扫码），登录成功后清空。
	Message string `json:"message,omitempty"`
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
	if s.clawState.ContextUpdatedAt == nil {
		s.clawState.ContextUpdatedAt = map[string]int64{}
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
	if st.ContextUpdatedAt == nil {
		st.ContextUpdatedAt = map[string]int64{}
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
	s.mu.Unlock()
	// 重新登录成功后清掉之前的过期提示。
	s.clawMu.Lock()
	if s.clawState.Message != "" {
		s.clawState.Message = ""
		s.persistClawBotStateLocked()
	}
	s.clawMu.Unlock()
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

		started := time.Now()
		updates, nextBuf, hasNext, err := s.clawbotPollOnce(ctx, base, token, syncBuf)
		if ctx.Err() != nil {
			return
		}
		if err != nil {
			if errors.Is(err, errClawBotSessionExpired) {
				slog.Warn("通知：微信 ClawBot 登录会话已过期，停止轮询并等待重新扫码", "err", err)
				s.markClawBotSessionExpired()
				return
			}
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
				s.clawState.ContextUpdatedAt[u.UserID] = nowSec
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

		// 服务端未挂起且没有新消息时稍作停顿，避免紧密空轮询。
		if len(updates) == 0 && time.Since(started) < time.Second {
			select {
			case <-ctx.Done():
				return
			case <-time.After(300 * time.Millisecond):
			}
		}
	}
}

// markClawBotSessionExpired 处理长轮询返回的登录态失效：清理凭据并记录提示，
// 让设置页显示「未登录」并引导重新扫码，而不是无限重试。
func (s *Service) markClawBotSessionExpired() {
	s.clearClawBotCredentials()
	s.clawMu.Lock()
	s.clawState.SyncBuf = ""
	s.clawState.QRCode = ""
	s.clawState.QRCodeURL = ""
	s.clawState.QRCodeStatus = ""
	s.clawState.QRCodeUpdatedAt = 0
	s.clawState.ContextTokens = map[string]string{}
	s.clawState.ContextUpdatedAt = map[string]int64{}
	s.clawState.Message = "微信 ClawBot 登录已过期，请重新扫码登录"
	s.persistClawBotStateLocked()
	s.clawMu.Unlock()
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
	if clawBotIsSessionExpired(status, payload) {
		return nil, syncBuf, false, fmt.Errorf("%w：%s", errClawBotSessionExpired, clawBotErrMessage(payload, raw))
	}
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
		if status.Message == "" {
			status.Message = s.clawState.Message
		}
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
		KnownTargets:     map[string]clawBotTargetState{},
		ContextTokens:    map[string]string{},
		ContextUpdatedAt: map[string]int64{},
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

type clawQueuedNotification struct {
	ch Channel
	n  Notification
}

// enqueueClawBotDelivery 把通知放入串行投递队列，由单个 goroutine 合并后发送。
func (s *Service) enqueueClawBotDelivery(ch Channel, n Notification) {
	s.clawQueueMu.Lock()
	s.clawQueue = append(s.clawQueue, clawQueuedNotification{ch: ch, n: n})
	if s.clawQueueRun {
		s.clawQueueMu.Unlock()
		return
	}
	s.clawQueueRun = true
	s.clawQueueMu.Unlock()
	go s.clawBotDeliveryLoop()
}

func (s *Service) clawBotDeliveryLoop() {
	for {
		// 等待合并窗口，让同一突发内的多条通知攒成一条微信消息。
		time.Sleep(s.clawBotBatchWindow())
		s.clawQueueMu.Lock()
		batch := s.clawQueue
		s.clawQueue = nil
		if len(batch) == 0 {
			s.clawQueueRun = false
			s.clawQueueMu.Unlock()
			return
		}
		s.clawQueueMu.Unlock()
		s.deliverClawBotBatch(batch)
	}
}

func (s *Service) deliverClawBotBatch(batch []clawQueuedNotification) {
	ch := batch[0].ch
	items := make([]Notification, 0, len(batch))
	for _, it := range batch {
		items = append(items, it.n)
	}
	n := mergeClawBotBatch(items)
	if wait := s.clawBotMinSendGap() - time.Since(s.clawLastSent); wait > 0 {
		time.Sleep(wait)
	}
	var err error
	for attempt := 1; attempt <= clawBotMaxAttempts; attempt++ {
		err = s.sendChannel(context.Background(), ch, n)
		s.clawLastSent = time.Now()
		if err == nil || !clawBotRetryable(err) || attempt == clawBotMaxAttempts {
			break
		}
		delay := s.clawBotRetryDelay(attempt - 1)
		slog.Info("通知：微信 ClawBot 发送失败，稍后重试", "attempt", attempt, "count", len(items), "delay", delay, "err", err)
		time.Sleep(delay)
	}
	s.recordChannelResult(ch.Type, err)
	if err != nil {
		slog.Warn("通知：推送失败", "channel", ch.Type, "count", len(items), "err", err)
	}
}

// mergeClawBotBatch 将同一窗口内的多条通知合并成一条文本消息，
// 既减少突发推送触发的限流，也节省微信 24 小时 10 条主动消息的配额。
func mergeClawBotBatch(items []Notification) Notification {
	if len(items) == 1 {
		return items[0]
	}
	lines := make([]string, 0, len(items))
	for _, n := range items {
		title := singleLine(n.Title)
		msg := strings.Join(strings.Fields(n.Message), " ")
		line := title
		if msg != "" {
			if line != "" {
				line += "：" + msg
			} else {
				line = msg
			}
		}
		if line != "" {
			lines = append(lines, "• "+line)
		}
	}
	first := items[0]
	return Notification{
		ID:       first.ID,
		Time:     first.Time,
		Level:    first.Level,
		Category: first.Category,
		Title:    fmt.Sprintf("SeedArk 通知（%d 条）", len(items)),
		Message:  strings.Join(lines, "\n"),
	}
}

// sendWeChatClawBot 按 iLink Bot 协议发送标准文本消息。
func (s *Service) sendWeChatClawBot(ctx context.Context, cfg map[string]string, n Notification) error {
	token := strings.TrimSpace(cfg["botToken"])
	if token == "" {
		return errors.New("微信 ClawBot：请先扫码登录")
	}
	target, contextToken, tokenUpdatedAt := s.resolveClawBotTargetWithTime(cfg)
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
	client := &http.Client{Timeout: clawBotSendTimeout}
	raw, status, err := s.postJSON(ctx, client, endpoint, clawBotHeaders(token, true), body)
	if err != nil {
		slog.Warn("通知：微信 ClawBot 发送失败", "endpoint", endpoint, "toUser", target,
			"hasContextToken", contextToken != "", "status", status, "err", err)
		if status != 0 {
			// HTTP 非 2xx：401/403 视为登录态失效，5xx 可重试，其余为请求被拒。
			payload := parseJSONObject(raw)
			if clawBotIsSessionExpired(status, payload) {
				return &clawBotDeliveryError{msg: "微信 ClawBot 发送失败：登录已过期，请重新扫码登录"}
			}
			return &clawBotDeliveryError{
				msg:       fmt.Sprintf("微信 ClawBot 发送失败：HTTP %d：%s", status, truncateRunes(strings.TrimSpace(string(raw)), 160)),
				retryable: status >= 500,
			}
		}
		// 传输层错误：超时可能已送达，不重试以免重复占用配额；连接失败可重试。
		retryable := !errors.Is(err, context.DeadlineExceeded) && !isNetworkTimeout(err)
		return &clawBotDeliveryError{msg: fmt.Sprintf("微信 ClawBot 发送失败：%v", err), retryable: retryable}
	}
	payload := parseJSONObject(raw)
	if !clawBotPayloadIsFailure(payload) {
		return nil
	}
	errMsg := clawBotErrMessage(payload, raw)
	ret, hasRet := clawBotRetCode(payload)
	lowerMsg := strings.ToLower(strings.TrimSpace(errMsg))
	slog.Warn("通知：微信 ClawBot 被服务端拒绝", "endpoint", endpoint, "toUser", target,
		"hasContextToken", contextToken != "", "status", status,
		"response", truncateRunes(strings.TrimSpace(string(raw)), 300))
	if clawBotIsSessionExpired(status, payload) {
		return &clawBotDeliveryError{msg: "微信 ClawBot 发送失败：登录已过期，请重新扫码登录"}
	}
	if (hasRet && ret == -2) || lowerMsg == "prepare failed" || strings.Contains(lowerMsg, "rate limit") {
		// iLink 用 ret=-2 同时表示会话令牌过期与主动消息配额/限流，按令牌年龄给出不同提示。
		return &clawBotDeliveryError{msg: clawBotLimitMessage(errMsg, ret, hasRet, contextToken, tokenUpdatedAt)}
	}
	if contextToken == "" && lowerMsg == "invalid arguments" {
		return &clawBotDeliveryError{msg: fmt.Sprintf("微信 ClawBot 发送失败：%s（缺少会话令牌，请先在微信中向机器人发送一条消息后重试）", errMsg)}
	}
	return &clawBotDeliveryError{msg: fmt.Sprintf("微信 ClawBot 发送失败：%s", errMsg)}
}

func clawBotLimitMessage(errMsg string, ret int, hasRet bool, contextToken string, tokenUpdatedAt int64) string {
	detail := errMsg
	if strings.HasPrefix(strings.TrimSpace(detail), "{") && hasRet {
		detail = fmt.Sprintf("ret=%d", ret)
	}
	stale := contextToken == "" || tokenUpdatedAt == 0 ||
		time.Since(time.Unix(tokenUpdatedAt, 0)) > clawBotStaleTokenAge
	if stale {
		return fmt.Sprintf("微信 ClawBot 发送失败：%s（会话令牌可能已过期，请在微信中向机器人发送一条消息刷新会话后再试）", detail)
	}
	return fmt.Sprintf("微信 ClawBot 发送失败：%s（触发微信消息配额/限流：每次互动后 24 小时内最多主动发送 10 条，请稍后再试，或在微信中向机器人发送一条消息重置配额）", detail)
}

func clawBotRetCode(payload map[string]any) (int, bool) {
	for _, key := range []string{"ret", "errcode", "code", "result_code", "status_code"} {
		val, ok := payload[key]
		if !ok || val == nil {
			continue
		}
		s := strings.TrimSpace(scalarString(val))
		if s == "" || strings.EqualFold(s, "ok") || strings.EqualFold(s, "success") {
			return 0, false
		}
		if n, err := strconv.Atoi(s); err == nil {
			return n, true
		}
		return 0, false
	}
	return 0, false
}

func clawBotIsSessionExpired(status int, payload map[string]any) bool {
	if status == http.StatusUnauthorized || status == http.StatusForbidden {
		return true
	}
	if ret, ok := clawBotRetCode(payload); ok && ret == -14 {
		return true
	}
	msg := strings.ToLower(pickString(payload, "errmsg", "error", "error_msg", "message"))
	return strings.Contains(msg, "session expired") || strings.Contains(msg, "session_expired")
}

func isNetworkTimeout(err error) bool {
	type timeout interface{ Timeout() bool }
	var t timeout
	if errors.As(err, &t) {
		return t.Timeout()
	}
	return false
}

func (s *Service) resolveClawBotTarget(cfg map[string]string) (string, string) {
	target, contextToken, _ := s.resolveClawBotTargetWithTime(cfg)
	return target, contextToken
}

func (s *Service) resolveClawBotTargetWithTime(cfg map[string]string) (string, string, int64) {
	target := strings.TrimSpace(cfg["toUser"])
	var contextToken string
	var tokenUpdatedAt int64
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
	if target != "" {
		for _, candidate := range clawBotUserCandidates(target) {
			if tok := s.clawState.ContextTokens[candidate]; tok != "" {
				contextToken = tok
				tokenUpdatedAt = s.clawState.ContextUpdatedAt[candidate]
				break
			}
		}
	}
	// 轮询记录来自用户最近一次入站消息，比手动配置的旧令牌更新，优先使用。
	if contextToken == "" {
		contextToken = strings.TrimSpace(cfg["contextToken"])
		if contextToken != "" {
			tokenUpdatedAt = 0
		}
	}
	return target, contextToken, tokenUpdatedAt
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
