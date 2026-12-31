package api

import (
	"bytes"
	"encoding/json"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/models"
)

// Fresh 拉取每轮都是新对象：内容一致的新对象不得重新序列化，内容变化（含嵌套字段）必须重新序列化。
func TestMarshalTorrentBodiesComparesContentNotPointer(t *testing.T) {
	first := &models.Torrent{ID: 1, Name: "same"}
	initial, initialModels, err := marshalTorrentBodies([]*models.Torrent{first}, nil)
	if err != nil {
		t.Fatal(err)
	}
	if initial[0] == nil {
		t.Fatal("首轮必须序列化全部种子")
	}

	freshSame := &models.Torrent{ID: 1, Name: "same"}
	reused, reusedModels, err := marshalTorrentBodies([]*models.Torrent{freshSame}, initialModels)
	if err != nil {
		t.Fatal(err)
	}
	if reused[0] != nil {
		t.Fatal("内容未变化的新对象不应重新序列化")
	}
	if reusedModels[1] != freshSame {
		t.Fatal("基线应更新为最新一轮对象")
	}

	// 顶层字段变化
	renamed := &models.Torrent{ID: 1, Name: "changed"}
	next, nextModels, err := marshalTorrentBodies([]*models.Torrent{renamed}, reusedModels)
	if err != nil {
		t.Fatal(err)
	}
	if next[0] == nil || bytes.Equal(next[0], initial[0]) {
		t.Fatal("顶层字段变化必须重新序列化")
	}
	if !json.Valid(next[0]) {
		t.Fatalf("序列化结果不是合法 JSON: %q", next[0])
	}

	// 嵌套切片字段变化（tracker 状态是列表里最常变的嵌套数据）
	tracked := &models.Torrent{ID: 1, Name: "changed", TrackerStats: []models.TrackerStat{{Host: "tracker.example"}}}
	next2, next2Models, err := marshalTorrentBodies([]*models.Torrent{tracked}, nextModels)
	if err != nil {
		t.Fatal(err)
	}
	if next2[0] == nil {
		t.Fatal("嵌套字段变化必须重新序列化")
	}

	// 新增 ID 与空基线（首轮）
	added := &models.Torrent{ID: 2, Name: "new"}
	third, thirdModels, err := marshalTorrentBodies([]*models.Torrent{tracked, added}, next2Models)
	if err != nil {
		t.Fatal(err)
	}
	if third[0] != nil {
		t.Fatal("未变化对象仍不应重新序列化")
	}
	if third[1] == nil {
		t.Fatal("新增对象必须序列化")
	}
	if _, ok := thirdModels[2]; !ok {
		t.Fatal("基线应包含新增对象")
	}

	// 去掉 ID=1 后，下一轮应能识别出它已被移除
	removed, removedModels, err := marshalTorrentBodies([]*models.Torrent{}, thirdModels)
	if err != nil {
		t.Fatal(err)
	}
	if len(removed) != 0 || len(removedModels) != 0 {
		t.Fatalf("空列表应清空基线: bodies=%d models=%d", len(removed), len(removedModels))
	}
}
