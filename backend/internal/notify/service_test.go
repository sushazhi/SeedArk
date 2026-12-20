package notify

import (
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"
)

func TestAddListPersistence(t *testing.T) {
	dir := t.TempDir()
	svc, err := New(dir)
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	first := svc.Add(Notification{Level: LevelInfo, Category: CategorySystem, Title: "first", Message: "m1"})
	if first == nil || first.ID == "" {
		t.Fatalf("Add returned %#v", first)
	}
	second := svc.Add(Notification{Level: LevelWarning, Category: CategoryPolicy, Title: "second", Message: "m2", Params: map[string]string{"rule": "r1"}})

	res := svc.List(ListQuery{})
	if len(res.Items) != 2 || res.Unread != 2 || res.Total != 2 {
		t.Fatalf("unexpected list: %+v", res)
	}
	if res.Items[0].ID != second.ID || res.Items[1].ID != first.ID {
		t.Fatalf("expected newest first, got %s then %s", res.Items[0].ID, res.Items[1].ID)
	}
	if res.Items[0].Params["rule"] != "r1" {
		t.Fatalf("params not persisted in result: %+v", res.Items[0])
	}

	if n := svc.SetRead([]string{first.ID}, true); n != 1 {
		t.Fatalf("expected 1 marked read, got %d", n)
	}
	res = svc.List(ListQuery{Filter: "unread"})
	if len(res.Items) != 1 || res.Items[0].ID != second.ID || res.Unread != 1 || res.Total != 1 {
		t.Fatalf("unread filter failed: %+v", res)
	}
	if cat := svc.List(ListQuery{Category: CategoryPolicy}); len(cat.Items) != 1 || cat.Items[0].ID != second.ID || cat.Unread != 1 {
		t.Fatalf("category filter failed: %+v", cat)
	}

	// 重新加载验证持久化（读状态、参数、分类）
	reloaded, err := New(dir)
	if err != nil {
		t.Fatalf("reload: %v", err)
	}
	r2 := reloaded.List(ListQuery{})
	if len(r2.Items) != 2 || r2.Unread != 1 || r2.Items[1].Read != true || r2.Items[1].ID != first.ID {
		t.Fatalf("reloaded state mismatch: %+v", r2)
	}
}

func TestMaxItemsTrimmed(t *testing.T) {
	svc, _ := New("")
	svc.max = 2
	a := svc.Add(Notification{Title: "a"})
	b := svc.Add(Notification{Title: "b"})
	c := svc.Add(Notification{Title: "c"})
	res := svc.List(ListQuery{})
	if len(res.Items) != 2 || res.Items[0].ID != c.ID || res.Items[1].ID != b.ID {
		t.Fatalf("expected latest two (c,b), got %+v", res.Items)
	}
	if svc.Delete(a.ID) {
		t.Fatalf("trimmed notification should not exist")
	}
}

func TestDuplicateSuppressed(t *testing.T) {
	svc, _ := New("")
	n1 := svc.Add(Notification{Title: "first", DedupeKey: "k", DedupeWindow: time.Hour})
	if n1 == nil {
		t.Fatal("first add should succeed")
	}
	if n2 := svc.Add(Notification{Title: "second", DedupeKey: "k", DedupeWindow: time.Hour}); n2 != nil {
		t.Fatal("duplicate within window should be suppressed")
	}
	if n3 := svc.Add(Notification{Title: "other", DedupeKey: "k2", DedupeWindow: time.Hour}); n3 == nil {
		t.Fatal("different key should succeed")
	}
	if n4 := svc.Add(Notification{Title: "no window", DedupeKey: "k"}); n4 == nil {
		t.Fatal("empty window should not suppress")
	}
}

