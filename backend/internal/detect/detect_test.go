package detect

import (
	"context"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strconv"
	"testing"
	"time"
)

func portOf(t *testing.T, ts *httptest.Server) int {
	t.Helper()
	u, err := url.Parse(ts.URL)
	if err != nil {
		t.Fatalf("解析测试服务地址失败: %v", err)
	}
	port, err := strconv.Atoi(u.Port())
	if err != nil {
		t.Fatalf("解析端口失败: %v", err)
	}
	return port
}

func TestProbeIdentifiesDownloadersByProtocol(t *testing.T) {
	sessionID := "test-session-id"

	// Transmission：首次请求返回 409 + 握手头，带握手头重发返回 session-get 结果
	trPublic := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/transmission/rpc" {
			http.NotFound(w, r)
			return
		}
		if r.Header.Get("X-Transmission-Session-Id") != sessionID {
			w.Header().Set("X-Transmission-Session-Id", sessionID)
			w.WriteHeader(http.StatusConflict)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write([]byte(`{"result":"success","arguments":{"version":"4.0.6"}}`))
	}))
	defer trPublic.Close()

	// Transmission：开启认证，返回 401 + realm="Transmission"
	trAuth := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/transmission/rpc" {
			http.NotFound(w, r)
			return
		}
		w.Header().Set("WWW-Authenticate", `Basic realm="Transmission"`)
		w.WriteHeader(http.StatusUnauthorized)
	}))
	defer trAuth.Close()

	// qBittorrent：本机免认证，版本接口直接返回版本号
	qbPublic := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/api/v2/app/version" {
			http.NotFound(w, r)
			return
		}
		_, _ = w.Write([]byte("v5.3.2"))
	}))
	defer qbPublic.Close()

	// qBittorrent：开启认证，未登录调用返回 403，首页带 qBittorrent 特征
	qbAuth := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/api/v2/app/version":
			http.Error(w, "Forbidden", http.StatusForbidden)
		case "/":
			w.Header().Set("Content-Type", "text/html")
			_, _ = w.Write([]byte("<html><head><title>qBittorrent</title></head><body></body></html>"))
		default:
			http.NotFound(w, r)
		}
	}))
	defer qbAuth.Close()

	// 普通 Web 服务：端口上开着但不是下载器，不能误报
	other := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "text/html")
		_, _ = w.Write([]byte("<html>hello</html>"))
	}))
	defer other.Close()

	// 同样返回 403 的普通 Web 服务：403 不是 qBittorrent 专属特征，首页无特征时不能误报
	other403 := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/api/v2/app/version" {
			http.Error(w, "Forbidden", http.StatusForbidden)
			return
		}
		w.Header().Set("Content-Type", "text/html")
		_, _ = w.Write([]byte("<html><head><title>Admin</title></head><body>forbidden</body></html>"))
	}))
	defer other403.Close()

	got := Probe(context.Background(), Options{
		Hosts: []string{"127.0.0.1"},
		Ports: map[string][]int{
			TypeTransmission: {portOf(t, trPublic), portOf(t, trAuth)},
			TypeQBittorrent:  {portOf(t, qbPublic), portOf(t, qbAuth), portOf(t, other), portOf(t, other403)},
		},
		Timeout: time.Second,
	})

	if len(got) != 4 {
		t.Fatalf("应探测到 4 个下载器，实际 %d: %+v", len(got), got)
	}
	// 返回顺序按 类型 → 端口 确定
	tr1, tr2, qb1, qb2 := got[0], got[1], got[2], got[3]
	if tr1.Type != TypeTransmission || tr1.Port != portOf(t, trPublic) || tr1.AuthRequired || tr1.Version != "4.0.6" {
		t.Fatalf("免认证 Transmission 识别错误: %+v", tr1)
	}
	if tr1.URL != "http://127.0.0.1:"+strconv.Itoa(tr1.Port)+"/transmission/rpc" {
		t.Fatalf("Transmission 候选地址错误: %q", tr1.URL)
	}
	if tr2.Type != TypeTransmission || tr2.Port != portOf(t, trAuth) || !tr2.AuthRequired {
		t.Fatalf("需认证 Transmission 识别错误: %+v", tr2)
	}
	if qb1.Type != TypeQBittorrent || qb1.Port != portOf(t, qbPublic) || qb1.AuthRequired || qb1.Version != "v5.3.2" {
		t.Fatalf("免认证 qBittorrent 识别错误: %+v", qb1)
	}
	if qb1.URL != "http://127.0.0.1:"+strconv.Itoa(qb1.Port) {
		t.Fatalf("qBittorrent 候选地址应为 WebUI 根地址: %q", qb1.URL)
	}
	if qb2.Type != TypeQBittorrent || qb2.Port != portOf(t, qbAuth) || !qb2.AuthRequired {
		t.Fatalf("需认证 qBittorrent 识别错误: %+v", qb2)
	}
}

func TestProbeIgnoresClosedPorts(t *testing.T) {
	// 取一个刚关闭的服务端口，确保连接失败不会产生候选
	ts := httptest.NewServer(http.HandlerFunc(func(http.ResponseWriter, *http.Request) {}))
	port := portOf(t, ts)
	ts.Close()

	got := Probe(context.Background(), Options{
		Hosts: []string{"127.0.0.1"},
		Ports: map[string][]int{
			TypeTransmission: {port},
			TypeQBittorrent:  {port},
		},
		Timeout: 300 * time.Millisecond,
	})
	if len(got) != 0 {
		t.Fatalf("端口关闭时不应有候选，实际: %+v", got)
	}
}
