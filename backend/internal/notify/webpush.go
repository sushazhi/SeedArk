// Web Push（浏览器后台推送）支持：VAPID 密钥、订阅持久化与 aes128gcm 加密投递。
//
// 页面内轮询在应用切到后台时会被浏览器节流甚至冻结（移动端 PWA、桌面休眠标签页），
// 只有推送服务把消息送达到 Service Worker 才能真正做到「应用在后台也能收到」。
// 这里按 RFC 8030 / RFC 8291 / RFC 8292 实现最简推送链路：
//   - VAPID：ES256 签名的 JWT，身份凭据首次启动生成并持久化到 webpush.json；
//   - 订阅：同源每个浏览器/设备一条 PushSubscription，按通知级别筛选后投递；
//   - 载荷：单条 aes128gcm 记录加密（ECDH P-256 + HKDF-SHA256 + AES-128-GCM）。
package notify

import (
	"bytes"
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/ecdh"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/hkdf"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"math/big"
	"net"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"time"
)

const (
	// webPushTTL 推送在推送服务侧保留的时长（秒），设备短暂离线后上线仍能收到。
	webPushTTL = 86400
	// webPushRecordSize 单条 aes128gcm 记录声明的最大长度（RFC 8188）。
	webPushRecordSize = 4096
	// webPushMaxPayload 通知载荷上限（远小于单记录容量，避免分片加密）。
	webPushMaxPayload = 3000
	// webPushMaxSubscriptions 单实例允许保存的浏览器订阅数上限。
	webPushMaxSubscriptions = 64
	// vapidTokenTTL VAPID JWT 有效期（规范上限 24 小时，这里取 12 小时）。
	vapidTokenTTL   = 12 * time.Hour
	webPushVAPIDSub = "mailto:seedark@localhost"
)

var errPushSubscriptionGone = errors.New("push subscription gone")

// PushKeys 浏览器 PushSubscription 的密钥对（与浏览器 toJSON().keys 字段一致）。
type PushKeys struct {
	P256dh string `json:"p256dh"`
	Auth   string `json:"auth"`
}

// PushSubscription 一个浏览器的 Web Push 订阅，随应用启动持久化。
type PushSubscription struct {
	Endpoint  string   `json:"endpoint"`
	Keys      PushKeys `json:"keys"`
	MinLevel  string   `json:"minLevel,omitempty"`
	UserAgent string   `json:"userAgent,omitempty"`
	AddedAt   int64    `json:"addedAt,omitempty"`
}

type webPushState struct {
	VAPIDPrivateKey string             `json:"vapidPrivateKey"`
	Subscriptions   []PushSubscription `json:"subscriptions,omitempty"`
}

// webPushPayload 推送到 Service Worker 的通知内容；标题/正文沿用服务端兜底文本，
// 与外部推送渠道保持一致。
type webPushPayload struct {
	ID       string            `json:"id"`
	Title    string            `json:"title"`
	Message  string            `json:"message"`
	Level    string            `json:"level"`
	Category string            `json:"category"`
	Event    string            `json:"event,omitempty"`
	Params   map[string]string `json:"params,omitempty"`
	Time     int64             `json:"time"`
}

func decodePushKey(raw string) ([]byte, error) {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return nil, errors.New("缺少密钥")
	}
	// 浏览器下发的是无填充 base64url，这里兼容带填充的写法
	raw = strings.TrimRight(raw, "=")
	return base64.RawURLEncoding.DecodeString(raw)
}

// validLoopbackHost 仅允许回环地址使用 http 推送地址（本地测试）。
func validLoopbackHost(host string) bool {
	if host == "localhost" {
		return true
	}
	ip := net.ParseIP(host)
	return ip != nil && ip.IsLoopback()
}

