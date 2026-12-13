package rpc

import (
	"context"
	"errors"
	"sync/atomic"
	"testing"
	"time"
)

func waitSignal(t *testing.T, ch <-chan struct{}) {
	t.Helper()
	select {
	case <-ch:
	case <-time.After(2 * time.Second):
		t.Fatal("timed out waiting for signal")
	}
}

func TestSharedTorrentRefreshSurvivesLeaderCancellation(t *testing.T) {
	client := &Client{}
	started := make(chan struct{})
	release := make(chan struct{})
	result := []*Torrent{{}}
	var calls atomic.Int32

	fetch := func(ctx context.Context) ([]*Torrent, error) {
		if calls.Add(1) == 1 {
			close(started)
		}
		select {
		case <-release:
			if err := ctx.Err(); err != nil {
				t.Errorf("shared request context was canceled with leader: %v", err)
			}
			return result, nil
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}

	leaderCtx, cancelLeader := context.WithCancel(context.Background())
	leaderDone := make(chan error, 1)
	go func() {
		_, err := client.getTorrentsWithFetch(leaderCtx, false, fetch)
		leaderDone <- err
	}()
	waitSignal(t, started)

	cancelLeader()
	select {
	case err := <-leaderDone:
		if !errors.Is(err, context.Canceled) {
			t.Fatalf("leader should cancel its own wait, got %v", err)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("leader did not return after cancellation")
	}

	waiterDone := make(chan []*Torrent, 1)
	waiterErr := make(chan error, 1)
	go func() {
		list, err := client.getTorrentsWithFetch(context.Background(), false, fetch)
		if err != nil {
			waiterErr <- err
			return
		}
		waiterDone <- list
	}()

	close(release)
	select {
	case err := <-waiterErr:
		t.Fatalf("waiter unexpectedly failed: %v", err)
	case list := <-waiterDone:
		if len(list) != 1 || list[0] != result[0] {
			t.Fatalf("waiter did not receive shared result: %#v", list)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("waiter did not receive completed shared refresh")
	}
	if got := calls.Load(); got != 1 {
		t.Fatalf("expected one shared fetch, got %d", got)
	}
}

func TestFreshTorrentRefreshRunsAfterOlderFlight(t *testing.T) {
	client := &Client{}
	firstStarted := make(chan struct{})
	releaseFirst := make(chan struct{})
	secondStarted := make(chan struct{})
	oldResult := []*Torrent{{}}
	freshResult := []*Torrent{{}, {}}
	var calls atomic.Int32

	fetch := func(ctx context.Context) ([]*Torrent, error) {
		switch calls.Add(1) {
		case 1:
			close(firstStarted)
			select {
			case <-releaseFirst:
				return oldResult, nil
			case <-ctx.Done():
				return nil, ctx.Err()
			}
		default:
			close(secondStarted)
			return freshResult, nil
		}
	}

	ordinaryDone := make(chan struct{})
	go func() {
		defer close(ordinaryDone)
		_, _ = client.getTorrentsWithFetch(context.Background(), false, fetch)
	}()
	waitSignal(t, firstStarted)

	freshDone := make(chan []*Torrent, 1)
	freshErr := make(chan error, 1)
	go func() {
		list, err := client.getTorrentsWithFetch(context.Background(), true, fetch)
		if err != nil {
			freshErr <- err
			return
		}
		freshDone <- list
	}()

	close(releaseFirst)
	waitSignal(t, secondStarted)
	select {
	case err := <-freshErr:
		t.Fatalf("fresh refresh failed: %v", err)
	case list := <-freshDone:
		if len(list) != len(freshResult) || list[0] != freshResult[0] {
			t.Fatalf("Fresh returned pre-existing flight result, got %#v", list)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("Fresh did not complete")
	}
	<-ordinaryDone
	if got := calls.Load(); got != 2 {
		t.Fatalf("expected old flight plus one fresh fetch, got %d", got)
	}
}

func TestConcurrentFreshTorrentRefreshesCoalesce(t *testing.T) {
	client := &Client{}
	firstStarted := make(chan struct{})
	releaseFirst := make(chan struct{})
	secondStarted := make(chan struct{})
	oldResult := []*Torrent{{}}
	freshResult := []*Torrent{{}, {}}
	var calls atomic.Int32

	fetch := func(ctx context.Context) ([]*Torrent, error) {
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
			return freshResult, nil
		default:
			return nil, errors.New("unexpected duplicate fresh fetch")
		}
	}

	go func() {
		_, _ = client.getTorrentsWithFetch(context.Background(), false, fetch)
	}()
	waitSignal(t, firstStarted)

	firstFresh := make(chan []*Torrent, 1)
	firstErr := make(chan error, 1)
	go func() {
		list, err := client.getTorrentsWithFetch(context.Background(), true, fetch)
		if err != nil {
			firstErr <- err
			return
		}
		firstFresh <- list
	}()

	// 等待第一个 Fresh 确实排入旧 flight 的 next，并已开始等待。
	deadline := time.After(2 * time.Second)
	var queuedFlight *torrentListFlight
	for {
		client.listMu.Lock()
		if client.listFlight != nil {
			queuedFlight = client.listFlight.next
		}
		waiting := queuedFlight != nil && queuedFlight.waiters >= 1
		client.listMu.Unlock()
		if waiting {
			break
		}
		select {
		case <-deadline:
			t.Fatal("first Fresh did not queue behind the active flight")
		default:
			time.Sleep(time.Millisecond)
		}
	}

	secondFresh := make(chan []*Torrent, 1)
	secondErr := make(chan error, 1)
	go func() {
		list, err := client.getTorrentsWithFetch(context.Background(), true, fetch)
		if err != nil {
			secondErr <- err
			return
		}
		secondFresh <- list
	}()

	// 确认第二个调用也已加入同一个待执行 Fresh，再释放旧请求。
	deadline = time.After(2 * time.Second)
	for {
		client.listMu.Lock()
		waiting := queuedFlight.waiters >= 2
		client.listMu.Unlock()
		if waiting {
			break
		}
		select {
		case <-deadline:
			t.Fatal("second Fresh did not join the queued flight")
		default:
			time.Sleep(time.Millisecond)
		}
	}

	close(releaseFirst)
	waitSignal(t, secondStarted)

	for name, result := range map[string]<-chan []*Torrent{
		"first": firstFresh,
		"second": secondFresh,
	} {
		select {
		case err := <-firstErr:
			t.Fatalf("%s Fresh failed: %v", name, err)
		case err := <-secondErr:
			t.Fatalf("%s Fresh failed: %v", name, err)
		case list := <-result:
			if len(list) != len(freshResult) || list[0] != freshResult[0] {
				t.Fatalf("%s Fresh returned unexpected result: %#v", name, list)
			}
		case <-time.After(2 * time.Second):
			t.Fatalf("%s Fresh did not complete", name)
		}
	}
	if got := calls.Load(); got != 2 {
		t.Fatalf("expected old flight plus one coalesced fresh fetch, got %d", got)
	}
}
