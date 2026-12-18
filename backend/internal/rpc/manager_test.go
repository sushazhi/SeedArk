package rpc

import (
	"context"
	"errors"
	"sync"
	"testing"
	"time"

	"github.com/sushazhi/seedark/backend/internal/driver"
	"github.com/sushazhi/seedark/backend/internal/models"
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

func TestSetTargetsReindexesExistingMemberWithoutRecreatingIt(t *testing.T) {
	oldTarget := Target{
		ServerID: "stable-downloader-id", Index: 0, Kind: driver.KindQBittorrent,
		URL: "http://downloader.local", User: "alice", Pass: "secret", Enabled: true,
	}
	oldMember := &member{target: oldTarget}
	m := &Manager{
		members: map[int]*member{0: oldMember},
		lastErr: map[int]string{0: "stale error for previous index"},
	}
	newTarget := oldTarget
	newTarget.Index = 1
	newTarget.Name = "renamed"

	m.SetTargets([]Target{newTarget})

	if got := m.members[1]; got != oldMember {
		t.Fatal("server reorder should move the existing member instead of creating a new backend")
	}
	if _, ok := m.members[0]; ok {
		t.Fatal("old server index should no longer exist")
	}
	if len(m.lastErr) != 0 {
		t.Fatalf("stale errors from previous indexes should be cleared: %v", m.lastErr)
	}
}

func TestSetTargetsDoesNotShareMemberAcrossDuplicateIDs(t *testing.T) {
	oldTarget := Target{
		ServerID: "same-id", Index: 0, Kind: driver.KindQBittorrent,
		URL: "http://downloader.local", User: "alice", Pass: "secret", Enabled: true,
	}
	oldMember := &member{target: oldTarget}
	m := &Manager{members: map[int]*member{0: oldMember}}
	dup := oldTarget
	dup.Index = 1
	m.SetTargets([]Target{oldTarget, dup})
	first, second := m.members[0], m.members[1]
	if first == nil || second == nil {
		t.Fatalf("两份配置都应保留成员: %+v", m.members)
	}
	if first == second {
		t.Fatal("重复 ServerID 不应让两个索引共享同一个成员，否则 target 与归属会互相覆盖")
	}
	if first != oldMember {
		t.Fatal("第一份配置应沿用旧成员")
	}
	if first.target.Index != 0 || second.target.Index != 1 {
		t.Fatalf("成员 target 索引被覆盖: %+v / %+v", first.target, second.target)
	}
}

func TestSetTargetsDoesNotShareMemberAcrossDuplicateConnections(t *testing.T) {
	oldTarget := Target{
		Index: 0, Kind: driver.KindQBittorrent,
		URL: "http://same.local", User: "alice", Pass: "secret", Enabled: true,
	}
	oldMember := &member{target: oldTarget}
	m := &Manager{members: map[int]*member{0: oldMember}}
	a := oldTarget
	a.ServerID, a.Index = "id-a", 0
	b := oldTarget
	b.ServerID, b.Index = "id-b", 1
	m.SetTargets([]Target{a, b})
	if m.members[0] == nil || m.members[1] == nil {
		t.Fatalf("两份配置都应保留成员: %+v", m.members)
	}
	if m.members[0] == m.members[1] {
		t.Fatal("连接参数相同的两行不应复用同一个成员实例")
	}
}

func TestSetTargetsInvalidatesAggregateTorrentCache(t *testing.T) {
	oldTarget := Target{
		ServerID: "stable-downloader-id", Index: 0, Kind: driver.KindTransmission,
		URL: "http://one.local", Enabled: true,
	}
	m := &Manager{
		members: map[int]*member{
			0: {target: oldTarget},
		},
		aggIndex: []int{0, 1},
		aggList:  []*models.Torrent{},
		aggAt:    time.Now(),
	}
	if m.aggList == nil {
		t.Fatal("test setup: expected a populated cache marker")
	}

	changed := oldTarget
	changed.Index = 1
	m.SetTargets([]Target{changed})

	if m.aggList != nil || !m.aggAt.IsZero() {
		t.Fatal("changing downloader membership/index must invalidate the aggregate torrent cache")
	}
}

func TestSetTargetsIncrementsAggregateTopologyVersion(t *testing.T) {
	oldTarget := Target{
		ServerID: "stable-downloader-id", Index: 0, Kind: driver.KindTransmission,
		URL: "http://one.local", Enabled: true,
	}
	m := &Manager{
		members:  map[int]*member{0: {target: oldTarget}},
		aggIndex: []int{0, 1},
	}
	_, _, _, before := m.aggregateSnapshotVersion()

	changed := oldTarget
	changed.Index = 1
	second := Target{
		ServerID: "second-downloader-id", Index: 2, Kind: driver.KindTransmission,
		URL: "http://two.local", Enabled: true,
	}
	m.SetTargets([]Target{changed, second})

	_, members, _, after := m.aggregateSnapshotVersion()
	if after != before+1 {
		t.Fatalf("topology version should advance exactly once: before=%d after=%d", before, after)
	}
	if _, ok := members[1]; !ok {
		t.Fatal("new topology snapshot should contain the reindexed member")
	}
}

type blockingTorrentBackend struct {
	driver.Backend
	started chan struct{}
	release chan struct{}
	err     error
}

func (b *blockingTorrentBackend) GetTorrentsFresh(ctx context.Context) ([]*models.Torrent, error) {
	close(b.started)
	select {
	case <-b.release:
		return nil, b.err
	case <-ctx.Done():
		return nil, ctx.Err()
	}
}

func TestAggregateRefreshRejectsResultAfterTopologyChanges(t *testing.T) {
	backend := &blockingTorrentBackend{
		started: make(chan struct{}),
		release: make(chan struct{}),
		err:     errors.New("stale backend error"),
	}
	target := Target{
		ServerID: "server-before", Index: 0, Kind: driver.KindTransmission,
		URL: "http://before.local", Enabled: true,
	}
	m := &Manager{
		client:   backend,
		cred:     Credentials{Type: driver.KindTransmission, URL: target.URL},
		members:  map[int]*member{0: {target: target, backend: backend}},
		aggIndex: []int{0},
		lastErr:  map[int]string{0: "previous error"},
		lastSeen: map[int]time.Time{},
	}
	done := make(chan error, 1)
	go func() {
		_, _, err := m.aggregateTorrentsVersion(context.Background())
		done <- err
	}()
	<-backend.started

	if err := m.Reconfigure(Credentials{Type: driver.KindTransmission, URL: "http://after.local"}); err != nil {
		t.Fatalf("reconfigure failed: %v", err)
	}
	close(backend.release)

	if err := <-done; !errors.Is(err, ErrTargetsChanged) {
		t.Fatalf("stale aggregate result should be rejected with ErrTargetsChanged, got %v", err)
	}
	if got := m.AggregateErrors()[0]; got != "" {
		t.Fatalf("stale request must not overwrite errors for the new topology, got %q", got)
	}
}
