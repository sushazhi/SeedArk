package platform

import "testing"

func TestNormalizeFeedbackLinks(t *testing.T) {
	got := NormalizeFeedbackLinks([]FeedbackLink{
		{Label: "应用仓库", LabelEn: "App repo", URL: "  https://example.com/issues  "},
		{Label: "仅英文名", LabelEn: "Only EN", URL: "http://example.com/en"},
		{Label: "", LabelEn: "", URL: "https://example.com/no-label"},
		{Label: "非网页", URL: "javascript:alert(1)"},
		{Label: "缺主机", URL: "https:///path"},
		{Label: "重复", URL: "https://example.com/issues"},
	})
	if len(got) != 2 {
		t.Fatalf("应保留 2 条，实际 %+v", got)
	}
	if got[0].Label != "应用仓库" || got[0].LabelEn != "App repo" || got[0].URL != "https://example.com/issues" {
		t.Fatalf("清洗结果异常: %+v", got[0])
	}
	if got[1].Label != "仅英文名" || got[1].LabelEn != "Only EN" {
		t.Fatalf("仅英文名时中文应回退英文: %+v", got[1])
	}
}
