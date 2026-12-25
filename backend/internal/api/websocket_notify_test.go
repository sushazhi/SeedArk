package api

import (
	"encoding/json"
	"testing"
	"time"

	"github.com/sushazhi/seedark/backend/internal/notify"
)

func TestBroadcastNotifyEnqueuesEnvelope(t *testing.T) {
	h := NewHub(nil, time.Second, nil)
	h.BroadcastNotify(notify.Notification{
		ID:       "n1",
		Title:    "任务出错",
		Message:  "出错了",
		Level:    notify.LevelWarning,
		Category: notify.CategoryTorrent,
	})
	select {
	case raw := <-h.broadcast:
		var env struct {
			Type string              `json:"type"`
			Data notify.Notification `json:"data"`
		}
		if err := json.Unmarshal(raw, &env); err != nil {
			t.Fatalf("unmarshal: %v", err)
		}
		if env.Type != "notify" || env.Data.ID != "n1" || env.Data.Title != "任务出错" {
			t.Fatalf("unexpected envelope: %+v", env)
		}
	case <-time.After(time.Second):
		t.Fatal("notification broadcast not enqueued")
	}
}