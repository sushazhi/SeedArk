package pt

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/state"
)

func intPtr(n int) *int { return &n }

// 同一 infohash 存在于两台下载器时，采样必须按实例分别记账，报表再按站内合并。
func TestFarmReportMergesDuplicateHashAcrossServers(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Unix(testBase, 0)
	prev := now.AddDate(0, 0, -1)
	svc.local.recordSample(prev, map[string]int64{"s1:dup": 100, "s2:dup": 300}, nil)
	svc.local.recordSample(now, map[string]int64{"s1:dup": 600, "s2:dup": 800}, nil)

	torrents := []*models.Torrent{
		{ID: 1, HashString: "dup", ServerIndex: intPtr(1), Name: "同一种", TotalSize: 10 << 30, TrackerStats: []models.TrackerStat{{Host: "m-team.io"}}},
		{ID: 2, HashString: "dup", ServerIndex: intPtr(2), Name: "同一种", TotalSize: 10 << 30, TrackerStats: []models.TrackerStat{{Host: "m-team.io"}}},
	}
	profiles := []state.SiteProfile{{Name: "M-Team", Match: "m-team", Enabled: true}}
	got := svc.farmReport(torrents, profiles, &calcCtx{now: now}, now, 7)
	if len(got.Sites) != 1 {
		t.Fatalf("sites = %+v, want 一个站", got.Sites)
	}
	if got.Sites[0].Uploaded != 1000 {
		t.Fatalf("上传 = %d, want 1000（s1 500 + s2 500）", got.Sites[0].Uploaded)
	}
	if len(got.Sites[0].Top) != 1 || got.Sites[0].Top[0].Uploaded != 1000 {
		t.Fatalf("榜单 = %+v, want 同站同 hash 合并成一行", got.Sites[0].Top)
	}
	if got.Sites[0].Count != 1 || got.Sites[0].Size != 10<<30 {
		t.Fatalf("颗数/体积 = %d/%d，want 1/10GiB（同站在多下载器只算一颗）", got.Sites[0].Count, got.Sites[0].Size)
	}
}

// 全站日均的天数分母是「任一站点有样本的自然日」，不是各站天数的最大值。
func TestFarmTotalsKnownDaysUsesUnion(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Unix(testBase, 0)
	d1, d2, d3 := now.AddDate(0, 0, -2), now.AddDate(0, 0, -1), now
	svc.local.recordSample(d1, map[string]int64{"a1": 100}, nil)
	svc.local.recordSample(d2, map[string]int64{"a1": 300, "b1": 100}, nil)
	svc.local.recordSample(d3, map[string]int64{"b1": 400}, nil)

	torrents := []*models.Torrent{
		{ID: 1, HashString: "a1", Name: "A", TotalSize: 1 << 30, TrackerStats: []models.TrackerStat{{Host: "a.example"}}},
		{ID: 2, HashString: "b1", Name: "B", TotalSize: 1 << 30, TrackerStats: []models.TrackerStat{{Host: "b.example"}}},
	}
	got := svc.farmReport(torrents, nil, &calcCtx{now: now}, now, 7)
	if got.Totals.KnownDays != 2 {
		t.Fatalf("KnownDays = %d, want 2（A 一天 + B 一天）", got.Totals.KnownDays)
	}
	if got.Totals.Uploaded != 500 || got.Totals.DailyUpload != 250 {
		t.Fatalf("totals = %+v, want 500 / 250", got.Totals)
	}
	if len(got.SampleGaps) != 7-2 || got.CoverageRatio != ratioFloat(2, 7) {
		t.Fatalf("coverage = %v gaps=%v", got.CoverageRatio, got.SampleGaps)
	}
}

func TestFarmReportCustomRange(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Unix(testBase, 0)
	d1, d2, d3 := now.AddDate(0, 0, -2), now.AddDate(0, 0, -1), now
	svc.local.recordSample(d1, map[string]int64{"h1": 100}, nil)
	svc.local.recordSample(d2, map[string]int64{"h1": 200}, nil)
	svc.local.recordSample(d3, map[string]int64{"h1": 500}, nil)
	torrents := []*models.Torrent{{ID: 1, HashString: "h1", Name: "H", TotalSize: 1 << 30, TrackerStats: []models.TrackerStat{{Host: "m-team.io"}}}}
	got := svc.farmReportRange(torrents, []state.SiteProfile{{Name: "M-Team", Match: "m-team", Enabled: true}}, &calcCtx{now: now}, now, 7, d1, d3)
	if got.Days != 3 || got.From != dayKey(d1) || got.To != dayKey(d3) {
		t.Fatalf("range = %d %s..%s, want 3 天 %s..%s", got.Days, got.From, got.To, dayKey(d1), dayKey(d3))
	}
	if got.Totals.Uploaded != 400 {
		t.Fatalf("uploaded = %d, want 400（d2 100 + d3 300）", got.Totals.Uploaded)
	}
}

func TestPromoOfRejectsSnapshotOutsideWindow(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Now() // 快照按真实时钟做 180 天保留裁剪
	svc.snaps.add(SiteSnapshot{Site: "A", At: now.AddDate(0, 0, -10).Unix(), Uploaded: 100})
	svc.snaps.add(SiteSnapshot{Site: "A", At: now.AddDate(0, 0, -8).Unix(), Uploaded: 500})
	deltas := map[string]map[string]SampleDelta{"h1": {dayKey(now): {Up: 100}}}
	series := make([]string, 7)
	for i := range series {
		series[i] = dayKey(now.AddDate(0, 0, i-6))
	}
	_, _, note := svc.promoOf("A", deltas, map[string]string{"h1": "A"}, nil, nil, series)
	if !strings.Contains(note, "超出") {
		t.Fatalf("note = %q, want 提示超出看板区间", note)
	}
}

