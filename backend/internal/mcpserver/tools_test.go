package mcpserver

import (
	"context"
	"maps"
	"reflect"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/modelcontextprotocol/go-sdk/mcp"
	"github.com/sushazhi/seedark/backend/internal/driver"
	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/pt"
	"github.com/sushazhi/seedark/backend/internal/rpc"
)

// backendSig 用与运行时相同的工厂构造一次后端，取它声明的类型与能力。
// 直接取真实驱动而不是在测试里抄一份能力表，能力声明变了测试才会跟着变
func backendSig(t *testing.T, kind driver.Kind, url string) driverSig {
	t.Helper()
	b, err := rpc.NewProbe(rpc.Credentials{Type: kind, URL: url})
	if err != nil {
		t.Fatalf("构造 %s 后端失败: %v", kind, err)
	}
	return driverSig{kind: b.Kind(), caps: b.Capabilities()}
}

// listTools 用内存传输连一次 MCP 客户端，取回工具名 → 描述
func listTools(t *testing.T, srv *mcp.Server) map[string]string {
	t.Helper()
	ctx := context.Background()
	ct, st := mcp.NewInMemoryTransports()
	ss, err := srv.Connect(ctx, st, nil)
	if err != nil {
		t.Fatalf("服务端连接失败: %v", err)
	}
	defer ss.Close()
	cs, err := mcp.NewClient(&mcp.Implementation{Name: "test", Version: "test"}, nil).Connect(ctx, ct, nil)
	if err != nil {
		t.Fatalf("客户端连接失败: %v", err)
	}
	defer cs.Close()
	res, err := cs.ListTools(ctx, nil)
	if err != nil {
		t.Fatalf("拉取工具清单失败: %v", err)
	}
	out := make(map[string]string, len(res.Tools))
	for _, tool := range res.Tools {
		out[tool.Name] = tool.Description
	}
	return out
}

// toolsFor 按驱动签名注册一份工具清单（handlers 不会被调用，Server 允许为 nil）
func toolsFor(t *testing.T, sig driverSig) map[string]string {
	t.Helper()
	srv := mcp.NewServer(&mcp.Implementation{Name: "SeedArk", Version: "test"}, nil)
	registerTools(srv, nil, sig)
	return listTools(t, srv)
}

// TestToolsFollowCapabilities 工具清单必须随当前下载器能力自适应：
// 拿不到的能力不注册，AI 客户端才不会调用到注定返回「不支持」的工具
func TestToolsFollowCapabilities(t *testing.T) {
	tr := toolsFor(t, backendSig(t, driver.KindTransmission, "http://127.0.0.1:19091/transmission/rpc"))
	qb := toolsFor(t, backendSig(t, driver.KindQBittorrent, "http://127.0.0.1:18080"))

	// 两种下载器都该有的核心工具（防止清单整体塌成空集让下面的差异断言失去意义）
	for _, name := range []string{
		"list_torrents", "get_torrent", "preview_torrent_operation", "get_torrent_operation_status", "start_torrent_batch_task", "get_torrent_batch_task", "cancel_torrent_batch_task", "get_stats", "add_torrent", "remove_torrents",
		"get_free_space", "get_session_config", "set_session_config", "set_torrent_limits",
		"set_torrent_labels", "move_torrents", "queue_move", "rename_file", "execute_seed_policy",
		// 只读诊断：排障入口，两种下载器下都必须有
		"get_diagnostics", "get_tracker_health",
	} {
		_, inTR := tr[name]
		_, inQB := qb[name]
		if !inTR || !inQB {
			t.Errorf("核心工具 %s 在两种下载器下都应注册（tr=%v qb=%v）", name, inTR, inQB)
		}
	}

	// 仅 Transmission 具备的能力：透传 / 黑名单 / 端口测试
	trOnly := map[string]bool{}
	for name := range tr {
		if _, ok := qb[name]; !ok {
			trOnly[name] = true
		}
	}
	want := map[string]bool{"transmission_api_request": true, "update_blocklist": true, "test_port": true}
	if !maps.Equal(trOnly, want) {
		t.Errorf("Transmission 独有工具应为 %v，实际 %v", want, trOnly)
	}
	for name := range qb {
		if _, ok := tr[name]; !ok {
			t.Errorf("qBittorrent 出现了 Transmission 没有的工具 %s", name)
		}
	}

	// 行为差异要写在描述里：qBittorrent 追加说明，Transmission 保持通用描述
	if !strings.Contains(qb["get_free_space"], "qBittorrent") {
		t.Error("qBittorrent 下 get_free_space 的描述应说明「只提供全局剩余空间」")
	}
	if !strings.Contains(qb["set_session_config"], "Transmission 专属项") {
		t.Error("qBittorrent 下 set_session_config 的描述应说明被忽略的设置项")
	}
	if strings.Contains(tr["get_free_space"], "qBittorrent") || strings.Contains(tr["set_session_config"], "qBittorrent") {
		t.Error("Transmission 下的描述不应出现 qBittorrent 说明")
	}
}

