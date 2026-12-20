package notify

import (
	"bytes"
	"compress/gzip"
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net/url"
	"os"
	"strings"
	"time"
)

const (
	defaultFeishuAuthBase         = "https://accounts.feishu.cn"
	defaultFeishuLarkAuthBase     = "https://accounts.larksuite.com"
	feishuRegistrationEndpoint    = "/oauth/v1/app/registration"
	feishuAuthRequestTimeout      = 12 * time.Second
	feishuDefaultPollIntervalSecs = 5
	feishuDefaultExpiresInSecs    = 600
	feishuQRCodeStatusWaiting     = "waiting"
	feishuQRCodeStatusExpired     = "expired"
	feishuQRCodeStatusFailed      = "failed"
	feishuQRCodeStatusConfirmed   = "confirmed"
)

// feishuAuthState 是飞书扫码创建机器人任务的持久化状态。
type feishuAuthState struct {
	DeviceCode      string `json:"deviceCode,omitempty"`
	Domain          string `json:"domain,omitempty"` // feishu（默认）或 lark
	QRCodeURL       string `json:"qrcodeUrl,omitempty"`
	QRCodeStatus    string `json:"qrcodeStatus,omitempty"`
	QRCodeUpdatedAt int64  `json:"qrcodeUpdatedAt,omitempty"`
	ExpiresAt       int64  `json:"expiresAt,omitempty"`
	IntervalSeconds int    `json:"intervalSeconds,omitempty"`
	NextPollAt      int64  `json:"nextPollAt,omitempty"`
	Managed         bool   `json:"managed,omitempty"`
}

// FeishuAuthStatus 是飞书扫码绑定状态（不返回 AppSecret）。
type FeishuAuthStatus struct {
	Connected       bool   `json:"connected"`
	AppID           string `json:"appId,omitempty"`
	OpenID          string `json:"openId,omitempty"`
	QRCodeURL       string `json:"qrcodeUrl,omitempty"`
	QRCodeStatus    string `json:"qrcodeStatus,omitempty"`
	QRCodeUpdatedAt int64  `json:"qrcodeUpdatedAt,omitempty"`
	Message         string `json:"message,omitempty"`
}

type feishuRegisterResponse struct {
	Error                   string `json:"error"`
	ErrorDescription        string `json:"error_description"`
	VerificationURIComplete string `json:"verification_uri_complete"`
	DeviceCode              string `json:"device_code"`
	Interval                int    `json:"interval"`
	ExpiresIn               int    `json:"expires_in"`
	ClientID                string `json:"client_id"`
	ClientSecret            string `json:"client_secret"`
	UserInfo                *struct {
		OpenID      string `json:"open_id"`
		TenantBrand string `json:"tenant_brand"`
	} `json:"user_info"`
}

func (s *Service) loadFeishuAuthState() {
	s.feishuMu.Lock()
	defer s.feishuMu.Unlock()
	if s.feishuPath == "" {
		return
	}
	data, err := os.ReadFile(s.feishuPath)
	if err != nil {
		return
	}
	var st feishuAuthState
	if json.Unmarshal(data, &st) == nil {
		s.feishuState = st
	}
}

func (s *Service) persistFeishuAuthStateLocked() {
	if s.feishuPath == "" {
		return
	}
	writeStateJSON(s.feishuPath, s.feishuState)
}

func (s *Service) feishuAuthBaseURL(domain string) string {
	if strings.EqualFold(strings.TrimSpace(domain), "lark") {
		base := strings.TrimRight(strings.TrimSpace(s.feishuLarkAuthBase), "/")
		if base != "" {
			return base
		}
		return defaultFeishuLarkAuthBase
	}
	base := strings.TrimRight(strings.TrimSpace(s.feishuAuthBase), "/")
	if base == "" {
		return defaultFeishuAuthBase
	}
	return base
}

func (s *Service) feishuConfig() map[string]string {
	s.mu.Lock()
	defer s.mu.Unlock()
	ch, ok := s.channels[ChannelFeishu]
	if !ok || ch.Config == nil {
		return map[string]string{}
	}
	return cloneStringMap(ch.Config)
}

func (s *Service) feishuManaged() bool {
	s.feishuMu.Lock()
	defer s.feishuMu.Unlock()
	return s.feishuState.Managed
}

