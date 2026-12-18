package rpc

import (
	"bytes"
	"context"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"

	"github.com/sushazhi/seedark/backend/internal/platform"
)

// maxFetchedTorrentSize 代为下载 .torrent 时的体积上限（与上传种子文件一致）
const maxFetchedTorrentSize = platform.MaxTorrentFileSize

// isHTTPTorrentLink 是否为 http(s) 链接（磁力链接不走网络下载）
func isHTTPTorrentLink(link string) bool {
	u, err := url.Parse(strings.TrimSpace(link))
	if err != nil {
		return false
	}
	scheme := strings.ToLower(u.Scheme)
	return (scheme == "http" || scheme == "https") && u.Host != ""
}

// isFetchURLFailure 判断 Transmission 的错误是否是「下载器无法拉取种子链接」。
// 例如 "Couldn't fetch torrent: No Response (0)"：常见的代理、DNS、TLS 或对端
// 屏蔽下载器 UA 导致 Transmission 自己连接失败，此时可由面板代为下载后再添加。
func isFetchURLFailure(err error) bool {
	if err == nil {
		return false
	}
	msg := strings.ToLower(err.Error())
	return strings.Contains(msg, "couldn't fetch torrent") || strings.Contains(msg, "couldn’t fetch torrent")
}

// fetchHTTPTorrent 由 SeedArk 代为下载 http(s) 种子链接，返回 .torrent 内容。
// 复用面板的 HTTP 客户端（支持环境变量代理与 TLS 下限），并校验响应确为 bencode 字典。
func (c *Client) fetchHTTPTorrent(ctx context.Context, link string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 30*time.Second)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, strings.TrimSpace(link), nil)
	if err != nil {
		return nil, fmt.Errorf("种子链接无效: %w", err)
	}
	req.Header.Set("User-Agent", "Mozilla/5.0 (compatible; SeedArk)")
	req.Header.Set("Accept", "application/x-bittorrent, */*")
	resp, err := c.httpClient.Do(req)
	if err != nil {
		return nil, fmt.Errorf("请求种子链接失败: %w", err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(io.LimitReader(resp.Body, maxFetchedTorrentSize+1))
	if err != nil {
		return nil, fmt.Errorf("读取种子内容失败: %w", err)
	}
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return nil, fmt.Errorf("种子链接返回 HTTP %d", resp.StatusCode)
	}
	if len(body) == 0 {
		return nil, fmt.Errorf("种子链接返回空内容")
	}
	if len(body) > maxFetchedTorrentSize {
		return nil, fmt.Errorf("种子文件过大（上限 %dMB）", maxFetchedTorrentSize>>20)
	}
	// .torrent 是 bencode 字典，合法文件以 'd' 开头；HTML 错误页等直接拒绝
	if trimmed := bytes.TrimSpace(bytes.TrimPrefix(body, []byte("\xef\xbb\xbf"))); len(trimmed) == 0 || trimmed[0] != 'd' {
		return nil, fmt.Errorf("种子链接返回的内容不是有效的 .torrent 文件")
	}
	return body, nil
}