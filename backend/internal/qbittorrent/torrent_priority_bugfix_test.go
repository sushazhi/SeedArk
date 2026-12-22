package qbittorrent

import (
	"context"
	"net/http"
	"net/http/httptest"
	"strconv"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/driver"
)

// filePrioRecorder 记录 filePrio 请求的假下载器，供断言文件优先级编码。
type filePrioRecorder struct {
	server   *httptest.Server
	priority int64
	fileIDs  []int64
	hit      bool
}

func newFilePrioRecorder(t *testing.T) *filePrioRecorder {
	t.Helper()
	r := &filePrioRecorder{}
	r.server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		if req.URL.Path != "/api/v2/torrents/filePrio" {
			http.NotFound(w, req)
			return
		}
		_ = req.ParseForm()
		r.hit = true
		r.priority, _ = strconv.ParseInt(req.FormValue("priority"), 10, 64)
		for _, id := range req.Form["id"] {
			if v, err := strconv.ParseInt(id, 10, 64); err == nil {
				r.fileIDs = append(r.fileIDs, v)
			}
		}
		_, _ = w.Write([]byte("Ok."))
	}))
	t.Cleanup(r.server.Close)
	return r
}

// TestFilePriorityHighEncodesTo6 回归 #7：
// 面板「高优先级」必须下发 qB 编码 6（与 mapFilePriority 回读对齐：6/7 判为高），
// 原先错写成 2，经一轮往返会被读成低优先级(-1)。
func TestFilePriorityHighEncodesTo6(t *testing.T) {
	const hash = "0123456789abcdef0123456789abcdef01234567"
	rec := newFilePrioRecorder(t)
	c, err := New(rec.server.URL, "", "")
	if err != nil {
		t.Fatalf("创建客户端失败: %v", err)
	}
	c.syncIDs([]string{hash})
	id := c.IDFor(hash)

	err = c.SetTorrent(context.Background(), []int64{id}, driver.TorrentPatch{
		PriorityHigh: []int64{0},
	})
	if err != nil {
		t.Fatalf("SetTorrent 失败: %v", err)
	}
	if !rec.hit {
		t.Fatal("未捕获到 filePrio 写请求")
	}
	if rec.priority != 6 {
		t.Errorf("高优先级编码 = %d，期望 6（而非 2）", rec.priority)
	}
	if len(rec.fileIDs) != 1 || rec.fileIDs[0] != 0 {
		t.Errorf("文件索引 = %v，期望 [0]", rec.fileIDs)
	}
	// 回读口径：6 必须被判为高优先级，与写入编码闭环
	if got := mapFilePriority(rec.priority); got != 1 {
		t.Errorf("mapFilePriority(%d) = %d，期望 1（高）", rec.priority, got)
	}
}
