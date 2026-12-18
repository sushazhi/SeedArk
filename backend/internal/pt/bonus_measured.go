package pt

import (
	"sort"
	"strings"

	"github.com/sushazhi/seedark/backend/internal/state"
)

// 实测时魔（快照差分）与「算不出来时怎么说」。
//
// 为什么需要这一层：站点页上那句「你当前每小时能获取」并不是所有站都能抓到的字段，
// MoviePilot 的站点统计只给**魔力余额**（`bonus`）。余额的差分 `(b₂−b₁)/Δh` 是唯一
// 与公式无关的口径——魔改站换了曲线也照样成立。它落在 `pt/site-snapshots.json` 里，
// 数据源每同步一次就多一个点。
//
// 这份逻辑有两个消费者：站点数据页的「时魔三通道」，以及概览「站点分布」表的时魔列。
// 两处必须读**同一份结论**——一边显示 12/h、另一边显示「—」就是 bug，而这也正是
// 「接了 MoviePilot，站点分布里的时魔还是不显示」的成因：那一列此前只认站点规则里的
// 口径（公式 / 抄录），数据源采到的读数根本没有出口。

// EngineMeasured 实测口径的展示键。**不是**站点规则里的可选项（SiteProfile.BonusEngine
// 只接受 none/nexusphp/manual）：它只在「没配口径、或配了但参数不齐」的站上顶替显示，
// 表示这个数来自数据源快照的差分，而不是本地复刻的估算。
const EngineMeasured = "measured"

// 实测值算不出来的原因码。界面据此说「还在积累」而不是干巴巴一个「—」：
// 用户刚接上数据源时看到的应该是「还差一条读数」，而不是「这功能没做」。
const (
	// MeasuredReasonNoBonus 有快照，但没有一条带魔力读数（站点不显示魔力，或 MP 没采到）
	MeasuredReasonNoBonus = "no-bonus"
	// MeasuredReasonOnePoint 只有一条带魔力读数的快照，没有第二个点可减
	MeasuredReasonOnePoint = "one-point"
	// MeasuredReasonShortWindow 两条读数相隔不足 measuredMinHours，差分噪声太大
	MeasuredReasonShortWindow = "short-window"
	// MeasuredReasonBonusDrop 期间魔力下降（兑换或赠送过），差分不再是做种收益
	MeasuredReasonBonusDrop = "bonus-drop"
)

// measuredMinHours 差分的最小跨度。站点页的魔力通常只给整数或一位小数，
// 两条读数挨得太近时，读数取整带来的误差会被放大成离谱的速率。
const measuredMinHours = 1.0

// measuredLongHours 登记时间轴上愿意平均的最长历史。MP 的站点数据一轮刷新才动一次，
// 窗口越长，刷新相位带来的偏差越小（偏差 ≈ 刷新周期 ÷ 窗口）；72 小时是这个折中：
// 再长就该怀疑站点规则变了，而不是继续把老历史平均进去。
const measuredLongHours = 72.0

// measuredBonus 单站实测时魔的结论。Reason 为空串才表示有值。
type measuredBonus struct {
	PerHour float64
	// Hours 差分跨度（小时）。Reason=short-window/bonus-drop 时也有值，
	// 界面要能说清「两条读数只隔了 0.4 小时」
	Hours float64
	// Points 该站带魔力读数的快照条数（0/1/≥2），用来解释「还差几条」
	Points int
	Reason string
	// BySource 分母用的是**数据源自己的采集时间**（SourceAt），不是我们登记的时间（At）。
	//
	// 为什么必须分开记：我们每 30 分钟同步一次，而 MoviePilot 可能一天才刷一次站点数据。
	// 刷新的那一刻，Δ魔力 是**一整天**的，可我们两次登记只隔了 30 分钟——拿登记时间当分母，
	// 实测值会被放大成 24 倍（24h 的收益 ÷ 1h）。按采集时间算，分母才是收益真正累积的时长。
	// 界面据此在提示里写清「分母是采集时间差」，这是两条口径里唯一站得住的那条。
	BySource bool
}