func (s *Service) saveFeishuLogin(appID, appSecret, openID string) {
	s.mu.Lock()
	ch := s.channels[ChannelFeishu]
	if ch.Config == nil {
		ch.Config = map[string]string{}
	}
	ch.Type = ChannelFeishu
	ch.Config["appId"] = appID
	ch.Config["appSecret"] = appSecret
	if strings.TrimSpace(openID) != "" && strings.TrimSpace(ch.Config["openId"]) == "" {
		ch.Config["openId"] = strings.TrimSpace(openID)
	}
	s.channels[ChannelFeishu] = ch
	s.persistLocked()
	s.mu.Unlock()
}

func (s *Service) clearFeishuCredentials() {
	s.mu.Lock()
	if ch, ok := s.channels[ChannelFeishu]; ok {
		if ch.Config == nil {
			ch.Config = map[string]string{}
		}
		delete(ch.Config, "appId")
		delete(ch.Config, "appSecret")
		s.channels[ChannelFeishu] = ch
		s.persistLocked()
	}
	s.mu.Unlock()
}

func (s *Service) feishuRegister(ctx context.Context, baseURL string, form url.Values) ([]byte, error) {
	endpoint := strings.TrimRight(baseURL, "/") + feishuRegistrationEndpoint
	raw, _, err := s.postRaw(ctx, s.client, endpoint, map[string]string{"Accept": "application/json"}, "application/x-www-form-urlencoded; charset=utf-8", []byte(form.Encode()))
	if len(raw) > 0 {
		return raw, nil
	}
	return nil, err
}

func encodeFeishuAddons() (string, error) {
	payload := map[string]any{
		"preset": false,
		"scopes": map[string]any{
			"tenant": []string{"im:message:send_as_bot"},
		},
	}
	raw, err := json.Marshal(payload)
	if err != nil {
		return "", err
	}
	var buf bytes.Buffer
	zw := gzip.NewWriter(&buf)
	if _, err := zw.Write(raw); err != nil {
		return "", err
	}
	if err := zw.Close(); err != nil {
		return "", err
	}
	encoded := base64.StdEncoding.EncodeToString(buf.Bytes())
	encoded = strings.ReplaceAll(encoded, "+", "-")
	encoded = strings.ReplaceAll(encoded, "/", "_")
	encoded = strings.TrimRight(encoded, "=")
	return encoded, nil
}

// FeishuAuthRefreshQRCode 调用飞书扫码注册协议生成创建应用二维码。
func (s *Service) FeishuAuthRefreshQRCode() (FeishuAuthStatus, error) {
	if s == nil {
		return FeishuAuthStatus{}, fmt.Errorf("notification service unavailable")
	}
	if s.FeishuAuthStatus(false).Connected {
		return s.FeishuAuthStatus(false), nil
	}
	ctx, cancel := context.WithTimeout(context.Background(), feishuAuthRequestTimeout)
	defer cancel()
	form := url.Values{}
	form.Set("action", "begin")
	form.Set("archetype", "PersonalAgent")
	form.Set("auth_method", "client_secret")
	form.Set("request_user_info", "open_id")
	raw, err := s.feishuRegister(ctx, s.feishuAuthBaseURL("feishu"), form)
	if err != nil {
		return s.FeishuAuthStatus(false), err
	}
	var res feishuRegisterResponse
	if uerr := json.Unmarshal(raw, &res); uerr != nil {
		return s.FeishuAuthStatus(false), fmt.Errorf("解析飞书扫码任务失败：%w", uerr)
	}
	if res.Error != "" || strings.TrimSpace(res.VerificationURIComplete) == "" || strings.TrimSpace(res.DeviceCode) == "" {
		msg := strings.TrimSpace(res.ErrorDescription)
		if msg == "" {
			msg = strings.TrimSpace(res.Error)
		}
		if msg == "" {
			msg = "飞书未返回二维码地址"
		}
		return s.FeishuAuthStatus(false), fmt.Errorf("创建飞书扫码任务失败：%s", msg)
	}
	qrURL, err := url.Parse(strings.TrimSpace(res.VerificationURIComplete))
	if err != nil {
		return s.FeishuAuthStatus(false), fmt.Errorf("解析飞书二维码地址失败：%w", err)
	}
	addons, err := encodeFeishuAddons()
	if err != nil {
		return s.FeishuAuthStatus(false), err
	}
	q := qrURL.Query()
	q.Set("from", "sdk")
	q.Set("source", "node-sdk/seedark")
	q.Set("tp", "sdk")
	q.Set("name", "SeedArk 通知")
	q.Set("desc", "接收 SeedArk 系统事件通知")
	q.Set("createOnly", "true")
	q.Set("addons", addons)
	qrURL.RawQuery = q.Encode()

	interval := res.Interval
	if interval <= 0 {
		interval = feishuDefaultPollIntervalSecs
	}
	expiresIn := res.ExpiresIn
	if expiresIn <= 0 {
		expiresIn = feishuDefaultExpiresInSecs
	}
	now := time.Now()
	s.feishuMu.Lock()
	s.feishuState = feishuAuthState{
		DeviceCode:      strings.TrimSpace(res.DeviceCode),
		Domain:          "feishu",
		QRCodeURL:       qrURL.String(),
		QRCodeStatus:    feishuQRCodeStatusWaiting,
		QRCodeUpdatedAt: now.Unix(),
		ExpiresAt:       now.Add(time.Duration(expiresIn) * time.Second).Unix(),
		IntervalSeconds: interval,
		Managed:         s.feishuState.Managed,
	}
	s.persistFeishuAuthStateLocked()
	s.feishuMu.Unlock()
	return s.FeishuAuthStatus(false), nil
}

