package pt

import (
	"path/filepath"
	"testing"
	"time"

	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/state"
)

// 站点对照表把「同一个站的两个域名」并成一行，也把「没有站认领的主机」单独标出来。
// 这两件事直接决定概览的站点分布会不会出现两行 m-team，所以在这里钉死。

func registryTorrents() []*models.Torrent {
	return []*models.Torrent{
		// 同一个 M-Team：一颗走主 tracker 子域
		{ID: 1, TotalSize: 100, TrackerStats: []models.TrackerStat{{Host: "tracker.m-team.cc"}}},
		// 另一颗走 kp 子域——旧实现里这就是「另一个站」
		{ID: 2, TotalSize: 200, TrackerStats: []models.TrackerStat{{Host: "kp.m-team.cc"}}},
		// 没有站点规则认领的站：站点分布里以主机名成行，对照表里是「待归属」
		{ID: 3, TotalSize: 300, Trackers: []models.Tracker{{Announce: "http://passthepopcorn.me/announce/xyz"}}},
	}
}

func registryProfiles() []state.SiteProfile {
	return []state.SiteProfile{{
		ID:       "mt",
		Name:     "M-Team",
		Match:    "m-team",
		Trackers: []string{"m-team.cc"},
		Enabled:  true,
	}}
}

func TestRegistryOfMergesTrackerHostsIntoOneSite(t *testing.T) {
	reg := registryOf(registryTorrents(), registryProfiles(), &calcCtx{}, time.Unix(testBase, 0))
	if len(reg.Sites) != 2 {
		t.Fatalf("站点行数 = %d，want 2（M-Team + 待归属站）：%+v", len(reg.Sites), reg.Sites)
	}
	mt := reg.Sites[0]
	if mt.Site != "M-Team" || !mt.HasRule || mt.ProfileID != "mt" {
		t.Fatalf("首行应为有规则的 M-Team，got %+v", mt)
	}
	if mt.Count != 2 || mt.Size != 300 {
		t.Fatalf("M-Team 应并进两颗种子 300 字节，got count=%d size=%d", mt.Count, mt.Size)
	}
	// 三个域名三条记录：两个在用的子域各一行，规则里登记的主域暂时没种子也在表里
	hosts := map[string]SiteTracker{}
	for _, tr := range mt.Trackers {
		hosts[tr.Host] = tr
	}
	for _, want := range []string{"tracker.m-team.cc", "kp.m-team.cc"} {
		tr, ok := hosts[want]
		if !ok || tr.Count != 1 || tr.Source != SiteTrackerObserved {
			t.Fatalf("%s 应为 observed×1，got %+v", want, tr)
		}
	}
	if tr, ok := hosts["m-team.cc"]; !ok || tr.Count != 0 || tr.Source != SiteTrackerRule {
		t.Fatalf("规则里登记但当前没种子的域名应保留（count=0/source=rule），got %+v", tr)
	}
}

func TestRegistryOfListsUnassignedHosts(t *testing.T) {
	reg := registryOf(registryTorrents(), registryProfiles(), &calcCtx{}, time.Unix(testBase, 0))
	if len(reg.Unassigned) != 1 || reg.Unassigned[0].Host != "passthepopcorn.me" {
		t.Fatalf("待归属 = %+v，want 只有 passthepopcorn.me", reg.Unassigned)
	}
	row := reg.Sites[1]
	if row.HasRule || row.Site != "passthepopcorn.me" || row.Count != 1 {
		t.Fatalf("未归属行 = %+v", row)
	}
}

// 公共 tracker 挂在种子上但不代表站点归属：它不该出现在对照表里，
// 否则「待归属」会被 p2p 公共 tracker 堆满。
func TestRegistryOfIgnoresSecondaryPublicTrackers(t *testing.T) {
	torrents := []*models.Torrent{{
		ID:        1,
		TotalSize: 100,
		TrackerStats: []models.TrackerStat{
			{Host: "tracker.m-team.cc"},
			{Host: "open.stealth.si"},
		},
	}}
	reg := registryOf(torrents, registryProfiles(), &calcCtx{}, time.Unix(testBase, 0))
	for _, host := range reg.Unassigned {
		if host.Host == "open.stealth.si" {
			t.Fatalf("次要公共 tracker 不应进待归属：%+v", reg.Unassigned)
		}
	}
	for _, tr := range reg.Sites[0].Trackers {
		if tr.Host == "open.stealth.si" {
			t.Fatalf("次要公共 tracker 不应挂在站点行上：%+v", reg.Sites[0].Trackers)
		}
	}
}

