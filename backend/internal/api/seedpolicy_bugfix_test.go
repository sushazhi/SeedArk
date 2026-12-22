package api

import (
	"net/http"
	"testing"
)

// 纯继承规则（inheritSite=true）自身阈值全 0 应允许保存：运行时由 effectiveRule
// 按匹配站点 SiteProfile 补齐阈值，未匹配站点则不命中（回归报告 #3）。
func TestSaveSeedPolicyInheritOnlyRuleAccepted(t *testing.T) {
	f := newMemberFixture(t)
	f.engine.POST("/api/seedpolicy", f.handler.saveSeedPolicyRule)

	body := `{"name":"inherit-only","action":"pause","inheritSite":true,"labels":["video"]}`
	code, resp := f.doJSON(t, "POST", "/api/seedpolicy", body)
	if code != http.StatusOK {
		t.Fatalf("纯继承规则保存失败: status=%d resp=%v", code, resp)
	}

	rules := f.handler.state.Get().SeedPolicyRules
	if len(rules) != 1 {
		t.Fatalf("期望落盘 1 条规则，实际 %+v", rules)
	}
	if !rules[0].InheritSite {
		t.Errorf("规则应保留 inheritSite=true: %+v", rules[0])
	}
	if rules[0].MinRatio != 0 || rules[0].MinSeedDays != 0 || rules[0].MinUploadGB != 0 {
		t.Errorf("纯继承规则阈值应保持 0: %+v", rules[0])
	}
}

// 未开启继承且自身无任何达标条件时，仍按原口径拒绝（回归报告 #3 边界）。
func TestSaveSeedPolicyRequiresConditionWhenNotInherit(t *testing.T) {
	f := newMemberFixture(t)
	f.engine.POST("/api/seedpolicy", f.handler.saveSeedPolicyRule)

	body := `{"name":"plain","action":"pause"}`
	code, resp := f.doJSON(t, "POST", "/api/seedpolicy", body)
	if code != http.StatusBadRequest {
		t.Fatalf("无达标条件规则应返回 400: status=%d resp=%v", code, resp)
	}
	if rules := f.handler.state.Get().SeedPolicyRules; len(rules) != 0 {
		t.Errorf("被拒规则不应落盘: %+v", rules)
	}
}
