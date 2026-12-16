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


// 稳定服务器 ID 优先于连接参数：修改地址/用户名/密码后仍保持接管记录归属。
func TestTargetIdentityPrefersPersistentServerID(t *testing.T) {
	base := Target{ServerID: "server-uuid-1", Kind: driver.KindTransmission, URL: "http://one", User: "alice", Pass: "old"}
	changed := base
	changed.URL = "http://two"
	changed.User = "bob"
	changed.Pass = "new"
	if targetIdentity(base) != targetIdentity(changed) {
		t.Fatal("连接参数修改不应改变持久化服务器身份")
	}
	other := changed
	other.ServerID = "server-uuid-2"
	if targetIdentity(base) == targetIdentity(other) {
		t.Fatal("不同服务器 ID 不应共享身份")
	}
}


func TestSameTargetReusesConnectionAcrossServerReorder(t *testing.T) {
	before := Target{
		ServerID: "stable-id", Index: 0, Kind: driver.KindQBittorrent,
		URL: "http://downloader.local", User: "alice", Pass: "secret", Enabled: true,
	}
	after := before
	after.Index = 3
	after.Name = "renamed"
	if !sameTarget(before, after) {
		t.Fatal("changing server index or display name should reuse the existing backend session")
	}
	after.Pass = "rotated"
	if sameTarget(before, after) {
		t.Fatal("changing credentials must rebuild the backend session")
	}
	after = before
	after.URL = "http://another.local"
	if sameTarget(before, after) {
		t.Fatal("changing endpoint must rebuild the backend session")
	}
}
