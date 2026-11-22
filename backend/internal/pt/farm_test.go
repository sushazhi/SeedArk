package pt

import (
	"strings"
	"testing"
	"time"

	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/state"
)

// ---------- 按日增量 ----------

// TestDailyDeltas 只认「日历前一天也有读数」的那一天：
// 缺基线、读数回退、中间断了一天，都必须留空——留空才是「不可比」，
// 画成 0 用户会以为那天没刷。
func TestDailyDeltas(t *testing.T) {
	ls := newTestLocal(t)
	now := time.Unix(testBase, 0)
	d1 := now.AddDate(0, 0, -2) // 窗口内最早一天（没有前一天可比）
	d2 := now.AddDate(0, 0, -1) // 正常可比的一天
	d3 := now                   // 读数回退的一天

	ls.recordSample(d1, map[string]int64{"h1": 100, "h2": 50}, map[string]int64{"h1": 10})
	ls.recordSample(d2, map[string]int64{"h1": 160, "h2": 50}, map[string]int64{"h1": 30, "h3": 70})
	// 高水位按天分开记：今天读到比昨天小的值，就是「计数器重置/换下载器」
	ls.recordSample(d3, map[string]int64{"h1": 120}, nil)

	got := ls.dailyDeltas(now, 7)

	// d1 没有「前一天」，不该有数
	if _, ok := got["h1"][dayKey(d1)]; ok {
		t.Fatalf("最早一天不该出现增量：%v", got["h1"])
	}
	// d2：上传 60、下载 20，且下载有可比基线
	d := got["h1"][dayKey(d2)]
	if d.Up != 60 || d.Down != 20 || !d.DownKnown {
		t.Fatalf("h1@d2 = %+v, want up=60 down=20 downKnown=true", d)
	}
	// h2 两天读数相同：当天「算得出但没增长」= 0，且没有下载读数
	if d, ok := got["h2"][dayKey(d2)]; !ok || d.Up != 0 || d.DownKnown {
		t.Fatalf("h2@d2 = %+v (ok=%v), want up=0 downKnown=false", d, ok)
	}
	// 今天读数回退：不补算、不出负数
	if _, ok := got["h1"][dayKey(d3)]; ok {
		t.Fatalf("读数回退不该产生增量：%v", got["h1"][dayKey(d3)])
	}
}

func TestDailyDeltasKeepsGapDayEmpty(t *testing.T) {
	ls := newTestLocal(t)
	now := time.Unix(testBase, 0)
	// 中间整天没采到（服务停了）：跨两天的累计量不能记成「昨天一天刷的」
	ls.recordSample(now.AddDate(0, 0, -3), map[string]int64{"h1": 100}, nil)
	ls.recordSample(now.AddDate(0, 0, -1), map[string]int64{"h1": 900}, nil)

	got := ls.dailyDeltas(now, 7)
	if len(got["h1"]) != 0 {
		t.Fatalf("中间断档时不该算出增量，得到 %v", got["h1"])
	}
}

// ---------- 站点聚合 ----------

func farmTorrent(id int64, hash, host, name string, size int64) *models.Torrent {
	return &models.Torrent{
		ID:           id,
		HashString:   hash,
		Name:         name,
		TotalSize:    size,
		TrackerStats: []models.TrackerStat{{Host: host}},
	}
}