// measuredBonusOfSite 从该站的快照历史里取最近两条带魔力读数的快照做差分。
//
// 只认 Bonus>0：手工登记时没填魔力的那条不参与，避免把「没填」当成读数 0。
// 与 Snapshots() 的 diff 用同一把尺子（同一个函数），不允许两处各写一份。
//
// x 轴（分母）按优先级选：
//  1. 至少有两条快照带数据源采集时间（SourceAt）→ 用 SourceAt。它是「这份读数什么时候
//     采的」，与我们的同步节奏无关；同一个 Δ魔力 只有除以它才是真实的每小时收益。
//  2. 否则退回登记时间（At）——手工登记的条目只有这个时间可用，历史数据也没有 SourceAt。
//
// 刻意**不依赖历史数组的顺序**：内存里的快照由 add() 追加后按时间倒序裁剪，
// 但刚加载自磁盘的文件、导入的文件都可能是任意顺序。按出现顺序取「前两条」，
// 反序的文件会算出一个负的 Δh 和一个假的「魔力下降」。
func measuredBonusOfSite(history []SiteSnapshot, site string) measuredBonus {
	var withSource, withAt []SiteSnapshot
	for _, h := range history {
		if h.Site != site || h.Bonus <= 0 {
			continue
		}
		withAt = append(withAt, h)
		if h.SourceAt > 0 {
			withSource = append(withSource, h)
		}
	}
	m := measuredBonus{Points: len(withAt)}
	switch {
	case m.Points == 0:
		m.Reason = MeasuredReasonNoBonus
		return m
	case len(withSource) >= 2:
		m.BySource = true
		return measuredFinish(m, withSource, func(h SiteSnapshot) int64 { return h.SourceAt })
	case m.Points == 1:
		m.Reason = MeasuredReasonOnePoint
		return m
	}
	return measuredFinish(m, withAt, func(h SiteSnapshot) int64 { return h.At })
}

// measuredFinish 在给定时间轴上取一对点做差分。
//
// 两条时间轴的取点策略不同，因为误差来源不同：
//
//	采集时间（SourceAt）：它精确对应「这份读数是什么时候采的」。取最新一条 ≥1 小时的，
//	  窗口尽量短，反应快且没有系统偏差。
//	登记时间（At，历史数据/或对方没给采集时间）：只能看到「我们什么时候记的」。
//	  MP 的缓存往往一轮刷新才动一次，短窗口会把一整天收益除以一小时（实测出过
//	  2500/h 这种数）。魔力是单调累积量，于是拿**整段不回退的历史**平均（封顶 72 小时），
//	  把刷新相位造成的偏差压到「刷新周期 ÷ 窗口」的量级。
//
// 两种情况都遵守：同一时刻的重复读数（心跳写的）只算一个点；最新一条比上一条低
// = 期间花过（兑换/赠送），直接报 bonus-drop，不硬算。
func measuredFinish(m measuredBonus, list []SiteSnapshot, key func(SiteSnapshot) int64) measuredBonus {
	return measuredFinishUnique(m, uniqByTime(list, key), key)
}

// measuredFinishInPlace sorts and deduplicates an owned per-site slice without allocating
// another full copy. The grouped history passed here is private to this calculation.
func measuredFinishInPlace(m measuredBonus, list []SiteSnapshot, key func(SiteSnapshot) int64) measuredBonus {
	sort.SliceStable(list, func(i, j int) bool { return key(list[i]) < key(list[j]) })
	uniq := list[:0]
	for _, h := range list {
		if n := len(uniq); n > 0 && key(uniq[n-1]) == key(h) {
			uniq[n-1] = h
			continue
		}
		uniq = append(uniq, h)
	}
	return measuredFinishUnique(m, uniq, key)
}

