package mcpserver

import (
	"testing"

	"github.com/sushazhi/seedark/backend/internal/pt"
)

func TestSortRows(t *testing.T) {
	rows := []pt.TorrentRef{
		{Name: "small", Size: 10},
		{Name: "large", Size: 30},
		{Name: "medium", Size: 20},
	}
	sortRows(rows, func(a, b pt.TorrentRef) bool { return a.Size > b.Size })
	if rows[0].Name != "large" || rows[1].Name != "medium" || rows[2].Name != "small" {
		t.Fatalf("排序结果错误: %+v", rows)
	}
}

func TestFilterLedgerRows(t *testing.T) {
	rows := []pt.TorrentRef{
		{Name: "a", Site: "M-Team", IdleDays: 9},
		{Name: "b", Site: "m-team", InvalidSeed: true},
		{Name: "c", Site: "other", HasContract: true},
	}
	got, err := filterLedgerRows(rows, "idle", "m-team")
	if err != nil {
		t.Fatalf("合法筛选不应失败: %v", err)
	}
	if len(got) != 1 || got[0].Name != "a" {
		t.Fatalf("站点与状态组合筛选错误: %+v", got)
	}
	if _, err := filterLedgerRows(rows, "unknown", ""); err == nil {
		t.Fatal("未知过滤条件应被拒绝")
	}
}
