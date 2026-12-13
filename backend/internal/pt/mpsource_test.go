package pt

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/sushazhi/seedark/backend/internal/state"
)

func newMPTestService(t *testing.T) *Service {
	t.Helper()
	st, err := state.Load(filepath.Join(t.TempDir(), "state.json"))
	if err != nil {
		t.Fatalf("加载状态失败: %v", err)
	}
	return &Service{store: st, snaps: newSnapStore(t.TempDir())}
}

func TestNormalizeMPBase(t *testing.T) {
	cases := []struct{ in, want string }{
		{"http://192.168.1.10:3000", "http://192.168.1.10:3000"},
		{"http://192.168.1.10:3000/", "http://192.168.1.10:3000"},
		{"http://192.168.1.10:3000/api/v1", "http://192.168.1.10:3000"},
		{"http://192.168.1.10:3000/api/v1/site/statistic", "http://192.168.1.10:3000"},
		{"https://mp.example.com/mp/api/v1/site/userdata/latest?page=1", "https://mp.example.com/mp"},
		// 用户手上通常只有 MCP 端点这一条（我们上一轮给的连接示例就是它）
		{"http://192.168.1.10:3000/api/v1/mcp", "http://192.168.1.10:3000"},
		{"http://192.168.1.10:3000/api/v1/mcp/", "http://192.168.1.10:3000"},
		{"https://mp.example.com/mp/api/v1/mcp?apikey=x", "https://mp.example.com/mp"},
		{"http://host:3000/api", "http://host:3000"},
		// 反代前缀里带 api 字样时不能被误切
		{"http://host:3000/api/mp", "http://host:3000/api/mp"},
	}
	for _, c := range cases {
		got, err := normalizeMPBase(c.in)
		if err != nil {
			t.Fatalf("%s 解析失败: %v", c.in, err)
		}
		if got != c.want {
			t.Fatalf("%s → %s，期望 %s", c.in, got, c.want)
		}
	}
	for _, bad := range []string{"192.168.1.10:3000", "ftp://x", "http://"} {
		if _, err := normalizeMPBase(bad); err == nil {
			t.Fatalf("%s 应该被拒绝", bad)
		}
	}
}

// MoviePilot 的字段名会随版本变化，别名表必须都能命中；
// 人类可读的流量字符串（1.5 TB）也要解析。
func TestMPSnapshotFromAliases(t *testing.T) {
	now := time.Now().Unix()
	profiles := []state.SiteProfile{{Name: "M-Team", Match: "m-team", Enabled: true}}

	// 形态一：数字字段 + 主机名
	raw := map[string]any{
		"site_name":      "kp.m-team.io",
		"uploaded":       float64(3_000_000_000_000),
		"downloaded":     float64(1_000_000_000_000),
		"ratio":          float64(3.0),
		"bonus":          float64(12_345.5),
		"seeding":        float64(120),
		"seeding_size":   float64(9_000_000_000_000),
		"level_name":     "Power User",
		"hr_unsatisfied": float64(2),
		"hr_pre_warning": float64(1),
	}
	snap, ok := mpSnapshotFrom(raw, profiles, now)
	if !ok {
		t.Fatal("应能映射出一条快照")
	}
	// 站点名必须过本地规则：否则自动快照与手工快照会落在不同 key 上，差值算不出来
	if snap.Site != "M-Team" {
		t.Fatalf("站点名应被规则归一为 M-Team，得到 %s", snap.Site)
	}
	if snap.Source != SnapshotSourceAuto {
		t.Fatalf("来源应为 auto，得到 %q", snap.Source)
	}
	if snap.Uploaded != 3_000_000_000_000 || snap.Downloaded != 1_000_000_000_000 {
		t.Fatalf("流量解析错误: up=%d down=%d", snap.Uploaded, snap.Downloaded)
	}
	if snap.SeedingCount != 120 || snap.SeedingSize != 9_000_000_000_000 {
		t.Fatalf("做种解析错误: count=%d size=%d", snap.SeedingCount, snap.SeedingSize)
	}
	if snap.LevelName != "Power User" || snap.HNRUnsatisfied != 2 || snap.HNRPreWarning != 1 {
		t.Fatalf("等级/H&R 解析错误: %+v", snap)
	}

	// 形态二：人类可读字符串 + 嵌套 userdata
	nested := map[string]any{
		"name": "春天",
		"userdata": map[string]any{
			"total_upload":   "1.5 TB",
			"total_download": "800 GB",
			"share_ratio":    "1.92",
			"magic_value":    "8,400",
			"seedBonus":      "123.4",
			"seedingCount":   "42",
		},
	}
	snap2, ok := mpSnapshotFrom(flattenMPItems([]map[string]any{nested})[0], nil, now)
	if !ok {
		t.Fatal("嵌套 userdata 应能映射")
	}
	const tb = int64(1024 * 1024 * 1024 * 1024)
	if snap2.Uploaded != tb*3/2 {
		t.Fatalf("1.5 TB 应解析为 1.5×1024^4，得到 %d", snap2.Uploaded)
	}
	if snap2.Downloaded != 800*1024*1024*1024 {
		t.Fatalf("800 GB 解析错误: %d", snap2.Downloaded)
	}
	if snap2.Bonus != 8400 || snap2.SeedingCount != 42 {
		t.Fatalf("千分位/计数器解析错误: %+v", snap2)
	}
	if snap2.Site != "春天" {
		t.Fatalf("无规则命中时应保留原名，得到 %s", snap2.Site)
	}

	// 形态三：只有站点名、没有任何数值 → 不写快照（不制造空点）
	if _, ok := mpSnapshotFrom(map[string]any{"site": "空站"}, nil, now); ok {
		t.Fatal("没有任何数值时不应写快照")
	}
}

