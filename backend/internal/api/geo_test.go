package api

import (
	"context"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
)

// 直连源失败时必须继续尝试后续镜像，且所有源失败时错误信息保留每个源的失败原因。
func TestGeoDownloadFallsBackAcrossSources(t *testing.T) {
	var mu sync.Mutex
	var hits []string
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		hits = append(hits, r.URL.Path)
		mu.Unlock()
		switch r.URL.Path {
		case "/direct":
			http.Error(w, "blocked", http.StatusBadGateway)
		case "/mirror":
			// 镜像返回的并非有效 mmdb，应校验失败并清理残留文件
			_, _ = w.Write([]byte("<html>error page</html>"))
		default:
			http.NotFound(w, r)
		}
	}))
	defer server.Close()

	old := geoDownloadURLs
	geoDownloadURLs = []string{server.URL + "/direct", server.URL + "/mirror"}
	defer func() { geoDownloadURLs = old }()

	dir := t.TempDir()
	dbPath := filepath.Join(dir, "mmdb", "GeoLite2-City.mmdb")
	g := &GeoService{}
	_, err := g.download(context.Background(), dbPath)
	if err == nil {
		t.Fatal("期望全部源失败时返回错误")
	}
	if len(hits) != 2 || hits[0] != "/direct" || hits[1] != "/mirror" {
		t.Fatalf("期望按顺序尝试两个源，实际请求: %v", hits)
	}
	if !strings.Contains(err.Error(), "/direct") || !strings.Contains(err.Error(), "/mirror") {
		t.Fatalf("错误信息应包含每个源的失败原因，实际: %v", err)
	}
	if _, statErr := os.Stat(dbPath); !os.IsNotExist(statErr) {
		t.Fatalf("无效内容不应保留为 mmdb，stat err: %v", statErr)
	}
	if _, statErr := os.Stat(dbPath + ".tmp"); !os.IsNotExist(statErr) {
		t.Fatalf("临时文件应被清理，stat err: %v", statErr)
	}
}
