package notify

import (
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net/url"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"
)

const (
	defaultQQBindBase            = "https://q.qq.com"
	qqBotAuthRequestTimeout      = 12 * time.Second
	qqBotBindStatusNone          = 0
	qqBotBindStatusPending       = 1
	qqBotBindStatusCompleted     = 2
	qqBotBindStatusExpired       = 3
	qqBotQRCodeStatusWaiting     = "waiting"
	qqBotQRCodeStatusExpired     = "expired"
	qqBotQRCodeStatusConfirmed   = "confirmed"
	qqBotOpenClawConnectPagePath = "/qqbot/openclaw/connect.html"
)

// qqBotAuthState 是 QQ 机器人扫码绑定任务的持久化状态。
type qqBotAuthState struct {
	TaskID          string `json:"taskId,omitempty"`
	Key             string `json:"key,omitempty"`
	QRCodeURL       string `json:"qrcodeUrl,omitempty"`
	QRCodeStatus    string `json:"qrcodeStatus,omitempty"`
	QRCodeUpdatedAt int64  `json:"qrcodeUpdatedAt,omitempty"`
	Managed         bool   `json:"managed,omitempty"`
}

// QQBotStatus 是 QQ 机器人扫码绑定状态（不返回 AppSecret）。
type QQBotStatus struct {
	Connected       bool   `json:"connected"`
	AppID           string `json:"appId,omitempty"`
	OpenID          string `json:"openId,omitempty"`
	QRCodeURL       string `json:"qrcodeUrl,omitempty"`
	QRCodeStatus    string `json:"qrcodeStatus,omitempty"`
	QRCodeUpdatedAt int64  `json:"qrcodeUpdatedAt,omitempty"`
	Message         string `json:"message,omitempty"`
}

func (s *Service) loadQQBotState() {
	s.qqMu.Lock()
	defer s.qqMu.Unlock()
	if s.qqPath == "" {
		return
	}
	data, err := os.ReadFile(s.qqPath)
	if err != nil {
		return
	}
	var st qqBotAuthState
	if json.Unmarshal(data, &st) == nil {
		s.qqState = st
	}
}

func (s *Service) persistQQBotStateLocked() {
	if s.qqPath == "" {
		return
	}
	writeStateJSON(s.qqPath, s.qqState)
}

func (s *Service) qqBindBaseURL() string {
	base := strings.TrimRight(strings.TrimSpace(s.qqBindBase), "/")
	if base == "" {
		base = defaultQQBindBase
	}
	return base
}

func (s *Service) qqBotConfig() map[string]string {
	s.mu.Lock()
	defer s.mu.Unlock()
	ch, ok := s.channels[ChannelQQBot]
	if !ok || ch.Config == nil {
		return map[string]string{}
	}
	return cloneStringMap(ch.Config)
}

func (s *Service) qqBotManaged() bool {
	s.qqMu.Lock()
	defer s.qqMu.Unlock()
	return s.qqState.Managed
}

func (s *Service) saveQQBotLogin(appID, appSecret, openID string) {
	s.mu.Lock()
	ch := s.channels[ChannelQQBot]
	if ch.Config == nil {
		ch.Config = map[string]string{}
	}
	ch.Type = ChannelQQBot
	ch.Config["appId"] = appID
	ch.Config["appSecret"] = appSecret
	if strings.TrimSpace(openID) != "" && strings.TrimSpace(ch.Config["openId"]) == "" {
		ch.Config["openId"] = strings.TrimSpace(openID)
	}
	s.channels[ChannelQQBot] = ch
	s.persistLocked()
	s.mu.Unlock()
}

func (s *Service) clearQQBotCredentials() {
	s.mu.Lock()
	if ch, ok := s.channels[ChannelQQBot]; ok {
		if ch.Config == nil {
			ch.Config = map[string]string{}
		}
		delete(ch.Config, "appId")
		delete(ch.Config, "appSecret")
		s.channels[ChannelQQBot] = ch
		s.persistLocked()
	}
	s.mu.Unlock()
}

