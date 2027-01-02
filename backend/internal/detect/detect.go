// Package detect 探测本机（容器部署时为宿主）上运行的 Transmission / qBittorrent 下载器。
//
// 只探测固定的默认/常见端口，并用协议特征确认类型；不接受调用方传入任意地址，
// 避免接口沦为端口扫描器。探测在浏览器侧无法完成（跨域与安全限制），
// 必须由后端发起。
package detect

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"regexp"
	"strings"
	"sync"
	"time"
)

// 下载器类型，与 driver.Kind 的字符串取值一致
const (
	TypeTransmission = "transmission"
	TypeQBittorrent  = "qbittorrent"
)

// Candidate 一个探测确认的下载器候选
type Candidate struct {
	Type         string `json:"type"`
	URL          string `json:"url"`
	Host         string `json:"host"`
	Port         int    `json:"port"`
	AuthRequired bool   `json:"authRequired"`
	Version      string `json:"version,omitempty"`
}

func portRange(start, end int) []int {
	ports := make([]int, 0, end-start+1)
	for p := start; p <= end; p++ {
		ports = append(ports, p)
	}
	return ports
}

// defaultPorts 各下载器的默认端口与常见备用端口。
// fnOS 的 qBittorrent 应用在 8080 被占用时会顺序扫描到 8180，一并覆盖；
// 全部是本机固定范围，不接受调用方传入任意地址或端口。
var defaultPorts = map[string][]int{
	TypeTransmission: portRange(9091, 9099),
	TypeQBittorrent:  portRange(8080, 8180),
}

// Options 探测参数，零值即默认配置
type Options struct {
	// Hosts 待探测主机，空则用 DefaultHosts()
	Hosts []string
	// Ports 按类型覆盖探测端口，nil 用默认端口表
	Ports map[string][]int
	// Timeout 单个探测请求超时，<=0 时取 500ms
	Timeout time.Duration
	// Client 测试注入的 HTTP 客户端
	Client *http.Client
}

type probeTarget struct {
	kind string
	host string
	port int
}

// DefaultHosts 返回默认探测主机：127.0.0.1；容器内追加 host.docker.internal，
// 以便发现运行在宿主机上的下载器（容器内的 localhost 是容器自己）。
func DefaultHosts() []string {
	hosts := []string{"127.0.0.1"}
	if inContainer() {
		hosts = append(hosts, "host.docker.internal")
	}
	return hosts
}

func inContainer() bool {
	for _, marker := range []string{"/.dockerenv", "/run/.containerenv"} {
		if _, err := os.Stat(marker); err == nil {
			return true
		}
	}
	return false
}

// Probe 并发探测所有候选端点，按确定顺序返回确认命中的下载器
func Probe(ctx context.Context, opts Options) []Candidate {
	hosts := opts.Hosts
	if len(hosts) == 0 {
		hosts = DefaultHosts()
	}
	ports := opts.Ports
	if ports == nil {
		ports = defaultPorts
	}
	timeout := opts.Timeout
	if timeout <= 0 {
		timeout = 500 * time.Millisecond
	}
	client := opts.Client
	if client == nil {
		client = &http.Client{
			Timeout: timeout,
			Transport: &http.Transport{
				// 本机探测绝不能走环境代理：代理会把回环/宿主别名请求转发到别处
				Proxy:             nil,
				DisableKeepAlives: true,
				DialContext: (&net.Dialer{
					Timeout: timeout,
				}).DialContext,
			},
		}
	}

	kinds := []string{TypeTransmission, TypeQBittorrent}
	targets := make([]probeTarget, 0, len(hosts)*4)
	for _, h := range hosts {
		for _, kind := range kinds {
			for _, port := range ports[kind] {
				targets = append(targets, probeTarget{kind: kind, host: h, port: port})
			}
		}
	}

	results := make([]*Candidate, len(targets))
	var wg sync.WaitGroup
	for i, tg := range targets {
		wg.Add(1)
		go func(i int, tg probeTarget) {
			defer wg.Done()
			if ctx.Err() != nil {
				return
			}
			results[i] = probeOne(ctx, client, tg, timeout)
		}(i, tg)
	}
	wg.Wait()

	out := make([]Candidate, 0, len(targets))
	for _, r := range results {
		if r != nil {
			out = append(out, *r)
		}
	}
	return out
}

func probeOne(ctx context.Context, client *http.Client, tg probeTarget, timeout time.Duration) *Candidate {
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	switch tg.kind {
	case TypeTransmission:
		return probeTransmission(ctx, client, tg)
	case TypeQBittorrent:
		return probeQBittorrent(ctx, client, tg)
	}
	return nil
}