func measuredFinishUnique(m measuredBonus, uniq []SiteSnapshot, key func(SiteSnapshot) int64) measuredBonus {
	if len(uniq) < 2 {
		m.Reason = MeasuredReasonOnePoint
		return m
	}
	cur := uniq[len(uniq)-1]
	prev := uniq[len(uniq)-2]
	if cur.Bonus < prev.Bonus {
		m.Hours = gapHours(cur, prev, key)
		m.Reason = MeasuredReasonBonusDrop
		return m
	}
	base := prev
	if m.BySource {
		for i := len(uniq) - 2; i >= 0; i-- {
			if gapHours(cur, uniq[i], key) >= measuredMinHours {
				base = uniq[i]
				break
			}
		}
	} else {
		base = monotoneBase(uniq, key)
	}
	m.Hours = gapHours(cur, base, key)
	if m.Hours < measuredMinHours {
		m.Reason = MeasuredReasonShortWindow
		return m
	}
	m.PerHour = (cur.Bonus - base.Bonus) / m.Hours
	return m
}

// uniqByTime 按时间轴排序并合并同一时刻的重复读数（保留该时刻最后一条）。
// 列表顺序任意：刚加载自磁盘或导入的文件可能不是倒序的。
func uniqByTime(list []SiteSnapshot, key func(SiteSnapshot) int64) []SiteSnapshot {
	sorted := make([]SiteSnapshot, len(list))
	copy(sorted, list)
	sort.SliceStable(sorted, func(i, j int) bool { return key(sorted[i]) < key(sorted[j]) })
	out := make([]SiteSnapshot, 0, len(sorted))
	for _, h := range sorted {
		if n := len(out); n > 0 && key(out[n-1]) == key(h) {
			out[n-1] = h
			continue
		}
		out = append(out, h)
	}
	return out
}

// gapHours 两点在时间轴上的间隔（小时）。
func gapHours(cur, prev SiteSnapshot, key func(SiteSnapshot) int64) float64 {
	return float64(key(cur)-key(prev)) / 3600
}

// monotoneBase 登记时间轴上「不回退」段里最早的那一点（封顶 measuredLongHours）。
// 遇到一次下降就停：那之前的收益已经被花掉一部分，再往前算会低估速率。
func monotoneBase(uniq []SiteSnapshot, key func(SiteSnapshot) int64) SiteSnapshot {
	cur := uniq[len(uniq)-1]
	maxBack := int64(measuredLongHours * 3600)
	base := uniq[len(uniq)-2]
	for i := len(uniq) - 2; i >= 0; i-- {
		if uniq[i].Bonus > uniq[i+1].Bonus {
			break
		}
		if key(cur)-key(uniq[i]) > maxBack {
			break
		}
		base = uniq[i]
	}
	return base
}

// measuredBonusBySite 按站点算出实测时魔，并把同一份结论挂到它的各种写法上。
//
// 为什么要挂多份：MoviePilot 里的站点名是显示名（`M-Team`，用户可以改成中文），
// 下载器 tracker 是 `kp.m-team.cc`；命中站点规则时快照的 key 已经是规则名，
// 没命中时两边就是两套命名。实测值必须能按「规则名 / 归一化主机名 / 数据源给的域名」
// 都查得到，否则站点分布那一行永远显示「—」。
func (s *Service) measuredBonusBySite(profiles []state.SiteProfile) map[string]measuredBonus {
	return measuredBonusBySiteFromHistory(s.snaps.all(), s.snaps.latest(), profiles)
}

// measuredBonusBySiteFromHistory 先按站点分组历史，再逐站计算，避免每个站点都扫描全量历史。
// measuredBonusOfGroupedSite consumes a private, already site-filtered history slice.
// It avoids copying the same snapshots into withAt, withSource and uniq slices.
func measuredBonusOfGroupedSite(history []SiteSnapshot) measuredBonus {
	m := measuredBonus{Points: len(history)}
	if m.Points == 0 {
		m.Reason = MeasuredReasonNoBonus
		return m
	}
	sourceCount := 0
	for _, h := range history {
		if h.SourceAt > 0 {
			sourceCount++
		}
	}
	if sourceCount >= 2 {
		m.BySource = true
		withSource := history[:0]
		for _, h := range history {
			if h.SourceAt > 0 {
				withSource = append(withSource, h)
			}
		}
		return measuredFinishInPlace(m, withSource, func(h SiteSnapshot) int64 { return h.SourceAt })
	}
	if m.Points == 1 {
		m.Reason = MeasuredReasonOnePoint
		return m
	}
	return measuredFinishInPlace(m, history, func(h SiteSnapshot) int64 { return h.At })
}