func TestReadDeleteClear(t *testing.T) {
	svc, _ := New("")
	a := svc.Add(Notification{Title: "a"})
	b := svc.Add(Notification{Title: "b"})
	c := svc.Add(Notification{Title: "c"})

	if n := svc.SetRead([]string{a.ID, b.ID}, true); n != 2 {
		t.Fatalf("expected 2 updated, got %d", n)
	}
	if n := svc.SetRead([]string{a.ID}, false); n != 1 {
		t.Fatalf("expected 1 unmark, got %d", n)
	}
	if sum := svc.Summary(); sum.Unread != 2 || sum.Total != 3 {
		t.Fatalf("summary mismatch: %+v", sum)
	}
	if n := svc.MarkAllRead(); n != 2 {
		t.Fatalf("expected 2 marked, got %d", n)
	}
	if sum := svc.Summary(); sum.Unread != 0 {
		t.Fatalf("expected 0 unread, got %d", sum.Unread)
	}
	svc.SetRead([]string{c.ID}, false)
	if n := svc.Clear("read"); n != 2 {
		t.Fatalf("expected 2 read cleared, got %d", n)
	}
	if res := svc.List(ListQuery{}); len(res.Items) != 1 || res.Items[0].ID != c.ID {
		t.Fatalf("remaining should be c: %+v", res.Items)
	}
	if n := svc.Clear("all"); n != 1 {
		t.Fatalf("expected 1 cleared, got %d", n)
	}
	if res := svc.List(ListQuery{}); len(res.Items) != 0 || res.Items == nil {
		t.Fatalf("expected empty non-nil list, got %#v", res.Items)
	}
}

func TestSaveWebhookValidation(t *testing.T) {
	svc, _ := New("")
	if err := svc.SaveWebhook(WebhookConfig{Enabled: true}); err == nil {
		t.Fatal("enabled without URL should fail")
	}
	if err := svc.SaveWebhook(WebhookConfig{Enabled: true, URL: "ftp://example.com"}); err == nil {
		t.Fatal("non-http scheme should fail")
	}
	if err := svc.SaveWebhook(WebhookConfig{Enabled: true, URL: "not a url"}); err == nil {
		t.Fatal("malformed URL should fail")
	}
	if err := svc.SaveWebhook(WebhookConfig{Enabled: true, URL: "https://example.com/hook", Secret: " s "}); err != nil {
		t.Fatalf("valid config rejected: %v", err)
	}
	st := svc.WebhookSettings()
	if !st.Enabled || st.URL != "https://example.com/hook" || st.Secret != "s" {
		t.Fatalf("unexpected settings: %+v", st)
	}
}

func TestWebhookDelivery(t *testing.T) {
	type got struct {
		header http.Header
		body   map[string]any
	}
	ch := make(chan got, 1)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		raw, _ := io.ReadAll(r.Body)
		var body map[string]any
		_ = json.Unmarshal(raw, &body)
		ch <- got{header: r.Header.Clone(), body: body}
		w.WriteHeader(http.StatusNoContent)
	}))
	defer srv.Close()

	svc, _ := New(t.TempDir())
	if err := svc.SaveWebhook(WebhookConfig{Enabled: true, URL: srv.URL, Secret: "topsecret"}); err != nil {
		t.Fatalf("save webhook: %v", err)
	}
	n := svc.Add(Notification{
		Level: LevelWarning, Category: CategoryPolicy, Event: "policy.executed",
		Title: "t", Message: "m", Params: map[string]string{"count": "3"},
	})
	if n == nil {
		t.Fatal("add failed")
	}

	select {
	case g := <-ch:
		if g.header.Get("X-SeedArk-Secret") != "topsecret" || g.header.Get("X-SeedArk-Event") != "policy.executed" {
			t.Fatalf("unexpected headers: %+v", g.header)
		}
		if g.body["title"] != "t" || g.body["message"] != "m" || g.body["event"] != "policy.executed" ||
			g.body["level"] != LevelWarning || g.body["category"] != CategoryPolicy || g.body["id"] != n.ID {
			t.Fatalf("unexpected payload: %+v", g.body)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("webhook was not delivered in time")
	}

	deadline := time.Now().Add(time.Second)
	for {
		st := svc.WebhookSettings()
		if st.LastDeliveredAt > 0 && st.LastError == "" {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("webhook status not updated: %+v", st)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

func TestWebhookFailureRecorded(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusInternalServerError)
	}))
	defer srv.Close()
	svc, _ := New(t.TempDir())
	_ = svc.SaveWebhook(WebhookConfig{Enabled: true, URL: srv.URL})
	svc.Add(Notification{Title: "boom"})
	deadline := time.Now().Add(3 * time.Second)
	for {
		st := svc.WebhookSettings()
		if st.LastError != "" {
			if st.LastError != "HTTP 500" {
				t.Fatalf("unexpected last error: %q", st.LastError)
			}
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("failure was not recorded")
		}
		time.Sleep(10 * time.Millisecond)
	}
}