func TestSkipMPDuplicate(t *testing.T) {
	now := int64(1_700_000_000)
	prev := SiteSnapshot{Site: "A", At: now - 3600, Uploaded: 100, Bonus: 10}
	latest := map[string]SiteSnapshot{"A": prev}

	// 数值没变、距上一条 1 小时 → 不到心跳间隔，跳过
	if !skipMPDuplicate(latest, SiteSnapshot{Site: "A", At: now, Uploaded: 100, Bonus: 10}, now) {
		t.Fatal("数值未变且未到心跳间隔时不该写")
	}
	// 数值没变、超过心跳间隔 → 写一条，保证差值有时间轴
	old := SiteSnapshot{Site: "A", At: now - mpHeartbeatHours*3600 - 60, Uploaded: 100, Bonus: 10}
	if skipMPDuplicate(map[string]SiteSnapshot{"A": old}, SiteSnapshot{Site: "A", At: now, Uploaded: 100, Bonus: 10}, now) {
		t.Fatal("超过心跳间隔应写一条")
	}
	// 数值变了但间隔过近 → 跳过，避免手动连点刷文件
	recent := SiteSnapshot{Site: "A", At: now - 60, Uploaded: 100, Bonus: 10}
	if !skipMPDuplicate(map[string]SiteSnapshot{"A": recent}, SiteSnapshot{Site: "A", At: now, Uploaded: 200, Bonus: 10}, now) {
		t.Fatal("间隔过近时不该写")
	}
	// 首次出现 → 写
	if skipMPDuplicate(map[string]SiteSnapshot{}, SiteSnapshot{Site: "B", At: now}, now) {
		t.Fatal("首次出现的站点应写")
	}
}

