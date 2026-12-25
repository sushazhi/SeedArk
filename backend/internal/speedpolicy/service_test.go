package speedpolicy

import (
	"context"
	"errors"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/rpc"
	"github.com/sushazhi/seedark/backend/internal/state"
)

func TestPlanDirPerTorrentCapsEachTorrent(t *testing.T) {
	rule := &state.SpeedPolicyRule{ID: "r1", Enabled: true, DownLimit: 100, PerTorrent: true}
	torrents := []*rpc.Torrent{
		{ID: 1, Status: 4},
		{ID: 2, Status: 4},
	}
	got := (&Service{}).planDir(state.SpeedDirectionDown, []*state.SpeedPolicyRule{rule}, torrents, nil, &state.State{})
	if len(got) != 2 || got[1] != 100 || got[2] != 100 {
		t.Fatalf("按种子限速应给每颗种子各自下发 100 KB/s, got=%v", got)
	}
}

func TestPlanDirPerTorrentSkipsManuallyLimitedTorrents(t *testing.T) {
	rule := &state.SpeedPolicyRule{ID: "r1", Enabled: true, UpLimit: 200, PerTorrent: true}
	torrents := []*rpc.Torrent{
		{ID: 1, Status: 6},
		{ID: 2, Status: 6, UploadLimited: true, UploadLimit: 50}, // 用户手动限速
	}
	st := &state.State{}
	got := (&Service{}).planDir(state.SpeedDirectionUp, []*state.SpeedPolicyRule{rule}, torrents, nil, st)
	if len(got) != 1 || got[1] != 200 {
		t.Fatalf("按种子限速应只接管未手动限速的种子, got=%v", got)
	}
}

func TestPlanDirSharedCapSplitsAcrossTorrents(t *testing.T) {
	rule := &state.SpeedPolicyRule{ID: "r1", Enabled: true, DownLimit: 100}
	torrents := []*rpc.Torrent{
		{ID: 1, Status: 4},
		{ID: 2, Status: 4},
	}
	got := (&Service{}).planDir(state.SpeedDirectionDown, []*state.SpeedPolicyRule{rule}, torrents, nil, &state.State{})
	if len(got) != 2 || got[1] != 50 || got[2] != 50 {
		t.Fatalf("默认整组总上限应均分给组内种子, got=%v", got)
	}
}

func TestAcquireTickHonorsContextCancellation(t *testing.T) {
	s := &Service{tickSem: make(chan struct{}, 1)}
	s.tickSem <- struct{}{}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if err := s.acquireTick(ctx); !errors.Is(err, context.Canceled) {
		t.Fatalf("acquireTick() error = %v, want context.Canceled", err)
	}
}


func TestReconcileAppliedIdentityAcrossActiveServerSwitch(t *testing.T) {
	serverIndex := 0
	// 切换前：服务器 0 是活动下载器，ID 保持本地原始值。
	beforeID := int64(42)
	applied := map[int64]state.SpeedApplied{
		beforeID: {
			Down:        512,
			Honors:      true,
			ServerIndex: &serverIndex,
			LocalID:     42,
		},
	}

	// 切换后：服务器 0 变成非活动成员，ID 被编码；归属和本地 ID 不变。
	afterID := rpc.EncodeID(serverIndex, 42)
	torrents := []*rpc.Torrent{{ID: afterID, ServerIndex: &serverIndex}}
	got := reconcileAppliedIdentity(applied, torrents)
	if len(got) != 1 {
		t.Fatalf("切换后接管记录数量 = %d, want 1", len(got))
	}
	record, ok := got[afterID]
	if !ok {
		t.Fatalf("接管记录未迁移到新 ID %d: %+v", afterID, got)
	}
	if record.Down != 512 || record.LocalID != 42 || record.ServerIndex == nil || *record.ServerIndex != serverIndex {
		t.Fatalf("迁移后的接管记录身份或限速值错误: %+v", record)
	}
}

func TestReconcileAppliedIdentityDoesNotGuessLegacyOwner(t *testing.T) {
	// 旧版本记录没有 serverIndex；当前列表中 ID 不匹配时，不能猜成另一台同号种子。
	legacy := map[int64]state.SpeedApplied{7: {Down: 256}}
	otherServer := 1
	torrents := []*rpc.Torrent{{ID: rpc.EncodeID(otherServer, 7), ServerIndex: &otherServer}}
	got := reconcileAppliedIdentity(legacy, torrents)
	if _, ok := got[7]; !ok {
		t.Fatalf("无法确认归属的旧记录不应被静默删除: %+v", got)
	}
	if _, ok := got[rpc.EncodeID(otherServer, 7)]; ok {
		t.Fatalf("旧记录不应被错误关联到另一台服务器: %+v", got)
	}
}


func TestReconcileAppliedIdentitySurvivesServerReordering(t *testing.T) {
	oldIndex := 2
	applied := map[int64]state.SpeedApplied{
		rpc.EncodeID(oldIndex, 99): {
			Down:        128,
			ServerIndex: &oldIndex,
			ServerKey:   "stable-downloader-key",
			LocalID:     99,
		},
	}
	newIndex := 0
	newID := int64(99) // after reordering, this server is now the active downloader
	torrents := []*rpc.Torrent{{
		ID:          newID,
		ServerIndex: &newIndex,
		ServerKey:   "stable-downloader-key",
	}}
	got := reconcileAppliedIdentity(applied, torrents)
	record, ok := got[newID]
	if !ok {
		t.Fatalf("服务器重排后未按稳定摘要迁移记录: %+v", got)
	}
	if record.Down != 128 || record.ServerIndex == nil || *record.ServerIndex != newIndex {
		t.Fatalf("重排后的记录归属错误: %+v", record)
	}
}


// 下载器暂时不可见时必须保留接管记录，等其恢复后才能安全释放引擎限速。
func TestReconcileAppliedIdentityKeepsUnavailableDownloaderRecord(t *testing.T) {
	applied := map[int64]state.SpeedApplied{
		rpc.EncodeID(2, 99): {
			Down:      128,
			ServerKey: "offline-downloader-key",
			LocalID:   99,
		},
	}
	// 聚合结果只有另一台在线下载器的种子。
	otherIndex := 0
	torrents := []*rpc.Torrent{{
		ID:          7,
		ServerIndex: &otherIndex,
		ServerKey:   "online-downloader-key",
	}}
	got := reconcileAppliedIdentity(applied, torrents)
	record, ok := got[rpc.EncodeID(2, 99)]
	if !ok || record.ServerKey != "offline-downloader-key" || record.Down != 128 {
		t.Fatalf("离线下载器的接管记录应保留，got=%+v", got)
	}
}

// 下载器仍可见且本地种子已不存在时，旧记录可以安全清理。
func TestReconcileAppliedIdentityPrunesDeletedTorrentOnVisibleDownloader(t *testing.T) {
	applied := map[int64]state.SpeedApplied{
		rpc.EncodeID(2, 99): {
			Down:      128,
			ServerKey: "visible-downloader-key",
			LocalID:   99,
		},
	}
	otherIndex := 2
	torrents := []*rpc.Torrent{{
		ID:          rpc.EncodeID(otherIndex, 100),
		ServerIndex: &otherIndex,
		ServerKey:   "visible-downloader-key",
	}}
	got := reconcileAppliedIdentity(applied, torrents)
	if _, ok := got[rpc.EncodeID(2, 99)]; ok {
		t.Fatalf("在线下载器中已不存在的种子记录应清理，got=%+v", got)
	}
}
