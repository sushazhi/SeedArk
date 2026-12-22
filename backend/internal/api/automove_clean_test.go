package api

import (
	"net/http"
	"reflect"
	"testing"
)

// 保存 automove 规则时应对 labels/sites 清理空白项并去掉纯空格条件（回归报告 #15）。
func TestSaveAutoMoveRuleCleansLists(t *testing.T) {
	f := newMemberFixture(t)
	f.engine.POST("/api/automove", f.handler.saveAutoMoveRule)

	body := `{"name":"ws","enabled":true,"labels":[" video ","","Movie"],"sites":[" m-team.cc ",""],"targetDir":"/volume1/video"}`
	code, resp := f.doJSON(t, "POST", "/api/automove", body)
	if code != http.StatusOK {
		t.Fatalf("保存 automove 规则失败: status=%d resp=%v", code, resp)
	}

	rules := f.handler.state.Get().AutoMoveRules
	if len(rules) != 1 {
		t.Fatalf("期望落盘 1 条规则，实际 %+v", rules)
	}
	wantLabels := []string{"video", "Movie"}
	if !reflect.DeepEqual(rules[0].Labels, wantLabels) {
		t.Errorf("labels 未按空白清洗: %q", rules[0].Labels)
	}
	wantSites := []string{"m-team.cc"}
	if !reflect.DeepEqual(rules[0].Sites, wantSites) {
		t.Errorf("sites 未按空白清洗: %q", rules[0].Sites)
	}
}