// 有些版本的 MoviePilot 其 /api/v1/site/statistic 只认网页登录态，不认 API_TOKEN；
// 此时必须自动改走 MCP 端点（文档写明用 X-API-KEY），否则用户会一直卡在 401。
func TestSyncMPSourceFallsBackToMCP(t *testing.T) {
	var hitMCP int
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasSuffix(r.URL.Path, "/api/v1/site/statistic"):
			w.WriteHeader(http.StatusUnauthorized)
			_, _ = w.Write([]byte(`{"message":"认证失败，请检查用户名和密码"}`))
		case strings.HasSuffix(r.URL.Path, "/api/v1/mcp"):
			hitMCP++
			if r.Header.Get("X-API-KEY") != "tok-mcp" {
				w.WriteHeader(http.StatusUnauthorized)
				return
			}
			var req struct {
				Method string `json:"method"`
			}
			_ = json.NewDecoder(r.Body).Decode(&req)
			business := `{"success":true,"data":[{"site_name":"A","uploaded":4321,"bonus":12.5}]}`
			resp := map[string]any{
				"jsonrpc": "2.0",
				"id":      1,
				"result": map[string]any{
					"content": []map[string]any{{"type": "text", "text": business}},
				},
			}
			_ = json.NewEncoder(w).Encode(resp)
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	defer srv.Close()

	svc := newMPTestService(t)
	if _, err := svc.SaveMPSource(MPSourceConfig{Enabled: true, BaseURL: srv.URL, Token: "tok-mcp"}); err != nil {
		t.Fatalf("保存配置失败: %v", err)
	}
	res, err := svc.SyncMPSource(context.Background())
	if err != nil {
		t.Fatalf("REST 401 后应回退到 MCP 并成功: %v", err)
	}
	if hitMCP == 0 {
		t.Fatal("应该调用过 MCP 端点")
	}
	if res.Written != 1 {
		t.Fatalf("应写入 1 条，得到 %d（%s）", res.Written, res.Message)
	}
	if snap, ok := svc.snaps.latest()["A"]; !ok || snap.Uploaded != 4321 || snap.Bonus != 12.5 {
		t.Fatalf("MCP 通道解析错误: %+v", svc.snaps.latest())
	}
}

// 两条路都失败时，错误信息要同时带上「MP 自己说的话」和两条通道的结论，
// 否则用户只看到一句 401，不知道该改令牌还是改地址。
func TestSyncMPSourceReportsBothChannels(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.HasSuffix(r.URL.Path, "/api/v1/mcp") {
			w.WriteHeader(http.StatusOK)
			_, _ = w.Write([]byte(`{"jsonrpc":"2.0","id":1,"error":{"message":"Unauthorized"}}`))
			return
		}
		w.WriteHeader(http.StatusUnauthorized)
		_, _ = w.Write([]byte(`{"message":"认证失败，请检查用户名和密码"}`))
	}))
	defer srv.Close()

	svc := newMPTestService(t)
	if _, err := svc.SaveMPSource(MPSourceConfig{Enabled: true, BaseURL: srv.URL, Token: "bad"}); err != nil {
		t.Fatalf("保存配置失败: %v", err)
	}
	_, err := svc.SyncMPSource(context.Background())
	if err == nil {
		t.Fatal("两条通道都失败时应报错")
	}
	msg := err.Error()
	for _, want := range []string{"认证失败，请检查用户名和密码", "API_TOKEN", "MCP"} {
		if !strings.Contains(msg, want) {
			t.Fatalf("错误信息应包含 %q，实际：%s", want, msg)
		}
	}
}

// MoviePilot 的 `count` 上限是 200，超过直接 422（真机实测：
// `{"success":false,"message":"请求参数不正确","data":[{"location":["query","count"],
// "message":"Input should be less than or equal to 200"}]}`）。
// 这里同时验证三件事：请求参数不越界、多页能翻完、422 的错误文案能读懂。
func TestSyncMPSourcePaginationAndCountLimit(t *testing.T) {
	const totalSites = 250
	var pages []int
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		count := r.URL.Query().Get("count")
		page := r.URL.Query().Get("page")
		// 越界的 count 必须像真机一样被拒，否则测试就掩盖了 422
		if count != "" && count != "200" {
			w.WriteHeader(http.StatusUnprocessableEntity)
			_, _ = w.Write([]byte(`{"success":false,"message":"请求参数不正确","data":[{"location":["query","count"],"message":"Input should be less than or equal to 200","error_type":"less_than_equal"}]}`))
			return
		}
		pages = append(pages, parsePage(page))
		start := (parsePage(page) - 1) * mpPageSize
		end := start + mpPageSize
		if end > totalSites {
			end = totalSites
		}
		items := make([]map[string]any, 0, end-start)
		for i := start; i < end; i++ {
			items = append(items, map[string]any{
				"site_name": fmt.Sprintf("site-%03d", i),
				"uploaded":  float64(1000 + i),
			})
		}
		_ = json.NewEncoder(w).Encode(map[string]any{
			"success":    true,
			"data":       items,
			"collection": map[string]any{"total_count": totalSites, "result_count": len(items)},
		})
	}))
	defer srv.Close()

	svc := newMPTestService(t)
	if _, err := svc.SaveMPSource(MPSourceConfig{Enabled: true, BaseURL: srv.URL, Token: "tok"}); err != nil {
		t.Fatalf("保存配置失败: %v", err)
	}
	res, err := svc.SyncMPSource(context.Background())
	if err != nil {
		t.Fatalf("同步失败（不应因 count 越界 422）: %v", err)
	}
	if res.Written != totalSites {
		t.Fatalf("应写入 %d 条，得到 %d（%s）", totalSites, res.Written, res.Message)
	}
	// 250 条 = 200 + 50，两页
	if len(pages) != 2 || pages[0] != 1 || pages[1] != 2 {
		t.Fatalf("应按 200 一页翻两次（page=1,page=2），实际 %v", pages)
	}
}

