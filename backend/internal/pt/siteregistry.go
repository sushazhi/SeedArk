package pt

import (
	"context"
	"fmt"
	"sort"
	"strings"
	"time"

	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/state"
)

// 站点对照表（tracker 主机 ↔ 站点）。
//
// 为什么需要它：同一个站的 announce 域往往不止一个（`m-team.cc` / `tracker.m-team.cc` /
// `kp.m-team.cc`），而「站点数据」里的站名是用户自己打的。两边一旦对不上，概览的
// 「站点分布」就会出现两行——一行是规则名 `m-team`、一行是主机名 `tracker.m-team.cc`，
// 看上去像两个站，释放日历与考核也跟着各算一套。这张表就是那条「谁是谁」的归属关系：
// 站点规则里的 `Trackers` 是它持久化的形态，本文件负责把它和**当前观察到的**主机对齐。
//
// 只读部分从现有种子列表推：没有为它单独打 RPC，也不登录站点。
// 唯一的写操作是绑定（把某个主机登记到某个站名下），它只改站点规则，不动任何种子。
//
// 归属口径与概览一致：`displaySite`（规则名 > 主 tracker 主机名）。因此这里表里的
// `count` 与站点分布表逐行对得上——两处数字不同就是 bug，而不是「另一个统计口径」。

// SiteTracker 一条 tracker 归属。Count 是**当前**观察到的种子数，0 表示这条只在
// 站点规则里登记过、眼下没有种子在用（换域名期间很常见，不能当成无效项删掉）。
type SiteTracker struct {
	Host  string `json:"host"`
	Count int    `json:"count"`
	// Source 这条归属从哪来：rule=规则里显式登记；observed=只在种子列表里观察到；
	// both=登记过且也观察到了。界面据此标「已登记 / 待确认」。
	Source string `json:"source"`
}

// SiteTrackerSource 常量
const (
	SiteTrackerRule     = "rule"
	SiteTrackerObserved = "observed"
	SiteTrackerBoth     = "both"
)

// SiteRegistryRow 一个站点在对照表里的一行：站点名 + 它名下的 tracker 主机。
type SiteRegistryRow struct {
	Site      string `json:"site"`
	ProfileID string `json:"profileId,omitempty"`
	Match     string `json:"match,omitempty"`
	// HasRule 是否有站点规则认领这个站。false 的行是「观察到了但没有规则」，
	// 也就是站点分布里以主机名出现的那种行——它可以直接绑定到某个站。
	HasRule  bool          `json:"hasRule"`
	Trackers []SiteTracker `json:"trackers"`
	Count    int           `json:"count"`
	Size     int64         `json:"size"`
}

// SiteRegistry GET /pt/sites/registry
type SiteRegistry struct {
	Sites []SiteRegistryRow `json:"sites"`
	// Unassigned 没有规则认领的主机（就是 Sites 里 HasRule=false 那些行的主机），
	// 单独列一份是为了界面能直接给「N 个待归属」的计数，不必自己过滤。
	Unassigned  []SiteTracker `json:"unassigned"`
	GeneratedAt int64         `json:"generatedAt"`
	Note        string        `json:"note"`
}

// announceHosts 一颗种子实际用到的全部 announce 主机（去重、归一化）。
//
// 取 TrackerStats 与 Trackers 两处：qBittorrent 只在详情里给完整 tracker 列表，
// Transmission 的列表接口则带 trackerStats；两边都给不全，合起来才够画对照表。
func announceHosts(t *models.Torrent) []string {
	out := make([]string, 0, 3)
	seen := make(map[string]bool, 3)
	add := func(raw string) {
		h := state.NormalizeSiteHost(raw)
		if h == "" || seen[h] {
			return
		}
		seen[h] = true
		out = append(out, h)
	}
	for _, ts := range t.TrackerStats {
		add(ts.Host)
		add(hostFromAnnounce(ts.Announce))
	}
	for _, tr := range t.Trackers {
		add(hostFromAnnounce(tr.Announce))
	}
	return out
}

// SiteRegistry 生成站点对照表。
//
// 数据来源全部是本地已有的东西：当前种子列表（观察到的 tracker 主机与种子数）
// 与站点规则（显式登记的 Trackers）。不新打 RPC、不登录站点。
func (s *Service) SiteRegistry(ctx context.Context) (*SiteRegistry, error) {
	torrents, profiles, now, err := s.snapshot(ctx)
	if err != nil {
		return nil, err
	}
	return registryOf(torrents, profiles, s.calc(ctx, now, torrents), now), nil
}

