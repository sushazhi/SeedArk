package rpc

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
)

func TestAddTorrentByURLHandlesTransmissionAddResults(t *testing.T) {
	tests := []struct {
		name       string
		result     string
		response   string
		wantID     int64
		wantErr    string
	}{
		{
			name:     "new torrent",
			result:   "success",
			response: "torrent-added",
			wantID:   42,
		},
		{
			name:     "duplicate torrent on Transmission 4.0.2",
			result:   "duplicate torrent",
			response: "torrent-duplicate",
			wantID:   43,
		},
		{
			name:    "other RPC result is still an error",
			result:  "invalid or unsupported URL",
			wantErr: "invalid or unsupported URL",
		},
		{
			name:     "duplicate result without torrent payload",
			result:   "duplicate torrent",
			wantErr:  "缺少 torrent-added/torrent-duplicate",
		},
	}

	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			var requests atomic.Int32
			const sessionID = "test-transmission-session"
			magnet := "magnet:?xt=urn:btih:0123456789012345678901234567890123456789&dn=compat-test"

			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.Method != http.MethodPost {
					t.Errorf("RPC method = %s, want POST", r.Method)
				}
				if got := requests.Add(1); got == 1 {
					w.Header().Set("X-Transmission-Session-Id", sessionID)
					w.WriteHeader(http.StatusConflict)
					return
				}
				if got := r.Header.Get("X-Transmission-Session-Id"); got != sessionID {
					t.Errorf("session id = %q, want %q", got, sessionID)
				}

				var request struct {
					Method    string         `json:"method"`
					Arguments map[string]any `json:"arguments"`
				}
				if err := json.NewDecoder(r.Body).Decode(&request); err != nil {
					t.Errorf("decode RPC request: %v", err)
					http.Error(w, "bad request", http.StatusBadRequest)
					return
				}
				if request.Method != "torrent-add" {
					t.Errorf("RPC method = %q, want torrent-add", request.Method)
				}
				if got := request.Arguments["filename"]; got != magnet {
					t.Errorf("filename = %#v, want magnet URI unchanged", got)
				}
				if got := request.Arguments["paused"]; got != true {
					t.Errorf("paused = %#v, want true", got)
				}
				if got := request.Arguments["download-dir"]; got != "/downloads" {
					t.Errorf("download-dir = %#v, want /downloads", got)
				}
				if got := request.Arguments["bandwidthPriority"]; got != float64(0) {
					t.Errorf("bandwidthPriority = %#v, want 0", got)
				}

				arguments := map[string]any{}
				if tc.response != "" {
					id := tc.wantID
					if id == 0 {
						id = 43
					}
					arguments[tc.response] = map[string]any{
						"id":         id,
						"name":       "compat-test",
						"hashString": "0123456789012345678901234567890123456789",
					}
				}
				w.Header().Set("Content-Type", "application/json")
				_ = json.NewEncoder(w).Encode(map[string]any{
					"arguments": arguments,
					"result":    tc.result,
				})
			}))
			defer server.Close()

			client, err := New(server.URL+"/transmission/rpc", "", "")
			if err != nil {
				t.Fatalf("New: %v", err)
			}

			priority := int64(0)
			id, err := client.AddTorrentByURL(context.Background(), magnet, "/downloads", true, nil, &priority)
			if tc.wantErr != "" {
				if err == nil || !strings.Contains(err.Error(), tc.wantErr) {
					t.Fatalf("AddTorrentByURL error = %v, want containing %q", err, tc.wantErr)
				}
				if id != 0 {
					t.Fatalf("failed add returned ID %d", id)
				}
			} else {
				if err != nil {
					t.Fatalf("AddTorrentByURL: %v", err)
				}
				if id != tc.wantID {
					t.Fatalf("AddTorrentByURL ID = %d, want %d", id, tc.wantID)
				}
			}
			if got := requests.Load(); got != 2 {
				t.Fatalf("HTTP request count = %d, want 2 (409 handshake + RPC)", got)
			}
		})
	}
}


func TestAddTorrentByURLHandlesLegacyLabelsVersions(t *testing.T) {
	for _, rpcVersion := range []int{16, 17} {
		t.Run(fmt.Sprintf("rpc-%d", rpcVersion), func(t *testing.T) {
			const sessionID = "labels-compat-session"
			var addHasLabels, setHasLabels atomic.Bool
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.Header.Get("X-Transmission-Session-Id") != sessionID {
					w.Header().Set("X-Transmission-Session-Id", sessionID)
					w.WriteHeader(http.StatusConflict)
					return
				}
				var request struct {
					Method    string         `json:"method"`
					Tag       any            `json:"tag"`
					Arguments map[string]any `json:"arguments"`
				}
				if err := json.NewDecoder(r.Body).Decode(&request); err != nil {
					t.Errorf("decode RPC request: %v", err)
					http.Error(w, "bad request", http.StatusBadRequest)
					return
				}
				arguments := map[string]any{}
				switch request.Method {
				case "session-get":
					arguments["version"] = "4.0.x (test)"
					arguments["rpc-version"] = rpcVersion
				case "torrent-add":
					if _, ok := request.Arguments["labels"]; ok {
						addHasLabels.Store(true)
					}
					arguments["torrent-added"] = map[string]any{"id": 88, "name": "labels-test"}
				case "torrent-set":
					if _, ok := request.Arguments["labels"]; ok {
						setHasLabels.Store(true)
					}
				default:
					t.Errorf("unexpected RPC method %q", request.Method)
				}
				w.Header().Set("Content-Type", "application/json")
				_ = json.NewEncoder(w).Encode(map[string]any{
					"arguments": arguments,
					"result":    "success",
					"tag":       request.Tag,
				})
			}))
			defer server.Close()

			client, err := New(server.URL+"/transmission/rpc", "", "")
			if err != nil {
				t.Fatalf("New: %v", err)
			}
			id, err := client.AddTorrentByURL(
				context.Background(),
				"magnet:?xt=urn:btih:0123456789012345678901234567890123456789",
				"",
				false,
				[]string{"keep"},
				nil,
			)
			if err != nil {
				t.Fatalf("AddTorrentByURL: %v", err)
			}
			if id != 88 {
				t.Fatalf("AddTorrentByURL ID = %d, want 88", id)
			}
			if rpcVersion >= 17 {
				if !addHasLabels.Load() || setHasLabels.Load() {
					t.Fatalf("RPC %d labels placement: torrent-add=%v torrent-set=%v, want add only",
						rpcVersion, addHasLabels.Load(), setHasLabels.Load())
				}
			} else {
				if addHasLabels.Load() || !setHasLabels.Load() {
					t.Fatalf("RPC %d labels placement: torrent-add=%v torrent-set=%v, want set only",
						rpcVersion, addHasLabels.Load(), setHasLabels.Load())
				}
			}
		})
	}
}
