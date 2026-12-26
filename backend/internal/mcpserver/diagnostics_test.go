package mcpserver

import (
	"testing"

	"github.com/sushazhi/seedark/backend/internal/models"
)

func stat(host, announce string, state int64, ok bool, result string, at int64) models.TrackerStat {
	return models.TrackerStat{
		Host: host, Announce: announce, AnnounceState: state,
		LastAnnounceSucceeded: ok, LastAnnounceResult: result, LastAnnounceTime: at,
	}
}

func torrent(id int64, activity int64, stats ...models.TrackerStat) *models.Torrent {
	return &models.Torrent{ID: id, Status: 6, ActivityDate: activity, TrackerStats: stats}
}

func TestClassifyTrackerStat(t *testing.T) {
	cases := []struct {
		name string
		ts   models.TrackerStat
		want string
	}{
		{"成功", stat("a", "", 3, true, "", 100), "ok"},
		{"从未宣告（停止中）", stat("a", "", 0, false, "", 0), "ok"},
		{"未注册 → torrent", stat("a", "", 3, false, "Unregistered torrent", 100), "torrent"},
		{"not found → torrent", stat("a", "", 3, false, "Torrent not found", 100), "torrent"},
		{"封禁 → rejected", stat("a", "", 3, false, "banned client", 100), "rejected"},
		{"白名单 → rejected", stat("a", "", 3, false, "Not in whitelist", 100), "rejected"},
		{"UA → rejected", stat("a", "", 3, false, "Unsupported user agent", 100), "rejected"},
		{"超时 → tracker", stat("a", "", 3, false, "Timeout", 100), "tracker"},
		{"5xx → tracker", stat("a", "", 3, false, "HTTP 502", 100), "tracker"},
	}
	for _, c := range cases {
		if got := models.ClassifyTrackerStat(c.ts); got != c.want {
			t.Errorf("%s: 期望 %s，得到 %s", c.name, c.want, got)
		}
	}
}

func TestUsedTrackerStats(t *testing.T) {
	// 兄弟已宣告 → 从未宣告的备用域不参与判定（否则侧栏天天误报）
	withBackup := torrent(1, 1000,
		stat("main", "", 3, true, "", 900),
		stat("backup", "", 0, false, "Timeout", 0),
	)
	if got := models.UsedTrackerStats(withBackup); len(got) != 1 || got[0].Host != "main" {
		t.Fatalf("备用域应被排除，得到 %+v", got)
	}

	// 全部未宣告（刚添加还没到宣告点）→ 保留全部，避免把未宣告状态误报成故障
	stopped := torrent(2, 1000,
		stat("a", "", 0, false, "Timeout", 0),
		stat("b", "", 0, false, "Timeout", 0),
	)
	stopped.Status = 0
	if got := models.UsedTrackerStats(stopped); len(got) != 2 {
		t.Fatalf("未宣告的种子应保留全部 tracker，得到 %d 个", len(got))
	}
	// 但聚合结果里它们只能是 ok：没宣告过就没有「故障」可谈
	for _, h := range aggregateTrackerHealth([]*models.Torrent{stopped}, 2000) {
		if h.State != "ok" || h.Failing != 0 {
			t.Fatalf("未宣告的种子不应产生故障记录，得到 %+v", h)
		}
	}
}

// TestAggregateTrackerHealthSkipsPausedTorrents 暂停种子残留的 tracker 失败不能进入诊断结果。
func TestAggregateTrackerHealthSkipsPausedTorrents(t *testing.T) {
	const now = int64(1_700_000_000)
	paused := torrent(9, now-3600, stat("paused.example", "https://paused.example/announce", 4, false, "Timeout", now-3600))
	paused.Status = 0
	if got := aggregateTrackerHealth([]*models.Torrent{paused}, now); len(got) != 0 {
		t.Fatalf("暂停种子不应产生 tracker 健康度记录，得到 %+v", got)
	}
}

