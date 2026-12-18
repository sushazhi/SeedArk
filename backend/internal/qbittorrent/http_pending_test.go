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

// qBittorrent 5.3 的种子入列是异步的：文件上传接口回了 added_torrent_ids
// 也可能在后台入列失败。面板代下载 HTTP 链接后走文件上传，必须确认种子
// 真的出现在列表里；没出现就报错，不能提示成功。
func TestAddHTTPURLNotAddedReturnsError(t *testing.T) {
	oldInterval, oldAttempts := httpAddPollInterval, httpAddPollAttempts
	httpAddPollInterval, httpAddPollAttempts = time.Millisecond, 3
	defer func() {
		httpAddPollInterval, httpAddPollAttempts = oldInterval, oldAttempts
	}()

	fileSrv := startTorrentFileServer(t)
	hash := infoHashFromTorrent([]byte(e2eTorrentBody))
	if hash == "" {
		t.Fatal("测试种子内容应能解析出 infohash")
	}

	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasSuffix(r.URL.Path, "/torrents/add") && r.Method == http.MethodPost:
			w.Header().Set("Content-Type", "application/json")
			_, _ = io.WriteString(w, `{"added_torrent_ids":["`+hash+`"],"success_count":1,"pending_count":0,"failure_count":0}`)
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
	if _, err := c.AddTorrentByURL(context.Background(), fileSrv.URL+"/ok.torrent", "", false, nil, nil); err == nil {
		t.Fatal("qBittorrent 受理了请求但种子里未出现该种子，应返回错误")
	}
}
