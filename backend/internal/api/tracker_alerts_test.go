package api

import (
	"strconv"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/notify"
)

func alertStat(host string, ok bool, result string, at int64, estimated bool) models.TrackerStat {
	state := int64(3)
	if ok {
		state = 2
	}
	return models.TrackerStat{
		Host:                      host,
		Announce:                  "https://" + host + "/announce",
		AnnounceState:             state,
		LastAnnounceSucceeded:     ok,
		LastAnnounceResult:        result,
		LastAnnounceTime:          at,
		LastAnnounceTimeEstimated: estimated,
	}
}

func alertTorrent(id int64, status int64, activity int64, stats ...models.TrackerStat) *models.Torrent {
	return &models.Torrent{
		ID:           id,
		HashString:   strconv.FormatInt(id, 10),
		Name:         "demo",
		Status:       status,
		ActivityDate: activity,
		TrackerStats: stats,
	}
}

// TestDetectTrackerAlertsDownAndRepeat 验证整站不可达的 10 分钟防抖、按主机聚合
// 去重（同场故障只发一条）以及恢复后再次故障可重新通知。
func TestDetectTrackerAlertsDownAndRepeat(t *testing.T) {
	svc, err := notify.New("")
	if err != nil {
		t.Fatalf("notify.New: %v", err)
	}
	hub := &Hub{notify: svc}
	const t0 = int64(1_700_000_000)
	count := func() int { return svc.List(notify.ListQuery{}).Total }

	// 两颗种子共用同一 host，宣告失败发生于 t0-60 / t0-30（真实时间）
	mk := func(now int64) []*models.Torrent {
		return []*models.Torrent{
			alertTorrent(1, 6, now, alertStat("site.example", false, "Could not connect to tracker", t0-60, false)),
			alertTorrent(2, 4, now, alertStat("site.example", false, "Timeout", t0-30, false)),
		}
	}

	hub.detectTrackerAlerts(mk(t0), t0)
	if got := count(); got != 0 {
		t.Fatalf("未满 10 分钟不应通知，得到 %d 条", got)
	}
	hub.detectTrackerAlerts(mk(t0+539), t0+539)
	if got := count(); got != 0 {
		t.Fatalf("还差 1 秒满 10 分钟不应通知，得到 %d 条", got)
	}

	// 满 10 分钟 → 一条按主机聚合的通知，影响 2 个种子
	hub.detectTrackerAlerts(mk(t0+540), t0+540)
	if got := count(); got != 1 {
		t.Fatalf("满 10 分钟应通知 1 条，得到 %d 条", got)
	}
	items := svc.List(notify.ListQuery{}).Items
	n := items[0]
	if n.Event != "tracker.down" || n.Category != notify.CategoryTorrent || n.Level != notify.LevelWarning {
		t.Fatalf("通知类型不正确: %+v", n)
	}
	if n.Params["host"] != "site.example" || n.Params["count"] != "2" || n.Params["minutes"] != "10" {
		t.Fatalf("通知参数不正确: %+v", n.Params)
	}

	// 同一场故障持续期间不重复通知
	hub.detectTrackerAlerts(mk(t0+600), t0+600)
	if got := count(); got != 1 {
		t.Fatalf("同一场故障不应重复通知，得到 %d 条", got)
	}

	// 恢复后清除本轮故障记录
	recovered := []*models.Torrent{
		alertTorrent(1, 6, t0+700, alertStat("site.example", true, "", t0+700, false)),
	}
	hub.detectTrackerAlerts(recovered, t0+700)
	if got := count(); got != 1 {
		t.Fatalf("恢复时不通知，得到 %d 条", got)
	}

	// 再次故障，且真实宣告时间显示已持续 15 分钟 → 立即重新通知
	failAgain := []*models.Torrent{
		alertTorrent(1, 6, t0+900, alertStat("site.example", false, "Timeout", t0+900-15*60, false)),
	}
	hub.detectTrackerAlerts(failAgain, t0+900)
	if got := count(); got != 2 {
		t.Fatalf("恢复后再次故障应重新通知 1 条，得到 %d 条", got)
	}
}

// TestDetectTrackerAlertsSkipsPausedTorrents 暂停/停止的种子不再宣告，tracker 列表里
// 的失败是暂停前（或 Transmission stopped 收尾宣告）的残留，不应触发告警，也不计入受影响种子数。
func TestDetectTrackerAlertsSkipsPausedTorrents(t *testing.T) {
	svc, err := notify.New("")
	if err != nil {
		t.Fatalf("notify.New: %v", err)
	}
	hub := &Hub{notify: svc}
	const now = int64(1_700_000_000)
	count := func() int { return svc.List(notify.ListQuery{}).Total }

	// 全部暂停：即使残留失败时间已超过 10 分钟也不通知
	pausedOnly := []*models.Torrent{
		alertTorrent(1, 0, now-3600, alertStat("paused.example", false, "Timeout", now-3600, false)),
	}
	hub.detectTrackerAlerts(pausedOnly, now)
	if got := count(); got != 0 {
		t.Fatalf("暂停种子的残留失败不应通知，得到 %d 条", got)
	}

	// 混合：只统计仍在宣告的种子，受影响数为 1 而不是 2
	hub.detectTrackerAlerts([]*models.Torrent{
		alertTorrent(2, 0, now-3600, alertStat("mix.example", false, "Timeout", now-15*60, false)),
		alertTorrent(3, 6, now, alertStat("mix.example", false, "Timeout", now-15*60, false)),
	}, now)
	items := svc.List(notify.ListQuery{}).Items
	if len(items) != 1 {
		t.Fatalf("应通知 1 条，得到 %d 条", len(items))
	}
	if items[0].Params["count"] != "1" {
		t.Fatalf("受影响种子数应排除暂停种子，得到 %q", items[0].Params["count"])
	}
}

