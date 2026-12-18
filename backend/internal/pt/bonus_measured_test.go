package pt

import (
	"testing"
	"time"

	"github.com/sushazhi/seedark/backend/internal/state"
)

// 实测时魔（快照差分）与「没配口径时退回实测」的口径测试。
//
// 这一组的来由：用户接上 MoviePilot 数据源后，概览「站点分布」的时魔列仍然显示「—」。
// 原因是那一列此前只认站点规则里的口径（公式 / 抄录），数据源采到的魔力读数只喂给了
// 站点数据页的「时魔三通道」。下面几条把「读数够不够 → 出不出数 → 出哪个数」钉死。

func floatDiff(a, b float64) float64 {
	if a > b {
		return a - b
	}
	return b - a
}

func TestMeasuredBonusOfSite(t *testing.T) {
	base := time.Unix(testBase, 0).Unix()
	// 历史按时间倒序（snapStore 的排序约定），第一条是最近的
	snap := func(at int64, bonus float64) SiteSnapshot {
		return SiteSnapshot{Site: "M-Team", At: at, Bonus: bonus}
	}
	cases := []struct {
		name    string
		history []SiteSnapshot
		want    measuredBonus
	}{
		{
			name:    "没有快照",
			history: nil,
			want:    measuredBonus{Reason: MeasuredReasonNoBonus},
		},
		{
			name:    "有快照但没有魔力读数（没填或站点不显示魔力）",
			history: []SiteSnapshot{{Site: "M-Team", At: base}, {Site: "M-Team", At: base - 3600}},
			want:    measuredBonus{Reason: MeasuredReasonNoBonus},
		},
		{
			name:    "只有一条读数：差一个点，不能拿 0 当分母",
			history: []SiteSnapshot{snap(base, 1200)},
			want:    measuredBonus{Points: 1, Reason: MeasuredReasonOnePoint},
		},
		{
			name:    "两条读数相隔不足 1 小时：噪声太大，判不可比",
			history: []SiteSnapshot{snap(base, 1210), snap(base-30*60, 1200)},
			want:    measuredBonus{Points: 2, Hours: 0.5, Reason: MeasuredReasonShortWindow},
		},
		{
			name:    "魔力下降：期间兑换过，差分不是做种收益",
			history: []SiteSnapshot{snap(base, 900), snap(base-2*3600, 1200)},
			want:    measuredBonus{Points: 2, Hours: 2, Reason: MeasuredReasonBonusDrop},
		},
		{
			name:    "两条读数相隔 2 小时：120 点差 = 60/h",
			history: []SiteSnapshot{snap(base, 1320), snap(base-2*3600, 1200)},
			want:    measuredBonus{Points: 2, Hours: 2, PerHour: 60},
		},
		{
			name: "中间没填魔力的快照不参与差分（不能把「没填」当读数 0）",
			history: []SiteSnapshot{
				snap(base, 1320),
				{Site: "M-Team", At: base - 3600}, // 手工登记没填魔力
				snap(base-2*3600, 1200),
			},
			want: measuredBonus{Points: 2, Hours: 2, PerHour: 60},
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got := measuredBonusOfSite(tc.history, "M-Team")
			if got.Reason != tc.want.Reason {
				t.Fatalf("Reason = %q, want %q", got.Reason, tc.want.Reason)
			}
			if got.Points != tc.want.Points {
				t.Errorf("Points = %d, want %d", got.Points, tc.want.Points)
			}
			if floatDiff(got.Hours, tc.want.Hours) > 1e-9 {
				t.Errorf("Hours = %v, want %v", got.Hours, tc.want.Hours)
			}
			if floatDiff(got.PerHour, tc.want.PerHour) > 1e-9 {
				t.Errorf("PerHour = %v, want %v", got.PerHour, tc.want.PerHour)
			}
		})
	}
}