// TestFarmReportAggregatesSites 站点归属走 displaySite（命中规则 → 用规则名），
// 逐日数组与 series 等长，缺数据的日子 Known=false。
func TestFarmReportAggregatesSites(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Unix(testBase, 0)
	prev := now.AddDate(0, 0, -1)

	svc.local.recordSample(prev, map[string]int64{"h1": 1000, "h2": 5000, "h3": 0}, map[string]int64{"h1": 100})
	svc.local.recordSample(now, map[string]int64{"h1": 1500, "h2": 5000, "h3": 800}, map[string]int64{"h1": 400, "h3": 200})

	torrents := []*models.Torrent{
		farmTorrent(1, "h1", "tracker.m-team.io", "刷流种子一", 100<<30),
		farmTorrent(2, "h2", "tracker.other.org", "别的站种子", 50<<30),
		farmTorrent(3, "h3", "tracker.m-team.io", "刷流种子二", 200<<30),
	}
	profiles := []state.SiteProfile{{Name: "M-Team", Match: "m-team", Enabled: true}}
	cc := &calcCtx{now: now, coverage: SampleCoverage{Days: 1}}

	got := svc.farmReport(torrents, profiles, cc, now, 7)
	if len(got.Series) != 7 {
		t.Fatalf("series = %d 天, want 7", len(got.Series))
	}
	if len(got.Sites) != 2 {
		t.Fatalf("sites = %+v, want 两个站", got.Sites)
	}
	// 上传多的排前面：M-Team 500 + 800 = 1300 > other 0
	m := got.Sites[0]
	if m.Site != "M-Team" || m.Uploaded != 1300 || m.Downloaded != 300 {
		t.Fatalf("首行 = %+v, want M-Team up=1300 down=300", m)
	}
	if m.Count != 2 || m.Size != 300<<30 {
		t.Fatalf("M-Team 颗数/体积 = %d/%d", m.Count, m.Size)
	}
	if m.KnownDays != 1 {
		t.Fatalf("M-Team 已采天数 = %d, want 1", m.KnownDays)
	}
	if len(m.Days) != 7 || !m.Days[6].Known || m.Days[6].Up != 1300 {
		t.Fatalf("最后一格应等于今天：%+v", m.Days)
	}
	// 前 6 格没有可比基线：必须是空档而不是 0
	for i := 0; i < 6; i++ {
		if m.Days[i].Known {
			t.Fatalf("第 %d 格没有基线却被标成 Known：%+v", i, m.Days[i])
		}
	}
	// 单种贡献榜按上传降序：h3(800) 先于 h1(500)
	if len(m.Top) != 2 || m.Top[0].Hash != "h3" || m.Top[0].Uploaded != 800 {
		t.Fatalf("top = %+v, want h3 在前", m.Top)
	}
	// 效率 = 上传 ÷ 体积
	if m.Top[0].Efficiency != round2(800.0/float64(200<<30)) {
		t.Fatalf("h3 效率 = %v", m.Top[0].Efficiency)
	}
	if got.Totals.Uploaded != 1300 || got.Totals.Downloaded != 300 {
		t.Fatalf("totals = %+v", got.Totals)
	}
	// 没配规则、也没采到数据的站仍要出现（让人看见「这个站这周没动」）
	if got.Sites[1].Site != "tracker.other.org" || got.Sites[1].Uploaded != 0 || got.Sites[1].KnownDays != 1 {
		t.Fatalf("第二行 = %+v", got.Sites[1])
	}
}

// TestFarmReportWindowClamp 窗口收敛到 [7,30]：采样只留 45 天，越界没有意义。
func TestFarmReportWindowClamp(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Unix(testBase, 0)
	cc := &calcCtx{now: now}
	if got := svc.farmReport(nil, nil, cc, now, 0); got.Days != 30 {
		t.Fatalf("days=0 → %d, want 30", got.Days)
	}
	if got := svc.farmReport(nil, nil, cc, now, 3); got.Days != 7 {
		t.Fatalf("days=3 → %d, want 7", got.Days)
	}
	if got := svc.farmReport(nil, nil, cc, now, 365); got.Days != 30 {
		t.Fatalf("days=365 → %d, want 30", got.Days)
	}
}

// TestFarmReportFallsBackToVault 已删种的上传量要从档案库补站点归属，
// 否则它那几天的流量会挂在「未识别」上。
func TestFarmReportFallsBackToVault(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Unix(testBase, 0)
	prev := now.AddDate(0, 0, -1)
	svc.local.recordSample(prev, map[string]int64{"gone": 100}, nil)
	svc.local.recordSample(now, map[string]int64{"gone": 900}, nil)
	if err := svc.local.vaultPut(vaultRecord{VaultEntry: VaultEntry{
		Hash: "gone", Name: "删掉的种子", Site: "M-Team", Size: 10 << 30,
	}}); err != nil {
		t.Fatalf("vaultPut: %v", err)
	}

	got := svc.farmReport(nil, nil, &calcCtx{now: now}, now, 7)
	if len(got.Sites) != 1 || got.Sites[0].Site != "M-Team" || got.Sites[0].Uploaded != 800 {
		t.Fatalf("sites = %+v, want 归到 M-Team 的 800", got.Sites)
	}
	if len(got.Sites[0].Top) != 1 || !got.Sites[0].Top[0].Deleted {
		t.Fatalf("top = %+v, want 标记已删", got.Sites[0].Top)
	}
}

