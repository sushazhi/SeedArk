package api

import (
	"bytes"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/models"
)

func TestMarshalTorrentBodiesReusesUnchangedReadOnlyObjects(t *testing.T) {
	first := &models.Torrent{ID: 1, Name: "same"}
	initial, initialByID, initialModels, err := marshalTorrentBodies([]*models.Torrent{first}, nil, nil)
	if err != nil { t.Fatal(err) }
	reused, reusedByID, reusedModels, err := marshalTorrentBodies([]*models.Torrent{first}, initialByID, initialModels)
	if err != nil { t.Fatal(err) }
	if &initial[0][0] != &reused[0][0] {
		t.Fatal("未变化对象应复用原 JSON 字节")
	}
	if !bytes.Equal(initial[0], reused[0]) || reusedModels[1] != first || len(reusedByID) != 1 {
		t.Fatal("复用结果不正确")
	}
	updated := &models.Torrent{ID: 1, Name: "changed"}
	next, _, _, err := marshalTorrentBodies([]*models.Torrent{updated}, reusedByID, reusedModels)
	if err != nil { t.Fatal(err) }
	if bytes.Equal(reused[0], next[0]) {
		t.Fatal("替换后的对象必须重新序列化")
	}
}