// measuredBonusBySiteFromHistory 先按站点分组历史，再逐站计算，避免每个站点都扫描全量历史。
func measuredBonusBySiteFromHistory(history []SiteSnapshot, latest map[string]SiteSnapshot, profiles []state.SiteProfile) map[string]measuredBonus {
	// Count first so each site's owned slice is allocated once at its exact capacity.
	counts := make(map[string]int, len(latest))
	for _, snap := range history {
		if snap.Bonus > 0 {
			if _, exists := latest[snap.Site]; exists {
				counts[snap.Site]++
			}
		}
	}
	historyBySite := make(map[string][]SiteSnapshot, len(counts))
	for site, count := range counts {
		historyBySite[site] = make([]SiteSnapshot, 0, count)
	}
	for _, snap := range history {
		if snap.Bonus <= 0 {
			continue
		}
		if group, exists := historyBySite[snap.Site]; exists {
			historyBySite[snap.Site] = append(group, snap)
		}
	}
	out := make(map[string]measuredBonus, len(latest))
	for site, snap := range latest {
		m := measuredBonusOfGroupedSite(historyBySite[site])
		out[site] = m
		// 规范名（有规则就是规则名，否则是归一化主机名）
		if canon := state.ResolveSiteName(profiles, site); canon != "" && canon != site {
			if _, exists := out[canon]; !exists {
				out[canon] = m
			}
		}
		// 数据源给的域名：站点名被改成中文别名时，只有这一层能对上 tracker 主机
		if d := strings.TrimSpace(snap.Domain); d != "" && d != site {
			if _, exists := out[d]; !exists {
				out[d] = m
			}
			if canon := state.ResolveSiteName(profiles, d); canon != "" && canon != site {
				if _, exists := out[canon]; !exists {
					out[canon] = m
				}
			}
		}
		if p, ok := matchProfile(profiles, site); ok && strings.TrimSpace(p.Name) != "" && p.Name != site {
			if _, exists := out[p.Name]; !exists {
				out[p.Name] = m
			}
		}
	}
	return out
}

// measuredIndex 实测值的查表器：精确名 → 归一化名 → 唯一的归一化包含关系。
//
// 最后一步是给「没配站点规则的站」用的：MP 叫「M-Team」、tracker 可能叫
// `m-team.io` 或 `kp.m-team.cc`，归一后是 `mteam` / `mteamio` / `kpmteamcc`——
// 前缀对不上子域，所以判据是「一边包含另一边」。只在前两步都落空时才用，
// 且要求命中唯一（多个候选就放弃）——宁可显示「—」，也不能把别的站的时魔安到这站上。
type measuredIndex struct {
	exact map[string]measuredBonus
	byKey map[string]measuredBonus
	keys  []string
}

func newMeasuredIndex(m map[string]measuredBonus) *measuredIndex {
	ix := &measuredIndex{
		exact: make(map[string]measuredBonus, len(m)),
		byKey: make(map[string]measuredBonus, len(m)),
		keys:  make([]string, 0, len(m)),
	}
	ambiguous := map[string]bool{}
	for k, v := range m {
		ix.exact[k] = v
		key := siteNameKey(k)
		if key == "" {
			continue
		}
		if prev, dup := ix.byKey[key]; dup {
			// 同一个站会有多个写法（`M-Team` 与它的规范名 `m-team`），归一键相同、
			// 值也相同，这不是冲突；只有值不同才是不敢猜的冲突。
			if prev != v {
				ambiguous[key] = true
			}
			continue
		}
		ix.byKey[key] = v
		ix.keys = append(ix.keys, key)
	}
	for key := range ambiguous {
		delete(ix.byKey, key)
	}
	sort.Strings(ix.keys)
	return ix
}

