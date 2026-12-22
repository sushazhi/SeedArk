package rpc

import (
	"errors"
	"net"
	"net/url"
	"strings"
	"testing"
)

// TestIsConnectionErrorClassifiesNetworkFailures 连接/网络层失败必须被识别为断连，
// 业务类错误（如种子不存在、参数无效）不得误判。
func TestIsConnectionErrorClassifiesNetworkFailures(t *testing.T) {
	networkErrs := []error{
		// 原始 dial 错误（下载器不可达时的典型文本）
		errors.New(`Get "http://127.0.0.1:22170/api/v2/torrents/info": dial tcp 127.0.0.1:22170: connect: connection refused`),
		// *url.Error 包裹的传输层错误
		&url.Error{Op: "Get", URL: "http://127.0.0.1:22170/api/v2/torrents/info", Err: errors.New("dial tcp 127.0.0.1:22170: connect: connection refused")},
		// DNS 解析失败
		&net.DNSError{Err: "no such host", Name: "qb.example.com"},
		// 链路中断
		errors.New("connection reset by peer"),
		errors.New("read: unexpected EOF"),
		errors.New("i/o timeout"),
	}
	for _, err := range networkErrs {
		if !IsConnectionError(err) {
			t.Errorf("网络错误应判为断连: %v", err)
		}
	}

	businessErrs := []error{
		errors.New("种子 3 不存在"),
		errors.New("添加成功但未返回 ID"),
		errors.New("无效的队列方向: up"),
		// *url.Error 包裹非网络错误时不应误判为断连
		&url.Error{Op: "Get", URL: "http://127.0.0.1:22170/api/v2/torrents/info", Err: errors.New("invalid scheme")},
	}
	for _, err := range businessErrs {
		if IsConnectionError(err) {
			t.Errorf("业务错误不应判为断连: %v", err)
		}
	}
}

// TestSanitizeClientMsgStillRedactsSecrets 既有脱敏口径不能回归：
// userinfo 与登记的密码仍需抹除。地址/端口/路径的收敛由调用方按连接失败处理，
// 本函数只负责凭据脱敏。
func TestSanitizeClientMsgStillRedactsSecrets(t *testing.T) {
	RegisterSecret("plain-secret")
	msg := SanitizeClientMsg(`Get "http://plain-secret@127.0.0.1:22170/api/v2": dial tcp 127.0.0.1:22170: connect: connection refused`)
	if strings.Contains(msg, "plain-secret") {
		t.Errorf("脱敏后仍泄露密码: %s", msg)
	}
}

// TestSanitizeClientMsgKeepsBusinessText 业务错误原文应保留（仅截断长度）。
func TestSanitizeClientMsgKeepsBusinessText(t *testing.T) {
	got := SanitizeClientMsg("种子 3 不存在（可能已删除）")
	if got != "种子 3 不存在（可能已删除）" {
		t.Errorf("业务错误原文被改动: %q", got)
	}
}