func validatePushEndpoint(endpoint string) error {
	u, err := url.Parse(endpoint)
	if err != nil || u.Host == "" {
		return errors.New("推送订阅地址无效")
	}
	switch u.Scheme {
	case "https":
		return nil
	case "http":
		if validLoopbackHost(u.Hostname()) {
			return nil
		}
	}
	return errors.New("推送订阅地址必须使用 HTTPS")
}

func validatePushKeys(keys PushKeys) ([]byte, []byte, error) {
	p256dh, err := decodePushKey(keys.P256dh)
	if err != nil || len(p256dh) != 65 || p256dh[0] != 0x04 {
		return nil, nil, errors.New("无效的推送公钥")
	}
	if _, err := ecdh.P256().NewPublicKey(p256dh); err != nil {
		return nil, nil, errors.New("无效的推送公钥")
	}
	auth, err := decodePushKey(keys.Auth)
	if err != nil || len(auth) != 16 {
		return nil, nil, errors.New("无效的推送认证密钥")
	}
	return p256dh, auth, nil
}

func generateVAPIDPrivateKey() (string, error) {
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return "", err
	}
	d := make([]byte, 32)
	key.D.FillBytes(d)
	return base64.RawURLEncoding.EncodeToString(d), nil
}

// parseVAPIDPrivateKey 由持久化的私钥标量还原签名私钥与未压缩公钥（65 字节）。
func parseVAPIDPrivateKey(raw string) (*ecdsa.PrivateKey, []byte, error) {
	d, err := decodePushKey(raw)
	if err != nil || len(d) != 32 {
		return nil, nil, errors.New("无效的 VAPID 私钥")
	}
	ecdhKey, err := ecdh.P256().NewPrivateKey(d)
	if err != nil {
		return nil, nil, errors.New("无效的 VAPID 私钥")
	}
	pub := ecdhKey.PublicKey().Bytes()
	if len(pub) != 65 || pub[0] != 0x04 {
		return nil, nil, errors.New("无效的 VAPID 公钥")
	}
	priv := &ecdsa.PrivateKey{
		PublicKey: ecdsa.PublicKey{
			Curve: elliptic.P256(),
			X:     new(big.Int).SetBytes(pub[1:33]),
			Y:     new(big.Int).SetBytes(pub[33:65]),
		},
		D: new(big.Int).SetBytes(d),
	}
	return priv, pub, nil
}

// loadPushState 载入（或首次生成）VAPID 密钥与历史订阅；失败时按空订阅继续运行。
func (s *Service) loadPushState() {
	if s.pushPath != "" {
		if data, err := os.ReadFile(s.pushPath); err == nil {
			var st webPushState
			if uerr := json.Unmarshal(data, &st); uerr == nil {
				if _, _, kerr := parseVAPIDPrivateKey(st.VAPIDPrivateKey); kerr == nil {
					s.pushState = st
					return
				}
			}
			slog.Warn("通知：Web Push 存储解析失败，已重新生成 VAPID 密钥")
		} else if !os.IsNotExist(err) {
			slog.Warn("通知：读取 Web Push 存储失败", "err", err)
		}
	}
	key, err := generateVAPIDPrivateKey()
	if err != nil {
		slog.Warn("通知：生成 VAPID 密钥失败，浏览器后台推送不可用", "err", err)
		return
	}
	s.pushState = webPushState{VAPIDPrivateKey: key}
	s.persistPushState()
}

func (s *Service) persistPushState() {
	if s.pushPath == "" {
		return
	}
	data, err := json.Marshal(s.pushState)
	if err != nil {
		slog.Warn("通知：序列化 Web Push 存储失败", "err", err)
		return
	}
	dir := filepath.Dir(s.pushPath)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		slog.Warn("通知：创建数据目录失败", "err", err)
		return
	}
	tmp, err := os.CreateTemp(dir, "webpush-*.tmp")
	if err != nil {
		slog.Warn("通知：写入 Web Push 存储失败", "err", err)
		return
	}
	tmpName := tmp.Name()
	_ = tmp.Chmod(0o600)
	if _, err := tmp.Write(data); err != nil {
		tmp.Close()
		os.Remove(tmpName)
		slog.Warn("通知：写入 Web Push 存储失败", "err", err)
		return
	}
	if err := tmp.Close(); err != nil {
		os.Remove(tmpName)
		slog.Warn("通知：写入 Web Push 存储失败", "err", err)
		return
	}
	if err := os.Rename(tmpName, s.pushPath); err != nil {
		os.Remove(tmpName)
		slog.Warn("通知：写入 Web Push 存储失败", "err", err)
	}
}

