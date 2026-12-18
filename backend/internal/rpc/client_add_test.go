package rpc

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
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
					Tag       int                        `json:"tag"`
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
				if payload.Tag == 0 {
					t.Error("RPC request tag is missing")
				}
				var got string
				if err := json.Unmarshal(payload.Arguments["filename"], &got); err != nil {
					t.Errorf("decode filename: %v", err)
				}
				if got != link {
					t.Errorf("filename = %q, want exact link %q", got, link)
				}

				w.Header().Set("Content-Type", "application/json")
				response := struct {
					Result    string         `json:"result"`
					Arguments map[string]any `json:"arguments"`
					Tag       int            `json:"tag"`
				}{
					Result: "success",
					Arguments: map[string]any{
						"torrent-added": map[string]any{
							"id": 42, "name": "demo",
							"hashString": "0123456789012345678901234567890123456789",
						},
					},
					Tag: payload.Tag,
				}
				if err := json.NewEncoder(w).Encode(response); err != nil {
					t.Errorf("encode RPC response: %v", err)
				}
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

// Transmission 自己拉取种子链接失败（如代理/DNS/TLS 不通）时，面板应代为下载
// .torrent 内容并以文件方式重新提交，而不是直接向用户报错。
func TestAddTorrentByURLFallsBackToPanelFetch(t *testing.T) {
	torrentData := []byte("d4:infod6:lengthi1e4:name4:demoee")
	torrentServer := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/download.torrent" {
			http.NotFound(w, r)
			return
		}
		w.Header().Set("Content-Type", "application/x-bittorrent")
		_, _ = w.Write(torrentData)
	}))
	defer torrentServer.Close()

	var addCalls atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("X-Transmission-Session-Id") == "" {
			w.Header().Set("X-Transmission-Session-Id", "test-session")
			w.WriteHeader(http.StatusConflict)
			return
		}
		var payload struct {
			Method    string                     `json:"method"`
			Tag       int                        `json:"tag"`
			Arguments map[string]json.RawMessage `json:"arguments"`
		}
		if err := json.NewDecoder(r.Body).Decode(&payload); err != nil {
			t.Errorf("decode RPC payload: %v", err)
			http.Error(w, "bad request", http.StatusBadRequest)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		if addCalls.Add(1) == 1 {
			_ = json.NewEncoder(w).Encode(map[string]any{
				"result":    "Couldn't fetch torrent: No Response (0)",
				"arguments": map[string]any{},
				"tag":       payload.Tag,
			})
			return
		}
		if _, ok := payload.Arguments["filename"]; ok {
			t.Error("回退后不应再携带 filename")
		}
		var meta string
		if err := json.Unmarshal(payload.Arguments["metainfo"], &meta); err != nil {
			t.Errorf("decode metainfo: %v", err)
		}
		decoded, err := base64.StdEncoding.DecodeString(meta)
		if err != nil {
			t.Errorf("decode metainfo base64: %v", err)
		}
		if !bytes.Equal(decoded, torrentData) {
			t.Errorf("metainfo 内容与面板下载的种子不一致")
		}
		var downloadDir string
		if err := json.Unmarshal(payload.Arguments["download-dir"], &downloadDir); err == nil && downloadDir != "/data" {
			t.Errorf("download-dir = %q, want /data", downloadDir)
		}
		_ = json.NewEncoder(w).Encode(map[string]any{
			"result": "success",
			"arguments": map[string]any{
				"torrent-added": map[string]any{
					"id": 7, "name": "demo",
					"hashString": "0123456789012345678901234567890123456789",
				},
			},
			"tag": payload.Tag,
		})
	}))
	defer server.Close()

	client, err := New(server.URL, "", "")
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	id, err := client.AddTorrentByURL(context.Background(), torrentServer.URL+"/download.torrent", "/data", false, nil, nil)
	if err != nil {
		t.Fatalf("AddTorrentByURL: %v", err)
	}
	if id != 7 {
		t.Fatalf("ID = %d, want 7", id)
	}
	if got := addCalls.Load(); got != 2 {
		t.Fatalf("torrent-add 调用次数 = %d, want 2", got)
	}
}

// 面板代为下载也失败时，错误信息应保留 Transmission 的原始原因并说明代下失败
func TestAddTorrentByURLPanelFetchRejectsHTML(t *testing.T) {
	torrentServer := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "text/html")
		_, _ = w.Write([]byte("<html>login required</html>"))
	}))
	defer torrentServer.Close()

	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("X-Transmission-Session-Id") == "" {
			w.Header().Set("X-Transmission-Session-Id", "test-session")
			w.WriteHeader(http.StatusConflict)
			return
		}
		var payload struct {
			Tag int `json:"tag"`
		}
		_ = json.NewDecoder(r.Body).Decode(&payload)
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(map[string]any{
			"result":    "Couldn't fetch torrent: No Response (0)",
			"arguments": map[string]any{},
			"tag":       payload.Tag,
		})
	}))
	defer server.Close()

	client, err := New(server.URL, "", "")
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	_, err = client.AddTorrentByURL(context.Background(), torrentServer.URL+"/download.torrent", "", false, nil, nil)
	if err == nil {
		t.Fatal("期望返回错误")
	}
	msg := err.Error()
	if !bytes.Contains([]byte(msg), []byte("Couldn't fetch torrent")) || !bytes.Contains([]byte(msg), []byte("不是有效的")) {
		t.Fatalf("错误信息未包含原始原因与代下失败说明: %s", msg)
	}
}
