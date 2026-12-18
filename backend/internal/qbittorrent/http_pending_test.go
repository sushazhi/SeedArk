package qbittorrent

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

// qBittorrent 接受 HTTP 种子链接后，种子可能超过轮询窗口才出现在列表里。
// 此时驱动应返回 (0, nil) 表示「已提交待确认」，不能误报失败诱发用户重试重复添加。
func TestAddHTTPURLPendingAfterPollWindowReturnsPendingNotError(t *testing.T) {
	oldInterval, oldAttempts := httpAddPollInterval, httpAddPollAttempts
	httpAddPollInterval, httpAddPollAttempts = time.Millisecond, 3
	defer func() { httpAddPollInterval, httpAddPollAttempts = oldInterval, oldAttempts }()

	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasSuffix(r.URL.Path, "/torrents/add") && r.Method == http.MethodPost:
			w.Header().Set("Content-Type", "application/json")
			_, _ = io.WriteString(w, `{"added_torrent_ids":[],"success_count":0,"pending_count":1,"failure_count":0}`)
		case strings.HasSuffix(r.URL.Path, "/torrents/info"):
			w.Header().Set("Content-Type", "application/json")
			_, _ = io.WriteString(w, `[]`)
		default:
			http.NotFound(w, r)
		}
	}))
	defer server.Close()

	c, err := New(server.URL, "", "")
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	id, err := c.AddTorrentByURL(context.Background(), "https://example.com/slow.torrent", "", false, nil, nil)
	if err != nil {
		t.Fatalf("已接受但暂未出现在列表的 HTTP 链接不应报错: %v", err)
	}
	if id != 0 {
		t.Fatalf("未确认 ID 时应返回 0，实际 %d", id)
	}
}
