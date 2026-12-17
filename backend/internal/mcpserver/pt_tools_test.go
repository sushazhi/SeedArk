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
