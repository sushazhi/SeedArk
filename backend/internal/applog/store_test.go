package applog

import (
	"io"
	"log/slog"
	"testing"
)

func TestAppendQueryAndPersistence(t *testing.T) {
	dir := t.TempDir()
	st, err := Open(dir, 3)
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	for i, e := range []Entry{
		{Level: "info", Source: "app", Message: "one"},
		{Level: "warn", Source: "policy", Message: "two", Fields: map[string]string{"rule": "r1"}},
		{Level: "error", Source: "http", Message: "Three", Fields: map[string]string{"status": "500"}},
		{Level: "info", Source: "app", Message: "four"},
	} {
		e.Time = int64(1000 + i)
		st.Append(e)
	}
	// capacity=3：最旧的 "one" 被丢弃
	res := st.Query(Query{})
	if res.Total != 3 || len(res.Items) != 3 || res.Capacity != 3 {
		t.Fatalf("unexpected result: %+v", res)
	}
	if res.Items[0].Message != "four" || res.Items[2].Message != "two" {
		t.Fatalf("expected newest first and oldest trimmed: %+v", res.Items)
	}
	if res.Counts["info"] != 1 || res.Counts["warn"] != 1 || res.Counts["error"] != 1 {
		t.Fatalf("unexpected counts: %+v", res.Counts)
	}

	byLevel := st.Query(Query{Level: "warn"})
	if byLevel.Total != 1 || byLevel.Items[0].Message != "two" || byLevel.Counts["info"] != 1 {
		t.Fatalf("level filter mismatch: %+v", byLevel)
	}
	bySource := st.Query(Query{Source: "http"})
	if bySource.Total != 1 || bySource.Items[0].Message != "Three" {
		t.Fatalf("source filter mismatch: %+v", bySource)
	}
	bySearch := st.Query(Query{Search: "r1"})
	if bySearch.Total != 1 || bySearch.Items[0].Message != "two" {
		t.Fatalf("search should match field values: %+v", bySearch)
	}
	paged := st.Query(Query{Limit: 1, Offset: 1})
	if paged.Total != 3 || len(paged.Items) != 1 || paged.Items[0].Message != "Three" {
		t.Fatalf("pagination mismatch: %+v", paged)
	}
	_ = st.Close()

	// 重新打开验证落盘与容量裁剪
	re, err := Open(dir, 3)
	if err != nil {
		t.Fatalf("reopen: %v", err)
	}
	r2 := re.Query(Query{})
	if r2.Total != 3 || r2.Items[0].Message != "four" {
		t.Fatalf("reloaded entries mismatch: %+v", r2)
	}
	re.Clear()
	if r3 := re.Query(Query{}); r3.Total != 0 || r3.Items == nil {
		t.Fatalf("clear failed: %+v", r3)
	}
	_ = re.Close()
}

func TestHandlerCapture(t *testing.T) {
	st, err := Open(t.TempDir(), 100)
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	logger := slog.New(NewHandler(slog.NewTextHandler(io.Discard, &slog.HandlerOptions{Level: slog.LevelDebug}), st))

	logger.Debug("debug message", "k", "v")
	logger.With("component", "tester").Info("做种策略执行完成", "paused", 2)
	logger.Warn("请求失败", "err", io.EOF)
	logger.Info("request", "method", "GET", "path", "/api/torrents", "status", 200)
	logger.Info("request", "method", "GET", "path", "/api/logs", "status", 200)
	logger.Info("request", "method", "GET", "path", "/assets/app.js", "status", 200)
	logger.Info("request", "method", "GET", "path", "/app/ws", "status", 101)

	res := st.Query(Query{})
	// 应捕获：debug、policy、warn、/api/torrents、/app/ws；跳过 /api/logs 与静态资源
	if res.Total != 5 {
		t.Fatalf("expected 5 captured entries, got %d: %+v", res.Total, res.Items)
	}
	var sawDebug, sawPolicy, sawWarn, sawHTTP bool
	for _, e := range res.Items {
		switch {
		case e.Message == "debug message":
			sawDebug = e.Level == "debug" && e.Fields["k"] == "v"
		case e.Message == "做种策略执行完成":
			sawPolicy = e.Source == "policy" && e.Fields["paused"] == "2" && e.Fields["component"] == "tester"
		case e.Message == "请求失败":
			sawWarn = e.Level == "warn" && e.Fields["err"] == "EOF"
		case e.Message == "request":
			sawHTTP = e.Source == "http" && (e.Fields["path"] == "/api/torrents" || e.Fields["path"] == "/app/ws")
			if e.Fields["path"] == "/app/ws" {
				// 保留
			}
		}
	}
	if !sawDebug || !sawPolicy || !sawWarn || !sawHTTP {
		t.Fatalf("missing expected entries: debug=%v policy=%v warn=%v http=%v", sawDebug, sawPolicy, sawWarn, sawHTTP)
	}
	for _, e := range res.Items {
		if e.Fields["path"] == "/api/logs" || e.Fields["path"] == "/assets/app.js" {
			t.Fatalf("noisy entry should be skipped: %+v", e)
		}
	}
	_ = st.Close()
}

func TestHandlerRespectsNextLevel(t *testing.T) {
	st, err := Open(t.TempDir(), 10)
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	defer func() { _ = st.Close() }()
	logger := slog.New(NewHandler(slog.NewTextHandler(io.Discard, &slog.HandlerOptions{Level: slog.LevelWarn}), st))
	logger.Info("hidden info")
	logger.Warn("visible warn")
	res := st.Query(Query{})
	if res.Total != 1 || res.Items[0].Message != "visible warn" {
		t.Fatalf("level filter from next handler not respected: %+v", res)
	}
}