func parsePage(s string) int {
	n, err := strconv.Atoi(s)
	if err != nil || n < 1 {
		return 1
	}
	return n
}

// 422 的字段级原因必须被翻成人话，否则用户只看到一句 HTTP 422 不知道改什么
func TestMPAPIErrorText(t *testing.T) {
	body := []byte(`{"success":false,"message":"请求参数不正确","data":[{"location":["query","count"],"message":"Input should be less than or equal to 200","error_type":"less_than_equal"}]}`)
	got := mpAPIErrorText(body, 422)
	for _, want := range []string{"HTTP 422", "请求参数不正确", "query.count", "less than or equal to 200"} {
		if !strings.Contains(got, want) {
			t.Fatalf("错误文案应包含 %q，实际：%s", want, got)
		}
	}
	// 非 JSON 响应退回原文摘要，不能返回空串
	if got := mpAPIErrorText([]byte("<html>502 Bad Gateway</html>"), 502); !strings.Contains(got, "502") {
		t.Fatalf("非 JSON 响应应保留状态码，实际：%s", got)
	}
}

func TestSyncMPSourceEndToEnd(t *testing.T) {
	var gotAPIKey, gotBearer string
	hits := 0
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits++
		gotAPIKey = r.Header.Get("X-API-KEY")
		gotBearer = r.Header.Get("Authorization")
		// v3 的账号数据在 /site/userdata/latest；/site/statistic 只剩访问统计
		// （success/fail/seconds），拿它当账号数据解析会一条都写不出来。
		if r.URL.Path != "/api/v1/site/userdata/latest" {
			t.Errorf("请求路径错误: %s", r.URL.Path)
		}
		payload := map[string]any{
			"success": true,
			"data": []map[string]any{
				{"name": "M-Team", "domain": "kp.m-team.io", "upload": 5000, "download": 1000, "bonus": 300, "seeding": 10},
				{"name": "其他站", "domain": "other.example", "upload": 900, "download": 100, "bonus": 7},
			},
		}
		_ = json.NewEncoder(w).Encode(payload)
	}))
	defer srv.Close()

	svc := newMPTestService(t)
	if err := svc.store.Update(func(st *state.State) {
		st.SiteProfiles = []state.SiteProfile{{Name: "M-Team", Match: "m-team", Enabled: true}}
	}); err != nil {
		t.Fatalf("写入站点规则失败: %v", err)
	}
	if _, err := svc.SaveMPSource(MPSourceConfig{Enabled: true, BaseURL: srv.URL, Token: "secret-token", IntervalMinutes: 15}); err != nil {
		t.Fatalf("保存配置失败: %v", err)
	}

	res, err := svc.SyncMPSource(context.Background())
	if err != nil {
		t.Fatalf("同步失败: %v", err)
	}
	if res.Written != 2 {
		t.Fatalf("应写入 2 条，得到 %d（%s）", res.Written, res.Message)
	}
	// 默认走 MoviePilot 文档里的 X-API-KEY；不应同时把令牌塞进 Authorization
	if gotAPIKey != "secret-token" {
		t.Fatalf("X-API-KEY 头错误: %q", gotAPIKey)
	}
	if gotBearer != "" {
		t.Fatalf("首选方式下不该同时发 Authorization: %q", gotBearer)
	}

	// 快照必须落在规则名上，且标记来源
	latest := svc.snaps.latest()
	if _, ok := latest["M-Team"]; !ok {
		t.Fatalf("自动快照应归到 M-Team，实得 %v", keysOf(latest))
	}
	if latest["M-Team"].Source != SnapshotSourceAuto {
		t.Fatalf("来源应为 auto，得到 %q", latest["M-Team"].Source)
	}

	status := svc.MPSourceStatus()
	if !status.TokenSet || status.LastSyncAt == 0 || status.LastError != "" || status.SnapshotCount != 2 {
		t.Fatalf("状态不正确: %+v", status)
	}
	// 令牌不能出现在状态里（接口只回 tokenSet）
	if status.BaseURL != srv.URL {
		t.Fatalf("地址未保存: %s", status.BaseURL)
	}

	// 立刻再同步一次：数值没变 → 全部跳过（不灌文件）
	time.Sleep(10 * time.Millisecond)
	res2, err := svc.SyncMPSource(context.Background())
	if err != nil {
		t.Fatalf("第二次同步失败: %v", err)
	}
	if res2.Written != 0 || res2.Skipped != 2 {
		t.Fatalf("重复同步应全部跳过，得到 written=%d skipped=%d", res2.Written, res2.Skipped)
	}
	if n := len(svc.snaps.all()); n != 2 {
		t.Fatalf("快照条数应仍为 2，得到 %d", n)
	}
}