// MoviePilot 的站点名是「M-Team」，tracker 主机是「m-team.io」；没配站点规则时
// 两边对不上，概览就取不到实测值。归一化兜底必须能补上，但不能乱补。
func TestMeasuredIndexLookup(t *testing.T) {
	ix := newMeasuredIndex(map[string]measuredBonus{
		"M-Team": {PerHour: 47.7, Hours: 6, Points: 2},
		"tjupt":  {PerHour: 108, Hours: 6, Points: 2},
	})
	cases := []struct {
		name  string
		names []string
		want  bool
		value float64
	}{
		{"精确名", []string{"M-Team"}, true, 47.7},
		{"tracker 主机名按归一化前缀命中", []string{"", "m-team.io"}, true, 47.7},
		{"规则名与主机名都给时用规则名", []string{"tjupt", "tjupt.org"}, true, 108},
		{"完全不认识的站不给数", []string{"springsunday.net"}, false, 0},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got, ok := ix.lookup(tc.names...)
			if ok != tc.want {
				t.Fatalf("lookup(%v) ok = %v, want %v", tc.names, ok, tc.want)
			}
			if ok && floatDiff(got.PerHour, tc.value) > 1e-9 {
				t.Errorf("PerHour = %v, want %v", got.PerHour, tc.value)
			}
		})
	}

	// 前缀命中多个站时必须放弃：把 A 站的时魔安到 B 站上比显示「—」更糟
	ambiguous := newMeasuredIndex(map[string]measuredBonus{
		"M-Team.io": {PerHour: 1, Points: 2},
		"M-Team.cc": {PerHour: 2, Points: 2},
	})
	if _, ok := ambiguous.lookup("mteam"); ok {
		t.Error("前缀命中多个站时应放弃，不能猜一个")
	}

	// 两个站点名归一到同一个键时同样放弃（归一表里删掉，不让后写的那条覆盖）
	dup := newMeasuredIndex(map[string]measuredBonus{
		"M-Team": {PerHour: 1, Points: 2},
		"m team": {PerHour: 2, Points: 2},
	})
	if _, ok := dup.lookup("m.team"); ok {
		t.Error("归一键冲突时不该出数")
	}
}

// bonusForSite 的优先级：规则口径优先，算不出来才退回实测；显式「该站没有时魔」不退回。
func TestBonusForSiteFallsBackToMeasured(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	formula := state.SiteProfile{
		Name: "公式站", Enabled: true,
		BonusN0: 7, BonusB0: 50, BonusL: 300, BonusT0Weeks: 4, BonusPerSeeding: 0.1, BonusMaxSeeding: 50,
	}
	cc := &calcCtx{bonus: map[string]bonusCtx{
		"公式站": {hasParams: true, sumA: 300, count: 10, perCount: 10},
	}}
	ix := newMeasuredIndex(map[string]measuredBonus{
		"公式站": {PerHour: 99, Hours: 6, Points: 2},
		"实测站": {PerHour: 12.5, Hours: 6, Points: 2},
	})

	// ① 配了口径且参数齐全：出公式值，不被实测覆盖
	got := svc.bonusForSite(formula, cc, ix, "公式站")
	if !got.OK || got.Engine != state.BonusEngineNexusPHP {
		t.Fatalf("配了口径应走公式，got %+v", got)
	}
	if want := bonusTotalFrom(formula, 300, 10); floatDiff(got.PerHour, want) > 1e-9 {
		t.Errorf("公式值 = %v, want %v", got.PerHour, want)
	}

	// ② 没配站点规则：退回实测值，并把口径标成 measured
	none := state.SiteProfile{}
	got = svc.bonusForSite(none, cc, ix, "实测站")
	if !got.OK || got.Engine != EngineMeasured || floatDiff(got.PerHour, 12.5) > 1e-9 {
		t.Fatalf("没配口径应退回数据源实测，got %+v", got)
	}
	if floatDiff(got.Hours, 6) > 1e-9 {
		t.Errorf("实测窗口 = %v, want 6h", got.Hours)
	}

	// ③ 配了口径但参数不齐（例如只填了 B0）：同样退回实测。
	// cc 里的 hasParams 是 bonusCtxBySite 按同一份规则算出来的，这里如实模拟「不齐」。
	broken := formula
	broken.BonusL = 0
	brokenCC := &calcCtx{bonus: map[string]bonusCtx{"公式站": {hasParams: false}}}
	got = svc.bonusForSite(broken, brokenCC, ix, "公式站")
	if !got.OK || got.Engine != EngineMeasured || floatDiff(got.PerHour, 99) > 1e-9 {
		t.Fatalf("参数不齐应退回实测，got %+v", got)
	}

	// ④ 显式声明「该站没有时魔」：即使数据源有读数也不退回（用户的判断优先）
	noBonus := formula
	noBonus.BonusEngine = state.BonusEngineNone
	if got = svc.bonusForSite(noBonus, cc, ix, "公式站"); got.OK {
		t.Fatalf("engine=none 不该出数，got %+v", got)
	}

	// ⑤ 有数据源但读数还不够：带回原因码，界面据此说「还在积累」
	ixPending := newMeasuredIndex(map[string]measuredBonus{
		"实测站": {Points: 1, Reason: MeasuredReasonOnePoint},
	})
	got = svc.bonusForSite(none, cc, ixPending, "实测站")
	if got.OK || got.Reason != MeasuredReasonOnePoint || got.Points != 1 {
		t.Fatalf("只有一条读数时应带回原因，got %+v", got)
	}
}

