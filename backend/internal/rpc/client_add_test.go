package rpc

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
	"sync/atomic"
)

func TestAddTorrentByURLUsesFilenameForHTTPAndMagnet(t *testing.T) {
	for _, link := range []string{
		"https://example.com/torrents/demo.torrent?token=a%2Fb",
		"magnet:?xt=urn:btih:0123456789012345678901234567890123456789&dn=demo",
	} {
		t.Run(link, func(t *testing.T) {
			var requests atomic.Int32
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				requests.Add(1)
				if r.Method != http.MethodPost {
					t.Errorf("method = %s, want POST", r.Method)
				}
				if r.Header.Get("X-Transmission-Session-Id") == "" {
					w.Header().Set("X-Transmission-Session-Id", "test-session")
					w.WriteHeader(http.StatusConflict)
					return
				}

				var payload struct {
					Method    string                     `json:"method"`
					Arguments map[string]json.RawMessage `json:"arguments"`
				}
				if err := json.NewDecoder(r.Body).Decode(&payload); err != nil {
					t.Errorf("decode RPC payload: %v", err)
					http.Error(w, "bad request", http.StatusBadRequest)
					return
				}
				if payload.Method != "torrent-add" {
					t.Errorf("method = %q, want torrent-add", payload.Method)
				}
				var got string
				if err := json.Unmarshal(payload.Arguments["filename"], &got); err != nil {
					t.Errorf("decode filename: %v", err)
				}
				if got != link {
					t.Errorf("filename = %q, want exact link %q", got, link)
				}
				w.Header().Set("Content-Type", "application/json")
				_, _ = w.Write([]byte(`{"result":"success","arguments":{"torrent-added":{"id":42,"name":"demo","hashString":"0123456789012345678901234567890123456789"}}}`))
			}))
			defer server.Close()

			client, err := New(server.URL, "", "")
			if err != nil {
				t.Fatalf("New: %v", err)
			}
			id, err := client.AddTorrentByURL(context.Background(), link, "", false, nil, nil)
			if err != nil {
				t.Fatalf("AddTorrentByURL: %v", err)
			}
			if id != 42 {
				t.Fatalf("ID = %d, want 42", id)
			}
			if got := requests.Load(); got != 2 {
				t.Fatalf("RPC request count = %d, want session handshake + retry (2)", got)
			}
		})
	}
}
