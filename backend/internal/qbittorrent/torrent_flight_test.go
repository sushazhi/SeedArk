package qbittorrent

import (
	"context"
	"errors"
	"sync/atomic"
	"testing"
	"time"

	"github.com/sushazhi/seedark/backend/internal/models"
)

func waitQBSignal(t *testing.T, ch <-chan struct{}) {
	t.Helper()
	select {
	case <-ch:
	case <-time.After(2 * time.Second):
		t.Fatal("等待 qBittorrent 列表刷新超时")
	}
}

func TestConcurrentTorrentRefreshesShareOneFetch(t *testing.T) {
	client := &Client{}
	started := make(chan struct{})
	release := make(chan struct{})
	result := []*models.Torrent{{ID: 1}}
	var calls atomic.Int32
	fetch := func(ctx context.Context) ([]*models.Torrent, error) {
		calls.Add(1)
		close(started)
		select {
		case <-release:
			return result, nil
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}
	first := make(chan error, 1)
	go func() { _, err := client.getTorrentsWithFetch(context.Background(), false, fetch); first <- err }()
	waitQBSignal(t, started)
	second := make(chan []*models.Torrent, 1)
	go func() { list, _ := client.getTorrentsWithFetch(context.Background(), false, fetch); second <- list }()
	deadline := time.After(2 * time.Second)
	for {
		client.listMu.Lock()
		waiting := client.listFlight != nil && client.listFlight.waiters == 1
		client.listMu.Unlock()
		if waiting {
			break
		}
		select {
		case <-deadline:
			t.Fatal("第二个调用未加入共享刷新")
		default:
			time.Sleep(time.Millisecond)
		}
	}
	close(release)
	if err := <-first; err != nil {
		t.Fatal(err)
	}
	select {
	case list := <-second:
		if len(list) != 1 || list[0] != result[0] {
			t.Fatalf("共享结果错误: %+v", list)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("第二个调用未返回")
	}
	if got := calls.Load(); got != 1 {
		t.Fatalf("期望一次 RPC，实际 %d 次", got)
	}
}

func TestFreshTorrentRefreshQueuesAfterOrdinaryFlight(t *testing.T) {
	client := &Client{}
	firstStarted := make(chan struct{})
	releaseFirst := make(chan struct{})
	freshStarted := make(chan struct{})
	oldResult := []*models.Torrent{{ID: 1}}
	freshResult := []*models.Torrent{{ID: 1}, {ID: 2}}
	var calls atomic.Int32
	fetch := func(ctx context.Context) ([]*models.Torrent, error) {
		switch calls.Add(1) {
		case 1:
			close(firstStarted)
			select {
			case <-releaseFirst:
				return oldResult, nil
			case <-ctx.Done():
				return nil, ctx.Err()
			}
		case 2:
			close(freshStarted)
			return freshResult, nil
		default:
			return nil, errors.New("出现意外的重复列表请求")
		}
	}
	go func() { _, _ = client.getTorrentsWithFetch(context.Background(), false, fetch) }()
	waitQBSignal(t, firstStarted)
	freshDone := make(chan []*models.Torrent, 1)
	go func() { list, _ := client.getTorrentsWithFetch(context.Background(), true, fetch); freshDone <- list }()
	deadline := time.After(2 * time.Second)
	for {
		client.listMu.Lock()
		waiting := client.listFlight != nil && client.listFlight.next != nil && client.listFlight.next.waiters == 1
		client.listMu.Unlock()
		if waiting {
			break
		}
		select {
		case <-deadline:
			t.Fatal("Fresh 未排入普通刷新之后")
		default:
			time.Sleep(time.Millisecond)
		}
	}
	close(releaseFirst)
	waitQBSignal(t, freshStarted)
	select {
	case list := <-freshDone:
		if len(list) != 2 || list[1].ID != 2 {
			t.Fatalf("Fresh 返回旧结果: %+v", list)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("Fresh 未返回")
	}
	if got := calls.Load(); got != 2 {
		t.Fatalf("期望普通 + Fresh 两次请求，实际 %d 次", got)
	}
}

func TestFreshTorrentRefreshQueuesAfterForceFlight(t *testing.T) {
	client := &Client{}
	firstStarted := make(chan struct{})
	releaseFirst := make(chan struct{})
	secondStarted := make(chan struct{})
	oldResult := []*models.Torrent{{ID: 1}}
	newResult := []*models.Torrent{{ID: 1}, {ID: 2}}
	var calls atomic.Int32
	fetch := func(ctx context.Context) ([]*models.Torrent, error) {
		switch calls.Add(1) {
		case 1:
			close(firstStarted)
			select {
			case <-releaseFirst:
				return oldResult, nil
			case <-ctx.Done():
				return nil, ctx.Err()
			}
		case 2:
			close(secondStarted)
			return newResult, nil
		default:
			return nil, errors.New("出现意外的重复列表请求")
		}
	}
	// 第一路是轮询发起的强制刷新（读于写操作之前）
	go func() { _, _ = client.getTorrentsWithFetch(context.Background(), true, fetch) }()
	waitQBSignal(t, firstStarted)
	// 写操作完成后的确认刷新：不能并入已经在跑的强制刷新
	second := make(chan []*models.Torrent, 1)
	go func() { list, _ := client.getTorrentsWithFetch(context.Background(), true, fetch); second <- list }()
	deadline := time.After(2 * time.Second)
	for {
		client.listMu.Lock()
		queued := client.listFlight != nil && client.listFlight.next != nil && client.listFlight.next.waiters == 1
		client.listMu.Unlock()
		if queued {
			break
		}
		select {
		case <-deadline:
			t.Fatal("Fresh 未排入正在执行的强制刷新之后")
		default:
			time.Sleep(time.Millisecond)
		}
	}
	close(releaseFirst)
	waitQBSignal(t, secondStarted)
	select {
	case list := <-second:
		if len(list) != 2 || list[1].ID != 2 {
			t.Fatalf("Fresh 返回了写操作前的旧结果: %+v", list)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("Fresh 未返回")
	}
	if got := calls.Load(); got != 2 {
		t.Fatalf("期望强制刷新 + 排队 Fresh 两次请求，实际 %d 次", got)
	}
}

func TestInvalidateKeepsInFlightResultOutOfCache(t *testing.T) {
	client := &Client{}
	started := make(chan struct{})
	release := make(chan struct{})
	oldResult := []*models.Torrent{{ID: 1}}
	newResult := []*models.Torrent{{ID: 2}}
	var calls atomic.Int32
	fetch := func(ctx context.Context) ([]*models.Torrent, error) {
		switch calls.Add(1) {
		case 1:
			close(started)
			select {
			case <-release:
				return oldResult, nil
			case <-ctx.Done():
				return nil, ctx.Err()
			}
		case 2:
			return newResult, nil
		default:
			return nil, errors.New("出现意外的重复列表请求")
		}
	}
	go func() { _, _ = client.getTorrentsWithFetch(context.Background(), true, fetch) }()
	waitQBSignal(t, started)
	// 写操作作废缓存；在途刷新返回的是写前列表，不得写回缓存，后续普通读取也不能复用它
	client.invalidate()
	got := make(chan []*models.Torrent, 1)
	go func() {
		list, _ := client.getTorrentsWithFetch(context.Background(), false, fetch)
		got <- list
	}()
	deadline := time.After(2 * time.Second)
	for {
		client.listMu.Lock()
		queued := client.listFlight != nil && client.listFlight.next != nil && client.listFlight.next.waiters == 1
		client.listMu.Unlock()
		if queued {
			break
		}
		select {
		case <-deadline:
			t.Fatal("作废后的普通读取未排队到在途刷新之后")
		default:
			time.Sleep(time.Millisecond)
		}
	}
	close(release)
	select {
	case list := <-got:
		if len(list) != 1 || list[0].ID != 2 {
			t.Fatalf("普通读取返回了作废前的旧列表: %+v", list)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("普通读取未返回")
	}
	client.listMu.Lock()
	cached := client.listCache
	client.listMu.Unlock()
	if len(cached) != 1 || cached[0].ID != 2 {
		t.Fatalf("缓存被写前刷新污染: %+v", cached)
	}
}