// WebPushPublicKey 返回 VAPID 公钥（base64url 无填充），前端用作 applicationServerKey。
func (s *Service) WebPushPublicKey() string {
	if s == nil {
		return ""
	}
	s.pushMu.Lock()
	defer s.pushMu.Unlock()
	_, pub, err := parseVAPIDPrivateKey(s.pushState.VAPIDPrivateKey)
	if err != nil {
		return ""
	}
	return base64.RawURLEncoding.EncodeToString(pub)
}

// SavePushSubscription 保存或更新一个浏览器的 Web Push 订阅（按 endpoint 去重）。
func (s *Service) SavePushSubscription(sub PushSubscription) error {
	if s == nil {
		return errors.New("通知服务未启用")
	}
	sub.Endpoint = strings.TrimSpace(sub.Endpoint)
	if err := validatePushEndpoint(sub.Endpoint); err != nil {
		return err
	}
	if _, _, err := validatePushKeys(sub.Keys); err != nil {
		return err
	}
	sub.Keys.P256dh = strings.TrimRight(strings.TrimSpace(sub.Keys.P256dh), "=")
	sub.Keys.Auth = strings.TrimRight(strings.TrimSpace(sub.Keys.Auth), "=")
	minLevel, err := normalizeNotifyMinLevel(sub.MinLevel)
	if err != nil {
		return err
	}
	sub.MinLevel = minLevel
	sub.UserAgent = strings.TrimSpace(sub.UserAgent)
	if len(sub.UserAgent) > 256 {
		sub.UserAgent = sub.UserAgent[:256]
	}

	s.pushMu.Lock()
	defer s.pushMu.Unlock()
	now := time.Now().Unix()
	for i := range s.pushState.Subscriptions {
		if s.pushState.Subscriptions[i].Endpoint != sub.Endpoint {
			continue
		}
		// 同一浏览器重复订阅只刷新密钥、级别与 UA，保留首次订阅时间
		if s.pushState.Subscriptions[i].AddedAt > 0 {
			sub.AddedAt = s.pushState.Subscriptions[i].AddedAt
		}
		if sub.AddedAt == 0 {
			sub.AddedAt = now
		}
		s.pushState.Subscriptions[i] = sub
		s.persistPushState()
		return nil
	}
	if len(s.pushState.Subscriptions) >= webPushMaxSubscriptions {
		return errors.New("已保存的浏览器订阅数量已达上限，请先关闭其他设备的通知")
	}
	sub.AddedAt = now
	s.pushState.Subscriptions = append(s.pushState.Subscriptions, sub)
	s.persistPushState()
	return nil
}

// DeletePushSubscription 移除指定 endpoint 的浏览器订阅（不存在时视为成功）。
func (s *Service) DeletePushSubscription(endpoint string) error {
	if s == nil {
		return nil
	}
	endpoint = strings.TrimSpace(endpoint)
	if endpoint == "" {
		return errors.New("缺少推送订阅地址")
	}
	s.pushMu.Lock()
	defer s.pushMu.Unlock()
	kept := s.pushState.Subscriptions[:0]
	removed := false
	for _, sub := range s.pushState.Subscriptions {
		if sub.Endpoint == endpoint {
			removed = true
			continue
		}
		kept = append(kept, sub)
	}
	if !removed {
		return nil
	}
	s.pushState.Subscriptions = append([]PushSubscription(nil), kept...)
	s.persistPushState()
	return nil
}