// TestServerReusesInstancePerDriver 同一驱动复用实例（stateless 下每个请求都要取实例，
// 每次重建等于重算一遍全量工具定义的 JSON Schema）；切换下载器后按新能力重建
func TestServerReusesInstancePerDriver(t *testing.T) {
	m, err := rpc.NewManager(rpc.Credentials{Type: driver.KindTransmission, URL: "http://127.0.0.1:19091/transmission/rpc"})
	if err != nil {
		t.Fatalf("创建 Manager 失败: %v", err)
	}
	s := New(m, nil, nil, nil, &atomic.Bool{}, &atomic.Bool{}, nil, nil)
	first := s.server()
	if s.server() != first {
		t.Error("驱动未变时应复用同一实例")
	}
	if _, ok := listTools(t, first)["transmission_api_request"]; !ok {
		t.Error("Transmission 下应暴露 transmission_api_request")
	}

	if err := m.Reconfigure(rpc.Credentials{Type: driver.KindQBittorrent, URL: "http://127.0.0.1:18080"}); err != nil {
		t.Fatalf("切换下载器失败: %v", err)
	}
	second := s.server()
	if second == first {
		t.Fatal("切换下载器后应重建工具服务实例")
	}
	if _, ok := listTools(t, second)["transmission_api_request"]; ok {
		t.Error("切换为 qBittorrent 后不应再暴露 transmission_api_request")
	}
}

// ptToolNames 保种台的只读工具
var ptToolNames = []string{"pt_seed_ledger", "pt_release_calendar", "pt_vault_search", "pt_content_matrix", "pt_site_registry"}

// toolsForServer 用给定的 Server 注册一份工具清单（处理器不会被调用）
func toolsForServer(t *testing.T, s *Server, sig driverSig) map[string]string {
	t.Helper()
	srv := mcp.NewServer(&mcp.Implementation{Name: "SeedArk", Version: "test"}, nil)
	registerTools(srv, s, sig)
	return listTools(t, srv)
}

// TestPTToolsGatedOnService 保种台工具只在 pt 服务可用时才注册。
// ptSvc 为 nil 表示数据目录不可写：此时注册出去的工具只会返回错误，
// 不该出现在清单里让 AI 客户端白调一次。
func TestPTToolsGatedOnService(t *testing.T) {
	m, err := rpc.NewManager(rpc.Credentials{Type: driver.KindTransmission, URL: "http://127.0.0.1:19091/transmission/rpc"})
	if err != nil {
		t.Fatalf("创建 Manager 失败: %v", err)
	}
	sig := backendSig(t, driver.KindTransmission, "http://127.0.0.1:19091/transmission/rpc")

	off := toolsForServer(t, New(m, nil, nil, nil, &atomic.Bool{}, &atomic.Bool{}, nil, nil), sig)
	for _, name := range ptToolNames {
		if _, ok := off[name]; ok {
			t.Errorf("ptSvc 为 nil 时不应注册 %s", name)
		}
	}

	// 只验证注册条件，处理器不会被调用，因此 state.Store 传 nil 即可
	svc, err := pt.New(m, nil, t.TempDir())
	if err != nil {
		t.Fatalf("创建 pt 服务失败: %v", err)
	}
	on := toolsForServer(t, New(m, nil, nil, nil, &atomic.Bool{}, &atomic.Bool{}, nil, svc), sig)
	for _, name := range ptToolNames {
		if _, ok := on[name]; !ok {
			t.Errorf("ptSvc 可用时应注册 %s", name)
		}
	}
}
func TestRedactSensitiveFields(t *testing.T) {
	input := map[string]any{
		"download-dir": "/downloads",
		"rpc-password": "plain-secret",
		"nested": map[string]any{"api_key": "key-secret", "enabled": true},
		"items": []any{map[string]any{"Authorization": "Bearer secret"}},
	}
	got, ok := redactSensitiveFields(input).(map[string]any)
	if !ok {
		t.Fatal("脱敏结果类型错误")
	}
	if got["download-dir"] != "/downloads" {
		t.Errorf("普通参数不应改变: %#v", got["download-dir"])
	}
	if got["rpc-password"] != "[已脱敏]" {
		t.Errorf("密码未脱敏: %#v", got["rpc-password"])
	}
	nested := got["nested"].(map[string]any)
	if nested["api_key"] != "[已脱敏]" {
		t.Errorf("嵌套 API key 未脱敏: %#v", nested["api_key"])
	}
	items := got["items"].([]any)
	if items[0].(map[string]any)["Authorization"] != "[已脱敏]" {
		t.Error("数组中的 Authorization 未脱敏")
	}
	if input["rpc-password"] != "plain-secret" {
		t.Error("脱敏函数不应修改原始参数")
	}
}