func TestSyncMPSourceErrors(t *testing.T) {
	svc := newMPTestService(t)

	// 未启用
	if _, err := svc.SyncMPSource(context.Background()); err == nil {
		t.Fatal("未启用时应报错")
	}

	// 401（两种认证都拒）：错误信息要能指向令牌
	authFail := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusUnauthorized)
	}))
	defer authFail.Close()
	if _, err := svc.SaveMPSource(MPSourceConfig{Enabled: true, BaseURL: authFail.URL, Token: "bad"}); err != nil {
		t.Fatalf("保存配置失败: %v", err)
	}
	if _, err := svc.SyncMPSource(context.Background()); err == nil {
		t.Fatal("401 应报错")
	}
	if st := svc.MPSourceStatus(); st.LastError == "" {
		t.Fatal("失败原因应落在状态里，供界面展示")
	}

	// 0 个站点
	empty := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		_, _ = w.Write([]byte(`{"success":true,"data":[]}`))
	}))
	defer empty.Close()
	if _, err := svc.SaveMPSource(MPSourceConfig{Enabled: true, BaseURL: empty.URL, Token: "x"}); err != nil {
		t.Fatalf("保存配置失败: %v", err)
	}
	if _, err := svc.SyncMPSource(context.Background()); err == nil {
		t.Fatal("0 个站点应给出可读错误")
	}

	// 保存时令牌留空 = 保留原值（界面上只显示掩码，不能让一次保存抹掉令牌）
	if !svc.MPSourceStatus().TokenSet {
		t.Fatal("留空保存不应清空令牌")
	}
}

// 有些版本的 MoviePilot（或前面的网关）只认 Bearer：X-API-KEY 被拒时必须自动换一种再试，
// 而不是直接报「令牌无效」让用户去猜。
func TestSyncMPSourceFallsBackToBearer(t *testing.T) {
	var sawBearer bool
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("X-API-KEY") != "" && r.Header.Get("Authorization") == "" {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		if r.Header.Get("Authorization") == "Bearer tok-2" {
			sawBearer = true
			_, _ = w.Write([]byte(`{"success":true,"data":[{"site_name":"A","uploaded":10}]}`))
			return
		}
		w.WriteHeader(http.StatusForbidden)
	}))
	defer srv.Close()

	svc := newMPTestService(t)
	if _, err := svc.SaveMPSource(MPSourceConfig{Enabled: true, BaseURL: srv.URL, Token: "tok-2"}); err != nil {
		t.Fatalf("保存配置失败: %v", err)
	}
	res, err := svc.SyncMPSource(context.Background())
	if err != nil {
		t.Fatalf("应回退到 Bearer 并成功: %v", err)
	}
	if !sawBearer || res.Written != 1 {
		t.Fatalf("应走 Bearer 回退并写入 1 条，得到 written=%d sawBearer=%v", res.Written, sawBearer)
	}
}