// QQBotRefreshQRCode 调用 QQ 开放平台创建扫码绑定任务并返回二维码地址。
func (s *Service) QQBotRefreshQRCode() (QQBotStatus, error) {
	if s == nil {
		return QQBotStatus{}, fmt.Errorf("notification service unavailable")
	}
	if s.QQBotStatus(false).Connected {
		return s.QQBotStatus(false), nil
	}
	keyBytes := make([]byte, 32)
	if _, err := rand.Read(keyBytes); err != nil {
		return QQBotStatus{}, fmt.Errorf("生成扫码密钥失败：%w", err)
	}
	key := base64.StdEncoding.EncodeToString(keyBytes)
	ctx, cancel := context.WithTimeout(context.Background(), qqBotAuthRequestTimeout)
	defer cancel()
	base := s.qqBindBaseURL()
	raw, _, err := s.postJSON(ctx, s.client, base+"/lite/create_bind_task", nil, map[string]string{"key": key})
	if err != nil {
		return s.QQBotStatus(false), err
	}
	var res struct {
		RetCode int    `json:"retcode"`
		Msg     string `json:"msg"`
		Data    struct {
			TaskID string `json:"task_id"`
		} `json:"data"`
	}
	if err := json.Unmarshal(raw, &res); err != nil {
		return s.QQBotStatus(false), fmt.Errorf("解析 QQ 扫码任务失败：%w", err)
	}
	if res.RetCode != 0 || strings.TrimSpace(res.Data.TaskID) == "" {
		msg := strings.TrimSpace(res.Msg)
		if msg == "" {
			msg = fmt.Sprintf("retcode=%d", res.RetCode)
		}
		return s.QQBotStatus(false), fmt.Errorf("创建 QQ 扫码任务失败：%s", msg)
	}
	q := url.Values{}
	q.Set("task_id", strings.TrimSpace(res.Data.TaskID))
	q.Set("source", "seedark")
	q.Set("_wv", "2")
	qrURL := base + qqBotOpenClawConnectPagePath + "?" + q.Encode()

	s.qqMu.Lock()
	s.qqState.TaskID = strings.TrimSpace(res.Data.TaskID)
	s.qqState.Key = key
	s.qqState.QRCodeURL = qrURL
	s.qqState.QRCodeStatus = qqBotQRCodeStatusWaiting
	s.qqState.QRCodeUpdatedAt = time.Now().Unix()
	s.persistQQBotStateLocked()
	s.qqMu.Unlock()
	return s.QQBotStatus(false), nil
}

// QQBotStatus 返回 QQ 机器人绑定状态；refreshRemote 为 true 时会查询扫码结果。
func (s *Service) QQBotStatus(refreshRemote bool) QQBotStatus {
	if s == nil {
		return QQBotStatus{}
	}
	cfg := s.qqBotConfig()
	connected := strings.TrimSpace(cfg["appId"]) != "" && strings.TrimSpace(cfg["appSecret"]) != ""
	message := ""
	if !connected && refreshRemote {
		s.qqMu.Lock()
		taskID := s.qqState.TaskID
		key := s.qqState.Key
		status := s.qqState.QRCodeStatus
		s.qqMu.Unlock()
		if taskID != "" && status != qqBotQRCodeStatusExpired {
			ctx, cancel := context.WithTimeout(context.Background(), qqBotAuthRequestTimeout)
			raw, _, err := s.postJSON(ctx, s.client, s.qqBindBaseURL()+"/lite/poll_bind_result", nil, map[string]string{"task_id": taskID})
			cancel()
			if err != nil {
				message = err.Error()
			} else {
				var res struct {
					RetCode int    `json:"retcode"`
					Msg     string `json:"msg"`
					Data    struct {
						Status           int             `json:"status"`
						BotAppID         json.RawMessage `json:"bot_appid"`
						BotEncryptSecret string          `json:"bot_encrypt_secret"`
						UserOpenID       string          `json:"user_openid"`
					} `json:"data"`
				}
				if uerr := json.Unmarshal(raw, &res); uerr != nil {
					message = "解析 QQ 扫码结果失败：" + uerr.Error()
				} else if res.RetCode != 0 {
					msg := strings.TrimSpace(res.Msg)
					if msg == "" {
						msg = fmt.Sprintf("retcode=%d", res.RetCode)
					}
					message = msg
				} else {
					s.qqMu.Lock()
					if s.qqState.TaskID == taskID {
						s.qqState.QRCodeUpdatedAt = time.Now().Unix()
						switch res.Data.Status {
						case qqBotBindStatusCompleted:
							s.qqState.QRCodeStatus = qqBotQRCodeStatusConfirmed
						case qqBotBindStatusExpired:
							s.qqState.QRCodeStatus = qqBotQRCodeStatusExpired
							s.qqState.QRCodeURL = ""
						default:
							s.qqState.QRCodeStatus = qqBotQRCodeStatusWaiting
						}
						s.persistQQBotStateLocked()
					}
					s.qqMu.Unlock()

					if res.Data.Status == qqBotBindStatusCompleted {
						appID := parseFlexibleJSONString(res.Data.BotAppID)
						appSecret := ""
						if strings.TrimSpace(res.Data.BotEncryptSecret) != "" {
							decrypted, derr := decryptQQBotSecret(res.Data.BotEncryptSecret, key)
							if derr != nil {
								message = "解密 QQ 机器人密钥失败：" + derr.Error()
							} else {
								appSecret = decrypted
							}
						}
						if appID == "" || appSecret == "" {
							if message == "" {
								message = "QQ 扫码结果缺少机器人凭据"
							}
						} else {
							s.saveQQBotLogin(appID, appSecret, res.Data.UserOpenID)
							s.qqMu.Lock()
							s.qqState = qqBotAuthState{Managed: true}
							s.persistQQBotStateLocked()
							s.qqMu.Unlock()
							cfg = s.qqBotConfig()
							connected = true
							message = ""
						}
					}
				}
			}
		} else if status == qqBotQRCodeStatusExpired {
			message = "二维码已过期，请刷新"
		}
	}

	status := QQBotStatus{
		Connected: connected,
		AppID:     cfg["appId"],
		OpenID:    cfg["openId"],
		Message:   message,
	}
	s.qqMu.Lock()
	if !connected {
		status.QRCodeURL = s.qqState.QRCodeURL
		status.QRCodeStatus = s.qqState.QRCodeStatus
		status.QRCodeUpdatedAt = s.qqState.QRCodeUpdatedAt
	}
	s.qqMu.Unlock()
	return status
}

