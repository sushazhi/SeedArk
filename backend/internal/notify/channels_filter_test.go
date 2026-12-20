package notify

import (
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"
)

func TestChannelNotificationFilters(t *testing.T) {
	ch := Channel{Type: ChannelWebhook, Categories: []string{CategoryTorrent}, MinLevel: LevelWarning}
	if chMatches := channelMatchesNotification(ch, Notification{Category: CategoryTorrent, Level: LevelInfo}); chMatches {
		t.Fatal("info notification should be filtered out by warning minLevel")
	}
	if ok := channelMatchesNotification(ch, Notification{Category: CategoryPolicy, Level: LevelError}); ok {
		t.Fatal("policy notification should be filtered out by torrent categories")
	}
	if ok := channelMatchesNotification(ch, Notification{Category: CategoryTorrent, Level: LevelError}); !ok {
		t.Fatal("error torrent notification should pass filters")
	}
	// 未配置筛选条件时保持兼容，接收全部通知。
	if ok := channelMatchesNotification(Channel{Type: ChannelDingTalk}, Notification{Category: CategorySystem, Level: LevelInfo}); !ok {
		t.Fatal("channel without filters should receive all notifications")
	}
}

func TestChannelFilteringDispatchAndPersistence(t *testing.T) {
	var delivered atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		delivered.Add(1)
		w.WriteHeader(http.StatusOK)
	}))
	defer srv.Close()

	dir := t.TempDir()
	svc, err := New(dir)
	if err != nil {
		t.Fatalf("new: %v", err)
	}
	if err := svc.SaveChannels([]Channel{{
		Type:       ChannelWebhook,
		Enabled:    true,
		Config:     map[string]string{"url": srv.URL},
		Categories: []string{CategoryTorrent},
		MinLevel:   LevelWarning,
	}}); err != nil {
		t.Fatalf("save channels: %v", err)
	}

	// 不匹配分类或级别的通知不应触发渠道投递。
	svc.Add(Notification{Category: CategoryTorrent, Level: LevelInfo, Title: "info", Message: "m"})
	svc.Add(Notification{Category: CategoryPolicy, Level: LevelError, Title: "policy", Message: "m"})
	time.Sleep(150 * time.Millisecond)
	if got := delivered.Load(); got != 0 {
		t.Fatalf("filtered notifications should not be delivered, got %d requests", got)
	}

	svc.Add(Notification{Category: CategoryTorrent, Level: LevelError, Title: "error", Message: "m"})
	deadline := time.Now().Add(2 * time.Second)
	for delivered.Load() == 0 && time.Now().Before(deadline) {
		time.Sleep(20 * time.Millisecond)
	}
	if got := delivered.Load(); got != 1 {
		t.Fatalf("expected 1 matching delivery, got %d", got)
	}

	reloaded, err := New(dir)
	if err != nil {
		t.Fatalf("reload: %v", err)
	}
	st := channelStatusOf(reloaded.Channels(), ChannelWebhook)
	if len(st.Categories) != 1 || st.Categories[0] != CategoryTorrent || st.MinLevel != LevelWarning {
		t.Fatalf("channel filters were not persisted: %+v", st)
	}

	if err := reloaded.SaveChannels([]Channel{{Type: ChannelWebhook, Categories: []string{"unknown"}}}); err == nil {
		t.Fatal("unknown category should be rejected")
	}
	if err := reloaded.SaveChannels([]Channel{{Type: ChannelWebhook, MinLevel: "debug"}}); err == nil {
		t.Fatal("unsupported minLevel should be rejected")
	}
	// 全选分类会归一化为空（全部），warn 归一化为 warning。
	if err := reloaded.SaveChannels([]Channel{{
		Type:       ChannelWebhook,
		Config:     map[string]string{"url": srv.URL},
		Categories: []string{CategorySystem, CategoryConnection, CategoryTorrent, CategoryPolicy, CategoryAutoMove},
		MinLevel:   "warn",
	}}); err != nil {
		t.Fatalf("save normalized filters: %v", err)
	}
	norm := channelStatusOf(reloaded.Channels(), ChannelWebhook)
	if len(norm.Categories) != 0 || norm.MinLevel != LevelWarning {
		t.Fatalf("unexpected normalized filters: %+v", norm)
	}
}
