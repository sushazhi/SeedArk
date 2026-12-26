package api

import (
	"context"
	"encoding/json"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/sushazhi/seedark/backend/internal/driver"
	"github.com/sushazhi/seedark/backend/internal/notify"
	"github.com/sushazhi/seedark/backend/internal/qbmock"
	"github.com/sushazhi/seedark/backend/internal/rpc"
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

// TestPollLoopKeepsDetectingEventsWithoutClients 验证没有任何 WebSocket 客户端
// （界面未打开）时，后端轮询仍持续运行并在下载器断连时生成通知。
// 通知生成依赖 Hub 轮询，若轮询在无客户端时停摆，关闭页面后就再也收不到推送。
func TestPollLoopKeepsDetectingEventsWithoutClients(t *testing.T) {
	mock := httptest.NewServer(qbmock.New(qbmock.Options{Seed: 2}))
	mgr, err := rpc.NewManager(rpc.Credentials{Type: driver.KindQBittorrent, URL: mock.URL})
	if err != nil {
		mock.Close()
		t.Fatalf("创建 Manager 失败: %v", err)
	}
	svc, err := notify.New("")
	if err != nil {
		mock.Close()
		t.Fatalf("notify.New: %v", err)
	}
	hub := NewHub(mgr, 20*time.Millisecond, nil)
	hub.SetNotifier(svc)
	ctx, cancel := context.WithCancel(context.Background())
	hub.Start(ctx)
	defer func() {
		cancel()
		hub.Wait()
	}()

	// 等待首轮轮询完成：建立事件检测基准，首轮本身不产生通知
	deadline := time.Now().Add(3 * time.Second)
	for {
		hub.mu.RLock()
		ready := hub.curTorrents != nil
		hub.mu.RUnlock()
		if ready {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("首轮轮询超时")
		}
		time.Sleep(5 * time.Millisecond)
	}

	// 关闭下载器后唤醒一次后台轮询，模拟界面关闭期间下载器断开
	mock.Close()
	hub.Signal()

	deadline = time.Now().Add(3 * time.Second)
	for {
		for _, n := range svc.List(notify.ListQuery{}).Items {
			if n.Event == "connection.lost" {
				return
			}
		}
		if time.Now().After(deadline) {
			t.Fatal("无客户端时后台轮询未生成连接中断通知")
		}
		time.Sleep(10 * time.Millisecond)
	}
}