// TestFarmReportSurvivesTorrentRemoval 刷流种子的常态就是被删：它已经不在下载器里，
// 但采样时记下的站点归属必须让它那几天的流量仍然算在正确的站上。
func TestFarmReportSurvivesTorrentRemoval(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Unix(testBase, 0)
	prev := now.AddDate(0, 0, -1)

	// 种子还活着时：采一次读数与归属
	svc.local.recordSample(prev, map[string]int64{"h1": 100}, nil)
	svc.local.recordSites(map[string]string{"h1": "M-Team"})
	// 第二天它被刷流工具删掉之前又传了一段，然后就不在列表里了
	svc.local.recordSample(now, map[string]int64{"h1": 500}, nil)

	got := svc.farmReport(nil, nil, &calcCtx{now: now}, now, 7)
	if len(got.Sites) != 1 || got.Sites[0].Site != "M-Team" {
		t.Fatalf("sites = %+v, want 归到 M-Team", got.Sites)
	}
	if got.Sites[0].Uploaded != 400 {
		t.Fatalf("uploaded = %d, want 400（种子已删也要算进去）", got.Sites[0].Uploaded)
	}
	// 已删种的「现有颗数」为 0，但流量照样有
	if got.Sites[0].Count != 0 {
		t.Fatalf("count = %d, want 0（种子已不在下载器里）", got.Sites[0].Count)
	}
	if got.Sites[0].Top == nil || len(got.Sites[0].Top) != 1 || !got.Sites[0].Top[0].Deleted {
		t.Fatalf("top = %+v, want 一条且标记已删", got.Sites[0].Top)
	}
}

// TestFarmReportUnattributed 连归属都没有的增量必须单列出来，
// 静默丢掉会让「窗口上传」凭空少一截，用户还以为站点没出量。
func TestFarmReportUnattributed(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Unix(testBase, 0)
	prev := now.AddDate(0, 0, -1)
	// 只采了读数、没有归属（模拟归属落盘上线之前就删掉的种子）
	svc.local.recordSample(prev, map[string]int64{"ghost": 100}, nil)
	svc.local.recordSample(now, map[string]int64{"ghost": 900}, nil)

	got := svc.farmReport(nil, nil, &calcCtx{now: now}, now, 7)
	if len(got.Sites) != 0 {
		t.Fatalf("sites = %+v, want 空（没有可归属的站）", got.Sites)
	}
	if got.UnattributedUploaded != 800 {
		t.Fatalf("unattributedUp = %d, want 800", got.UnattributedUploaded)
	}
	if !strings.Contains(got.Note, "归属") {
		t.Fatalf("note = %q, want 说明未归属的原因", got.Note)
	}
}

// TestPruneHosts 归属跟着采样裁剪，不能无界增长
func TestPruneHosts(t *testing.T) {
	ls := newTestLocal(t)
	now := time.Unix(testBase, 0)
	ls.recordSample(now, map[string]int64{"keep": 100, "gone": 100}, nil)
	ls.recordSites(map[string]string{"keep": "A", "gone": "B"})
	if len(ls.hosts()) != 2 {
		t.Fatalf("hosts = %v, want 2", ls.hosts())
	}
	// 下一次采样已经看不到 gone：它的当日读数与归属都该被裁掉
	ls.recordSample(now, map[string]int64{"keep": 200}, nil)
	// 手工删掉 gone 在今天的读数，模拟「已经被裁掉的旧日期」
	delete(ls.sample.Days[dayKey(now)].Up, "gone")
	ls.recordSample(now, map[string]int64{"keep": 300}, nil)
	h := ls.hosts()
	if _, ok := h["gone"]; ok {
		t.Fatalf("hosts = %v, want gone 已裁剪", h)
	}
	if h["keep"] != "A" {
		t.Fatalf("hosts = %v, want keep→A", h)
	}
}

