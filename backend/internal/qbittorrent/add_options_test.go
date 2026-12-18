package qbittorrent

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/driver"
)

// 添加种子对话框的 qB 专属选项必须落到 torrents/add 表单字段，
// 且限速按 qB 约定从 KiB/s 换算为 bytes/s。
func TestAddOptionsForwardedToTorrentsAdd(t *testing.T) {
	hash := strings.Repeat("ab", 20)
	var mu sync.Mutex
	var lastForm map[string]string

	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasSuffix(r.URL.Path, "/torrents/add") && r.Method == http.MethodPost:
			_ = r.ParseMultipartForm(1 << 20)
			form := map[string]string{}
			for k := range r.Form {
				form[k] = r.Form.Get(k)
			}
			mu.Lock()
			lastForm = form
			mu.Unlock()
			w.Header().Set("Content-Type", "application/json")
			_, _ = io.WriteString(w, `{"added_torrent_ids":["`+hash+`"],"success_count":1,"pending_count":0,"failure_count":0}`)
		case strings.HasSuffix(r.URL.Path, "/torrents/info"):
			w.Header().Set("Content-Type", "application/json")
			mu.Lock()
			posted := lastForm != nil
			mu.Unlock()
			if !posted {
				_, _ = io.WriteString(w, `[]`)
				return
			}
			_, _ = io.WriteString(w, `[{"hash":"`+hash+`","infohash_v1":"`+hash+`","name":"opt","state":"metaDL"}]`)
		default:
			http.NotFound(w, r)
		}
	}))
	defer server.Close()

	c, err := New(server.URL, "", "")
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	ratio := 2.5
	seedTime := int64(120)
	inactive := int64(-1)
	opts := driver.AddTorrentOptions{
		SequentialDownload:       true,
		FirstLastPiecePrio:       true,
		SkipHashCheck:            true,
		ContentLayout:            "Subfolder",
		DownloadLimit:            128,
		UploadLimit:              64,
		Category:                 "movies",
		Rename:                   "new-name",
		DownloadPath:             "/tmp/incomplete",
		StopCondition:            "MetadataReceived",
		AddToTopOfQueue:          true,
		Forced:                   true,
		RatioLimit:               &ratio,
		SeedingTimeLimit:         &seedTime,
		InactiveSeedingTimeLimit: &inactive,
	}

	// 文件添加（multipart）与磁力链接添加（urlencoded）都要带上这些字段
	if _, err := c.AddTorrentByFile(context.Background(), []byte("d4:infod4:name1:ae"), "/data", false, nil, nil, nil, nil, opts); err != nil {
		t.Fatalf("AddTorrentByFile: %v", err)
	}
	mu.Lock()
	fileForm := lastForm
	lastForm = nil
	mu.Unlock()
	assertQbAddFields(t, "file", fileForm)

	magnet := "magnet:?xt=urn:btih:" + hash + "&dn=opt"
	if _, err := c.AddTorrentByURL(context.Background(), magnet, "/data", false, nil, nil, opts); err != nil {
		t.Fatalf("AddTorrentByURL: %v", err)
	}
	mu.Lock()
	magnetForm := lastForm
	mu.Unlock()
	assertQbAddFields(t, "magnet", magnetForm)
}

func assertQbAddFields(t *testing.T, label string, form map[string]string) {
	t.Helper()
	want := map[string]string{
		"sequentialDownload":         "true",
		"firstLastPiecePrio":         "true",
		"skip_checking":              "true", // 未探测到 2.16 版本时走旧字段
		"contentLayout":              "Subfolder",
		"dlLimit":                    "131072", // 128 KiB/s
		"upLimit":                    "65536",  // 64 KiB/s
		"category":                   "movies",
		"rename":                     "new-name",
		"downloadPath":               "/tmp/incomplete",
		"useDownloadPath":            "true",
		"stopCondition":              "MetadataReceived",
		"addToTopOfQueue":            "true",
		"forced":                     "true",
		"ratioLimit":                 "2.5",
		"seedingTimeLimit":           "120",
		"inactiveSeedingTimeLimit":   "-1",
	}
	for k, v := range want {
		if form[k] != v {
			t.Errorf("%s 表单字段 %s = %q, 期望 %q", label, k, form[k], v)
		}
	}
	if _, ok := form["seedMode"]; ok {
		t.Errorf("%s 旧版本不应下发 seedMode", label)
	}
}

