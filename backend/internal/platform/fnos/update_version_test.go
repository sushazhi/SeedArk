package fnos

import "testing"

// TestCompareAppVersion 验证「能否检测到更新」，规则对齐 fnOS 应用中心实测行为。
//
// 存量 4.1.4.0 设备的升级路径是「前三段更高的 4.1.5-N」，不是同线混比——
// 混比（4.1.4.0 vs 4.1.4-1）按点分规则判为同版本，这是 fnOS 的行为，不做归一。
func TestCompareAppVersion(t *testing.T) {
	cases := []struct {
		current, latest string
		want            int
		desc            string
	}{
		// 存量 4.1.4.0（四段）与 4.1.4.1.9（五段）都靠换版本线检测到更新
		{"4.1.4.0", "4.1.5-1", 1, "四段 4.1.4.0 应能升到 4.1.5-1"},
		{"4.1.4.1.9", "4.1.5-1", 1, "五段历史版本应能升到 4.1.5-1"},
		{"4.1.4-1", "4.1.5-1", 1, "同版本线内修订号递增"},

		// 混比不做归一：四段的第 4 段为 0 时与三段基线相等
		{"4.1.4.0", "4.1.4-1", 0, "混比按点分规则判为同版本（不再归一为可更新）"},
		{"4.1.4-1", "4.1.4.0", 0, "反向混比同样判为同版本，不误报更新"},

		// 不应误报
		{"4.1.5-1", "4.1.5-1", 0, "同版本不算更新"},
		{"4.1.5-2", "4.1.5-1", -1, "更旧的候选不提示更新"},
		{"4.1.4", "4.1.4.0", 0, "4.1.4 与 4.1.4.0 等价"},
		{"4.1.4-1", "4.1.4", -1, "无修订号视为 0，更旧"},

		// 与 README 真机实测保持一致
		{"4.1.4.1.9", "4.1.4-2", -1, "五段历史上大于三段+修订号（实测 false）"},
		{"4.1.4.1.9", "4.1.4.1.10", 1, "五段按数值继续递增（实测 true）"},

		// 其余常见场景
		{"4.1.4-2", "4.1.4-10", 1, "修订号按数值比较，不是字符串"},
		{"4.1.5", "4.1.5-1", 1, "同线加修订号"},
		{"5.0.0", "4.1.5", -1, "更旧版本不提示更新"},
		{"", "4.1.5", 1, "空版本按 0 处理"},
	}
	for _, c := range cases {
		got := compareAppVersion(c.current, c.latest)
		if got != c.want {
			t.Errorf("compareAppVersion(%q, %q) = %d, want %d (%s)",
				c.current, c.latest, got, c.want, c.desc)
		}
	}
}

// TestParseAppVersion 验证三种历史写法都能被正确拆解
func TestParseAppVersion(t *testing.T) {
	cases := []struct {
		in      string
		segs    []int
		rev     int
		hasRev  bool
		dotted4 bool
	}{
		{"4.1.5-1", []int{4, 1, 5}, 1, true, false},
		{"v4.1.4", []int{4, 1, 4}, 0, false, false},
		{"4.1.4.0", []int{4, 1, 4, 0}, 0, false, true},
		{"4.1.4.1.9", []int{4, 1, 4, 1, 9}, 0, false, true},
		{"4.2", []int{4, 2, 0}, 0, false, false},
	}
	for _, c := range cases {
		p := parseAppVersion(c.in)
		if len(p.segs) != len(c.segs) {
			t.Errorf("parseAppVersion(%q).segs = %v, want %v", c.in, p.segs, c.segs)
			continue
		}
		for i := range c.segs {
			if p.segs[i] != c.segs[i] {
				t.Errorf("parseAppVersion(%q).segs = %v, want %v", c.in, p.segs, c.segs)
				break
			}
		}
		if p.rev != c.rev || p.hasRev != c.hasRev || p.dotted4 != c.dotted4 {
			t.Errorf("parseAppVersion(%q) = rev=%d hasRev=%v dotted4=%v, want rev=%d hasRev=%v dotted4=%v",
				c.in, p.rev, p.hasRev, p.dotted4, c.rev, c.hasRev, c.dotted4)
		}
	}
}