// TestFarmReportUpgradesHostToRuleName 采样时站点规则还没配，落盘的是 tracker 主机名；
// 之后补配规则，看板必须跟着显示规则名，否则同一个站在「站点分布」叫 M-Team、
// 在这里叫 tracker.m-team.io，用户会以为是两份数据。
func TestFarmReportUpgradesHostToRuleName(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Unix(testBase, 0)
	prev := now.AddDate(0, 0, -1)
	svc.local.recordSample(prev, map[string]int64{"h1": 100}, nil)
	svc.local.recordSample(now, map[string]int64{"h1": 500}, nil)
	svc.local.recordSites(map[string]string{"h1": "tracker.m-team.io"})

	profiles := []state.SiteProfile{{Name: "M-Team", Match: "m-team", Enabled: true}}
	got := svc.farmReport(nil, profiles, &calcCtx{now: now}, now, 7)
	if len(got.Sites) != 1 || got.Sites[0].Site != "M-Team" {
		t.Fatalf("sites = %+v, want 主机名升级成规则名 M-Team", got.Sites)
	}
}

// TestFarmReportKeepsHistoricalRuleName 归属一旦是规则名就不再改写：
// 规则改名不该把历史流量从 A 站挪到 B 站。
func TestFarmReportKeepsHistoricalRuleName(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Unix(testBase, 0)
	prev := now.AddDate(0, 0, -1)
	svc.local.recordSample(prev, map[string]int64{"h1": 100}, nil)
	svc.local.recordSample(now, map[string]int64{"h1": 500}, nil)
	svc.local.recordSites(map[string]string{"h1": "OldName"})

	profiles := []state.SiteProfile{{Name: "NewName", Match: "newname", Enabled: true}}
	got := svc.farmReport(nil, profiles, &calcCtx{now: now}, now, 7)
	if len(got.Sites) != 1 || got.Sites[0].Site != "OldName" {
		t.Fatalf("sites = %+v, want 保留历史归属 OldName", got.Sites)
	}
}

// TestSameDaySeedIsBooked 刷流的种子当天加、当天删：第二天再比对时它已经不在列表里，
// 只有采样时逐次累加才留得住这段上传。
func TestSameDaySeedIsBooked(t *testing.T) {
	ls := newTestLocal(t)
	now := time.Unix(testBase, 0)
	ls.recordSample(now.Add(-2*time.Minute), map[string]int64{"h1": 100}, nil)
	ls.recordSample(now, map[string]int64{"h1": 900}, nil)

	got := ls.dailyDeltas(now, 7)
	d, ok := got["h1"][dayKey(now)]
	if !ok || d.Up != 800 {
		t.Fatalf("同日增量 = %+v (ok=%v), want up=800", d, ok)
	}
	// 今日增量同理：不需要「昨天有采样」也立刻有数
	td := ls.todayDelta(now)
	if td.Known["h1"] != 800 || td.Total != 800 {
		t.Fatalf("todayDelta = %+v, want h1=800", td)
	}
}

// TestIncDoesNotDoubleCount 有前一日高水位时，逐次累加与高水位差会算出同一个数，
// 不能两份相加。
func TestIncDoesNotDoubleCount(t *testing.T) {
	ls := newTestLocal(t)
	now := time.Unix(testBase, 0)
	prev := now.AddDate(0, 0, -1)
	ls.recordSample(prev, map[string]int64{"h1": 100}, nil)
	ls.recordSample(now, map[string]int64{"h1": 500}, nil)

	got := ls.dailyDeltas(now, 7)
	if d := got["h1"][dayKey(now)]; d.Up != 400 {
		t.Fatalf("同日增量 = %+v, want 400（不是 800）", d)
	}
}

// TestIncSkipsLongGap 采样停了两个多小时：那一段无从判断真伪，不补进当天增量。
func TestIncSkipsLongGap(t *testing.T) {
	ls := newTestLocal(t)
	now := time.Unix(testBase, 0)
	ls.recordSample(now.Add(-3*time.Hour), map[string]int64{"h1": 100}, nil)
	ls.recordSample(now, map[string]int64{"h1": 900}, nil)

	got := ls.dailyDeltas(now, 7)
	if d, ok := got["h1"][dayKey(now)]; ok && d.Up != 0 {
		t.Fatalf("断档不该补算，得到 %+v", d)
	}
}

