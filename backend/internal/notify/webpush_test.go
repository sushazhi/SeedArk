package notify

import (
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
	"io"
	"math/big"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

type testPushTarget struct {
	priv *ecdh.PrivateKey
	pub  []byte
	auth []byte
}

func newTestPushTarget(t *testing.T) testPushTarget {
	t.Helper()
	priv, err := ecdh.P256().GenerateKey(rand.Reader)
	if err != nil {
		t.Fatalf("generate key: %v", err)
	}
	auth := make([]byte, 16)
	if _, err := rand.Read(auth); err != nil {
		t.Fatalf("auth: %v", err)
	}
	return testPushTarget{priv: priv, pub: priv.PublicKey().Bytes(), auth: auth}
}

func (p testPushTarget) keys() PushKeys {
	enc := base64.RawURLEncoding
	return PushKeys{P256dh: enc.EncodeToString(p.pub), Auth: enc.EncodeToString(p.auth)}
}

// decryptWebPushRecord 以浏览器侧私钥解密单条 aes128gcm 记录（RFC 8291）。
func decryptWebPushRecord(t *testing.T, target testPushTarget, body []byte) []byte {
	t.Helper()
	if len(body) < 16+4+1+65+16 {
		t.Fatalf("encrypted body too short: %d", len(body))
	}
	salt := body[:16]
	rs := binary.BigEndian.Uint32(body[16:20])
	if rs != webPushRecordSize {
		t.Fatalf("record size = %d, want %d", rs, webPushRecordSize)
	}
	idLen := int(body[20])
	if idLen != 65 {
		t.Fatalf("key id length = %d, want 65", idLen)
	}
	ephPub := body[21 : 21+idLen]
	ciphertext := body[21+idLen:]

	ephKey, err := ecdh.P256().NewPublicKey(ephPub)
	if err != nil {
		t.Fatalf("parse ephemeral key: %v", err)
	}
	shared, err := target.priv.ECDH(ephKey)
	if err != nil {
		t.Fatalf("ecdh: %v", err)
	}
	prkKey, err := hkdf.Extract(sha256.New, shared, target.auth)
	if err != nil {
		t.Fatalf("extract prk_key: %v", err)
	}
	keyInfo := "WebPush: info\x00" + string(target.pub) + string(ephPub)
	ikm, err := hkdf.Expand(sha256.New, prkKey, keyInfo, 32)
	if err != nil {
		t.Fatalf("expand ikm: %v", err)
	}
	prk, err := hkdf.Extract(sha256.New, ikm, salt)
	if err != nil {
		t.Fatalf("extract prk: %v", err)
	}
	cek, err := hkdf.Expand(sha256.New, prk, "Content-Encoding: aes128gcm\x00", 16)
	if err != nil {
		t.Fatalf("expand cek: %v", err)
	}
	nonce, err := hkdf.Expand(sha256.New, prk, "Content-Encoding: nonce\x00", 12)
	if err != nil {
		t.Fatalf("expand nonce: %v", err)
	}
	block, err := aes.NewCipher(cek)
	if err != nil {
		t.Fatalf("aes: %v", err)
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		t.Fatalf("gcm: %v", err)
	}
	record, err := gcm.Open(nil, nonce, ciphertext, nil)
	if err != nil {
		t.Fatalf("decrypt: %v", err)
	}
	if len(record) == 0 || record[len(record)-1] != 0x02 {
		t.Fatalf("missing last-record delimiter")
	}
	return record[:len(record)-1]
}

func TestWebPushEncryptionRoundTrip(t *testing.T) {
	target := newTestPushTarget(t)
	plaintext := []byte(`{"id":"n1","title":"下载完成","message":"「测试」已下载完成"}`)
	body, err := encryptWebPushPayload(target.pub, target.auth, plaintext)
	if err != nil {
		t.Fatalf("encrypt: %v", err)
	}
	got := decryptWebPushRecord(t, target, body)
	if string(got) != string(plaintext) {
		t.Fatalf("roundtrip mismatch: got %q", got)
	}
	if _, err := encryptWebPushPayload(target.pub, target.auth, make([]byte, webPushMaxPayload+1)); err == nil {
		t.Fatal("oversized payload should fail")
	}
}

// TestWebPushEncryptionRFC8291Vector 用 RFC 8291 第 5 节 / 附录 A 的官方测试向量
// 校验加密结果逐字节一致，确保真实浏览器能够解密。
func TestWebPushEncryptionRFC8291Vector(t *testing.T) {
	enc := base64.RawURLEncoding
	mustDecode := func(s string) []byte {
		t.Helper()
		out, err := enc.DecodeString(strings.ReplaceAll(s, "\n", ""))
		if err != nil {
			t.Fatalf("decode vector %q: %v", s, err)
		}
		return out
	}
	uaPublic := mustDecode("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4")
	authSecret := mustDecode("BTBZMqHH6r4Tts7J_aSIgg")
	salt := mustDecode("DGv6ra1nlYgDCS1FRnbzlw")
	ephPrivBytes := mustDecode("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw")
	ephPriv, err := ecdh.P256().NewPrivateKey(ephPrivBytes)
	if err != nil {
		t.Fatalf("parse ephemeral key: %v", err)
	}
	want := mustDecode(
		"DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27ml" +
			"mlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPT" +
			"pK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN",
	)
	got, err := encryptWebPushPayloadWith(
		uaPublic, authSecret, []byte("When I grow up, I want to be a watermelon"), salt, ephPriv,
	)
	if err != nil {
		t.Fatalf("encrypt with vector: %v", err)
	}
	if string(got) != string(want) {
		t.Fatalf("ciphertext mismatch with RFC 8291 vector:\ngot  %x\nwant %x", got, want)
	}
}

func TestVAPIDAuthorization(t *testing.T) {
	svc, _ := New("")
	header, err := svc.vapidAuthorization("https://fcm.googleapis.com/fcm/send/abc")
	if err != nil {
		t.Fatalf("vapidAuthorization: %v", err)
	}
	if !strings.HasPrefix(header, "vapid t=") || !strings.Contains(header, ", k=") {
		t.Fatalf("unexpected header format: %s", header)
	}
	parts := strings.SplitN(strings.TrimPrefix(header, "vapid t="), ", k=", 2)
	if len(parts) != 2 {
		t.Fatalf("cannot split header: %s", header)
	}
	token, keyB64 := parts[0], parts[1]
	segs := strings.Split(token, ".")
	if len(segs) != 3 {
		t.Fatalf("jwt segments = %d", len(segs))
	}
	enc := base64.RawURLEncoding
	claimsRaw, err := enc.DecodeString(segs[1])
	if err != nil {
		t.Fatalf("decode claims: %v", err)
	}
	var claims map[string]any
	if err := json.Unmarshal(claimsRaw, &claims); err != nil {
		t.Fatalf("claims json: %v", err)
	}
	if claims["aud"] != "https://fcm.googleapis.com" {
		t.Fatalf("aud = %v", claims["aud"])
	}
	if sub, _ := claims["sub"].(string); !strings.HasPrefix(sub, "mailto:") {
		t.Fatalf("sub = %v", claims["sub"])
	}
	exp, _ := claims["exp"].(float64)
	if exp <= float64(time.Now().Unix()) {
		t.Fatalf("token already expired: %v", claims["exp"])
	}

	pub, err := enc.DecodeString(keyB64)
	if err != nil || len(pub) != 65 {
		t.Fatalf("invalid public key in header: %v len=%d", err, len(pub))
	}
	sig, err := enc.DecodeString(segs[2])
	if err != nil || len(sig) != 64 {
		t.Fatalf("invalid signature: %v len=%d", err, len(sig))
	}
	pubKey := &ecdsa.PublicKey{
		Curve: elliptic.P256(),
		X:     new(big.Int).SetBytes(pub[1:33]),
		Y:     new(big.Int).SetBytes(pub[33:65]),
	}
	digest := sha256.Sum256([]byte(segs[0] + "." + segs[1]))
	r := new(big.Int).SetBytes(sig[:32])
	s := new(big.Int).SetBytes(sig[32:])
	if !ecdsa.Verify(pubKey, digest[:], r, s) {
		t.Fatal("VAPID JWT signature verification failed")
	}
}

func TestWebPushSubscribeValidation(t *testing.T) {
	svc, _ := New("")
	if pub := svc.WebPushPublicKey(); pub == "" {
		t.Fatal("VAPID public key should be generated")
	}
	raw, err := base64.RawURLEncoding.DecodeString(svc.WebPushPublicKey())
	if err != nil || len(raw) != 65 || raw[0] != 0x04 {
		t.Fatalf("unexpected public key: %v len=%d", err, len(raw))
	}
	target := newTestPushTarget(t)
	valid := PushSubscription{Endpoint: "https://push.example.com/send/1", Keys: target.keys()}
	if err := svc.SavePushSubscription(valid); err != nil {
		t.Fatalf("valid subscription rejected: %v", err)
	}
	if svc.pushSubscriptionCount() != 1 {
		t.Fatalf("count = %d", svc.pushSubscriptionCount())
	}

	cases := []PushSubscription{
		{Endpoint: "http://push.example.com/send/1", Keys: target.keys()}, // 非回环 http 不安全
		{Endpoint: "ftp://push.example.com/send/1", Keys: target.keys()},
		{Endpoint: "https://push.example.com/send/2", Keys: PushKeys{P256dh: "bad", Auth: target.keys().Auth}},
		{Endpoint: "https://push.example.com/send/3", Keys: PushKeys{P256dh: target.keys().P256dh, Auth: "bad"}},
		{Endpoint: "https://push.example.com/send/4", Keys: target.keys(), MinLevel: "debug"},
	}
	for i, c := range cases {
		if err := svc.SavePushSubscription(c); err == nil {
			t.Fatalf("case %d should be rejected", i)
		}
	}

	// 同 endpoint 更新只改级别，不重复累积
	valid.MinLevel = "warning"
	if err := svc.SavePushSubscription(valid); err != nil {
		t.Fatalf("update failed: %v", err)
	}
	if svc.pushSubscriptionCount() != 1 {
		t.Fatalf("duplicate subscription should update in place, count=%d", svc.pushSubscriptionCount())
	}
	if err := svc.DeletePushSubscription(valid.Endpoint); err != nil {
		t.Fatalf("delete failed: %v", err)
	}
	if svc.pushSubscriptionCount() != 0 {
		t.Fatalf("expected subscription removed")
	}
	if err := svc.DeletePushSubscription(valid.Endpoint); err != nil {
		t.Fatalf("idempotent delete should succeed: %v", err)
	}
}

func TestWebPushStatePersistence(t *testing.T) {
	dir := t.TempDir()
	svc, err := New(dir)
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	pub1 := svc.WebPushPublicKey()
	target := newTestPushTarget(t)
	if err := svc.SavePushSubscription(PushSubscription{
		Endpoint: "https://push.example.com/send/persist",
		Keys:     target.keys(),
		MinLevel: "error",
	}); err != nil {
		t.Fatalf("save: %v", err)
	}

	reloaded, err := New(dir)
	if err != nil {
		t.Fatalf("reload: %v", err)
	}
	if reloaded.WebPushPublicKey() != pub1 {
		t.Fatal("VAPID key should persist across restarts")
	}
	if reloaded.pushSubscriptionCount() != 1 {
		t.Fatalf("subscriptions should persist, count=%d", reloaded.pushSubscriptionCount())
	}
	targets := reloaded.pushTargets(Notification{Level: LevelWarning})
	if len(targets) != 0 {
		t.Fatalf("warning notification should be filtered by error minLevel: %+v", targets)
	}
	targets = reloaded.pushTargets(Notification{Level: LevelError})
	if len(targets) != 1 || targets[0].MinLevel != "error" {
		t.Fatalf("error notification should match: %+v", targets)
	}
}

func TestWebPushDeliverAndPrune(t *testing.T) {
	var mu sync.Mutex
	var captured []struct {
		header http.Header
		body   []byte
	}
	received := make(chan struct{}, 8)
	var gone atomic.Bool
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		mu.Lock()
		captured = append(captured, struct {
			header http.Header
			body   []byte
		}{header: r.Header.Clone(), body: body})
		mu.Unlock()
		if gone.Load() {
			w.WriteHeader(http.StatusGone)
		} else {
			w.WriteHeader(http.StatusCreated)
		}
		select {
		case received <- struct{}{}:
		default:
		}
	}))
	defer srv.Close()

	svc, _ := New(t.TempDir())
	target := newTestPushTarget(t)
	endpoint := "http://" + srv.Listener.Addr().String() + "/push/sub-1"
	if err := svc.SavePushSubscription(PushSubscription{
		Endpoint: endpoint,
		Keys:     target.keys(),
		MinLevel: "warning",
	}); err != nil {
		t.Fatalf("save subscription: %v", err)
	}

	// 级别不足的通知不投递
	svc.Add(Notification{Level: LevelInfo, Category: CategorySystem, Title: "info", Message: "info"})
	select {
	case <-received:
		t.Fatal("info notification should not be pushed when minLevel=warning")
	case <-time.After(150 * time.Millisecond):
	}

	// 达到级别的通知会异步加密投递
	svc.Add(Notification{Level: LevelWarning, Category: CategoryTorrent, Event: "torrent.error", Title: "任务出错", Message: "出错了", Params: map[string]string{"name": "demo"}})
	select {
	case <-received:
	case <-time.After(2 * time.Second):
		t.Fatal("expected push delivery")
	}
	mu.Lock()
	if len(captured) != 1 {
		mu.Unlock()
		t.Fatalf("captured %d requests, want 1", len(captured))
	}
	req := captured[0]
	mu.Unlock()

	if req.header.Get("Content-Encoding") != "aes128gcm" {
		t.Fatalf("Content-Encoding = %q", req.header.Get("Content-Encoding"))
	}
	if req.header.Get("TTL") == "" {
		t.Fatal("missing TTL header")
	}
	if authz := req.header.Get("Authorization"); !strings.HasPrefix(authz, "vapid t=") {
		t.Fatalf("missing VAPID Authorization: %q", authz)
	}
	plain := decryptWebPushRecord(t, target, req.body)
	var payload webPushPayload
	if err := json.Unmarshal(plain, &payload); err != nil {
		t.Fatalf("payload json: %v (%q)", err, plain)
	}
	if payload.Title != "任务出错" || payload.Message != "出错了" || payload.Level != LevelWarning ||
		payload.Event != "torrent.error" || payload.Params["name"] != "demo" {
		t.Fatalf("unexpected payload: %+v", payload)
	}

	// 推送服务返回 410：自动清理失效订阅
	gone.Store(true)
	svc.Add(Notification{Level: LevelError, Category: CategorySystem, Title: "error", Message: "gone"})
	deadline := time.Now().Add(2 * time.Second)
	for svc.pushSubscriptionCount() != 0 && time.Now().Before(deadline) {
		time.Sleep(20 * time.Millisecond)
	}
	if svc.pushSubscriptionCount() != 0 {
		t.Fatal("410 Gone subscription should be removed")
	}
}

func TestOnAddHook(t *testing.T) {
	svc, _ := New("")
	var got []Notification
	svc.SetOnAdd(func(n Notification) { got = append(got, n) })
	svc.Add(Notification{Title: "hook", Message: "m"})
	if len(got) != 1 || got[0].Title != "hook" {
		t.Fatalf("onAdd hook not fired correctly: %+v", got)
	}
}