// 整条链路：快照落盘 → 差分 → 站点分布行的 tracker 主机名取到值。
// MoviePilot 写进来的是站点名（M-Team），下载器给的是主机名（m-team.io），
// 中间那一步必须能对上，否则「接了数据源但时魔还是不显示」。
func TestMeasuredBonusChainFromSnapshots(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	// 用真实时钟：快照保留窗口是「最近 180 天」，固定基准时间会被裁掉
	now := time.Now()
	if _, err := svc.snaps.add(SiteSnapshot{Site: "M-Team", At: now.Add(-6 * time.Hour).Unix(), Bonus: 1000}); err != nil {
		t.Fatalf("add: %v", err)
	}
	if _, err := svc.snaps.add(SiteSnapshot{Site: "M-Team", At: now.Unix(), Bonus: 1400}); err != nil {
		t.Fatalf("add: %v", err)
	}
	ix := newMeasuredIndex(svc.measuredBonusBySite(nil))
	v := svc.bonusForSite(state.SiteProfile{}, &calcCtx{}, ix, "m-team.io")
	if !v.OK || v.Engine != EngineMeasured {
		t.Fatalf("应出实测值，got %+v", v)
	}
	if want := 400.0 / 6; floatDiff(v.PerHour, want) > 1e-9 {
		t.Errorf("实测值 = %v, want %v", v.PerHour, want)
	}
	if floatDiff(v.Hours, 6) > 1e-9 {
		t.Errorf("窗口 = %v, want 6h", v.Hours)
	}
}

// ---------- 实测时魔的分母：采集时间 vs 登记时间 ----------

// 同步比数据源刷新快，是接了 MoviePilot 之后最常见的情况：我们每 30 分钟同步一次，
// 而 MP 一天才刷一次站点数据。刷新那一刻 Δ魔力 是一整天的，可两次登记只隔半小时。
// 拿登记时间当分母，实测值会被放大成 24 倍；必须用数据源自己的采集时间。
func TestMeasuredBonusUsesSourceTime(t *testing.T) {
	now := time.Unix(1_800_000_000, 0).Unix()
	history := []SiteSnapshot{
		{Site: "M-Team", At: now, SourceAt: now - 3600, Bonus: 1300},
		{Site: "M-Team", At: now - 5400, SourceAt: now - 25*3600, Bonus: 1000},
	}
	m := measuredBonusOfSite(history, "M-Team")
	if !m.BySource {
		t.Fatal("两条都带采集时间时应按采集时间做分母")
	}
	if floatDiff(m.Hours, 24) > 1e-9 {
		t.Fatalf("跨度应按采集时间算成 24h，得到 %v（按登记时间会算成 1.5h）", m.Hours)
	}
	if want := 300.0 / 24; floatDiff(m.PerHour, want) > 1e-9 {
		t.Fatalf("实测值 = %v，want %v（按登记时间会算成 200/h）", m.PerHour, want)
	}
}

