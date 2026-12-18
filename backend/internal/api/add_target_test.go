package api

import (
	"bytes"
	"context"
	"encoding/json"
	"mime/multipart"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/rpc"
)

// newAddTargetFixture 复用双服务器夹具（0 号活动、1 号聚合成员），并注册添加种子路由。
func newAddTargetFixture(t *testing.T) *memberFixture {
	t.Helper()
	f := newMemberFixture(t)
	f.handler.hub = &Hub{bump: make(chan struct{}, 1)}
	f.engine.POST("/api/torrents/add", f.handler.addTorrent)
	f.engine.POST("/api/torrents/add-batch", f.handler.addTorrentBatch)
	return f
}

func magnetLink(hash, name string) string {
	return "magnet:?xt=urn:btih:" + hash + "&dn=" + name
}

// 两个 mock 自带初始种子，按名字判断本次添加是否落到目标服务器
func containsTorrentNamed(list []*models.Torrent, name string) bool {
	for _, item := range list {
		if item != nil && item.Name == name {
			return true
		}
	}
	return false
}

// 指定 serverIndex 时种子应落到那台服务器，返回的 ID 按聚合规则编码，
// 且不改变当前活动连接的种子列表。
func TestAddTorrentRoutesToSelectedServer(t *testing.T) {
	f := newAddTargetFixture(t)
	body, _ := json.Marshal(map[string]any{
		"url":         magnetLink(strings.Repeat("a", 40), "remote-one"),
		"serverIndex": 1,
		"verify":      true,
	})
	code, resp := f.doJSON(t, "POST", "/api/torrents/add", string(body))
	if code != http.StatusOK {
		t.Fatalf("添加种子失败: status=%d resp=%v", code, resp)
	}
	id := int64(resp["data"].(map[string]any)["id"].(float64))
	idx, local := rpc.DecodeID(id)
	if idx != 1 || local <= 0 {
		t.Fatalf("返回 ID 未按 1 号服务器编码: id=%d idx=%d local=%d", id, idx, local)
	}

	ctx := context.Background()
	activeList, err := f.handler.rpc.ActiveBackend().GetTorrentsFresh(ctx)
	if err != nil {
		t.Fatalf("读取活动服务器列表失败: %v", err)
	}
	if containsTorrentNamed(activeList, "remote-one") {
		t.Fatal("种子被误加到活动服务器")
	}
	remote, ok := f.handler.rpc.BackendAt(1)
	if !ok {
		t.Fatal("1 号服务器成员不存在")
	}
	remoteList, err := remote.GetTorrentsFresh(ctx)
	if err != nil {
		t.Fatalf("读取远端服务器列表失败: %v", err)
	}
	if !containsTorrentNamed(remoteList, "remote-one") {
		t.Fatalf("1 号服务器未收到种子: %+v", remoteList)
	}

	// 聚合列表里同一颗种子的归属与全局 ID 应与添加响应对应
	agg, err := f.handler.rpc.GetTorrentsFresh(ctx)
	if err != nil {
		t.Fatalf("读取聚合列表失败: %v", err)
	}
	var found *models.Torrent
	for _, item := range agg {
		if item != nil && item.Name == "remote-one" {
			found = item
			break
		}
	}
	if found == nil || found.ID != id || found.ServerIndex == nil || *found.ServerIndex != 1 {
		t.Fatalf("聚合列表与添加结果不一致: found=%+v want id=%d", found, id)
	}
}

// multipart 文件上传同样支持 serverIndex。
func TestAddTorrentFileRoutesToSelectedServer(t *testing.T) {
	f := newAddTargetFixture(t)
	ctx := context.Background()
	beforeActive, err := f.handler.rpc.ActiveBackend().GetTorrentsFresh(ctx)
	if err != nil {
		t.Fatalf("读取活动服务器列表失败: %v", err)
	}
	remote, ok := f.handler.rpc.BackendAt(1)
	if !ok {
		t.Fatal("1 号服务器成员不存在")
	}
	beforeRemote, err := remote.GetTorrentsFresh(ctx)
	if err != nil {
		t.Fatalf("读取远端服务器列表失败: %v", err)
	}
	var buf bytes.Buffer
	mw := multipart.NewWriter(&buf)
	if err := mw.WriteField("serverIndex", "1"); err != nil {
		t.Fatal(err)
	}
	fw, err := mw.CreateFormFile("file", "sample.torrent")
	if err != nil {
		t.Fatal(err)
	}
	_, _ = fw.Write([]byte("fake torrent payload"))
	if err := mw.Close(); err != nil {
		t.Fatal(err)
	}
	req := httptest.NewRequest("POST", "/api/torrents/add", &buf)
	req.Header.Set("Content-Type", mw.FormDataContentType())
	w := httptest.NewRecorder()
	f.engine.ServeHTTP(w, req)
	if w.Code != http.StatusOK {
		t.Fatalf("上传种子失败: status=%d body=%s", w.Code, w.Body.String())
	}
	var resp map[string]any
	if err := json.Unmarshal(w.Body.Bytes(), &resp); err != nil {
		t.Fatalf("响应不是 JSON: %v (%s)", err, w.Body.String())
	}
	id := int64(resp["data"].(map[string]any)["id"].(float64))
	if idx, local := rpc.DecodeID(id); idx != 1 || local <= 0 {
		t.Fatalf("返回 ID 未按 1 号服务器编码: id=%d idx=%d local=%d", id, idx, local)
	}

	activeList, err := f.handler.rpc.ActiveBackend().GetTorrentsFresh(ctx)
	if err != nil {
		t.Fatalf("读取活动服务器列表失败: %v", err)
	}
	if len(activeList) != len(beforeActive) {
		t.Fatalf("文件种子被误加到活动服务器: before=%d after=%d", len(beforeActive), len(activeList))
	}
	remoteList, err := remote.GetTorrentsFresh(ctx)
	if err != nil {
		t.Fatalf("读取远端服务器列表失败: %v", err)
	}
	if len(remoteList) != len(beforeRemote)+1 {
		t.Fatalf("1 号服务器未收到文件种子: before=%d after=%d", len(beforeRemote), len(remoteList))
	}
}