// 未开启任何选项时不下发这些字段，保持客户端默认行为
func TestAddOptionsOmittedWhenUnset(t *testing.T) {
	hash := strings.Repeat("cd", 20)
	var mu sync.Mutex
	var lastForm map[string]string
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasSuffix(r.URL.Path, "/torrents/add") && r.Method == http.MethodPost:
			_ = r.ParseMultipartForm(1 << 20)
			form := map[string]string{}
			for k := range r.Form {
				form[k] = r.Form.Get(k)
			}
			mu.Lock()
			lastForm = form
			mu.Unlock()
			w.Header().Set("Content-Type", "application/json")
			_, _ = io.WriteString(w, `{"added_torrent_ids":["`+hash+`"],"success_count":1,"pending_count":0,"failure_count":0}`)
		case strings.HasSuffix(r.URL.Path, "/torrents/info"):
			w.Header().Set("Content-Type", "application/json")
			mu.Lock()
			posted := lastForm != nil
			mu.Unlock()
			if !posted {
				_, _ = io.WriteString(w, `[]`)
				return
			}
			_, _ = io.WriteString(w, `[{"hash":"`+hash+`","infohash_v1":"`+hash+`","name":"plain","state":"metaDL"}]`)
		default:
			http.NotFound(w, r)
		}
	}))
	defer server.Close()

	c, err := New(server.URL, "", "")
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	if _, err := c.AddTorrentByFile(context.Background(), []byte("d4:infod4:name1:be"), "", false, nil, nil, nil, nil); err != nil {
		t.Fatalf("AddTorrentByFile: %v", err)
	}
	mu.Lock()
	defer mu.Unlock()
	for _, k := range []string{"sequentialDownload", "firstLastPiecePrio", "skip_checking", "seedMode", "contentLayout", "dlLimit", "upLimit",
		"category", "rename", "downloadPath", "useDownloadPath", "stopCondition", "addToTopOfQueue", "forced",
		"ratioLimit", "seedingTimeLimit", "inactiveSeedingTimeLimit"} {
		if _, ok := lastForm[k]; ok {
			t.Errorf("未开启选项时不应下发 %s，实际为 %q", k, lastForm[k])
		}
	}
}

// 自动种子管理开启时只下发 autoTMM=true，不再下发 savepath
func TestAutoTMMOmitsSavePath(t *testing.T) {
	hash := strings.Repeat("12", 20)
	var mu sync.Mutex
	var form map[string]string
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasSuffix(r.URL.Path, "/app/webapiVersion"):
			_, _ = io.WriteString(w, "v2.16.2")
		case strings.HasSuffix(r.URL.Path, "/torrents/add") && r.Method == http.MethodPost:
			_ = r.ParseMultipartForm(1 << 20)
			f := map[string]string{}
			for k := range r.Form {
				f[k] = r.Form.Get(k)
			}
			mu.Lock()
			form = f
			mu.Unlock()
			w.Header().Set("Content-Type", "application/json")
			_, _ = io.WriteString(w, `{"added_torrent_ids":["`+hash+`"],"success_count":1,"pending_count":0,"failure_count":0}`)
		case strings.HasSuffix(r.URL.Path, "/torrents/info"):
			w.Header().Set("Content-Type", "application/json")
			mu.Lock()
			posted := form != nil
			mu.Unlock()
			if !posted {
				_, _ = io.WriteString(w, `[]`)
				return
			}
			_, _ = io.WriteString(w, `[{"hash":"`+hash+`","infohash_v1":"`+hash+`","name":"tmm","state":"metaDL"}]`)
		default:
			http.NotFound(w, r)
		}
	}))
	defer server.Close()

	c, err := New(server.URL, "", "")
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	if _, err := c.AddTorrentByFile(context.Background(), []byte("d4:infod4:name1:de"), "/data", false, nil, nil, nil, nil,
		driver.AddTorrentOptions{AutoTMM: true}); err != nil {
		t.Fatalf("AddTorrentByFile: %v", err)
	}
	mu.Lock()
	defer mu.Unlock()
	if form["autoTMM"] != "true" {
		t.Errorf("应下发 autoTMM=true，实际 %q", form["autoTMM"])
	}
	if _, ok := form["savepath"]; ok {
		t.Errorf("自动种子管理下不应下发 savepath，实际 %q", form["savepath"])
	}
}

// WebAPI 2.16+（qBittorrent 5.3）用 seedMode 代替 skip_checking
func TestSkipHashCheckUsesSeedModeOnNewWebAPI(t *testing.T) {
	hash := strings.Repeat("ef", 20)
	var mu sync.Mutex
	var form map[string]string
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasSuffix(r.URL.Path, "/app/webapiVersion"):
			_, _ = io.WriteString(w, "v2.16.2")
		case strings.HasSuffix(r.URL.Path, "/torrents/add") && r.Method == http.MethodPost:
			_ = r.ParseMultipartForm(1 << 20)
			f := map[string]string{}
			for k := range r.Form {
				f[k] = r.Form.Get(k)
			}
			mu.Lock()
			form = f
			mu.Unlock()
			w.Header().Set("Content-Type", "application/json")
			_, _ = io.WriteString(w, `{"added_torrent_ids":["`+hash+`"],"success_count":1,"pending_count":0,"failure_count":0}`)
		case strings.HasSuffix(r.URL.Path, "/torrents/info"):
			w.Header().Set("Content-Type", "application/json")
			mu.Lock()
			posted := form != nil
			mu.Unlock()
			if !posted {
				_, _ = io.WriteString(w, `[]`)
				return
			}
			_, _ = io.WriteString(w, `[{"hash":"`+hash+`","infohash_v1":"`+hash+`","name":"seed","state":"metaDL"}]`)
		default:
			http.NotFound(w, r)
		}
	}))
	defer server.Close()

	c, err := New(server.URL, "", "")
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	if _, err := c.AddTorrentByFile(context.Background(), []byte("d4:infod4:name1:ce"), "", false, nil, nil, nil, nil,
		driver.AddTorrentOptions{SkipHashCheck: true}); err != nil {
		t.Fatalf("AddTorrentByFile: %v", err)
	}
	mu.Lock()
	defer mu.Unlock()
	if form["seedMode"] != "true" {
		t.Errorf("WebAPI 2.16+ 应下发 seedMode=true，实际 %q", form["seedMode"])
	}
	if _, ok := form["skip_checking"]; ok {
		t.Errorf("WebAPI 2.16+ 不应再下发 skip_checking")
	}
}