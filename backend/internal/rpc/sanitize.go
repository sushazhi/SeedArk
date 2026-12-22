package rpc

import (
	"errors"
	"net"
	"net/url"
	"regexp"
	"sort"
	"strings"
	"sync"
)

// userinfoRe 匹配带凭据的 URL userinfo（形如 http://user:pass@host）。
var userinfoRe = regexp.MustCompile(`(?i)(https?://)[^\s/"?#]*@`)

// minSecretLen 过短的敏感值全局替换会误伤正常文本（如 1~2 字符密码），不做登记
const minSecretLen = 3

// 运行时登记的敏感值（密码等）。底层错误文本未必以 URL 形式带出密码
// （如拼进了自定义错误、请求体摘要等），只有按值精确替换才能兜底。
var (
	secretMu     sync.RWMutex
	knownSecrets []string // 按长度降序，避免长密码被短密码先替换掉一部分
)

// RegisterSecret 登记需要在错误文本中抹除的敏感值（密码）。
// 由后端构造入口调用；空值、过短值忽略，重复值不重复登记。
func RegisterSecret(values ...string) {
	secretMu.Lock()
	defer secretMu.Unlock()
	for _, v := range values {
		if len(v) < minSecretLen || v == "***" {
			continue
		}
		dup := false
		for _, s := range knownSecrets {
			if s == v {
				dup = true
				break
			}
		}
		if dup {
			continue
		}
		knownSecrets = append(knownSecrets, v)
	}
	sort.Slice(knownSecrets, func(i, j int) bool { return len(knownSecrets[i]) > len(knownSecrets[j]) })
}

// SanitizeClientMsg 收敛回传给客户端的错误文本。
// RPC 客户端用 URL userinfo 承载认证，底层 *url.Error 会把完整 URL 打进错误字符串，
// 而 REST/MCP 各接口习惯把 err.Error() 原样回传——不抹掉就等于把下载器密码发给调用方。
func SanitizeClientMsg(msg string) string {
	// 先按登记值替换：密码可能以非 URL 形式出现在错误文本里；
	// 再按 URL userinfo 模式兜底（覆盖单次探测等未登记场景）。
	secretMu.RLock()
	for _, s := range knownSecrets {
		msg = strings.ReplaceAll(msg, s, "***")
	}
	secretMu.RUnlock()
	msg = userinfoRe.ReplaceAllString(msg, "$1***@")
	if r := []rune(msg); len(r) > 512 {
		msg = string(r[:512]) + "…"
	}
	return msg
}

// connErrorKeywords 连接/网络层错误的常见措辞（小写匹配）。
// 驱动或第三方库未把错误包装成标准库 net.OpError 等类型时，按文本兜底识别。
var connErrorKeywords = []string{
	"dial tcp",
	"connection refused",
	"connection reset",
	"connection closed",
	"broken pipe",
	"no such host",
	"no route to host",
	"network is unreachable",
	"host is down",
	"unexpected eof",
	"i/o timeout",
	"deadline exceeded",
	"server is not responding",
	"server is unreachable",
}

// IsConnectionError 判断错误是否属于下载器连接/网络层失败（连接被拒绝、主机不可达、
// DNS 解析失败、链路中断、超时等）。这类错误的原始文本可能携带下载器内部地址、
// 端口、API 路径与 dial 细节，不应原样回传给客户端。
func IsConnectionError(err error) bool {
	if err == nil {
		return false
	}
	var opErr *net.OpError
	if errors.As(err, &opErr) {
		return true
	}
	var dnsErr *net.DNSError
	if errors.As(err, &dnsErr) {
		return true
	}
	var urlErr *url.Error
	if errors.As(err, &urlErr) {
		// http.Client.Do 返回的 *url.Error 内层即传输层错误；内层若为可识别的网络
		// 错误已由上面的 As 命中，这里再按文本兜底，避免把非网络错误一并判成断连。
		msg := strings.ToLower(urlErr.Error())
		for _, kw := range connErrorKeywords {
			if strings.Contains(msg, kw) {
				return true
			}
		}
		return false
	}
	msg := strings.ToLower(err.Error())
	for _, kw := range connErrorKeywords {
		if strings.Contains(msg, kw) {
			return true
		}
	}
	return false
}
