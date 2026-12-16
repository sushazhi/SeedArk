package rpc

import (
	"sync"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/driver"
)

func TestAggregateSnapshotKeepsIndexesAndMembersConsistent(t *testing.T) {
	m := &Manager{
		members:  make(map[int]*member),
		aggIndex: []int{},
	}

	const iterations = 5000
	var wg sync.WaitGroup
	finished := make(chan struct{})

	wg.Add(1)
	go func() {
		defer wg.Done()
		defer close(finished)
		for i := 0; i < iterations; i++ {
			idx := i % 3
			m.mu.Lock()
			m.members = map[int]*member{
				idx: {target: Target{Index: idx}},
			}
			m.aggIndex = []int{idx}
			m.mu.Unlock()
		}
	}()

	for range 4 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for {
				select {
				case <-finished:
					return
				default:
				}
				indexes, members, _ := m.aggregateSnapshot()
				for _, idx := range indexes {
					if got, ok := members[idx]; !ok || got.target.Index != idx {
						t.Errorf("snapshot returned index %d without a matching member", idx)
						return
					}
				}
			}
		}()
	}
	wg.Wait()
}

func TestAggregateSnapshotReturnsIndependentIndexSlice(t *testing.T) {
	m := &Manager{
		members: map[int]*member{
			2: {target: Target{Index: 2}},
		},
		aggIndex: []int{2},
	}

	indexes, members, _ := m.aggregateSnapshot()
	if len(indexes) != 1 {
		t.Fatalf("unexpected snapshot indexes: %v", indexes)
	}
	if got, ok := members[2]; !ok || got.target.Index != 2 {
		t.Fatalf("unexpected snapshot: indexes=%v members=%v", indexes, members)
	}
	indexes[0] = 99
	if got := m.AggregateIndexes(); len(got) != 1 || got[0] != 2 {
		t.Fatalf("mutating snapshot indexes changed manager state: %v", got)
	}
}

func TestSameBackendRequiresMatchingUsername(t *testing.T) {
	target := Target{Kind: driver.KindTransmission, URL: "http://downloader.local:9091", User: "alice"}
	credentials := Credentials{Type: driver.KindTransmission, URL: target.URL, User: "alice"}

	if !sameBackend(target, credentials) {
		t.Fatal("identical downloader credentials should match")
	}
	credentials.User = "bob"
	if sameBackend(target, credentials) {
		t.Fatal("different downloader usernames must not match")
	}
	credentials.User = "alice"
	credentials.Type = driver.KindQBittorrent
	if sameBackend(target, credentials) {
		t.Fatal("different downloader kinds must not match")
	}
}