func TestAggregateTrackerHealthStates(t *testing.T) {
	const now = int64(1_700_000_000)

	// 1) 宣告全失败且持续 20 分钟 → down
	down := torrent(1, now, stat("t1.example", "http://t1.example/announce", 3, false, "Timeout", now-20*60))
	got := aggregateTrackerHealth([]*models.Torrent{down}, now)
	if len(got) != 1 || got[0].State != "down" {
		t.Fatalf("持续失败 20 分钟应为 down，得到 %+v", got)
	}
	if got[0].Host != "t1.example" {
		t.Fatalf("host 解析错误: %s", got[0].Host)
	}

	// 2) 刚失败 1 分钟 → issues（不到 10 分钟不升级）
	recent := torrent(2, now, stat("t2.example", "", 3, false, "Timeout", now-60))
	if got := aggregateTrackerHealth([]*models.Torrent{recent}, now); got[0].State != "issues" {
		t.Fatalf("刚失败应为 issues，得到 %+v", got)
	}

	// 3) 全部被拒 → rejected（优先于 down）
	rejected := torrent(3, now, stat("t3.example", "", 3, false, "banned client", now-7200))
	if got := aggregateTrackerHealth([]*models.Torrent{rejected}, now); got[0].State != "rejected" {
		t.Fatalf("被拒应为 rejected，得到 %+v", got)
	}

	// 4) 未注册只算 torrentLevel，不进 down
	unreg := torrent(4, now, stat("t4.example", "", 3, false, "Unregistered torrent", now-7200))
	got = aggregateTrackerHealth([]*models.Torrent{unreg}, now)
	if got[0].State != "issues" || got[0].TorrentLevel != 1 {
		t.Fatalf("未注册应为 issues 且 torrentLevel=1，得到 %+v", got)
	}

	// 5) 同 host 多颗种子聚合、按影响面降序；同种内重复 host 只算一次
	multi := []*models.Torrent{
		torrent(5, now, stat("busy", "", 3, false, "Timeout", now-3600), stat("busy", "", 3, true, "", now-10)),
		torrent(6, now, stat("busy", "", 3, false, "Timeout", now-3600)),
		torrent(7, now, stat("quiet", "", 3, true, "", now-10)),
	}
	got = aggregateTrackerHealth(multi, now)
	if len(got) != 2 || got[0].Host != "busy" {
		t.Fatalf("应按影响面降序，得到 %+v", got)
	}
	if got[0].Torrents != 2 {
		t.Fatalf("busy 应聚合 2 颗种子（同种重复 host 只算一次），得到 %d", got[0].Torrents)
	}
	// 一颗成功一颗失败：failing(1) != announced(2) → 不判 down，只判 issues
	if got[0].State != "issues" {
		t.Fatalf("部分失败应为 issues（不是整站不可达），得到 %+v", got[0])
	}
}

func TestTrackerHostFallbacks(t *testing.T) {
	if got := models.TrackerHost(models.TrackerStat{Host: "cdn.example.org", Announce: "http://other.example/a"}); got != "cdn.example.org" {
		t.Fatalf("有 Host 时优先用 Host，得到 %s", got)
	}
	if got := models.TrackerHost(models.TrackerStat{Announce: "udp://tracker.example.net:6969/announce"}); got != "tracker.example.net" {
		t.Fatalf("应从 announce 提取主机名，得到 %s", got)
	}
	if got := models.TrackerHost(models.TrackerStat{}); got != "" {
		t.Fatalf("空 tracker 应返回空串，得到 %s", got)
	}
}

func TestClipText(t *testing.T) {
	if got := clipText("  hello  ", 10); got != "hello" {
		t.Fatalf("应去掉首尾空白，得到 %q", got)
	}
	if got := clipText("一二三四五六", 3); got != "一二三…" {
		t.Fatalf("应按字符截断并加省略号，得到 %q", got)
	}
}
