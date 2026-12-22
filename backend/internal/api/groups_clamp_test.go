package api

import "testing"

// 负限速应钳到 0，与 speedpolicy 保存口径一致：0 表示该方向不限制（回归报告 #14）。
func TestNonNegativeLimitClampsNegative(t *testing.T) {
	cases := []struct {
		in   int64
		want int64
	}{
		{5, 5},
		{0, 0},
		{-3, 0},
		{-100, 0},
	}
	for _, tc := range cases {
		if got := nonNegativeLimit(tc.in); got != tc.want {
			t.Errorf("nonNegativeLimit(%d) = %d, want %d", tc.in, got, tc.want)
		}
	}
}