// v3 的 `/site/statistic` 只剩「访问成功率/耗时」，账号数据在 `/site/userdata/latest`。
// 只认老端点会拿到一页 success/fail/seconds，逐条解析全是 0，界面表现就是
// 「同步成功但一条快照都没写」——时魔因此永远不显示。
func TestSyncMPSourcePrefersUserdataEndpoint(t *testing.T) {
	var paths []string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		paths = append(paths, r.URL.Path)
		switch r.URL.Path {
		case "/api/v1/site/userdata/latest":
			_ = json.NewEncoder(w).Encode(map[string]any{
				"success": true,
				"data": []map[string]any{
					{"name": "M-Team", "domain": "kp.m-team.cc", "bonus": 88123.5, "upload": 1000, "download": 10, "seeding": 42},
				},
			})
		default:
			// 访问统计：有 200、有行，但没有半个账号字段
			_ = json.NewEncoder(w).Encode(map[string]any{
				"success": true,
				"data": []map[string]any{
					{"domain": "kp.m-team.cc", "success": 120, "fail": 3, "seconds": 0},
				},
			})
		}
	}))
	defer srv.Close()

	svc := newMPTestService(t)
	if _, err := svc.SaveMPSource(MPSourceConfig{Enabled: true, BaseURL: srv.URL, Token: "tok"}); err != nil {
		t.Fatalf("保存配置失败: %v", err)
	}
	res, err := svc.SyncMPSource(context.Background())
	if err != nil {
		t.Fatalf("同步失败: %v", err)
	}
	if res.Written != 1 || len(paths) == 0 || paths[0] != "/api/v1/site/userdata/latest" {
		t.Fatalf("应先读 userdata/latest 并写入 1 条，得到 written=%d paths=%v（%s）", res.Written, paths, res.Message)
	}
	latest := svc.snaps.latest()
	snap, ok := latest["M-Team"]
	if !ok || snap.Bonus <= 0 {
		t.Fatalf("快照应带魔力值，得到 %+v", latest)
	}
	if snap.Domain != "kp.m-team.cc" {
		t.Errorf("快照应记下域名（站点名对不上 tracker 时靠它归属），得到 %q", snap.Domain)
	}
	if !strings.Contains(res.Message, "/site/userdata/latest") {
		t.Errorf("结果消息应说明读的是哪个端点，得到 %q", res.Message)
	}
}

// 老版本（v2）没有 userdata/latest：必须退回 /site/statistic，不能因为 404 就整次失败。
func TestSyncMPSourceFallsBackToLegacyStatistic(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/api/v1/site/userdata/latest" {
			w.WriteHeader(http.StatusNotFound)
			return
		}
		_ = json.NewEncoder(w).Encode(map[string]any{
			"success": true,
			"data": []map[string]any{
				{"site_name": "tjupt", "uploaded": 900, "downloaded": 100, "bonus": 7},
			},
		})
	}))
	defer srv.Close()

	svc := newMPTestService(t)
	if _, err := svc.SaveMPSource(MPSourceConfig{Enabled: true, BaseURL: srv.URL, Token: "tok"}); err != nil {
		t.Fatalf("保存配置失败: %v", err)
	}
	res, err := svc.SyncMPSource(context.Background())
	if err != nil {
		t.Fatalf("应退回老接口并成功: %v", err)
	}
	if res.Written != 1 {
		t.Fatalf("应写入 1 条，得到 written=%d（%s）", res.Written, res.Message)
	}
}

// 只有访问统计、且没有可用的账号接口时，必须报一句能照做的话，
// 而不是「0 条快照」让用户以为面板坏了。
func TestSyncMPSourceAccessOnlyStatisticsIsActionable(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/api/v1/site/userdata/latest" {
			w.WriteHeader(http.StatusNotFound)
			return
		}
		_ = json.NewEncoder(w).Encode(map[string]any{
			"success": true,
			"data": []map[string]any{
				{"domain": "kp.m-team.cc", "success": 120, "fail": 3, "seconds": 0},
			},
		})
	}))
	defer srv.Close()

	svc := newMPTestService(t)
	if _, err := svc.SaveMPSource(MPSourceConfig{Enabled: true, BaseURL: srv.URL, Token: "tok"}); err != nil {
		t.Fatalf("保存配置失败: %v", err)
	}
	_, err := svc.SyncMPSource(context.Background())
	if err == nil {
		t.Fatal("只有访问统计时应报错，不能静默返回 0 条")
	}
	for _, want := range []string{"userdata", "账号数据", "刷新"} {
		if !strings.Contains(err.Error(), want) {
			t.Errorf("错误文案应包含 %q，实际：%s", want, err.Error())
		}
	}
}

