package api

import (
	"net/http"
	"strconv"
	"testing"
)

// newTorrentActionFixture 注册种子写操作路由，供 location 校验与不存在种子状态码回归使用。
func newTorrentActionFixture(t *testing.T) *memberFixture {
	t.Helper()
	f := newMemberFixture(t)
	f.handler.hub = &Hub{bump: make(chan struct{}, 1)}
	f.engine.POST("/api/torrents/:id/start", f.handler.startTorrent)
	f.engine.POST("/api/torrents/:id/stop", f.handler.stopTorrent)
	f.engine.POST("/api/torrents/:id/verify", f.handler.verifyTorrent)
	f.engine.POST("/api/torrents/:id/reannounce", f.handler.reannounceTorrent)
	f.engine.DELETE("/api/torrents/:id", f.handler.deleteTorrent)
	f.engine.PUT("/api/torrents/:id", f.handler.updateTorrent)
	f.engine.POST("/api/torrents/update", f.handler.updateTorrents)
	f.engine.POST("/api/torrents/stop", f.handler.stopTorrents)
	return f
}

// 单条更新的 location 为空白时应判 400，与 /move 接口口径一致（回归报告 #11）。
func TestUpdateTorrentRejectsBlankLocation(t *testing.T) {
	f := newTorrentActionFixture(t)

	for _, location := range []string{"", "   ", "\t\n"} {
		body := `{"location":` + strconv.Quote(location) + `}`
		code, resp := f.doJSON(t, "PUT", "/api/torrents/1", body)
		if code != http.StatusBadRequest {
			t.Errorf("location=%q 应返回 400: status=%d resp=%v", location, code, resp)
		}
	}
}

// 批量更新的 location 为空白时同样判 400（回归报告 #11）。
func TestUpdateTorrentsRejectsBlankLocation(t *testing.T) {
	f := newTorrentActionFixture(t)

	for _, location := range []string{"", "   "} {
		body := `{"ids":[1],"location":` + strconv.Quote(location) + `}`
		code, resp := f.doJSON(t, "POST", "/api/torrents/update", body)
		if code != http.StatusBadRequest {
			t.Errorf("location=%q 应返回 400: status=%d resp=%v", location, code, resp)
		}
	}
}

// 不存在种子的启动操作应返回 404，与单查 GET 对齐（回归报告 #12）。
func TestStartMissingTorrentReturns404(t *testing.T) {
	f := newTorrentActionFixture(t)

	code, resp := f.doJSON(t, "POST", "/api/torrents/999999999999/start", "")
	if code != http.StatusNotFound {
		t.Fatalf("不存在种子启动应返回 404: status=%d resp=%v", code, resp)
	}
}

// 不存在种子的删除操作应返回 404（回归报告 #12）。
func TestDeleteMissingTorrentReturns404(t *testing.T) {
	f := newTorrentActionFixture(t)

	code, resp := f.doJSON(t, "DELETE", "/api/torrents/999999999999", "")
	if code != http.StatusNotFound {
		t.Fatalf("不存在种子删除应返回 404: status=%d resp=%v", code, resp)
	}
}

// 不存在种子的属性修改应返回 404，其余上游故障仍走 502（回归报告 #12）。
func TestUpdateMissingTorrentReturns404(t *testing.T) {
	f := newTorrentActionFixture(t)

	body := `{"labels":["x"]}`
	code, resp := f.doJSON(t, "PUT", "/api/torrents/999999999999", body)
	if code != http.StatusNotFound {
		t.Fatalf("不存在种子修改应返回 404: status=%d resp=%v", code, resp)
	}
}

// 批量暂停不存在种子应返回 404（回归报告 #12）。
func TestStopMissingTorrentReturns404(t *testing.T) {
	f := newTorrentActionFixture(t)

	body := `{"ids":[999999999999]}`
	code, resp := f.doJSON(t, "POST", "/api/torrents/stop", body)
	if code != http.StatusNotFound {
		t.Fatalf("不存在种子批量暂停应返回 404: status=%d resp=%v", code, resp)
	}
}
