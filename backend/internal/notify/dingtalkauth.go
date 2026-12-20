package notify

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"strings"
	"time"
)

const (
	defaultDingTalkAuthBase         = "https://oapi.dingtalk.com"
	defaultDingTalkAPIBase          = "https://api.dingtalk.com"
	dingTalkRegistrationSource      = "DING_DWS_CLAW"
	dingTalkAuthRequestTimeout      = 15 * time.Second
	dingTalkDefaultPollIntervalSecs = 5
	dingTalkDefaultExpiresInSecs    = 7200
	dingTalkQRCodeStatusWaiting     = "waiting"
	dingTalkQRCodeStatusExpired     = "expired"
	dingTalkQRCodeStatusFailed      = "failed"
	dingTalkQRCodeStatusConfirmed   = "confirmed"
)

// dingTalkAuthState 是钉钉扫码创建应用机器人任务的持久化状态。
type dingTalkAuthState struct {
	DeviceCode      string `json:"deviceCode,omitempty"`
	QRCodeURL       string `json:"qrcodeUrl,omitempty"`
	QRCodeStatus    string `json:"qrcodeStatus,omitempty"`
	QRCodeUpdatedAt int64  `json:"qrcodeUpdatedAt,omitempty"`
	ExpiresAt       int64  `json:"expiresAt,omitempty"`
	IntervalSeconds int    `json:"intervalSeconds,omitempty"`
	NextPollAt      int64  `json:"nextPollAt,omitempty"`
	Managed         bool   `json:"managed,omitempty"`
}

// DingTalkAuthStatus 是钉钉扫码绑定状态（不返回 Client Secret）。
type DingTalkAuthStatus struct {
	Connected          bool   `json:"connected"`
	ClientID           string `json:"clientId,omitempty"`
	UserID             string `json:"userId,omitempty"`
	OpenConversationID string `json:"openConversationId,omitempty"`
	QRCodeURL          string `json:"qrcodeUrl,omitempty"`
	QRCodeStatus       string `json:"qrcodeStatus,omitempty"`
	QRCodeUpdatedAt    int64  `json:"qrcodeUpdatedAt,omitempty"`
	Message            string `json:"message,omitempty"`
}

type dingTalkAuthResponse struct {
	ErrCode                 int    `json:"errcode"`
	ErrMsg                  string `json:"errmsg"`
	Nonce                   string `json:"nonce"`
	DeviceCode              string `json:"device_code"`
	VerificationURIComplete string `json:"verification_uri_complete"`
	ExpiresIn               int    `json:"expires_in"`
	Interval                int    `json:"interval"`
	Status                  string `json:"status"`
	ClientID                string `json:"client_id"`
	ClientSecret            string `json:"client_secret"`
	FailReason              string `json:"fail_reason"`
}

func (s *Service) loadDingTalkAuthState() {
	s.dingtalkMu.Lock()
	defer s.dingtalkMu.Unlock()
	if s.dingtalkPath == "" {
		return
	}
	data, err := os.ReadFile(s.dingtalkPath)
	if err != nil {
		return
	}
	var st dingTalkAuthState
	if json.Unmarshal(data, &st) == nil {
		s.dingtalkState = st
	}
}

func (s *Service) persistDingTalkAuthStateLocked() {
	if s.dingtalkPath == "" {
		return
	}
	writeStateJSON(s.dingtalkPath, s.dingtalkState)
}

func (s *Service) dingtalkAuthBaseURL() string {
	base := strings.TrimRight(strings.TrimSpace(s.dingtalkAuthBase), "/")
	if base == "" {
		return defaultDingTalkAuthBase
	}
	return base
}

func (s *Service) dingtalkAPIClientBaseURL() string {
	base := strings.TrimRight(strings.TrimSpace(s.dingtalkAPIBase), "/")
	if base == "" {
		return defaultDingTalkAPIBase
	}
	return base
}