// pushTargets 返回满足通知级别筛选条件的浏览器订阅副本。
func (s *Service) pushTargets(n Notification) []PushSubscription {
	s.pushMu.Lock()
	defer s.pushMu.Unlock()
	if len(s.pushState.Subscriptions) == 0 {
		return nil
	}
	out := make([]PushSubscription, 0, len(s.pushState.Subscriptions))
	for _, sub := range s.pushState.Subscriptions {
		if sub.MinLevel != "" && notifyLevelRank(n.Level) < notifyLevelRank(sub.MinLevel) {
			continue
		}
		out = append(out, sub)
	}
	return out
}

func (s *Service) pushSubscriptionCount() int {
	s.pushMu.Lock()
	defer s.pushMu.Unlock()
	return len(s.pushState.Subscriptions)
}

// vapidAuthorization 生成 VAPID 授权头（RFC 8292）：`vapid t=<jwt>, k=<publicKey>`。
func (s *Service) vapidAuthorization(endpoint string) (string, error) {
	u, err := url.Parse(endpoint)
	if err != nil || u.Host == "" {
		return "", errors.New("无效的推送订阅地址")
	}
	s.pushMu.Lock()
	rawKey := s.pushState.VAPIDPrivateKey
	s.pushMu.Unlock()
	priv, pub, err := parseVAPIDPrivateKey(rawKey)
	if err != nil {
		return "", err
	}
	header, err := json.Marshal(map[string]string{"typ": "JWT", "alg": "ES256"})
	if err != nil {
		return "", err
	}
	claims, err := json.Marshal(map[string]any{
		"aud": u.Scheme + "://" + u.Host,
		"exp": time.Now().Add(vapidTokenTTL).Unix(),
		"sub": webPushVAPIDSub,
	})
	if err != nil {
		return "", err
	}
	enc := base64.RawURLEncoding
	signingInput := enc.EncodeToString(header) + "." + enc.EncodeToString(claims)
	digest := sha256.Sum256([]byte(signingInput))
	r, sv, err := ecdsa.Sign(rand.Reader, priv, digest[:])
	if err != nil {
		return "", err
	}
	sig := make([]byte, 64)
	r.FillBytes(sig[:32])
	sv.FillBytes(sig[32:])
	jwt := signingInput + "." + enc.EncodeToString(sig)
	return "vapid t=" + jwt + ", k=" + enc.EncodeToString(pub), nil
}

// encryptWebPushPayload 按 RFC 8291 将载荷加密为单条 aes128gcm 记录。
func encryptWebPushPayload(uaPublic, authSecret, plaintext []byte) ([]byte, error) {
	if len(plaintext) > webPushMaxPayload {
		return nil, fmt.Errorf("推送载荷过大（%d 字节）", len(plaintext))
	}
	salt := make([]byte, 16)
	if _, err := rand.Read(salt); err != nil {
		return nil, err
	}
	eph, err := ecdh.P256().GenerateKey(rand.Reader)
	if err != nil {
		return nil, err
	}
	return encryptWebPushPayloadWith(uaPublic, authSecret, plaintext, salt, eph)
}