// probeTransmission 以 Transmission RPC 的 409 握手头作为强特征；
// 开启认证时返回 401 且 WWW-Authenticate 带 realm="Transmission"。
func probeTransmission(ctx context.Context, client *http.Client, tg probeTarget) *Candidate {
	endpoint := fmt.Sprintf("http://%s:%d/transmission/rpc", tg.host, tg.port)
	cand := &Candidate{Type: TypeTransmission, URL: endpoint, Host: tg.host, Port: tg.port}

	resp, err := doTransmission(ctx, client, endpoint, "")
	if err != nil {
		return nil
	}
	body := readLimited(resp.Body)
	_ = resp.Body.Close()

	switch resp.StatusCode {
	case http.StatusConflict:
		sessionID := resp.Header.Get("X-Transmission-Session-Id")
		if sessionID == "" {
			return nil
		}
		// 握手后重发一次读取版本号（非必需，失败也能确认是 Transmission）
		if resp2, err2 := doTransmission(ctx, client, endpoint, sessionID); err2 == nil {
			body2 := readLimited(resp2.Body)
			_ = resp2.Body.Close()
			if resp2.StatusCode == http.StatusOK {
				if version, ok := transmissionSession(body2); ok {
					cand.Version = version
				}
			}
		}
		return cand
	case http.StatusUnauthorized:
		if strings.Contains(strings.ToLower(resp.Header.Get("WWW-Authenticate")), "transmission") {
			cand.AuthRequired = true
			return cand
		}
	case http.StatusOK:
		if version, ok := transmissionSession(body); ok {
			cand.Version = version
			return cand
		}
	}
	return nil
}

func doTransmission(ctx context.Context, client *http.Client, endpoint, sessionID string) (*http.Response, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, strings.NewReader(`{"method":"session-get"}`))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Content-Type", "application/json")
	if sessionID != "" {
		req.Header.Set("X-Transmission-Session-Id", sessionID)
	}
	return client.Do(req)
}

func transmissionSession(body []byte) (string, bool) {
	var out struct {
		Result    string `json:"result"`
		Arguments struct {
			Version string `json:"version"`
		} `json:"arguments"`
	}
	if json.Unmarshal(body, &out) != nil || out.Result != "success" {
		return "", false
	}
	return strings.TrimSpace(out.Arguments.Version), true
}

var qbVersionRe = regexp.MustCompile(`^v?\d+(\.\d+)+`)

// probeQBittorrent 以 Web API 的版本接口确认类型：
// 免认证返回 200 + 版本号（如 v5.3.2）；开启认证后未登录调用统一返回 403。
// 403 本身不是 qBittorrent 的专属特征（任何 Web 服务都可能返回），需再核对首页特征。
func probeQBittorrent(ctx context.Context, client *http.Client, tg probeTarget) *Candidate {
	base := fmt.Sprintf("http://%s:%d", tg.host, tg.port)
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, base+"/api/v2/app/version", nil)
	if err != nil {
		return nil
	}
	resp, err := client.Do(req)
	if err != nil {
		return nil
	}
	body := readLimited(resp.Body)
	_ = resp.Body.Close()

	switch resp.StatusCode {
	case http.StatusOK:
		version := strings.TrimSpace(string(body))
		if qbVersionRe.MatchString(version) {
			return &Candidate{Type: TypeQBittorrent, URL: base, Host: tg.host, Port: tg.port, Version: version}
		}
	case http.StatusForbidden:
		if looksLikeQBittorrent(ctx, client, base) {
			return &Candidate{Type: TypeQBittorrent, URL: base, Host: tg.host, Port: tg.port, AuthRequired: true}
		}
	}
	return nil
}

// looksLikeQBittorrent 请求首页并确认带有 qBittorrent 页面特征，避免把其他
// 返回 403 的 Web 服务误报成下载器；兼容 VueTorrent 等替换前端。
func looksLikeQBittorrent(ctx context.Context, client *http.Client, base string) bool {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, base+"/", nil)
	if err != nil {
		return false
	}
	resp, err := client.Do(req)
	if err != nil {
		return false
	}
	body := readLimitedN(resp.Body, 64*1024)
	_ = resp.Body.Close()
	if resp.StatusCode < 200 || resp.StatusCode >= 400 {
		return false
	}
	html := strings.ToLower(string(body))
	return strings.Contains(html, "qbittorrent") ||
		strings.Contains(html, "vuetorrent") ||
		strings.Contains(html, "/api/v2/")
}

func readLimited(r io.Reader) []byte {
	b, _ := io.ReadAll(io.LimitReader(r, 4096))
	return b
}

func readLimitedN(r io.Reader, n int64) []byte {
	b, _ := io.ReadAll(io.LimitReader(r, n))
	return b
}