// registryOf 纯计算部分：给定种子列表与站点规则，排出对照表。
// 抽成纯函数是为了能在没有下载器的情况下断言「两个域名并进同一个站」这件事。
func registryOf(torrents []*models.Torrent, profiles []state.SiteProfile, cc *calcCtx, now time.Time) *SiteRegistry {
	countBySite := map[string]int{}
	sizeBySite := map[string]int64{}
	// hostCount 观察到的主机 → 用到它的种子数；hostSite 主机 → 归属站点名
	hostCount := map[string]int{}
	hostSite := map[string]string{}
	for _, t := range torrents {
		if t == nil {
			continue
		}
		site, _, _ := displaySite(t, cc, profiles)
		if site == "" {
			site = "未识别"
		}
		countBySite[site]++
		sizeBySite[site] += t.TotalSize
		primary := state.NormalizeSiteHost(site)
		for _, host := range announceHosts(t) {
			// 只有两种情况进表：① 有站点规则认领它 ② 它本身就是这颗种子被归到的那个站
			// （站点分布里以主机名出现的那种行）。其余是挂在种子上的公共 tracker，
			// 列进对照表只会把「待归属」堆成一屏噪音。
			if p, ok := matchProfile(profiles, host); ok && strings.TrimSpace(p.Name) != "" {
				hostCount[host]++
				hostSite[host] = p.Name
				continue
			}
			if host == primary {
				hostCount[host]++
				hostSite[host] = site
			}
		}
	}

	rows := map[string]*SiteRegistryRow{}
	rowOf := func(site string) *SiteRegistryRow {
		r, ok := rows[site]
		if !ok {
			r = &SiteRegistryRow{Site: site, Trackers: []SiteTracker{}}
			rows[site] = r
		}
		return r
	}

	// ① 站点规则先落行：即使眼下没有种子，规则里登记的域名也要能看见并解绑，
	// 否则「换域名期间」会以为规则丢了。
	//
	// 只列**启用**的规则：停用的规则不参与归属（MatchSiteProfile 也跳过它），
	// 把它列进来只会让同一个域名在表里出现两次——一次挂在这条停用规则下、
	// 一次作为「待归属」。
	for _, p := range profiles {
		if !p.Enabled {
			continue
		}
		name := strings.TrimSpace(p.Name)
		if name == "" {
			continue
		}
		r := rowOf(name)
		r.ProfileID = p.ID
		r.Match = p.Match
		r.HasRule = true
		for _, tr := range p.Trackers {
			h := state.NormalizeSiteHost(tr)
			if h == "" {
				continue
			}
			r.Trackers = append(r.Trackers, SiteTracker{Host: h, Source: SiteTrackerRule})
		}
	}

	// ② 观察到的归属并进去。规则里登记过的主机标 both，并把计数补进去；
	// 规则串（m-team.cc）盖住的子域（tracker.m-team.cc）各留一行——用户要看的
	// 正是「这个子域归不归这个站」，合并成一条反而看不出差异。
	for host, n := range hostCount {
		site := hostSite[host]
		r := rowOf(site)
		if r.ProfileID == "" {
			if p, ok := matchProfile(profiles, site); ok {
				r.ProfileID = p.ID
				r.Match = p.Match
				r.HasRule = true
			}
		}
		merged := false
		for i := range r.Trackers {
			if r.Trackers[i].Host != host {
				continue
			}
			r.Trackers[i].Count += n
			if r.Trackers[i].Source == SiteTrackerRule {
				r.Trackers[i].Source = SiteTrackerBoth
			}
			merged = true
			break
		}
		if !merged {
			r.Trackers = append(r.Trackers, SiteTracker{Host: host, Count: n, Source: SiteTrackerObserved})
		}
	}

	// ③ 计数与体积：站点分布同一口径（displaySite）
	for site, r := range rows {
		r.Count = countBySite[site]
		r.Size = sizeBySite[site]
	}

	out := &SiteRegistry{
		Sites:       make([]SiteRegistryRow, 0, len(rows)),
		Unassigned:  []SiteTracker{},
		GeneratedAt: now.Unix(),
		Note:        "对照表按当前种子列表推断归属：有站点规则的站优先用规则名，没有规则的站显示 announce 主机名。绑定时只登记站点规则里的 Tracker 域名，不改任何种子，也不登录站点。",
	}
	for _, r := range rows {
		sort.SliceStable(r.Trackers, func(i, j int) bool {
			a, b := r.Trackers[i], r.Trackers[j]
			if (a.Count > 0) != (b.Count > 0) {
				return a.Count > 0 // 在用的排前面，只登记过的沉底
			}
			if a.Count != b.Count {
				return a.Count > b.Count
			}
			return a.Host < b.Host
		})
		out.Sites = append(out.Sites, *r)
		if !r.HasRule {
			for _, tr := range r.Trackers {
				out.Unassigned = append(out.Unassigned, tr)
			}
		}
	}
	sort.SliceStable(out.Sites, func(i, j int) bool {
		a, b := out.Sites[i], out.Sites[j]
		if a.HasRule != b.HasRule {
			return a.HasRule // 有规则的站排前面，未归属的沉底等用户处理
		}
		if a.Count != b.Count {
			return a.Count > b.Count
		}
		return a.Site < b.Site
	})
	return out
}