// encryptWebPushPayloadWith 使用给定盐值与临时私钥执行加密（便于用 RFC 8291 向量校验）。
func encryptWebPushPayloadWith(uaPublic, authSecret, plaintext, salt []byte, eph *ecdh.PrivateKey) ([]byte, error) {
	if len(plaintext) > webPushMaxPayload {
		return nil, fmt.Errorf("推送载荷过大（%d 字节）", len(plaintext))
	}
	if len(salt) != 16 {
		return nil, errors.New("无效的加密盐值")
	}
	uaPub, err := ecdh.P256().NewPublicKey(uaPublic)
	if err != nil {
		return nil, errors.New("无效的订阅公钥")
	}
	shared, err := eph.ECDH(uaPub)
	if err != nil {
		return nil, err
	}
	ephPub := eph.PublicKey().Bytes()

	prkKey, err := hkdf.Extract(sha256.New, shared, authSecret)
	if err != nil {
		return nil, err
	}
	keyInfo := "WebPush: info\x00" + string(uaPublic) + string(ephPub)
	ikm, err := hkdf.Expand(sha256.New, prkKey, keyInfo, 32)
	if err != nil {
		return nil, err
	}
	prk, err := hkdf.Extract(sha256.New, ikm, salt)
	if err != nil {
		return nil, err
	}
	cek, err := hkdf.Expand(sha256.New, prk, "Content-Encoding: aes128gcm\x00", 16)
	if err != nil {
		return nil, err
	}
	nonce, err := hkdf.Expand(sha256.New, prk, "Content-Encoding: nonce\x00", 12)
	if err != nil {
		return nil, err
	}
	block, err := aes.NewCipher(cek)
	if err != nil {
		return nil, err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return nil, err
	}
	record := make([]byte, 0, len(plaintext)+1)
	record = append(record, plaintext...)
	record = append(record, 0x02) // 单条记录的末尾分隔符
	ciphertext := gcm.Seal(nil, nonce, record, nil)

	body := make([]byte, 0, 16+4+1+len(ephPub)+len(ciphertext))
	body = append(body, salt...)
	var rs [4]byte
	binary.BigEndian.PutUint32(rs[:], webPushRecordSize)
	body = append(body, rs[:]...)
	body = append(body, byte(len(ephPub)))
	body = append(body, ephPub...)
	body = append(body, ciphertext...)
	return body, nil
}

func redactPushEndpoint(endpoint string) string {
	u, err := url.Parse(endpoint)
	if err != nil || u.Host == "" {
		return "invalid-endpoint"
	}
	return u.Scheme + "://" + u.Host
}

// sendWebPush 将一条通知加密后投递到浏览器推送服务。
func (s *Service) sendWebPush(ctx context.Context, sub PushSubscription, n Notification) error {
	uaPub, authSecret, err := validatePushKeys(sub.Keys)
	if err != nil {
		return err
	}
	payload, err := json.Marshal(webPushPayload{
		ID: n.ID, Title: n.Title, Message: n.Message, Level: n.Level,
		Category: n.Category, Event: n.Event, Params: n.Params, Time: n.Time,
	})
	if err != nil {
		return err
	}
	body, err := encryptWebPushPayload(uaPub, authSecret, payload)
	if err != nil {
		return err
	}
	authz, err := s.vapidAuthorization(sub.Endpoint)
	if err != nil {
		return err
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, sub.Endpoint, bytes.NewReader(body))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/octet-stream")
	req.Header.Set("Content-Encoding", "aes128gcm")
	req.Header.Set("TTL", fmt.Sprintf("%d", webPushTTL))
	req.Header.Set("Authorization", authz)
	resp, err := s.client.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode == http.StatusNotFound || resp.StatusCode == http.StatusGone {
		_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 1024))
		return errPushSubscriptionGone
	}
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		detail, _ := io.ReadAll(io.LimitReader(resp.Body, 512))
		return fmt.Errorf("推送服务返回 %d：%s", resp.StatusCode, strings.TrimSpace(string(detail)))
	}
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 1024))
	return nil
}

// deliverPush 异步投递单条浏览器推送；订阅已失效（404/410）时顺手清掉本地记录。
func (s *Service) deliverPush(sub PushSubscription, n Notification) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	err := s.sendWebPush(ctx, sub, n)
	if err == nil {
		return
	}
	if errors.Is(err, errPushSubscriptionGone) {
		_ = s.DeletePushSubscription(sub.Endpoint)
		return
	}
	slog.Warn("通知：浏览器推送投递失败", "endpoint", redactPushEndpoint(sub.Endpoint), "err", err)
}