func TestBindAndUnbindTracker(t *testing.T) {
	st, err := state.Load(filepath.Join(t.TempDir(), "sa-state.json"))
	if err != nil {
		t.Fatalf("Load: %v", err)
	}
	// 站还不存在时绑定 → 新建一条阈值全 0 的占位规则（不替用户猜天数）
	saved, err := BindTracker(st, "m-team", "http://Tracker.M-Team.cc:8443/announce")
	if err != nil {
		t.Fatalf("BindTracker: %v", err)
	}
	if saved.Name != "m-team" || len(saved.Trackers) != 1 || saved.Trackers[0] != "tracker.m-team.cc" {
		t.Fatalf("新建规则 = %+v，want 归一化后的主机名", saved)
	}
	if saved.MinSeedDays != 0 || saved.HRSeedHours != 0 {
		t.Fatalf("占位规则不得猜天数：%+v", saved)
	}
	// 再绑一次同一主机（大小写/协议不同）→ 不应重复入表
	if _, err := BindTracker(st, "m-team", "tracker.m-team.cc"); err != nil {
		t.Fatalf("BindTracker 二次: %v", err)
	}
	// 另一个域名并进同一个站
	if _, err := BindTracker(st, "M-TEAM", "kp.m-team.cc"); err != nil {
		t.Fatalf("BindTracker 第二个域名: %v", err)
	}
	p := findProfile(t, st, "m-team")
	if len(p.Trackers) != 2 {
		t.Fatalf("Trackers = %v，want 2 个（去重 + 并站）", p.Trackers)
	}
	// 归一后两颗域名都该归到这个站
	if got := state.ResolveSiteName(st.Get().SiteProfiles, "tracker.m-team.cc"); got != "m-team" {
		t.Fatalf("ResolveSiteName(tracker.m-team.cc) = %q，want m-team", got)
	}
	// 解绑一个，剩一个
	if _, err := UnbindTracker(st, "m-team", "KP.M-Team.CC"); err != nil {
		t.Fatalf("UnbindTracker: %v", err)
	}
	p = findProfile(t, st, "m-team")
	if len(p.Trackers) != 1 || p.Trackers[0] != "tracker.m-team.cc" {
		t.Fatalf("解绑后 Trackers = %v", p.Trackers)
	}
	// 解绑不存在的站要报错，不能静默成功
	if _, err := UnbindTracker(st, "不存在的站", "x.cc"); err == nil {
		t.Fatal("解绑不存在的站点应报错")
	}
}

func findProfile(t *testing.T, st *state.Store, name string) state.SiteProfile {
	t.Helper()
	for _, p := range st.Get().SiteProfiles {
		if p.Name == name {
			return p
		}
	}
	t.Fatalf("找不到站点规则 %q", name)
	return state.SiteProfile{}
}

// 用户在手打目标站时写的是简称（m-team），已有规则叫 M-Team：绑定必须落到那条
// 规则上，而不是新建一条并存的「m-team」——否则对照表会自己造出重名站。
func TestBindTrackerReusesProfileByMatch(t *testing.T) {
	st, err := state.Load(filepath.Join(t.TempDir(), "sa-state.json"))
	if err != nil {
		t.Fatalf("Load: %v", err)
	}
	if err := st.Update(func(s *state.State) {
		s.SiteProfiles = append(s.SiteProfiles, state.SiteProfile{ID: "mt", Name: "M-Team", Match: "m-team", Enabled: true})
	}); err != nil {
		t.Fatalf("Update: %v", err)
	}
	saved, err := BindTracker(st, "m-team", "kp.m-team.cc")
	if err != nil {
		t.Fatalf("BindTracker: %v", err)
	}
	if saved.ID != "mt" || saved.Name != "M-Team" {
		t.Fatalf("应复用已有规则，got %+v", saved)
	}
	if n := len(st.Get().SiteProfiles); n != 1 {
		t.Fatalf("不得新增规则，got %d 条", n)
	}
}

// 一键生成规则先造了一条以主机名当站名的占位规则；之后用户在对照表里把该主机
// 绑定到 m-team，占位规则应就地改名并复用，而不是再新建一条与之并存。
func TestBindTrackerRenamesHostPlaceholder(t *testing.T) {
	st, err := state.Load(filepath.Join(t.TempDir(), "sa-state.json"))
	if err != nil {
		t.Fatalf("Load: %v", err)
	}
	if err := st.Update(func(s *state.State) {
		s.SiteProfiles = append(s.SiteProfiles, state.SiteProfile{
			ID: "ph", Name: "tracker.m-team.cc", Match: "tracker.m-team.cc", Enabled: true,
		})
	}); err != nil {
		t.Fatalf("Update: %v", err)
	}
	saved, err := BindTracker(st, "m-team", "tracker.m-team.cc")
	if err != nil {
		t.Fatalf("BindTracker: %v", err)
	}
	if saved.ID != "ph" || saved.Name != "m-team" {
		t.Fatalf("应把占位规则改名为 m-team，got %+v", saved)
	}
	if saved.Match != "m-team" {
		t.Fatalf("占位规则的 Match 应随之改为 m-team，got %q", saved.Match)
	}
	if n := len(st.Get().SiteProfiles); n != 1 {
		t.Fatalf("不得新增规则，got %d 条", n)
	}
	if got := state.ResolveSiteName(st.Get().SiteProfiles, "tracker.m-team.cc"); got != "m-team" {
		t.Fatalf("ResolveSiteName(tracker.m-team.cc) = %q，want m-team", got)
	}
}

// 快照的站名是手打的，考核的也是；「每站最新快照」按规范名归并后，
// 同一个站的两种写法只能留最新的一条，否则 H&R 提醒会说两遍。
func TestCanonicalLatestMergesRawSiteNames(t *testing.T) {
	profiles := registryProfiles()
	canon := func(raw string) string { return state.ResolveSiteName(profiles, raw) }
	raw := map[string]SiteSnapshot{
		"m-team":            {Site: "m-team", At: 1000, HNRUnsatisfied: 1},
		"tracker.m-team.cc": {Site: "tracker.m-team.cc", At: 2000, HNRPreWarning: 2},
		"other.site":        {Site: "other.site", At: 1500},
	}
	got := canonicalLatest(raw, canon)
	if len(got) != 2 {
		t.Fatalf("归并后 = %d 站，want 2：%+v", len(got), got)
	}
	if snap := got["M-Team"]; snap.At != 2000 || snap.HNRPreWarning != 2 {
		t.Fatalf("同一站应取最新的一条（2000/预警 2），got %+v", snap)
	}
	if _, ok := got["other.site"]; !ok {
		t.Fatalf("无规则的站应保持归一化主机名：%+v", got)
	}
}