// TestDetectTrackerAlertsEstimatedTimestampWaits 验证 qBittorrent 的估算宣告时间
// 不会被当作故障起点：即使估算时间在数小时前，也要从首次观察到失败起等满 10 分钟。
func TestDetectTrackerAlertsEstimatedTimestampWaits(t *testing.T) {
	svc, err := notify.New("")
	if err != nil {
		t.Fatalf("notify.New: %v", err)
	}
	hub := &Hub{notify: svc}
	const t0 = int64(1_700_000_000)
	count := func() int { return svc.List(notify.ListQuery{}).Total }
	mk := func(now int64) []*models.Torrent {
		return []*models.Torrent{
			alertTorrent(1, 6, now, alertStat("qb.example", false, "Timeout", now-7200, true)),
		}
	}

	// 轮询每次只隔几十秒（失败记忆 90s 内有效）；按分钟推进观察：
	// 估算时间指向 2 小时前，但离首次观察未满 10 分钟时不能提前判 down
	hub.detectTrackerAlerts(mk(t0), t0)
	if got := count(); got != 0 {
		t.Fatalf("估算时间不应让刚观察到的失败立即判 down，得到 %d 条", got)
	}
	for m := int64(1); m < 10; m++ {
		hub.detectTrackerAlerts(mk(t0+m*60), t0+m*60)
		if got := count(); got != 0 {
			t.Fatalf("观察 %d 分钟不应通知，得到 %d 条", m, got)
		}
	}
	hub.detectTrackerAlerts(mk(t0+10*60), t0+10*60)
	if got := count(); got != 1 {
		t.Fatalf("观察满 10 分钟应通知 1 条，得到 %d 条", got)
	}
	if mins := svc.List(notify.ListQuery{}).Items[0].Params["minutes"]; mins != "10" {
		t.Fatalf("持续时间应按观察起算为 10 分钟，得到 %q", mins)
	}
}

// TestDetectTrackerAlertsRejected 验证站点拒绝客户端时立即按主机合并发一条通知。
func TestDetectTrackerAlertsRejected(t *testing.T) {
	svc, err := notify.New("")
	if err != nil {
		t.Fatalf("notify.New: %v", err)
	}
	hub := &Hub{notify: svc}
	const t0 = int64(1_700_000_000)
	count := func() int { return svc.List(notify.ListQuery{}).Total }
	mk := func(now int64) []*models.Torrent {
		return []*models.Torrent{
			alertTorrent(1, 6, now, alertStat("pta.example", false, "Your client is banned", now, false)),
			alertTorrent(2, 6, now, alertStat("pta.example", false, "Your client is banned", now, false)),
		}
	}

	hub.detectTrackerAlerts(mk(t0), t0)
	if got := count(); got != 1 {
		t.Fatalf("被拒应立即通知 1 条，得到 %d 条", got)
	}
	n := svc.List(notify.ListQuery{}).Items[0]
	if n.Event != "tracker.rejected" || n.Params["host"] != "pta.example" ||
		n.Params["count"] != "2" || n.Params["result"] != "Your client is banned" {
		t.Fatalf("通知内容不正确: %+v", n)
	}

	hub.detectTrackerAlerts(mk(t0+30), t0+30)
	if got := count(); got != 1 {
		t.Fatalf("同一场被拒故障不应重复通知，得到 %d 条", got)
	}
}

// TestDetectTrackerAlertsPartialFailureSilent 部分种子失败不算整站不可达，不通知。
func TestDetectTrackerAlertsPartialFailureSilent(t *testing.T) {
	svc, err := notify.New("")
	if err != nil {
		t.Fatalf("notify.New: %v", err)
	}
	hub := &Hub{notify: svc}
	const now = int64(1_700_000_000)
	hub.detectTrackerAlerts([]*models.Torrent{
		alertTorrent(1, 6, now, alertStat("mix.example", false, "Timeout", now-3600, false)),
		alertTorrent(2, 6, now, alertStat("mix.example", true, "", now-10, false)),
	}, now)
	if got := svc.List(notify.ListQuery{}).Total; got != 0 {
		t.Fatalf("部分种子失败不应通知，得到 %d 条", got)
	}
}