// 心跳写出来的点与上一条的采集时间完全相同：不能拿它当「上一秒」，
// 否则 Δ魔力 恒为 0，实测永远显示 0/h。
func TestMeasuredBonusSourceSkipsHeartbeatDuplicates(t *testing.T) {
	now := time.Unix(1_800_000_000, 0).Unix()
	history := []SiteSnapshot{
		{Site: "A", At: now, SourceAt: now - 3600, Bonus: 1300},        // 心跳：数据没刷新
		{Site: "A", At: now - 3600, SourceAt: now - 3600, Bonus: 1300}, // 刷新那一刻
		{Site: "A", At: now - 2*3600, SourceAt: now - 25*3600, Bonus: 1000},
	}
	m := measuredBonusOfSite(history, "A")
	if m.Reason != "" {
		t.Fatalf("应算出值，得到 reason=%q", m.Reason)
	}
	if floatDiff(m.Hours, 24) > 1e-9 || floatDiff(m.PerHour, 300.0/24) > 1e-9 {
		t.Fatalf("应跳过同采集时间的心跳点，得到 hours=%v perHour=%v", m.Hours, m.PerHour)
	}
}

// 历史数据（或手工登记）没有采集时间：退回登记时间，口径标成非 source。
func TestMeasuredBonusFallsBackToRegisteredTime(t *testing.T) {
	now := time.Unix(1_800_000_000, 0).Unix()
	history := []SiteSnapshot{
		{Site: "A", At: now, SourceAt: now - 3600, Bonus: 1320},
		{Site: "A", At: now - 2*3600, Bonus: 1200}, // 手工登记，没有 SourceAt
	}
	m := measuredBonusOfSite(history, "A")
	if m.BySource {
		t.Fatal("只有一条带采集时间时不能按采集时间做分母")
	}
	if floatDiff(m.Hours, 2) > 1e-9 || floatDiff(m.PerHour, 60) > 1e-9 {
		t.Fatalf("应退回登记时间，得到 hours=%v perHour=%v", m.Hours, m.PerHour)
	}
}

// 数据源刷新很密（每 10 分钟一次）时，若只取相邻两点，窗口只有几分钟，差分噪声大到
// 只能判「不可比」——实测值反而永远出不来。取点时往前够 1 小时，口径不变、噪声变小。
func TestMeasuredBonusWidensShortWindows(t *testing.T) {
	now := time.Unix(1_800_000_000, 0).Unix()
	// 收益按 60/h 线性累积：4 小时前 1000、1.5 小时前 1150、20 分钟前 1220
	history := []SiteSnapshot{
		{Site: "A", At: now, SourceAt: now - 1200, Bonus: 1220},
		{Site: "A", At: now - 600, SourceAt: now - 5400, Bonus: 1150},
		{Site: "A", At: now - 1200, SourceAt: now - 4*3600, Bonus: 1000},
	}
	m := measuredBonusOfSite(history, "A")
	if m.Reason != "" {
		t.Fatalf("应能算出值（往前够 1 小时取点），得到 reason=%q hours=%v", m.Reason, m.Hours)
	}
	// 最新点 20 分钟前，往前够 1 小时取到 1.5 小时前那条：窗口 1.167h，70 点 → 60/h
	if floatDiff(m.Hours, 7.0/6) > 1e-9 {
		t.Fatalf("窗口应放宽到 1.167 小时，得到 %v", m.Hours)
	}
	if floatDiff(m.PerHour, 60) > 1e-9 {
		t.Fatalf("实测值 = %v，want 60", m.PerHour)
	}
}

