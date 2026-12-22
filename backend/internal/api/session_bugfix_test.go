package api

import (
	"encoding/json"
	"testing"
)

// TestSessionPatchMapsUTPAndLPD 回归 #2：
// 请求体里的 utpEnabled / lpdEnabled 必须进入驱动层补丁（Transmission 侧分别
// 下发 utp-enabled / lpd-enabled），原先在 API 层被静默丢弃。
func TestSessionPatchMapsUTPAndLPD(t *testing.T) {
	body := `{"utpEnabled":false,"lpdEnabled":false,"pexEnabled":false}`
	var b sessionBody
	if err := json.Unmarshal([]byte(body), &b); err != nil {
		t.Fatalf("解析请求体失败: %v", err)
	}
	p := b.patch()

	if p.UTPEnabled == nil || *p.UTPEnabled {
		t.Errorf("UTPEnabled = %v，期望非 nil 且为 false", p.UTPEnabled)
	}
	if p.LPDEnabled == nil || *p.LPDEnabled {
		t.Errorf("LPDEnabled = %v，期望非 nil 且为 false", p.LPDEnabled)
	}
	if p.PEXEnabled == nil || *p.PEXEnabled {
		t.Errorf("PEXEnabled = %v，期望非 nil 且为 false", p.PEXEnabled)
	}

	// 未提交的开关必须保持 nil，避免把上游原值误覆盖
	var omitted sessionBody
	if err := json.Unmarshal([]byte(`{"downloadDir":"/tmp"}`), &omitted); err != nil {
		t.Fatalf("解析请求体失败: %v", err)
	}
	op := omitted.patch()
	if op.UTPEnabled != nil {
		t.Errorf("未提交 UTPEnabled 应为 nil，得到 %v", *op.UTPEnabled)
	}
	if op.LPDEnabled != nil {
		t.Errorf("未提交 LPDEnabled 应为 nil，得到 %v", *op.LPDEnabled)
	}
}