// BindTracker 把一个 announce 主机登记到某个站点名下。
//
// 站点不存在时新建一条**占位规则**（阈值全 0、Match 取站点名）：它只让这个站有个
// 名字和一份域名清单，释放时间仍会显示「待定」，与「一键生成规则」同一口径——
// 不替用户猜天数。
func BindTracker(st *state.Store, site, host string) (state.SiteProfile, error) {
	name := strings.TrimSpace(site)
	if name == "" {
		return state.SiteProfile{}, fmt.Errorf("站点名不能为空")
	}
	h := state.NormalizeSiteHost(host)
	if h == "" {
		return state.SiteProfile{}, fmt.Errorf("tracker 主机不能为空")
	}
	var saved state.SiteProfile
	err := st.Update(func(s *state.State) {
		// 先按名字/ID 找；找不到再看有没有「拿这个主机名当站名」的占位规则（一键生成规则
		// 在没有规则时造出来的那种），有就把它改名成用户输入的站名——否则改完站名表里
		// 仍会留一条 tracker.m-team.cc，用户点绑定却看不到变化。
		idx := -1
		for i := range s.SiteProfiles {
			p := &s.SiteProfiles[i]
			if strings.EqualFold(strings.TrimSpace(p.Name), name) || p.ID == name {
				idx = i
				break
			}
		}
		if idx < 0 {
			for i := range s.SiteProfiles {
				p := &s.SiteProfiles[i]
				if !p.IsHostPlaceholder() || state.NormalizeSiteHost(p.Name) != h {
					continue
				}
				old := state.NormalizeSiteHost(p.Name)
				p.Name = name
				if state.NormalizeSiteHost(p.Match) == old {
					p.Match = strings.ToLower(name)
				}
				if !hasTracker(p, h) {
					p.Trackers = append(p.Trackers, h)
				}
				saved = *p
				return
			}
		}
		if idx < 0 {
			// 只在非占位规则里找模糊命中：占位规则是主机名不是站名，不能拿它顶替目标站
			if hit, ok := state.MatchSiteProfile(s.SiteProfiles, name); ok && !hit.IsHostPlaceholder() {
				for i := range s.SiteProfiles {
					if s.SiteProfiles[i].ID == hit.ID {
						idx = i
						break
					}
				}
			}
		}
		if idx >= 0 {
			p := &s.SiteProfiles[idx]
			if !hasTracker(p, h) {
				p.Trackers = append(p.Trackers, h)
			}
			saved = *p
			return
		}
		s.SiteProfiles = append(s.SiteProfiles, state.SiteProfile{
			ID:       fmt.Sprintf("sp-%d", time.Now().UnixNano()),
			Name:     name,
			Match:    strings.ToLower(name),
			Trackers: []string{h},
			Enabled:  true,
		})
		saved = s.SiteProfiles[len(s.SiteProfiles)-1]
	})
	return saved, err
}

// UnbindTracker 从站点规则里移除一个 tracker 主机。
//
// 只解绑**显式登记**的那一条：若归属其实是靠 Match 子串推断出来的（例如规则串
// `m-team` 盖住了 `kp.m-team.cc`），删掉清单项并不能让它不再被认领——那种情况
// 界面会提示去改匹配串，而不是给一个点了没反应的按钮。
func UnbindTracker(st *state.Store, site, host string) (state.SiteProfile, error) {
	h := state.NormalizeSiteHost(host)
	if h == "" {
		return state.SiteProfile{}, fmt.Errorf("tracker 主机不能为空")
	}
	var saved state.SiteProfile
	var found bool
	err := st.Update(func(s *state.State) {
		for i := range s.SiteProfiles {
			p := &s.SiteProfiles[i]
			if !strings.EqualFold(strings.TrimSpace(p.Name), strings.TrimSpace(site)) && p.ID != site {
				continue
			}
			out := p.Trackers[:0]
			for _, tr := range p.Trackers {
				if state.NormalizeSiteHost(tr) != h {
					out = append(out, tr)
				}
			}
			p.Trackers = out
			saved = *p
			found = true
			return
		}
	})
	if err != nil {
		return state.SiteProfile{}, err
	}
	if !found {
		return state.SiteProfile{}, fmt.Errorf("站点规则不存在")
	}
	return saved, nil
}

// hasTracker 清单里是否已有这条主机（按归一化比较，避免 `Tracker.M-Team.cc` 重复入表）
func hasTracker(p *state.SiteProfile, host string) bool {
	for _, tr := range p.Trackers {
		if state.NormalizeSiteHost(tr) == host {
			return true
		}
	}
	return false
}