// MP 的站点数据一轮刷新才动一次：数值平一整天，然后一次跳上去。取「相邻两条」会把
// 一整天的收益除以一小时（表格里那种 2500/h 就是这么来的）。登记时间轴上必须拿整段
// 不回退的历史平均，偏差才被压到「刷新周期 ÷ 窗口」。
func TestMeasuredBonusLongWindowOnRegisteredAxis(t *testing.T) {
	now := time.Unix(1_800_000_000, 0).Unix()
	history := []SiteSnapshot{
		{Site: "A", At: now, Bonus: 1240},
		{Site: "A", At: now - 3600, Bonus: 1000},
		{Site: "A", At: now - 12*3600, Bonus: 1000},
		{Site: "A", At: now - 30*3600, Bonus: 1000},
	}
	m := measuredBonusOfSite(history, "A")
	if m.BySource {
		t.Fatal("没有采集时间时应走登记时间轴")
	}
	if floatDiff(m.Hours, 30) > 1e-9 {
		t.Fatalf("应拿整段历史平均（30 小时），得到 %v（旧口径 1 小时会算成 240/h）", m.Hours)
	}
	if floatDiff(m.PerHour, 8) > 1e-9 {
		t.Fatalf("实测值 = %v，want 8（240 点 ÷ 30 小时）", m.PerHour)
	}
}

// 期间花过一次（魔力下降）：只平均那之后的段，不把被花掉的收益算进去，
// 也不把这次下降判成「不可比」——之后的增长仍是真实的做种收益。
func TestMeasuredBonusResetsAfterSpend(t *testing.T) {
	now := time.Unix(1_800_000_000, 0).Unix()
	history := []SiteSnapshot{
		{Site: "A", At: now, Bonus: 600},
		{Site: "A", At: now - 10*3600, Bonus: 500}, // 兑换后回落的点
		{Site: "A", At: now - 20*3600, Bonus: 1200},
	}
	m := measuredBonusOfSite(history, "A")
	if m.Reason != "" {
		t.Fatalf("回落之后仍有增长，应能算出值，得到 reason=%q", m.Reason)
	}
	if floatDiff(m.Hours, 10) > 1e-9 || floatDiff(m.PerHour, 10) > 1e-9 {
		t.Fatalf("应只平均回落之后那段：hours=%v perHour=%v（want 10 / 10）", m.Hours, m.PerHour)
	}
}

// 最新一条就是下降本身：差值不再是做种收益，如实报 bonus-drop。
func TestMeasuredBonusLatestDrop(t *testing.T) {
	now := time.Unix(1_800_000_000, 0).Unix()
	history := []SiteSnapshot{
		{Site: "A", At: now, Bonus: 400},
		{Site: "A", At: now - 2*3600, Bonus: 1000},
	}
	m := measuredBonusOfSite(history, "A")
	if m.Reason != MeasuredReasonBonusDrop {
		t.Fatalf("最新一条下降应报 bonus-drop，得到 %q", m.Reason)
	}
}


func TestMeasuredBonusBySiteGroupsHistoryWithoutChangingResults(t *testing.T) {
	now := int64(1_800_000_000)
	history := []SiteSnapshot{
		{Site: "A", At: now - 2*3600, SourceAt: now - 3*3600, Bonus: 100},
		{Site: "B", At: now - 2*3600, SourceAt: now - 3*3600, Bonus: 200},
		{Site: "A", At: now, SourceAt: now - 3600, Bonus: 160},
		{Site: "B", At: now, SourceAt: now - 3600, Bonus: 260},
		{Site: "A", At: now + 1, Bonus: 0},
	}
	latest := map[string]SiteSnapshot{
		"A": {Site: "A", Domain: "a.example", At: now + 1},
		"B": {Site: "B", Domain: "b.example", At: now},
	}
	got := measuredBonusBySiteFromHistory(history, latest, nil)
	for site := range latest {
		want := measuredBonusOfSite(history, site)
		if got[site] != want {
			t.Errorf("%s measured result = %+v, want %+v", site, got[site], want)
		}
	}
	if got["a.example"] != got["A"] || got["b.example"] != got["B"] {
		t.Fatalf("domain aliases must retain the same measured result: %+v", got)
	}
}