// lookup 按候选名找实测值（names 依次为规则名、站点分布行里的站名）。
func (ix *measuredIndex) lookup(names ...string) (measuredBonus, bool) {
	if ix == nil {
		return measuredBonus{}, false
	}
	for _, n := range names {
		if n == "" {
			continue
		}
		if v, ok := ix.exact[n]; ok {
			return v, true
		}
	}
	for _, n := range names {
		if key := siteNameKey(n); key != "" {
			if v, ok := ix.byKey[key]; ok {
				return v, true
			}
		}
	}
	for _, n := range names {
		key := siteNameKey(n)
		if len([]rune(key)) < 4 {
			continue
		}
		var hit measuredBonus
		matched := 0
		for _, k := range ix.keys {
			if len([]rune(k)) < 4 {
				continue
			}
			v, ok := ix.byKey[k]
			if !ok {
				continue
			}
			// 包含而不是前缀：`kp.m-team.cc` 归一成 `kpmteamcc`，`M-Team` 是 `mteam`，
			// 只有子串关系能把它们连起来（`tracker.` / `kp.` 这类子域前缀太常见了）。
			if strings.Contains(k, key) || strings.Contains(key, k) {
				hit = v
				matched++
				if matched > 1 {
					break
				}
			}
		}
		if matched == 1 {
			return hit, true
		}
	}
	return measuredBonus{}, false
}

// siteNameKey 站点名的宽松归一：小写、只留字母数字。
// 只用于「精确匹配落空之后」的兜底，不参与任何显示或规则匹配。
func siteNameKey(s string) string {
	var b strings.Builder
	for _, r := range strings.ToLower(strings.TrimSpace(s)) {
		if (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') {
			b.WriteRune(r)
		}
	}
	return b.String()
}

// siteBonusValue 单站在概览里的时魔展示值。
type siteBonusValue struct {
	PerHour    float64
	CapPerHour float64
	// Engine none/nexusphp/manual/measured；OK=false 时只用于说明原因
	Engine string
	OK     bool
	// Reason/Hours/Points 配了口径却算不出、或没配口径时，数据源实测卡在哪一步；
	// Reason 为空才表示 OK（此时 Hours 是差分跨度）
	Reason string
	Hours  float64
	Points int
	// BySource 差分分母用的是数据源采集时间而不是登记时间（见 measuredBonus.BySource）
	BySource bool
}

// bonusForSite 单站时魔的展示值：先按站点规则的口径算，算不出再退回数据源实测。
//
// 优先级刻意是「配置优先」而不是「实测优先」：规则里的公式/抄录值是用户对着站点页
// 校准过的，且不受快照时间跨度影响；实测是**兜底**，专门用来覆盖「这个站根本没配规则」
// 与「配了但参数不齐」两种情形。显式声明「该站没有时魔」（engine=none）的站也不退回——
// 用户的判断优先，不能被一个偶然有读数的数据源推翻。
func (s *Service) bonusForSite(p state.SiteProfile, cc *calcCtx, ix *measuredIndex, site string) siteBonusValue {
	if p.Name != "" {
		if ph, cap, engine, ok := s.bonusActualOf(p, cc); ok {
			return siteBonusValue{PerHour: ph, CapPerHour: cap, Engine: engine, OK: true}
		}
		if state.BonusEngineOf(p) == state.BonusEngineNone {
			return siteBonusValue{}
		}
	}
	m, has := ix.lookup(site, p.Name)
	if !has {
		return siteBonusValue{}
	}
	v := siteBonusValue{Reason: m.Reason, Hours: m.Hours, Points: m.Points, BySource: m.BySource}
	if m.Reason == "" {
		v.PerHour = m.PerHour
		v.Engine = EngineMeasured
		v.OK = true
	}
	return v
}
