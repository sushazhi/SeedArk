package api

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"testing"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/detect"
	"github.com/sushazhi/seedark/backend/internal/state"
)

func TestDetectServersFiltersConfiguredEndpoints(t *testing.T) {
	st, err := state.Load(filepath.Join(t.TempDir(), "sa-state.json"))
	if err != nil {
		t.Fatalf("加载状态文件失败: %v", err)
	}
	if err := st.Update(func(s *state.State) {
		s.Servers = []state.Server{
			// 回环写法差异：配置 localhost，探测结果是 127.0.0.1，按同一端点过滤
			{Type: "transmission", URL: "http://localhost:9091/transmission/rpc", Enabled: true},
			// 已禁用的服务器同样算已配置，不再重复提醒；地址带 /api/v2 路径也能识别
			{Type: "qbittorrent", URL: "http://127.0.0.1:8080/api/v2", Enabled: false},
			// 省略协议的写法
			{Type: "qbittorrent", URL: "localhost:9092", Enabled: true},
			// 缺少地址的行不影响任何候选
			{Type: "transmission", URL: "", Enabled: true},
		}
	}); err != nil {
		t.Fatalf("写入状态失败: %v", err)
	}

	probed := []detect.Candidate{
		{Type: detect.TypeTransmission, URL: "http://127.0.0.1:9091/transmission/rpc", Host: "127.0.0.1", Port: 9091},
		{Type: detect.TypeQBittorrent, URL: "http://127.0.0.1:8080", Host: "127.0.0.1", Port: 8080, AuthRequired: true},
		{Type: detect.TypeQBittorrent, URL: "http://host.docker.internal:8080", Host: "host.docker.internal", Port: 8080},
		{Type: detect.TypeTransmission, URL: "http://127.0.0.1:9092/transmission/rpc", Host: "127.0.0.1", Port: 9092},
		{Type: detect.TypeQBittorrent, URL: "http://127.0.0.1:9092", Host: "127.0.0.1", Port: 9092},
	}

	h := &Handler{
		state: st,
		localProbe: func(context.Context) []detect.Candidate {
			return probed
		},
	}
	gin.SetMode(gin.TestMode)
	r := gin.New()
	r.GET("/api/servers/detect", h.detectServers)

	req := httptest.NewRequest(http.MethodGet, "/api/servers/detect", nil)
	rec := httptest.NewRecorder()
	r.ServeHTTP(rec, req)
	if rec.Code != http.StatusOK {
		t.Fatalf("探测接口状态码异常: %d %s", rec.Code, rec.Body.String())
	}
	var resp struct {
		Code int `json:"code"`
		Data struct {
			Candidates []detect.Candidate `json:"candidates"`
		} `json:"data"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &resp); err != nil {
		t.Fatalf("解析响应失败: %v", err)
	}
	if resp.Code != 0 {
		t.Fatalf("响应 code 非 0: %+v", resp)
	}
	got := resp.Data.Candidates
	if len(got) != 2 {
		t.Fatalf("应只返回 2 个未配置候选，实际 %d: %+v", len(got), got)
	}
	if got[0].Type != detect.TypeQBittorrent || got[0].Host != "host.docker.internal" || got[0].Port != 8080 {
		t.Fatalf("宿主别名上的 qBittorrent 不应被回环配置过滤: %+v", got[0])
	}
	if got[1].Type != detect.TypeTransmission || got[1].Port != 9092 {
		t.Fatalf("类型不同的同端口配置不应过滤 Transmission 候选: %+v", got[1])
	}
}

func TestDetectServersEmptyResultIsArray(t *testing.T) {
	st, err := state.Load(filepath.Join(t.TempDir(), "sa-state.json"))
	if err != nil {
		t.Fatalf("加载状态文件失败: %v", err)
	}
	h := &Handler{
		state: st,
		localProbe: func(context.Context) []detect.Candidate {
			return nil
		},
	}
	gin.SetMode(gin.TestMode)
	r := gin.New()
	r.GET("/api/servers/detect", h.detectServers)

	req := httptest.NewRequest(http.MethodGet, "/api/servers/detect", nil)
	rec := httptest.NewRecorder()
	r.ServeHTTP(rec, req)
	var raw struct {
		Data map[string]json.RawMessage `json:"data"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &raw); err != nil {
		t.Fatalf("解析响应失败: %v", err)
	}
	if string(raw.Data["candidates"]) != "[]" {
		t.Fatalf("没有候选时应返回空数组而不是 null，实际 %s", raw.Data["candidates"])
	}
}

func TestParseHostPort(t *testing.T) {
	cases := []struct {
		raw  string
		host string
		port int
		ok   bool
	}{
		{"http://localhost:9091/transmission/rpc", "loopback", 9091, true},
		{"http://127.0.0.1:8080/api/v2", "loopback", 8080, true},
		{"http://[::1]:8081", "loopback", 8081, true},
		{"http://host.docker.internal:8080", "host.docker.internal", 8080, true},
		{"127.0.0.1:9091", "loopback", 9091, true},
		{"192.168.1.10", "192.168.1.10", 80, true},
		{"", "", 0, false},
	}
	for _, c := range cases {
		host, port, ok := parseHostPort(c.raw)
		if ok != c.ok || host != c.host || port != c.port {
			t.Errorf("parseHostPort(%q) = (%q, %d, %v)，期望 (%q, %d, %v)", c.raw, host, port, ok, c.host, c.port, c.ok)
		}
	}
}