// 站点名被 MP 改成中文别名时，靠快照里的 domain 仍能算出概览的实测时魔。
func TestMeasuredBonusViaSnapshotDomainAlias(t *testing.T) {
	svc := &Service{local: newTestLocal(t), snaps: newSnapStore(t.TempDir())}
	now := time.Now()
	if _, err := svc.snaps.add(SiteSnapshot{Site: "馒头", Domain: "kp.m-team.cc", At: now.Add(-6 * time.Hour).Unix(), Bonus: 1000}); err != nil {
		t.Fatalf("add: %v", err)
	}
	if _, err := svc.snaps.add(SiteSnapshot{Site: "馒头", Domain: "kp.m-team.cc", At: now.Unix(), Bonus: 1400}); err != nil {
		t.Fatalf("add: %v", err)
	}
	ix := newMeasuredIndex(svc.measuredBonusBySite(nil))
	v := svc.bonusForSite(state.SiteProfile{}, &calcCtx{}, ix, "kp.m-team.cc")
	if !v.OK || v.Engine != EngineMeasured {
		t.Fatalf("中文别名也应能按域名对上，got %+v", v)
	}
	if want := 400.0 / 6; floatDiff(v.PerHour, want) > 1e-9 {
		t.Errorf("实测值 = %v, want %v", v.PerHour, want)
	}
}

func keysOf[V any](m map[string]V) []string {
	out := make([]string, 0, len(m))
	for k := range m {
		out = append(out, k)
	}
	return out
}

// ---------- 数据源侧采集时间 / 数据陈旧提示 ----------

// 同步成功但数值一动不动时，「去重跳过」与「MoviePilot 早就不刷新了」在旧文案里是
// 同一句话。这一组钉住两件事：采集时间要能落进快照，陈旧要能单独说出来。
func TestMPSnapshotFromSourceTime(t *testing.T) {
	now := time.Now().Unix()
	local := func(s string) int64 {
		parsed, err := time.ParseInLocation("2006-01-02 15:04:05", s, time.Local)
		if err != nil {
			t.Fatalf("测试基准时间写错了: %v", err)
		}
		return parsed.Unix()
	}
	cases := []struct {
		name string
		raw  map[string]any
		want int64
	}{
		{"秒级数字", map[string]any{"site": "A", "upload": 1, "updated_at": float64(now - 3600)}, now - 3600},
		{"毫秒级数字", map[string]any{"site": "A", "upload": 1, "update_at": float64((now - 7200) * 1000)}, now - 7200},
		{"字符串秒级", map[string]any{"site": "A", "upload": 1, "updatedAt": strconv.FormatInt(now-60, 10)}, now - 60},
		{"页面式日期串", map[string]any{"site": "A", "upload": 1, "last_update": "2026-11-22 08:30:00"}, local("2026-11-22 08:30:00")},
		{"RFC3339", map[string]any{"site": "A", "upload": 1, "data_time": "2026-11-22T08:30:00+08:00"}, func() int64 { parsed, _ := time.Parse(time.RFC3339, "2026-11-22T08:30:00+08:00"); return parsed.Unix() }()},
		// 未来时间会被「数据年龄」算成负数，必须当成未知而不是采信
		{"未来时间不采信", map[string]any{"site": "A", "upload": 1, "updated_at": float64(now + 86400)}, 0},
		{"对方没给这个字段", map[string]any{"site": "A", "upload": 1}, 0},
		{"字段是垃圾", map[string]any{"site": "A", "upload": 1, "updated_at": "not a time"}, 0},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			snap, ok := mpSnapshotFrom(tc.raw, nil, now)
			if !ok {
				t.Fatalf("应能映射出一条快照")
			}
			if snap.SourceAt != tc.want {
				t.Fatalf("SourceAt = %d, want %d", snap.SourceAt, tc.want)
			}
		})
	}
}

