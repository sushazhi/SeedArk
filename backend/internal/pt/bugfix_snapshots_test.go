package pt

import (
	"path/filepath"
	"testing"
	"time"

	"github.com/sushazhi/seedark/backend/internal/state"
)

// 本文件对应 Bug 报告 #4 / #8 / #9 / #10 的回归测试：
//   - 编辑快照只覆盖显式提供的字段，未提供的元数据沿用旧值；
//   - 未提供/空 baseUrl 沿用旧地址（与 token 口径一致）；
//   - 复活不存在的档案返回 notFound（接口层转 404）；
//   - 编辑不存在的快照返回 notFound（接口层转 404）。

func newBugfixService(t *testing.T) *Service {
	t.Helper()
	st, err := state.Load(filepath.Join(t.TempDir(), "state.json"))
	if err != nil {
		t.Fatalf("加载状态失败: %v", err)
	}
	return &Service{store: st, local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
}

func strPtr(v string) *string       { return &v }
func int64Ptr(v int64) *int64       { return &v }
func float64Ptr(v float64) *float64 { return &v }
func boolPtr(v bool) *bool          { return &v }

// TestSnapshotUpdateMergesUnprovidedFields 只带 site/uploaded/bonus 的编辑，
// 不得抹掉 source/sourceAt/domain 及附属计数/等级/备注等旧值。
func TestSnapshotUpdateMergesUnprovidedFields(t *testing.T) {
	svc := newBugfixService(t)
	now := time.Now().Unix()

	old, err := svc.AddSnapshot(SiteSnapshot{
		Site:           "kp.m-team.io",
		Domain:         "kp.m-team.io",
		At:             now - 3600,
		Source:         SnapshotSourceAuto,
		SourceAt:       now - 7200,
		Uploaded:       1_000_000_000,
		Downloaded:     200_000_000,
		Ratio:          5.0,
		Bonus:          120,
		SeedBonus:      88.5,
		LevelName:      "Power User",
		SeedingCount:   12,
		SeedingSize:    9_000_000_000,
		HNRUnsatisfied: 2,
		HNRPreWarning:  1,
		LastAccessAt:   now - 1800,
		Note:           "MoviePilot 自动采集",
	})
	if err != nil {
		t.Fatalf("新增快照失败: %v", err)
	}

	// 请求只显式提供 site/uploaded/bonus，其余字段一律未提供。
	updated, err := svc.UpdateSnapshot(old.ID, SnapshotUpdate{
		Site:     strPtr("open-mirror.net"),
		Uploaded: int64Ptr(1_000_000_000),
		Bonus:    float64Ptr(120),
	})
	if err != nil {
		t.Fatalf("编辑快照失败: %v", err)
	}

	if updated.Site != "open-mirror.net" || updated.Uploaded != 1_000_000_000 || updated.Bonus != 120 {
		t.Fatalf("显式字段未被覆盖: %+v", updated)
	}
	// 未提供的元数据与附属字段必须沿用旧值，不能被空值/0 抹掉。
	want := old
	if updated.Source != want.Source || updated.SourceAt != want.SourceAt || updated.Domain != want.Domain {
		t.Errorf("来源元数据被覆盖: got source=%q sourceAt=%d domain=%q，want %+v",
			updated.Source, updated.SourceAt, updated.Domain, want)
	}
	if updated.SeedBonus != want.SeedBonus || updated.LevelName != want.LevelName ||
		updated.HNRUnsatisfied != want.HNRUnsatisfied || updated.HNRPreWarning != want.HNRPreWarning ||
		updated.SeedingCount != want.SeedingCount || updated.SeedingSize != want.SeedingSize ||
		updated.Note != want.Note || updated.Downloaded != want.Downloaded ||
		updated.Ratio != want.Ratio || updated.LastAccessAt != want.LastAccessAt {
		t.Errorf("附属字段被清空: got %+v，want %+v", updated, want)
	}

	// 合并结果必须持久化到快照存储，重启读取后旧值仍在。
	got := svc.snaps.all()
	if len(got) != 1 || got[0].ID != old.ID {
		t.Fatalf("落盘后快照列表异常: %+v", got)
	}
	if got[0].Source != want.Source || got[0].Domain != want.Domain || got[0].SeedBonus != want.SeedBonus {
		t.Errorf("持久化结果未保留旧元数据: %+v", got[0])
	}
}

// TestSnapshotUpdateExplicitZeroOverrides 显式提交 0 / 空串属于明确覆盖，
// 不得因为「零值」又被旧值顶回去。
func TestSnapshotUpdateExplicitZeroOverrides(t *testing.T) {
	svc := newBugfixService(t)
	now := time.Now().Unix()

	old, err := svc.AddSnapshot(SiteSnapshot{
		Site:      "kp.m-team.io",
		At:        now - 3600,
		Bonus:     120,
		SeedBonus: 88.5,
		LevelName: "Power User",
		Note:      "采集备注",
	})
	if err != nil {
		t.Fatalf("新增快照失败: %v", err)
	}

	updated, err := svc.UpdateSnapshot(old.ID, SnapshotUpdate{
		SeedBonus: float64Ptr(0),
		LevelName: strPtr(""),
		Note:      strPtr(""),
	})
	if err != nil {
		t.Fatalf("编辑快照失败: %v", err)
	}
	if updated.SeedBonus != 0 || updated.LevelName != "" || updated.Note != "" {
		t.Errorf("显式置零/空未生效: %+v", updated)
	}
	// 未提供的 Bonus 仍沿用旧值。
	if updated.Bonus != old.Bonus {
		t.Errorf("未提供的 Bonus 被改动: got %v，want %v", updated.Bonus, old.Bonus)
	}
}

// TestSnapshotUpdateNotFoundIsNotFound 编辑不存在的快照应返回 notFound，
// 接口层据此转 404（与删除路径统一）。
func TestSnapshotUpdateNotFoundIsNotFound(t *testing.T) {
	svc := newBugfixService(t)
	_, err := svc.UpdateSnapshot("nope", SnapshotUpdate{Site: strPtr("x")})
	if err == nil {
		t.Fatal("编辑不存在的快照应返回错误")
	}
	if !IsNotFound(err) {
		t.Fatalf("错误应判定为 notFound（404），实际 %T: %v", err, err)
	}
}

// TestSaveMPSourcePreservesBaseURLAndToken 二次保存省略 baseUrl/token 时，
// 已存地址与令牌沿用旧值；启用且旧地址为空才拒绝。
func TestSaveMPSourcePreservesBaseURLAndToken(t *testing.T) {
	svc := newBugfixService(t)

	// 先保存完整配置。
	if _, err := svc.SaveMPSource(MPSourceConfig{
		Enabled: true, BaseURL: "http://127.0.0.1:22152/api/v1/mcp", Token: "t",
	}); err != nil {
		t.Fatalf("首次保存数据源失败: %v", err)
	}

	// 只提交开关，不带地址与令牌：两者都必须沿用旧值。
	status, err := svc.SaveMPSource(MPSourceConfig{Enabled: false})
	if err != nil {
		t.Fatalf("省略地址二次保存失败: %v", err)
	}
	if status.BaseURL != "http://127.0.0.1:22152" {
		t.Errorf("BaseURL 被清空: %q", status.BaseURL)
	}
	if !status.TokenSet {
		t.Error("Token 被清空，应沿用旧值")
	}

	// 再打开开关：旧地址仍在，不应报「尚未配置地址」。
	if _, err := svc.SaveMPSource(MPSourceConfig{Enabled: true}); err != nil {
		t.Fatalf("沿用旧地址重新启用失败: %v", err)
	}

	// 全新状态下启用且没有地址，仍要拒绝。
	svc2 := newBugfixService(t)
	if _, err := svc2.SaveMPSource(MPSourceConfig{Enabled: true}); err == nil {
		t.Fatal("无地址启用数据源应被拒绝")
	}
}

// TestReviveNotFoundIsNotFound 复活不存在的档案返回 notFound（404），
// 而不是把资源不存在误报成上游故障（502）。
func TestReviveNotFoundIsNotFound(t *testing.T) {
	svc := newBugfixService(t)
	if _, _, err := svc.Revive(t.Context(), "nope"); err == nil {
		t.Fatal("复活不存在的档案应返回错误")
	} else if !IsNotFound(err) {
		t.Fatalf("错误应判定为 notFound（404），实际 %T: %v", err, err)
	}
}