func (s *Service) dingtalkConfig() map[string]string {
	s.mu.Lock()
	defer s.mu.Unlock()
	ch, ok := s.channels[ChannelDingTalk]
	if !ok || ch.Config == nil {
		return map[string]string{}
	}
	return cloneStringMap(ch.Config)
}

func (s *Service) dingtalkManaged() bool {
	s.dingtalkMu.Lock()
	defer s.dingtalkMu.Unlock()
	return s.dingtalkState.Managed
}

func (s *Service) saveDingTalkLogin(clientID, clientSecret string) {
	s.mu.Lock()
	ch := s.channels[ChannelDingTalk]
	if ch.Config == nil {
		ch.Config = map[string]string{}
	}
	ch.Type = ChannelDingTalk
	ch.Config["clientId"] = clientID
	ch.Config["clientSecret"] = clientSecret
	s.channels[ChannelDingTalk] = ch
	s.persistLocked()
	s.mu.Unlock()
}

func (s *Service) clearDingTalkCredentials() {
	s.mu.Lock()
	if ch, ok := s.channels[ChannelDingTalk]; ok {
		if ch.Config == nil {
			ch.Config = map[string]string{}
		}
		delete(ch.Config, "clientId")
		delete(ch.Config, "clientSecret")
		s.channels[ChannelDingTalk] = ch
		s.persistLocked()
	}
	s.mu.Unlock()
}

func (s *Service) dingtalkRegister(ctx context.Context, path string, payload any) ([]byte, error) {
	body, err := json.Marshal(payload)
	if err != nil {
		return nil, err
	}
	endpoint := s.dingtalkAuthBaseURL() + path
	raw, _, err := s.postRaw(ctx, s.client, endpoint, map[string]string{"Accept": "application/json"}, "application/json; charset=utf-8", body)
	if len(raw) > 0 {
		return raw, nil
	}
	return nil, err
}

// DingTalkAuthRefreshQRCode 调用钉钉设备注册协议生成扫码创建应用机器人二维码。
func (s *Service) DingTalkAuthRefreshQRCode() (DingTalkAuthStatus, error) {
	if s == nil {
		return DingTalkAuthStatus{}, fmt.Errorf("notification service unavailable")
	}
	if s.DingTalkAuthStatus(false).Connected {
		return s.DingTalkAuthStatus(false), nil
	}
	ctx, cancel := context.WithTimeout(context.Background(), dingTalkAuthRequestTimeout)
	initRaw, err := s.dingtalkRegister(ctx, "/app/registration/init", map[string]string{"source": dingTalkRegistrationSource})
	cancel()
	if err != nil {
		return s.DingTalkAuthStatus(false), err
	}
	var initRes dingTalkAuthResponse
	if uerr := json.Unmarshal(initRaw, &initRes); uerr != nil {
		return s.DingTalkAuthStatus(false), fmt.Errorf("解析钉钉扫码任务失败：%w", uerr)
	}
	if initRes.ErrCode != 0 || strings.TrimSpace(initRes.Nonce) == "" {
		msg := strings.TrimSpace(initRes.ErrMsg)
		if msg == "" {
			msg = "钉钉未返回 nonce"
		}
		return s.DingTalkAuthStatus(false), fmt.Errorf("创建钉钉扫码任务失败：%s", msg)
	}

	ctx, cancel = context.WithTimeout(context.Background(), dingTalkAuthRequestTimeout)
	beginRaw, err := s.dingtalkRegister(ctx, "/app/registration/begin", map[string]string{"nonce": strings.TrimSpace(initRes.Nonce)})
	cancel()
	if err != nil {
		return s.DingTalkAuthStatus(false), err
	}
	var beginRes dingTalkAuthResponse
	if uerr := json.Unmarshal(beginRaw, &beginRes); uerr != nil {
		return s.DingTalkAuthStatus(false), fmt.Errorf("解析钉钉二维码失败：%w", uerr)
	}
	if beginRes.ErrCode != 0 || strings.TrimSpace(beginRes.DeviceCode) == "" || strings.TrimSpace(beginRes.VerificationURIComplete) == "" {
		msg := strings.TrimSpace(beginRes.ErrMsg)
		if msg == "" {
			msg = "钉钉未返回二维码地址"
		}
		return s.DingTalkAuthStatus(false), fmt.Errorf("创建钉钉扫码任务失败：%s", msg)
	}
	interval := beginRes.Interval
	if interval <= 0 {
		interval = dingTalkDefaultPollIntervalSecs
	}
	expiresIn := beginRes.ExpiresIn
	if expiresIn <= 0 {
		expiresIn = dingTalkDefaultExpiresInSecs
	}
	now := time.Now()
	s.dingtalkMu.Lock()
	s.dingtalkState = dingTalkAuthState{
		DeviceCode:      strings.TrimSpace(beginRes.DeviceCode),
		QRCodeURL:       strings.TrimSpace(beginRes.VerificationURIComplete),
		QRCodeStatus:    dingTalkQRCodeStatusWaiting,
		QRCodeUpdatedAt: now.Unix(),
		ExpiresAt:       now.Add(time.Duration(expiresIn) * time.Second).Unix(),
		IntervalSeconds: interval,
		Managed:         s.dingtalkState.Managed,
	}
	s.persistDingTalkAuthStateLocked()
	s.dingtalkMu.Unlock()
	return s.DingTalkAuthStatus(false), nil
}