// 批量添加整批落到所选服务器，且每个返回 ID 都带该服务器索引。
func TestAddTorrentBatchRoutesToSelectedServer(t *testing.T) {
	f := newAddTargetFixture(t)
	body, _ := json.Marshal(map[string]any{
		"urls": []string{
			magnetLink(strings.Repeat("b", 40), "batch-one"),
			magnetLink(strings.Repeat("c", 40), "batch-two"),
		},
		"serverIndex": 1,
		"verify":      true,
	})
	code, resp := f.doJSON(t, "POST", "/api/torrents/add-batch", string(body))
	if code != http.StatusOK {
		t.Fatalf("批量添加失败: status=%d resp=%v", code, resp)
	}
	data := resp["data"].(map[string]any)
	ids := data["ids"].([]any)
	if len(ids) != 2 {
		t.Fatalf("批量添加返回数量 = %d, want 2: %v", len(ids), data)
	}
	for _, raw := range ids {
		id := int64(raw.(float64))
		if idx, local := rpc.DecodeID(id); idx != 1 || local <= 0 {
			t.Fatalf("批量返回 ID 未按 1 号服务器编码: id=%d idx=%d local=%d", id, idx, local)
		}
	}
	ctx := context.Background()
	activeList, err := f.handler.rpc.ActiveBackend().GetTorrentsFresh(ctx)
	if err != nil {
		t.Fatalf("读取活动服务器列表失败: %v", err)
	}
	if containsTorrentNamed(activeList, "batch-one") || containsTorrentNamed(activeList, "batch-two") {
		t.Fatal("批量种子被误加到活动服务器")
	}
	remote, _ := f.handler.rpc.BackendAt(1)
	remoteList, err := remote.GetTorrentsFresh(ctx)
	if err != nil {
		t.Fatalf("读取远端服务器列表失败: %v", err)
	}
	if !containsTorrentNamed(remoteList, "batch-one") || !containsTorrentNamed(remoteList, "batch-two") {
		t.Fatalf("1 号服务器未收齐批量种子: %+v", remoteList)
	}
}

// 非法、越界、未启用或缺少地址的服务器索引必须明确拒绝，且不落到活动服务器。
func TestAddTorrentRejectsInvalidServerIndex(t *testing.T) {
	cases := []struct {
		name       string
		server     any
		wantStatus int
		wantMsg    string
	}{
		{"索引越界", 9, http.StatusNotFound, "服务器不存在"},
		{"负索引", -1, http.StatusNotFound, "服务器不存在"},
		{"未启用", 2, http.StatusBadRequest, "未启用"},
		{"缺少地址", 3, http.StatusBadRequest, "未启用"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			f := newAddTargetFixture(t)
			body, _ := json.Marshal(map[string]any{
				"url":         magnetLink(strings.Repeat("d", 40), "rejected"),
				"serverIndex": tc.server,
			})
			code, resp := f.doJSON(t, "POST", "/api/torrents/add", string(body))
			if code != tc.wantStatus {
				t.Fatalf("状态码 = %d, want %d, resp=%v", code, tc.wantStatus, resp)
			}
			msg, _ := resp["message"].(string)
			if !strings.Contains(msg, tc.wantMsg) {
				t.Fatalf("错误提示 = %q, want contains %q", msg, tc.wantMsg)
			}
			ctx := context.Background()
			activeList, _ := f.handler.rpc.ActiveBackend().GetTorrentsFresh(ctx)
			if containsTorrentNamed(activeList, "rejected") {
				t.Fatal("被拒绝的请求不应添加种子到活动服务器")
			}
			remote, _ := f.handler.rpc.BackendAt(1)
			remoteList, _ := remote.GetTorrentsFresh(ctx)
			if containsTorrentNamed(remoteList, "rejected") {
				t.Fatal("被拒绝的请求不应添加种子到目标服务器")
			}
		})
	}

	// 非数字索引属于请求体格式错误
	f := newAddTargetFixture(t)
	code, _ := f.doJSON(t, "POST", "/api/torrents/add", `{"url":"`+magnetLink(strings.Repeat("e", 40), "x")+`","serverIndex":"abc"}`)
	if code != http.StatusBadRequest {
		t.Fatalf("非数字索引状态码 = %d, want 400", code)
	}
}
