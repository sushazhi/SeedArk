package rpc

import (
	"context"
	"errors"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/driver"
)

func TestDormantManagerWhenUnconfigured(t *testing.T) {
	ctx := context.Background()
	m, err := NewManager(Credentials{})
	if err != nil {
		t.Fatalf("未配置状态创建 Manager 不应报错: %v", err)
	}
	if got := m.Credentials().URL; got != "" {
		t.Fatalf("未配置状态不应带默认地址，实际 %q", got)
	}
	if got := m.Kind(); got != driver.KindTransmission {
		t.Fatalf("未配置状态类型应为 transmission，实际 %v", got)
	}
	if _, err := m.Ping(ctx); !errors.Is(err, ErrNotConfigured) {
		t.Fatalf("Ping 应返回 ErrNotConfigured，实际 %v", err)
	}
	if list, err := m.GetTorrents(ctx); err != nil || len(list) != 0 {
		t.Fatalf("空列表读取应成功且为空，list=%d err=%v", len(list), err)
	}
	if list, err := m.GetTorrentsFresh(ctx); err != nil || len(list) != 0 {
		t.Fatalf("空列表强制刷新应成功且为空，list=%d err=%v", len(list), err)
	}
	if sites, err := m.GetTorrentSites(ctx); err != nil || len(sites) != 0 {
		t.Fatalf("站点映射应为空且不报错，len=%d err=%v", len(sites), err)
	}
	if sess, err := m.GetSession(ctx); err != nil || sess != nil {
		t.Fatalf("未配置状态会话应为 nil 且不报错，sess=%v err=%v", sess, err)
	}
	if err := m.StartTorrents(ctx, []int64{1}); !errors.Is(err, ErrNotConfigured) {
		t.Fatalf("写操作应返回 ErrNotConfigured，实际 %v", err)
	}

	// 界面添加/切换到真实服务器后应切回正常驱动，再清空可回到未配置占位
	if err := m.Reconfigure(Credentials{Type: driver.KindQBittorrent, URL: "http://127.0.0.1:8080"}); err != nil {
		t.Fatalf("切换到 qBittorrent 不应失败: %v", err)
	}
	if m.Kind() != driver.KindQBittorrent {
		t.Fatalf("切换后类型应为 qbittorrent，实际 %v", m.Kind())
	}
	if err := m.Reconfigure(Credentials{}); err != nil {
		t.Fatalf("切回未配置状态不应失败: %v", err)
	}
	if _, err := m.Ping(ctx); !errors.Is(err, ErrNotConfigured) {
		t.Fatalf("切回未配置后 Ping 应返回 ErrNotConfigured，实际 %v", err)
	}

	// 已显式指定类型但尚未填地址时，占位后端应保留该类型（设置页据此展示对应表单）
	qm, err := NewManager(Credentials{Type: driver.KindQBittorrent})
	if err != nil {
		t.Fatalf("未配置地址的 qBittorrent 创建 Manager 不应报错: %v", err)
	}
	if qm.Kind() != driver.KindQBittorrent {
		t.Fatalf("占位后端应保留 qbittorrent 类型，实际 %v", qm.Kind())
	}
}

// NewProbe 遇到空地址也会返回占位后端而不是报错（调用方「保存前探测」只在地址非空时走这里），
// 钉住该约定：若不慎传入空地址，Ping 会明确报 ErrNotConfigured 而不是去连默认端口。
func TestNewProbeEmptyURLReturnsDormant(t *testing.T) {
	b, err := NewProbe(Credentials{})
	if err != nil {
		t.Fatalf("空地址探测构造不应报错: %v", err)
	}
	if b.Kind() != driver.KindTransmission {
		t.Fatalf("空地址占位后端应保留默认 transmission 类型，实际 %v", b.Kind())
	}
	if _, err := b.Ping(context.Background()); !errors.Is(err, ErrNotConfigured) {
		t.Fatalf("占位后端 Ping 应返回 ErrNotConfigured，实际 %v", err)
	}
}