// DingTalkAuthStatus 返回钉钉扫码绑定状态；refreshRemote 为 true 时会查询扫码结果。
func (s *Service) DingTalkAuthStatus(refreshRemote bool) DingTalkAuthStatus {
	if s == nil {
		return DingTalkAuthStatus{}
	}
	cfg := s.dingtalkConfig()
	connected := strings.TrimSpace(cfg["clientId"]) != "" && strings.TrimSpace(cfg["clientSecret"]) != ""
	message := ""
	if !connected && refreshRemote {
		message = s.pollDingTalkRegistration()
		cfg = s.dingtalkConfig()
		connected = strings.TrimSpace(cfg["clientId"]) != "" && strings.TrimSpace(cfg["clientSecret"]) != ""
	}
	status := DingTalkAuthStatus{
		Connected:          connected,
		ClientID:           cfg["clientId"],
		UserID:             cfg["userId"],
		OpenConversationID: cfg["openConversationId"],
		Message:            message,
	}
	s.dingtalkMu.Lock()
	if !connected {
		status.QRCodeURL = s.dingtalkState.QRCodeURL
		status.QRCodeStatus = s.dingtalkState.QRCodeStatus
		status.QRCodeUpdatedAt = s.dingtalkState.QRCodeUpdatedAt
	}
	s.dingtalkMu.Unlock()
	return status
}

