package rpc

import (
	"context"
	"sync/atomic"
	"testing"
	"time"

	"github.com/sushazhi/seedark/backend/internal/models"
)

func TestAggregateRefreshIsSharedAndSurvivesCallerCancellation(t *testing.T) {
	manager := &Manager{targetVersion: 7}
	started := make(chan struct{})
	release := make(chan struct{})
	result := []*models.Torrent{{ID: 1}}
	var calls atomic.Int32
	fetch := func(ctx context.Context) ([]*models.Torrent, uint64, error) {
		calls.Add(1)
		close(started)
		select {
		case <-release:
			return result, 7, nil
		case <-ctx.Done():
			return nil, 7, ctx.Err()
		}
	}
	leaderCtx, cancelLeader := context.WithCancel(context.Background())
	leaderDone := make(chan error, 1)
	go func() {
		_, _, err := manager.aggregateTorrentsWithFetch(leaderCtx, 7, fetch)
		leaderDone <- err
	}()
	select {
	case <-started:
	case <-time.After(2 * time.Second):
		t.Fatal("聚合刷新未启动")
	}
	cancelLeader()
	select {
	case err := <-leaderDone:
		if err == nil { t.Fatal("已取消调用方应返回取消错误") }
	case <-time.After(2 * time.Second):
		t.Fatal("已取消调用方未及时返回")
	}
	waiterDone := make(chan []*models.Torrent, 1)
	waiterErr := make(chan error, 1)
	go func() {
		list, _, err := manager.aggregateTorrentsWithFetch(context.Background(), 7, fetch)
		if err != nil { waiterErr <- err; return }
		waiterDone <- list
	}()
	deadline := time.After(2 * time.Second)
	for {
		manager.mu.RLock()
		waiting := manager.aggFlight != nil && manager.aggFlight.waiters == 1
		manager.mu.RUnlock()
		if waiting { break }
		select {
		case <-deadline: t.Fatal("第二个调用未加入共享聚合刷新")
		default: time.Sleep(time.Millisecond)
		}
	}
	close(release)
	select {
	case err := <-waiterErr: t.Fatal(err)
	case list := <-waiterDone:
		if len(list) != 1 || list[0] != result[0] { t.Fatalf("共享结果错误: %+v", list) }
	case <-time.After(2 * time.Second): t.Fatal("等待者未收到聚合结果")
	}
	if got := calls.Load(); got != 1 { t.Fatalf("期望一次聚合 RPC，实际 %d 次", got) }
}