// QQBotLogout 清除扫码绑定的 QQ 机器人凭据。
func (s *Service) QQBotLogout() QQBotStatus {
	if s == nil {
		return QQBotStatus{}
	}
	s.clearQQBotCredentials()
	s.qqMu.Lock()
	s.qqState = qqBotAuthState{}
	s.persistQQBotStateLocked()
	s.qqMu.Unlock()
	return s.QQBotStatus(false)
}

func decryptQQBotSecret(encrypted, keyBase64 string) (string, error) {
	key, err := base64.StdEncoding.DecodeString(strings.TrimSpace(keyBase64))
	if err != nil {
		return "", err
	}
	if len(key) != 32 {
		return "", fmt.Errorf("invalid key length %d", len(key))
	}
	blob, err := base64.StdEncoding.DecodeString(strings.TrimSpace(encrypted))
	if err != nil {
		return "", err
	}
	if len(blob) < 12+16 {
		return "", fmt.Errorf("invalid encrypted secret")
	}
	block, err := aes.NewCipher(key)
	if err != nil {
		return "", err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return "", err
	}
	nonce := blob[:12]
	ciphertext := blob[12:]
	plain, err := gcm.Open(nil, nonce, ciphertext, nil)
	if err != nil {
		return "", err
	}
	return string(plain), nil
}

func parseFlexibleJSONString(raw json.RawMessage) string {
	text := strings.TrimSpace(string(raw))
	if text == "" || text == "null" {
		return ""
	}
	if strings.HasPrefix(text, `"`) {
		if unquoted, err := strconv.Unquote(text); err == nil {
			return strings.TrimSpace(unquoted)
		}
	}
	return strings.Trim(text, `"`)
}

func writeStateJSON(path string, v any) {
	if strings.TrimSpace(path) == "" {
		return
	}
	data, err := json.MarshalIndent(v, "", "  ")
	if err != nil {
		return
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return
	}
	tmp, err := os.CreateTemp(filepath.Dir(path), ".auth-*.tmp")
	if err != nil {
		return
	}
	tmpName := tmp.Name()
	_ = tmp.Chmod(0o600)
	if _, err := tmp.Write(data); err != nil {
		tmp.Close()
		os.Remove(tmpName)
		return
	}
	if err := tmp.Close(); err != nil {
		os.Remove(tmpName)
		return
	}
	if err := os.Rename(tmpName, path); err != nil {
		os.Remove(tmpName)
	}
}