// pollDingTalkRegistration 查询当前扫码任务，返回需要展示给用户的提示信息（空表示正常）。
func (s *Service) pollDingTalkRegistration() string {
	s.dingtalkMu.Lock()
	deviceCode := s.dingtalkState.DeviceCode
	status := s.dingtalkState.QRCodeStatus
	expiresAt := s.dingtalkState.ExpiresAt
	interval := s.dingtalkState.IntervalSeconds
	nextPollAt := s.dingtalkState.NextPollAt
	s.dingtalkMu.Unlock()
	if deviceCode == "" {
		return ""
	}
	if status == dingTalkQRCodeStatusExpired {
		return "二维码已过期，请刷新"
	}
	if status == dingTalkQRCodeStatusFailed {
		return "二维码绑定失败，请刷新重试"
	}
	now := time.Now().Unix()
	if expiresAt > 0 && now > expiresAt {
		s.dingtalkMu.Lock()
		if s.dingtalkState.DeviceCode == deviceCode {
			s.dingtalkState.QRCodeStatus = dingTalkQRCodeStatusExpired
			s.dingtalkState.QRCodeURL = ""
			s.dingtalkState.QRCodeUpdatedAt = time.Now().Unix()
			s.persistDingTalkAuthStateLocked()
		}
		s.dingtalkMu.Unlock()
		return "二维码已过期，请刷新"
	}
	// 尊重钉钉返回的轮询间隔（默认 5 秒）。
	if nextPollAt > 0 && now < nextPollAt {
		return ""
	}
	if interval <= 0 {
		interval = dingTalkDefaultPollIntervalSecs
	}

	ctx, cancel := context.WithTimeout(context.Background(), dingTalkAuthRequestTimeout)
	raw, err := s.dingtalkRegister(ctx, "/app/registration/poll", map[string]string{"device_code": deviceCode})
	cancel()
	if err != nil {
		return err.Error()
	}
	var res dingTalkAuthResponse
	if uerr := json.Unmarshal(raw, &res); uerr != nil {
		return "解析钉钉扫码结果失败：" + uerr.Error()
	}
	nowAfter := time.Now()
	scheduleNextPoll := func() {
		s.dingtalkMu.Lock()
		if s.dingtalkState.DeviceCode == deviceCode && s.dingtalkState.QRCodeStatus == dingTalkQRCodeStatusWaiting {
			s.dingtalkState.QRCodeUpdatedAt = nowAfter.Unix()
			s.dingtalkState.IntervalSeconds = interval
			s.dingtalkState.NextPollAt = nowAfter.Add(time.Duration(interval) * time.Second).Unix()
			s.persistDingTalkAuthStateLocked()
		}
		s.dingtalkMu.Unlock()
	}
	if res.ErrCode != 0 {
		scheduleNextPoll()
		msg := strings.TrimSpace(res.ErrMsg)
		if msg == "" {
			msg = "查询钉钉扫码结果失败"
		}
		return msg
	}
	if interval > 0 && res.Interval > 0 && res.Interval != interval {
		interval = res.Interval
	}
	switch strings.ToUpper(strings.TrimSpace(res.Status)) {
	case "WAITING", "":
		scheduleNextPoll()
		return ""
	case "SUCCESS":
		clientID := strings.TrimSpace(res.ClientID)
		clientSecret := strings.TrimSpace(res.ClientSecret)
		if clientID == "" || clientSecret == "" {
			s.markDingTalkQRStatus(deviceCode, dingTalkQRCodeStatusFailed)
			return "钉钉未返回应用凭据"
		}
		s.saveDingTalkLogin(clientID, clientSecret)
		s.dingtalkMu.Lock()
		s.dingtalkState = dingTalkAuthState{Managed: true}
		s.persistDingTalkAuthStateLocked()
		s.dingtalkMu.Unlock()
		return ""
	case "EXPIRED":
		s.markDingTalkQRStatus(deviceCode, dingTalkQRCodeStatusExpired)
		return "二维码已过期，请刷新"
	case "FAIL", "FAILED":
		s.markDingTalkQRStatus(deviceCode, dingTalkQRCodeStatusFailed)
		msg := strings.TrimSpace(res.FailReason)
		if msg == "" {
			msg = "钉钉扫码绑定失败，请刷新重试"
		}
		return msg
	default:
		scheduleNextPoll()
		return ""
	}
}

func (s *Service) markDingTalkQRStatus(deviceCode, status string) {
	s.dingtalkMu.Lock()
	defer s.dingtalkMu.Unlock()
	if s.dingtalkState.DeviceCode != deviceCode {
		return
	}
	s.dingtalkState.QRCodeStatus = status
	if status == dingTalkQRCodeStatusExpired {
		s.dingtalkState.QRCodeURL = ""
	}
	s.dingtalkState.QRCodeUpdatedAt = time.Now().Unix()
	s.persistDingTalkAuthStateLocked()
}

// DingTalkAuthLogout 清除扫码绑定的钉钉应用机器人凭据。
func (s *Service) DingTalkAuthLogout() DingTalkAuthStatus {
	if s == nil {
		return DingTalkAuthStatus{}
	}
	s.clearDingTalkCredentials()
	s.dingtalkMu.Lock()
	s.dingtalkState = dingTalkAuthState{}
	s.persistDingTalkAuthStateLocked()
	s.dingtalkMu.Unlock()
	return s.DingTalkAuthStatus(false)
}
