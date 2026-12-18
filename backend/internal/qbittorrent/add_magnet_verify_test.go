package qbittorrent

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

// shortenMagnetConfirmPolling 缩短添加后的确认轮询，避免测试等待数秒
func shortenMagnetConfirmPolling(t *testing.T) {
	t.Helper()
	oldInterval, oldAttempts := httpAddPollInterval, httpAddPollAttempts
	httpAddPollInterval, httpAddPollAttempts = time.Millisecond, 3
	t.Cleanup(func() {
		httpAddPollInterval, httpAddPollAttempts = oldInterval, oldAttempts
	})
}

// qBittorrent 5.3 的 torrents/add 是异步入列：HTTP 响应带 added_torrent_ids
// 只代表「已受理」，真正添加失败（路径不可写、参数被拒、异步重复检测等）时
// 种子不会出现在列表里。驱动不能凭响应或磁力里的 infohash 直接报成功。
func TestAddMagnetAcceptedButMissingFromListFails(t *testing.T) {
	shortenMagnetConfirmPolling(t)
	hash := strings.Repeat("ab", 20)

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
	magnet := "magnet:?xt=urn:btih:" + hash + "&dn=ghost"
	id, err := c.AddTorrentByURL(context.Background(), magnet, "/data", false, nil, nil)
	if err == nil {
		t.Fatalf("种子未出现在列表里却返回成功: id=%d", id)
	}
	if !strings.Contains(err.Error(), "未出现在下载器列表") {
		t.Fatalf("错误提示应说明未在列表中确认到种子: %v", err)
	}
}

// 旧版 WebAPI 只回 "Ok." 时同理：磁力链接没真正入列必须报失败
func TestAddMagnetLegacyOkButMissingFromListFails(t *testing.T) {
	shortenMagnetConfirmPolling(t)
	hash := strings.Repeat("cd", 20)

	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasSuffix(r.URL.Path, "/torrents/add") && r.Method == http.MethodPost:
			w.Header().Set("Content-Type", "text/plain")
			_, _ = io.WriteString(w, "Ok.")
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
	magnet := "magnet:?xt=urn:btih:" + hash + "&dn=legacy-ghost"
	if _, err := c.AddTorrentByURL(context.Background(), magnet, "", false, nil, nil); err == nil {
		t.Fatal("旧版回 Ok. 但列表里始终没有该种子，应判定为添加失败")
	}
}

// 异步入列稍后才出现在列表里时仍应成功，并能按 hybrid 的 v1/v2 infohash
// 识别同一颗种子（列表 hash 字段是 v2 TorrentID，磁力只带 v1 BTIH）。
func TestAddMagnetWaitsForAsyncAppearanceAndMatchesHybrid(t *testing.T) {
	shortenMagnetConfirmPolling(t)
	v1 := strings.Repeat("01", 20)
	v2 := strings.Repeat("02", 32)

	var postCount atomic.Int32
	var infoAfterPost atomic.Int32
	record := `[{"hash":"` + v2 + `","infohash_v1":"` + v1 + `","infohash_v2":"` + v2 + `","name":"async-magnet","state":"metaDL"}]`

	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasSuffix(r.URL.Path, "/torrents/add") && r.Method == http.MethodPost:
			postCount.Add(1)
			w.Header().Set("Content-Type", "application/json")
			_, _ = io.WriteString(w, `{"added_torrent_ids":["`+v2+`"],"success_count":1,"pending_count":0,"failure_count":0}`)
		case strings.HasSuffix(r.URL.Path, "/torrents/info"):
			w.Header().Set("Content-Type", "application/json")
			if postCount.Load() == 0 {
				_, _ = io.WriteString(w, `[]`) // 提交前的列表
				return
			}
			if infoAfterPost.Add(1) == 1 {
				_, _ = io.WriteString(w, `[]`) // 刚受理，异步入列还没完成
				return
			}
			_, _ = io.WriteString(w, record)
		default:
			http.NotFound(w, r)
		}
	}))
	defer server.Close()

	c, err := New(server.URL, "", "")
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	magnet := "magnet:?xt=urn:btih:" + v1 + "&dn=async-magnet"
	id, err := c.AddTorrentByURL(context.Background(), magnet, "", false, nil, nil)
	if err != nil {
		t.Fatalf("异步出现在列表中应视为成功: %v", err)
	}
	if want := c.IDFor(v2); id != want || id <= 0 {
		t.Fatalf("返回 ID = %d, 期望按列表 hash(v2) 映射的 %d", id, want)
	}
}

// 列表里已存在同一磁力对应种子时，提前按重复添加拒绝，不能因为 qBittorrent
// 异步重复检测前先回成功而提示添加成功。
func TestAddMagnetDuplicateRejectedBeforePost(t *testing.T) {
	shortenMagnetConfirmPolling(t)
	v1 := strings.Repeat("03", 20)
	v2 := strings.Repeat("04", 32)

	var postCount atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasSuffix(r.URL.Path, "/torrents/add") && r.Method == http.MethodPost:
			postCount.Add(1)
			w.Header().Set("Content-Type", "application/json")
			_, _ = io.WriteString(w, `{"added_torrent_ids":[],"success_count":0,"pending_count":0,"failure_count":0}`)
		case strings.HasSuffix(r.URL.Path, "/torrents/info"):
			w.Header().Set("Content-Type", "application/json")
			_, _ = io.WriteString(w, `[{"hash":"`+v2+`","infohash_v1":"`+v1+`","infohash_v2":"`+v2+`","name":"already-there","state":"metaDL"}]`)
		default:
			http.NotFound(w, r)
		}
	}))
	defer server.Close()

	c, err := New(server.URL, "", "")
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	magnet := "magnet:?xt=urn:btih:" + v1 + "&dn=already-there"
	if _, err := c.AddTorrentByURL(context.Background(), magnet, "", false, nil, nil); err == nil {
		t.Fatal("已存在的种子重复添加应返回错误")
	}
	if postCount.Load() != 0 {
		t.Fatalf("已确认重复的磁力链接不应再发给 qBittorrent，实际 POST %d 次", postCount.Load())
	}
}