// FeishuAuthStatus 返回飞书扫码绑定状态；refreshRemote 为 true 时会查询扫码结果。
func (s *Service) FeishuAuthStatus(refreshRemote bool) FeishuAuthStatus {
	if s == nil {
		return FeishuAuthStatus{}
	}
	cfg := s.feishuConfig()
	connected := strings.TrimSpace(cfg["appId"]) != "" && strings.TrimSpace(cfg["appSecret"]) != ""
	message := ""
	if !connected && refreshRemote {
		message = s.pollFeishuRegistration()
		cfg = s.feishuConfig()
		connected = strings.TrimSpace(cfg["appId"]) != "" && strings.TrimSpace(cfg["appSecret"]) != ""
	}
	status := FeishuAuthStatus{
		Connected: connected,
		AppID:     cfg["appId"],
		OpenID:    cfg["openId"],
		Message:   message,
	}
	s.feishuMu.Lock()
	if !connected {
		status.QRCodeURL = s.feishuState.QRCodeURL
		status.QRCodeStatus = s.feishuState.QRCodeStatus
		status.QRCodeUpdatedAt = s.feishuState.QRCodeUpdatedAt
	}
	s.feishuMu.Unlock()
	return status
}

// pollFeishuRegistration 查询当前扫码任务，返回需要展示给用户的提示信息（空表示正常）。
func (s *Service) pollFeishuRegistration() string {
	s.feishuMu.Lock()
	deviceCode := s.feishuState.DeviceCode
	domain := s.feishuState.Domain
	status := s.feishuState.QRCodeStatus
	expiresAt := s.feishuState.ExpiresAt
	interval := s.feishuState.IntervalSeconds
	nextPollAt := s.feishuState.NextPollAt
	s.feishuMu.Unlock()
	if deviceCode == "" {
		return ""
	}
	if status == feishuQRCodeStatusExpired {
		return "二维码已过期，请刷新"
	}
	if status == feishuQRCodeStatusFailed {
		return "二维码绑定失败，请刷新重试"
	}
	now := time.Now().Unix()
	if expiresAt > 0 && now > expiresAt {
		s.feishuMu.Lock()
		if s.feishuState.DeviceCode == deviceCode {
			s.feishuState.QRCodeStatus = feishuQRCodeStatusExpired
			s.feishuState.QRCodeURL = ""
			s.feishuState.QRCodeUpdatedAt = time.Now().Unix()
			s.persistFeishuAuthStateLocked()
		}
		s.feishuMu.Unlock()
		return "二维码已过期，请刷新"
	}
	// 尊重飞书返回的轮询间隔（默认 5 秒），前端轮询过快时直接复用当前状态。
	if nextPollAt > 0 && now < nextPollAt {
		return ""
	}
	if interval <= 0 {
		interval = feishuDefaultPollIntervalSecs
	}
	if domain == "" {
		domain = "feishu"
	}

	for attempt := 0; attempt < 2; attempt++ {
		ctx, cancel := context.WithTimeout(context.Background(), feishuAuthRequestTimeout)
		form := url.Values{}
		form.Set("action", "poll")
		form.Set("device_code", deviceCode)
		raw, err := s.feishuRegister(ctx, s.feishuAuthBaseURL(domain), form)
		cancel()
		if err != nil {
			return err.Error()
		}
		var res feishuRegisterResponse
		if uerr := json.Unmarshal(raw, &res); uerr != nil {
			return "解析飞书扫码结果失败：" + uerr.Error()
		}
		brand := ""
		openID := ""
		if res.UserInfo != nil {
			brand = strings.ToLower(strings.TrimSpace(res.UserInfo.TenantBrand))
			openID = strings.TrimSpace(res.UserInfo.OpenID)
		}
		// 国际版 Lark 的扫码任务需要切换到 accounts.larksuite.com 继续轮询。
		if brand == "lark" && domain != "lark" {
			domain = "lark"
			s.feishuMu.Lock()
			if s.feishuState.DeviceCode == deviceCode {
				s.feishuState.Domain = "lark"
				s.persistFeishuAuthStateLocked()
			}
			s.feishuMu.Unlock()
			continue
		}
		// 成功响应（客户端凭据在 SDK 中为 snake_case 字段）。
		if strings.TrimSpace(res.ClientID) != "" && strings.TrimSpace(res.ClientSecret) != "" {
			s.saveFeishuLogin(strings.TrimSpace(res.ClientID), strings.TrimSpace(res.ClientSecret), openID)
			s.feishuMu.Lock()
			s.feishuState = feishuAuthState{Managed: true}
			s.persistFeishuAuthStateLocked()
			s.feishuMu.Unlock()
			return ""
		}
		switch strings.TrimSpace(res.Error) {
		case "", "authorization_pending", "slow_down":
			if strings.TrimSpace(res.Error) == "slow_down" {
				interval += 5
			}
			nowAfter := time.Now()
			s.feishuMu.Lock()
			if s.feishuState.DeviceCode == deviceCode && s.feishuState.QRCodeStatus == feishuQRCodeStatusWaiting {
				s.feishuState.QRCodeUpdatedAt = nowAfter.Unix()
				s.feishuState.IntervalSeconds = interval
				s.feishuState.NextPollAt = nowAfter.Add(time.Duration(interval) * time.Second).Unix()
				s.persistFeishuAuthStateLocked()
			}
			s.feishuMu.Unlock()
			return ""
		case "access_denied":
			s.markFeishuQRStatus(deviceCode, feishuQRCodeStatusFailed)
			msg := strings.TrimSpace(res.ErrorDescription)
			if msg == "" {
				msg = "已拒绝授权"
			}
			return msg
		case "expired_token":
			s.markFeishuQRStatus(deviceCode, feishuQRCodeStatusExpired)
			return "二维码已过期，请刷新"
		default:
			s.markFeishuQRStatus(deviceCode, feishuQRCodeStatusFailed)
			msg := strings.TrimSpace(res.ErrorDescription)
			if msg == "" {
				msg = strings.TrimSpace(res.Error)
			}
			if msg == "" {
				msg = "飞书扫码绑定失败"
			}
			return msg
		}
	}
	return ""
}

func (s *Service) markFeishuQRStatus(deviceCode, status string) {
	s.feishuMu.Lock()
	defer s.feishuMu.Unlock()
	if s.feishuState.DeviceCode != deviceCode {
		return
	}
	s.feishuState.QRCodeStatus = status
	if status == feishuQRCodeStatusExpired {
		s.feishuState.QRCodeURL = ""
	}
	s.feishuState.QRCodeUpdatedAt = time.Now().Unix()
	s.persistFeishuAuthStateLocked()
}

// FeishuAuthLogout 清除扫码绑定的飞书机器人凭据。
func (s *Service) FeishuAuthLogout() FeishuAuthStatus {
	if s == nil {
		return FeishuAuthStatus{}
	}
	s.clearFeishuCredentials()
	s.feishuMu.Lock()
	s.feishuState = feishuAuthState{}
	s.persistFeishuAuthStateLocked()
	s.feishuMu.Unlock()
	return s.FeishuAuthStatus(false)
}