func TestSnapshotCRUDAndValidation(t *testing.T) {
	svc := &Service{snaps: newSnapStore(t.TempDir())}
	now := time.Now()
	first, err := svc.AddSnapshot(SiteSnapshot{Site: "A", At: now.Add(-time.Hour).Unix(), Uploaded: 100, HasUploaded: true})
	if err != nil {
		t.Fatalf("add: %v", err)
	}
	if first.ID == "" {
		t.Fatal("新增快照必须有稳定 ID")
	}
	second, err := svc.AddSnapshot(SiteSnapshot{Site: "A", At: now.Unix(), Uploaded: 0, HasUploaded: true})
	if err != nil {
		t.Fatalf("上传读数为 0 的快照应允许: %v", err)
	}

	site, at, uploaded, hasUploaded := "A", first.At, int64(0), true
	updated, err := svc.UpdateSnapshot(first.ID, SnapshotUpdate{
		Site: &site, At: &at, Uploaded: &uploaded, HasUploaded: &hasUploaded,
	})
	if err != nil {
		t.Fatalf("update: %v", err)
	}
	if updated.ID != first.ID || !updated.HasUploaded || updated.At != first.At {
		t.Fatalf("update = %+v，want 保留 ID/时间且仍标上传存在", updated)
	}

	// 单条删除不得影响同站其他快照（原实现这里是整站清空）。
	if ok, err := svc.DeleteSnapshot(second.ID); err != nil || !ok {
		t.Fatalf("delete one: ok=%v err=%v", ok, err)
	}
	if got := svc.snaps.all(); len(got) != 1 || got[0].ID != first.ID {
		t.Fatalf("after delete one = %+v，want 只剩第一条", got)
	}

	if _, err := svc.AddSnapshot(SiteSnapshot{Site: "A", Uploaded: -1, HasUploaded: true}); err == nil {
		t.Fatal("负数上传必须被拒绝")
	}
	if _, err := svc.AddSnapshot(SiteSnapshot{Site: "", Uploaded: 1}); err == nil {
		t.Fatal("空站点名必须被拒绝")
	}
}

func TestSnapshotDeleteSiteAndImport(t *testing.T) {
	svc := &Service{snaps: newSnapStore(t.TempDir())}
	now := time.Now()
	if _, err := svc.ImportSnapshots([]SiteSnapshot{
		{Site: "A", At: now.Add(-2 * time.Hour).Unix(), Uploaded: 100},
		{Site: "B", At: now.Add(-time.Hour).Unix(), Uploaded: 50},
	}); err != nil {
		t.Fatalf("import: %v", err)
	}
	if len(svc.snaps.all()) != 2 {
		t.Fatalf("import 后 = %d 条", len(svc.snaps.all()))
	}
	if ok, err := svc.DeleteSnapshots("A"); err != nil || !ok {
		t.Fatalf("delete site: ok=%v err=%v", ok, err)
	}
	got := svc.snaps.all()
	if len(got) != 1 || got[0].Site != "B" {
		t.Fatalf("清空 A 后 = %+v", got)
	}
}

func TestSnapshotSaveFailureIsNotSuccess(t *testing.T) {
	dir := t.TempDir()
	blocked := filepath.Join(dir, "not-a-dir")
	if err := os.WriteFile(blocked, []byte("x"), 0o600); err != nil {
		t.Fatal(err)
	}
	svc := &Service{snaps: newSnapStore(blocked)}
	_, err := svc.AddSnapshot(SiteSnapshot{Site: "A", Uploaded: 100})
	if err == nil || !IsSnapshotSaveError(err) {
		t.Fatalf("写盘失败必须返回保存错误，got %v", err)
	}
	if got := svc.snaps.all(); len(got) != 0 {
		t.Fatalf("写盘失败后内存不得保留未落盘数据：%+v", got)
	}
}

func TestLegacySnapshotMigration(t *testing.T) {
	dir := t.TempDir()
	raw := []byte(`{"items":[{"site":"A","at":1700000000,"uploaded":123}]}`)
	if err := os.WriteFile(filepath.Join(dir, "site-snapshots.json"), raw, 0o600); err != nil {
		t.Fatal(err)
	}
	store := newSnapStore(dir)
	got := store.all()
	if len(got) != 1 || got[0].ID == "" || !got[0].HasUploaded {
		t.Fatalf("迁移后 = %+v，want 有 ID 且 HasUploaded", got)
	}
}

func TestBuildExamAlertsCoversHnrWithoutExams(t *testing.T) {
	latest := map[string]SiteSnapshot{
		"A": {Site: "A", HNRUnsatisfied: 2},
		"B": {Site: "B", HNRPreWarning: 3},
	}
	alerts := buildExamAlerts(nil, latest, map[string]int{"C": 1})
	if len(alerts) != 3 {
		t.Fatalf("alerts = %+v, want 3 条（站点 H&R 两条 + 本地风险一条）", alerts)
	}
	var critical int
	for _, a := range alerts {
		if a.Level == "critical" {
			critical++
		}
	}
	if critical != 1 {
		t.Fatalf("critical = %d, want 1", critical)
	}
}
