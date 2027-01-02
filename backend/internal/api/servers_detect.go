package api

import (
	"context"
	"net"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/detect"
	"github.com/sushazhi/seedark/backend/internal/driver"
	"github.com/sushazhi/seedark/backend/internal/state"
)

// localDetectTimeout 一次探测请求的总超时：各候选端点并发探测，
// 单个请求超时 500ms，这里留出连接建立与调度余量。
const localDetectTimeout = 1500 * time.Millisecond

// detectServers 探测本机运行的 Transmission / qBittorrent，返回尚未配置的候选。
// 由后端发起探测：浏览器无法越过跨域与安全限制扫描本机端口。
func (h *Handler) detectServers(c *gin.Context) {
	ctx, cancel := context.WithTimeout(c.Request.Context(), localDetectTimeout)
	defer cancel()

	candidates := h.probeLocalDownloaders(ctx)
	servers := h.state.Get().Servers
	out := make([]detect.Candidate, 0, len(candidates))
	for _, cand := range candidates {
		if endpointConfigured(servers, cand) {
			continue
		}
		out = append(out, cand)
	}
	respond(c, gin.H{"candidates": out})
}

// probeLocalDownloaders 抽出成方法便于测试注入固定候选；未注入时执行真实探测
func (h *Handler) probeLocalDownloaders(ctx context.Context) []detect.Candidate {
	if h.localProbe != nil {
		return h.localProbe(ctx)
	}
	return detect.Probe(ctx, detect.Options{})
}

// endpointConfigured 候选是否已在服务器列表中配置过（按类型 + 主机 + 端口，
// 忽略路径与 localhost/127.0.0.1 这类回环写法差异）。已禁用或地址为空的条目
// 同样算已配置，避免把用户已经录入过的服务器当成新发现重复提醒。
func endpointConfigured(servers []state.Server, cand detect.Candidate) bool {
	for _, s := range servers {
		if driver.NormalizeKind(s.Type).String() != cand.Type {
			continue
		}
		host, port, ok := parseHostPort(s.URL)
		if !ok {
			continue
		}
		if host == normalizeHost(cand.Host) && port == cand.Port {
			return true
		}
	}
	return false
}

// parseHostPort 从服务器地址中解析规范化主机与端口。
// 兼容省略协议的写法（如 127.0.0.1:9091）与省略端口的默认值。
func parseHostPort(raw string) (host string, port int, ok bool) {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return "", 0, false
	}
	if !strings.Contains(raw, "://") {
		raw = "http://" + raw
	}
	u, err := url.Parse(raw)
	if err != nil {
		return "", 0, false
	}
	h := u.Hostname()
	if h == "" {
		return "", 0, false
	}
	if p := u.Port(); p != "" {
		n, err := strconv.Atoi(p)
		if err != nil {
			return "", 0, false
		}
		port = n
	} else if strings.EqualFold(u.Scheme, "https") || strings.EqualFold(u.Scheme, "wss") {
		port = 443
	} else {
		port = 80
	}
	return normalizeHost(h), port, true
}

// normalizeHost 把等价的回环写法归一，避免配置 localhost 后仍把 127.0.0.1 当成新候选。
// host.docker.internal 等宿主别名不并入回环：容器内它们指向宿主机，与容器自身 localhost 不同。
func normalizeHost(host string) string {
	h := strings.ToLower(strings.Trim(strings.TrimSpace(host), "[]"))
	switch h {
	case "localhost", "127.0.0.1", "::1":
		return "loopback"
	}
	if ip := net.ParseIP(h); ip != nil && ip.IsLoopback() {
		return "loopback"
	}
	return h
}
