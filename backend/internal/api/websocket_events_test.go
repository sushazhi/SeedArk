package api

import (
	"testing"

	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/notify"
)

// TestDetectTorrentEventsTrackerError 验证 tracker 失败回填到种子级 Error 后：
// 首次出现发通知、持续不重复发、恢复后再次出错可再次通知（同文案受 1h 去重窗口限制）。
func TestDetectTorrentEventsTrackerError(t *testing.T) {
	svc, err := notify.New("")
	if err != nil {
		t.Fatalf("notify.New: %v", err)
	}
	hub := &Hub{notify: svc}
	const id int64 = 1
	const hash = "abc123"
	base := func(errCode int64, errText string) *models.Torrent {
		return &models.Torrent{ID: id, HashString: hash, Name: "demo", PercentDone: 1, Status: 6, Error: errCode, ErrorString: errText}
	}
	snapshot := func(t *models.Torrent) map[int64]*models.Torrent {
		return map[int64]*models.Torrent{id: t}
	}
	count := func() int { return svc.List(notify.ListQuery{}).Total }

	// 首轮（prev == nil）不通知
	hub.detectTorrentEvents(nil, []*models.Torrent{base(2, "Could not connect to tracker")})
	if got := count(); got != 0 {
		t.Fatalf("首轮不应通知，得到 %d 条", got)
	}

	// 0 → 2：首次出现错误，通知
	ok := base(0, "")
	trackerDown := base(2, "Could not connect to tracker")
	hub.detectTorrentEvents(snapshot(ok), []*models.Torrent{trackerDown})
	if got := count(); got != 1 {
		t.Fatalf("首次出现错误应通知 1 条，得到 %d", got)
	}
	items := svc.List(notify.ListQuery{}).Items
	if items[0].Event != "torrent.error" || items[0].Params["error"] != "Could not connect to tracker" {
		t.Fatalf("通知内容不正确: %+v", items[0])
	}

	// 错误持续：不重复通知
	hub.detectTorrentEvents(snapshot(trackerDown), []*models.Torrent{trackerDown})
	if got := count(); got != 1 {
		t.Fatalf("错误持续时不应重复通知，得到 %d 条", got)
	}

	// 恢复：不通知
	hub.detectTorrentEvents(snapshot(trackerDown), []*models.Torrent{ok})
	if got := count(); got != 1 {
		t.Fatalf("恢复时不应通知，得到 %d 条", got)
	}

	// 注意：以上复用了同一个指针作为前后两轮快照，后续用独立对象避免引用混淆
	// 恢复后再次出错：换一种错误文案（不同 DedupeKey）可以再次通知
	otherDown := base(2, "Tracker did not respond")
	hub.detectTorrentEvents(snapshot(ok), []*models.Torrent{otherDown})
	if got := count(); got != 2 {
		t.Fatalf("恢复后再次出错应再通知 1 条，得到 %d", got)
	}

	// 同文案在 1h 去重窗口内被抑制
	recovered2 := base(0, "")
	hub.detectTorrentEvents(snapshot(otherDown), []*models.Torrent{recovered2})
	hub.detectTorrentEvents(snapshot(recovered2), []*models.Torrent{base(2, "Could not connect to tracker")})
	if got := count(); got != 2 {
		t.Fatalf("同文案 1h 内应被去重，得到 %d 条", got)
	}

	// 暂停中的种子携带 tracker 级错误：不算活动错误，不通知
	pausedTrackerErr := base(2, "Tracker did not respond")
	pausedTrackerErr.Status = 0
	hub.detectTorrentEvents(snapshot(base(0, "")), []*models.Torrent{pausedTrackerErr})
	if got := count(); got != 2 {
		t.Fatalf("暂停种子的 tracker 错误不应通知，得到 %d 条", got)
	}

	// 暂停中的种子本地硬错误仍要通知
	pausedLocalErr := base(3, "No data found!")
	pausedLocalErr.Status = 0
	hub.detectTorrentEvents(snapshot(base(0, "")), []*models.Torrent{pausedLocalErr})
	if got := count(); got != 3 {
		t.Fatalf("暂停种子的本地错误应通知 1 条，得到 %d 条", got)
	}
}
