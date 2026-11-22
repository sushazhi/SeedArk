package state

import "testing"

// 站点对照是「规则名 ↔ announce 主机」的那张表。这里盯住三件事：
//  1. 一个站登记多个域名后，任一域名都能归到同一个规则名；
//  2. 域名按后缀比较，不是裸子串（`m-teambition.com` 不该被 `m-team.cc` 认领）；
//  3. 归一化能把下载器给的完整 announce URL 与用户手打的名字放到同一把尺子上。

func siteFixtures() []SiteProfile {
	return []SiteProfile{
		{ID: "mt", Name: "M-Team", Match: "m-team", Trackers: []string{"m-team.cc", "kp.m-team.cc"}, Enabled: true},
		{ID: "ipt", Name: "IPTorrents", Match: "iptorrents", Trackers: []string{"iptorrents.com", "stackoverflow.tech"}, Enabled: true},
		{ID: "off", Name: "停用的站", Match: "disabled-site", Enabled: false},
	}
}

func TestNormalizeSiteHost(t *testing.T) {
	cases := map[string]string{
		"http://tracker.m-team.cc:8443/announce": "tracker.m-team.cc",
		"HTTPS://Tracker.M-Team.CC/announce.php": "tracker.m-team.cc",
		"  tracker.m-team.cc  ":                  "tracker.m-team.cc",
		"www.m-team.cc":                          "m-team.cc",
		"m-team.cc.":                             "m-team.cc",
		"M-Team":                                 "m-team",
		"":                                       "",
	}
	for raw, want := range cases {
		if got := NormalizeSiteHost(raw); got != want {
			t.Errorf("NormalizeSiteHost(%q) = %q，want %q", raw, got, want)
		}
	}
}

func TestMatchSiteProfileByTrackers(t *testing.T) {
	profiles := siteFixtures()
	cases := []struct {
		site string
		want string // 期望的规则名；空 = 不命中
	}{
		// 同一台站的三个域名：主域、tracker 子域、带端口/协议的完整 announce
		{"m-team.cc", "M-Team"},
		{"tracker.m-team.cc", "M-Team"},
		{"kp.m-team.cc", "M-Team"},
		{"http://tracker.m-team.cc:8443/announce/abc", "M-Team"},
		{"TRACKER.M-TEAM.CC", "M-Team"},
		// 多域名的站：备用域同样归到同一个规则名
		{"stackoverflow.tech", "IPTorrents"},
		{"t.iptorrents.com", "IPTorrents"},
		// 后缀边界：`m-team.cc` 只认 `.m-team.cc`，不认 `m-teambition.com`
		{"m-teambition.com", ""},
		// 停用的规则不参与匹配
		{"disabled-site.cc", ""},
		// 完全无关的站
		{"passthepopcorn.me", ""},
	}
	for _, c := range cases {
		p, ok := MatchSiteProfile(profiles, c.site)
		if c.want == "" {
			if ok {
				t.Errorf("MatchSiteProfile(%q) 命中 %q，应当不命中", c.site, p.Name)
			}
			continue
		}
		if !ok || p.Name != c.want {
			t.Errorf("MatchSiteProfile(%q) = (%q,%v)，want %q", c.site, p.Name, ok, c.want)
		}
	}
}

// 规则名全等要压过别人的模糊串：`M-Team` 这一行不能被一条 Match=`team` 的规则抢走。
func TestMatchSiteProfilePrefersExactNameThenLongest(t *testing.T) {
	profiles := []SiteProfile{
		{ID: "loose", Name: "Team", Match: "team", Enabled: true},
		{ID: "exact", Name: "M-Team", Match: "m-team", Enabled: true},
	}
	p, ok := MatchSiteProfile(profiles, "M-Team")
	if !ok || p.ID != "exact" {
		t.Fatalf("站点名全等应优先，got (%q,%v)", p.ID, ok)
	}
	p, ok = MatchSiteProfile(profiles, "team.example")
	if !ok || p.ID != "loose" {
		t.Fatalf("只有模糊串命中时应取它，got (%q,%v)", p.ID, ok)
	}
}

// ResolveSiteName 是「同一个站只能有一个名字」的落点：手打名与主机名收敛到规则名，
// 没有规则的站保持归一化后的主机名（不猜站）。
func TestResolveSiteName(t *testing.T) {
	profiles := siteFixtures()
	cases := map[string]string{
		"m-team":                            "M-Team",
		"tracker.m-team.cc":                 "M-Team",
		"  Tracker.M-Team.CC  ":             "M-Team",
		"passthepopcorn.me":                 "passthepopcorn.me",
		"http://unknown.site:8080/announce": "unknown.site",
		"":                                  "",
	}
	for raw, want := range cases {
		if got := ResolveSiteName(profiles, raw); got != want {
			t.Errorf("ResolveSiteName(%q) = %q，want %q", raw, got, want)
		}
	}
}