func TestMPStaleHint(t *testing.T) {
	now := time.Now().Unix()

	if got := mpStaleHint(2, 0, now-72*3600, 9, now); got != "" {
		t.Fatalf("有写入时不该提陈旧：%q", got)
	}
	if got := mpStaleHint(0, 0, now-72*3600, 9, now); got != "" {
		t.Fatalf("一条都没读到时不该提陈旧：%q", got)
	}
	// 数据源自己说读数是一天半前的 → 直说「等它刷新」
	got := mpStaleHint(0, 51, now-36*3600, 1, now)
	if !strings.Contains(got, "采集的") || !strings.Contains(got, "实测时魔") {
		t.Fatalf("陈旧提示应说清数据时间与后果，得到 %q", got)
	}
	// 对方没给采集时间时退回连击计数：连续 3 次零写入才提示
	if got := mpStaleHint(0, 51, 0, 2, now); got != "" {
		t.Fatalf("未达连击阈值不该提示：%q", got)
	}
	got = mpStaleHint(0, 51, 0, mpStaleStreak, now)
	if !strings.Contains(got, "连续") {
		t.Fatalf("连击提示文案不对：%q", got)
	}
	// 数据是新的（刚采过）就别用「陈旧」那套话，但连击照样要说：
	// 对方声称刚采过、数值却一直一样，是「刷新了也没变化」，不能替它下「没刷新」的结论
	got = mpStaleHint(0, 51, now-600, 9, now)
	if strings.Contains(got, "一直没变——") || !strings.Contains(got, "连续") || !strings.Contains(got, "自称") {
		t.Fatalf("新鲜数据应退回连击口径并保留对方说法：%q", got)
	}
	// 新鲜数据 + 未达连击阈值 → 什么都不用说（正常的去重心跳）
	if got := mpStaleHint(0, 51, now-600, 1, now); got != "" {
		t.Fatalf("正常的去重心跳不该提示：%q", got)
	}
}

// 端到端：数据源一直报同一组数、且采集时间停在一天多以前。
// 第二次同步应写 0 条，但要把「MP 侧没刷新」说出来，并把数据时间落盘。
func TestSyncMPSourceReportsStaleDataSource(t *testing.T) {
	now := time.Now().Unix()
	dataAt := now - 30*3600
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		payload := map[string]any{
			"success": true,
			"data": []map[string]any{
				{"name": "M-Team", "domain": "kp.m-team.io", "upload": 5000, "download": 1000, "bonus": 300, "updated_at": dataAt},
			},
		}
		_ = json.NewEncoder(w).Encode(payload)
	}))
	defer srv.Close()

	svc := newMPTestService(t)
	if _, err := svc.SaveMPSource(MPSourceConfig{Enabled: true, BaseURL: srv.URL, Token: "tok", IntervalMinutes: 30}); err != nil {
		t.Fatalf("保存配置失败: %v", err)
	}
	if _, err := svc.SyncMPSource(context.Background()); err != nil {
		t.Fatalf("首次同步失败: %v", err)
	}
	// 快照要带上数据源自己的采集时间（不是我们的同步时间）
	snaps := svc.snaps.all()
	if len(snaps) != 1 || snaps[0].SourceAt != dataAt {
		t.Fatalf("快照应带 SourceAt=%d，得到 %+v", dataAt, snaps)
	}

	time.Sleep(10 * time.Millisecond)
	res, err := svc.SyncMPSource(context.Background())
	if err != nil {
		t.Fatalf("第二次同步失败: %v", err)
	}
	if res.Written != 0 {
		t.Fatalf("数值没变不该写，得到 written=%d", res.Written)
	}
	if !strings.Contains(res.Message, "实测时魔") || !strings.Contains(res.Message, "没变") {
		t.Fatalf("结果说明应指出数据源没刷新，得到 %q", res.Message)
	}
	status := svc.MPSourceStatus()
	if status.LastDataAt != dataAt || !status.Stale || status.DataAgeHours < mpStaleHours {
		t.Fatalf("状态应体现数据陈旧: %+v", status)
	}
	if status.UnchangedSyncs != 1 {
		t.Fatalf("连续零写入计数应为 1，得到 %d", status.UnchangedSyncs)
	}
}
