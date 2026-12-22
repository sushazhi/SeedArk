package automove

import (
	"testing"

	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/rpc"
	"github.com/sushazhi/seedark/backend/internal/state"
)

// 标签匹配应大小写不敏感，与 seedpolicy 的 matchesAny 口径一致（回归报告 #15）。
func TestMatchRuleLabelsCaseInsensitive(t *testing.T) {
	rule := &state.AutoMoveRule{Enabled: true, TargetDir: "/v", Labels: []string{"Video"}}
	torrent := &rpc.Torrent{Name: "x", Labels: []string{"video"}}
	if !matchRule(rule, torrent) {
		t.Error("标签大小写不同也应命中")
	}
}

// 标签互不相干时不应命中。
func TestMatchRuleLabelsNoMatch(t *testing.T) {
	rule := &state.AutoMoveRule{Enabled: true, TargetDir: "/v", Labels: []string{"video"}}
	torrent := &rpc.Torrent{Name: "x", Labels: []string{"movie"}}
	if matchRule(rule, torrent) {
		t.Error("标签不匹配时不应命中")
	}
}

// 站点简称与完整主机名互为双向子串时应命中（回归报告 #15）。
func TestMatchRuleSitesBidirectionalSubstring(t *testing.T) {
	rule := &state.AutoMoveRule{Enabled: true, TargetDir: "/v", Sites: []string{"m-team"}}
	torrent := &rpc.Torrent{Name: "x", Trackers: []models.Tracker{{SiteName: "trackers.m-team.cc"}}}
	if !matchRule(rule, torrent) {
		t.Error("站点简称应通过双向子串命中完整 tracker 主机名")
	}
}

// 站点名缺失时应从 announce 地址提取主机名参与匹配。
func TestMatchRuleSiteFromAnnounceHost(t *testing.T) {
	rule := &state.AutoMoveRule{Enabled: true, TargetDir: "/v", Sites: []string{"m-team.cc"}}
	torrent := &rpc.Torrent{Name: "x", Trackers: []models.Tracker{{Announce: "https://trackers.m-team.cc/announce"}}}
	if !matchRule(rule, torrent) {
		t.Error("应从 announce 主机名匹配站点")
	}
}

// 站点与 tracker 完全不相干时不应命中。
func TestMatchRuleSiteNoMatch(t *testing.T) {
	rule := &state.AutoMoveRule{Enabled: true, TargetDir: "/v", Sites: []string{"unknown-site"}}
	torrent := &rpc.Torrent{Name: "x", Trackers: []models.Tracker{{SiteName: "trackers.m-team.cc"}}}
	if matchRule(rule, torrent) {
		t.Error("站点不匹配时不应命中")
	}
}

// 站点名与 announce 主机都为空时，不应因候选集中混入空串而命中任意站点规则。
func TestMatchRuleEmptyTrackerDoesNotMatchSite(t *testing.T) {
	rule := &state.AutoMoveRule{Enabled: true, TargetDir: "/v", Sites: []string{"m-team"}}
	torrent := &rpc.Torrent{Name: "x", Trackers: []models.Tracker{{}}}
	if matchRule(rule, torrent) {
		t.Error("空 tracker 候选不应被子串匹配误命中")
	}
}

// 纯空白标签不构成有效标签条件：与 seedpolicy 的 matchesAny 口径一致，
// 空白项被跳过，规则不会因此命中任意种子（空白列表应由保存接口清洗为 []）。
func TestMatchRuleBlankLabelsDoNotMatch(t *testing.T) {
	rule := &state.AutoMoveRule{Enabled: true, TargetDir: "/v", Labels: []string{"  "}}
	torrent := &rpc.Torrent{Name: "x", Labels: []string{"movie"}}
	if matchRule(rule, torrent) {
		t.Error("纯空白标签不应参与匹配，规则不应命中")
	}
}