func TestNormalizeTorrentIDs(t *testing.T) {
	got, err := normalizeTorrentIDs([]int64{3, 2, 3, 1})
	if err != nil {
		t.Fatalf("合法 ID 应通过校验: %v", err)
	}
	want := []int64{3, 2, 1}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("应保留顺序并去重，得到 %v，期望 %v", got, want)
	}

	for _, ids := range [][]int64{nil, {0}, {-1}} {
		if _, err := normalizeTorrentIDs(ids); err == nil {
			t.Errorf("无效 ID 列表应被拒绝: %v", ids)
		}
	}
	tooMany := make([]int64, maxBatchTorrentIDs+1)
	for i := range tooMany {
		tooMany[i] = int64(i + 1)
	}
	if _, err := normalizeTorrentIDs(tooMany); err == nil {
		t.Errorf("超过 %d 个 ID 应被拒绝", maxBatchTorrentIDs)
	}
}

func TestBuildTorrentOperationPreview(t *testing.T) {
	torrents := []*models.Torrent{
		{ID: 1, Name: "one", TotalSize: 100, Status: 4, PercentDone: 0.5},
		{ID: 2, Name: "two", TotalSize: 200, Status: 6, PercentDone: 1},
		nil,
	}
	got := buildTorrentOperationPreview(torrents, []int64{2, 1, 3}, "remove", true)
	if got["matched"] != 2 || got["requested"] != 3 || got["totalSizeBytes"] != int64(300) {
		t.Fatalf("预览汇总不正确: %#v", got)
	}
	missing, ok := got["missingIDs"].([]int64)
	if !ok || !reflect.DeepEqual(missing, []int64{3}) {
		t.Fatalf("缺失 ID 不正确: %#v", got["missingIDs"])
	}
	if got["deleteData"] != true {
		t.Fatal("删除数据标记应保留")
	}
	if got["note"] == nil {
		t.Fatal("预览必须明确声明不会执行操作")
	}
}

func TestBuildTorrentOperationStatus(t *testing.T) {
	torrents := []*models.Torrent{
		{ID: 1, Status: 4},
		{ID: 2, Status: 0},
	}
	start := buildTorrentOperationStatus(torrents, []int64{1, 2, 3}, "start")
	if start["completed"] != 1 || start["pending"] != 2 {
		t.Fatalf("开始状态汇总错误: %#v", start)
	}
	stop := buildTorrentOperationStatus(torrents, []int64{1, 2}, "stop")
	if stop["completed"] != 1 || stop["pending"] != 1 {
		t.Fatalf("暂停状态汇总错误: %#v", stop)
	}
	remove := buildTorrentOperationStatus(torrents, []int64{2, 3}, "remove")
	if remove["completed"] != 1 || remove["pending"] != 1 {
		t.Fatalf("删除状态汇总错误: %#v", remove)
	}
}