// ---------- 促销放大系数 ----------
func TestPromoOf(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	// 快照的保留策略以真实时钟为准（超过 180 天会被裁掉），所以这里不能用 testBase
	now := time.Now()
	// 两条快照：站点侧涨 2000，本地采到 1000 → 2 倍（典型 2x 上传）
	svc.snaps.add(SiteSnapshot{Site: "M-Team", At: now.AddDate(0, 0, -2).Unix(), Uploaded: 1000})
	svc.snaps.add(SiteSnapshot{Site: "M-Team", At: now.Unix(), Uploaded: 3000})
	deltas := map[string]map[string]SampleDelta{
		"h1": {dayKey(now): {Up: 1000}},
	}
	series := []string{dayKey(now.AddDate(0, 0, -2)), dayKey(now.AddDate(0, 0, -1)), dayKey(now)}
	siteOf := map[string]string{"h1": "M-Team"}
	promo, detail, note := svc.promoOf("M-Team", deltas, siteOf, nil, nil, series)
	if note != "" {
		t.Fatalf("不该有 note：%s", note)
	}
	if promo != 2 {
		t.Fatalf("promo = %v, want 2", promo)
	}
	if detail.SpanDays != 2 {
		t.Fatalf("span = %v, want 2 天", detail.SpanDays)
	}
}

func TestPromoOfIgnoresOtherSites(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Now()
	svc.snaps.add(SiteSnapshot{Site: "A", At: now.AddDate(0, 0, -2).Unix(), Uploaded: 1000})
	svc.snaps.add(SiteSnapshot{Site: "A", At: now.Unix(), Uploaded: 3000})
	deltas := map[string]map[string]SampleDelta{
		"a1": {dayKey(now): {Up: 1000}},
		"b1": {dayKey(now): {Up: 9000}}, // B 站流量不能稀释 A 站倍率
	}
	series := []string{dayKey(now.AddDate(0, 0, -2)), dayKey(now.AddDate(0, 0, -1)), dayKey(now)}
	promo, _, note := svc.promoOf("A", deltas, map[string]string{"a1": "A", "b1": "B"}, nil, nil, series)
	if note != "" || promo != 2 {
		t.Fatalf("promo=%v note=%q，want 2 且无 note", promo, note)
	}
}

func TestPromoOfExplainsWhyUnknown(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Now() // 同上：快照会按真实时钟裁剪
	deltas := map[string]map[string]SampleDelta{"h1": {dayKey(now): {Up: 1000}}}
	series := []string{dayKey(now.AddDate(0, 0, -3)), dayKey(now.AddDate(0, 0, -2)), dayKey(now.AddDate(0, 0, -1)), dayKey(now)}
	siteOf := map[string]string{"h1": "A"}

	// 只有一条快照
	svc.snaps.add(SiteSnapshot{Site: "A", At: now.Unix(), Uploaded: 5000})
	if _, _, note := svc.promoOf("A", deltas, siteOf, nil, nil, series); !strings.Contains(note, "只有一条") {
		t.Fatalf("单条快照 note = %q", note)
	}
	// 站点读数下降
	svc.snaps.add(SiteSnapshot{Site: "B", At: now.AddDate(0, 0, -3).Unix(), Uploaded: 5000})
	svc.snaps.add(SiteSnapshot{Site: "B", At: now.Unix(), Uploaded: 100})
	if _, _, note := svc.promoOf("B", deltas, siteOf, nil, nil, series); !strings.Contains(note, "下降") {
		t.Fatalf("读数下降 note = %q", note)
	}
	// 区间内本地没采到上传
	svc.snaps.add(SiteSnapshot{Site: "C", At: now.AddDate(0, 0, -2).Unix(), Uploaded: 100})
	svc.snaps.add(SiteSnapshot{Site: "C", At: now.Unix(), Uploaded: 900})
	if _, _, note := svc.promoOf("C", nil, siteOf, nil, nil, series); !strings.Contains(note, "没有采到") {
		t.Fatalf("无本地增量 note = %q", note)
	}
}
