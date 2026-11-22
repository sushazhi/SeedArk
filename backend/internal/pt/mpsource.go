package pt

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/sushazhi/seedark/backend/internal/state"
)

// MoviePilot 只读数据源。
//
// 为什么是「拉取」而不是「登录站点」：本面板的定位是不碰站点账号。站点侧的
// 上传/下载/魔力/等级/做种数/H&R 这些数只存在于站点账号页，MoviePilot 已经把
// 「登录站点并采集」这件事做成了产品，并把它暴露成 REST：
//
//	GET {base}/api/v1/site/userdata/latest    每站最近一次采集（SiteUserData：魔力/流量/做种）
//	GET {base}/api/v1/site/statistic          旧版（v2）的账号统计入口；v3 只剩「访问成功率/耗时」
//
// 我们只做单向只读：拉回来写进 `pt/site-snapshots.json`（source=auto），
// 与用户手工登记的条目共存。绝不向 MoviePilot 写任何东西。
//
// 字段名容忍度：MoviePilot 的响应字段会随版本变化（且其接口文档只写了语义、
// 没列字段名），所以这里按「别名表」解析——命中任一别名即取，全都命不中就当该
// 字段缺失（不猜、不补 0）。这条设计是为了「对方升级不把我们的同步弄坏」。

const (
	// mpDefaultIntervalMinutes 默认同步间隔：站点侧统计本身是分钟级更新，
	// 15 分钟已经是足够的粒度；更密只是给 MoviePilot 添压力
	mpDefaultIntervalMinutes = 30
	mpMinIntervalMinutes     = 5
	mpMaxIntervalMinutes     = 1440
	// mpHeartbeatHours 数值没变也至少这么久写一条：差值计算需要时间轴上有两个点
	mpHeartbeatHours = 6
	// mpMinGapMinutes 同一站点两条自动快照的最小间隔，避免手动连点把文件灌满
	mpMinGapMinutes = 10
	// mpMaxBody 响应体上限，防止对端返回异常大内容
	mpMaxBody = 8 << 20
)

// MPSourceConfig 保存数据源配置的入参（Token 不传 = 保留原值）
type MPSourceConfig struct {
	Enabled         bool   `json:"enabled"`
	BaseURL         string `json:"baseUrl"`
	Token           string `json:"token"`
	IntervalMinutes int    `json:"intervalMinutes"`
	// ClearToken true 时清空已保存的令牌（界面「清除」用）
	ClearToken bool `json:"clearToken"`
}

// MPSourceStatus 数据源状态（不含令牌明文）
type MPSourceStatus struct {
	Enabled         bool   `json:"enabled"`
	BaseURL         string `json:"baseUrl"`
	TokenSet        bool   `json:"tokenSet"`
	IntervalMinutes int    `json:"intervalMinutes"`
	LastSyncAt      int64  `json:"lastSyncAt"`
	LastError       string `json:"lastError"`
	LastCount       int    `json:"lastCount"`
	// LastMessage 最近一次同步的结果说明（含实际读取的端点），写入 0 条时尤其重要
	LastMessage string `json:"lastMessage"`
	// SnapshotCount 已写入的自动快照条数（供界面确认「真的在积累」）
	SnapshotCount int `json:"snapshotCount"`
	// SiteCount 自动快照覆盖的站点数
	SiteCount int `json:"siteCount"`
}

// MPSyncResult 一次同步的结果
type MPSyncResult struct {
	At      int64    `json:"at"`
	Written int      `json:"written"`
	Skipped int      `json:"skipped"`
	Sites   []string `json:"sites"`
	// Message 给人看的一句话（成功也算，例如「12 个站点，写入 3 条」）
	Message string `json:"message"`
}

var mpSyncMu sync.Mutex

// mpSyncing 防重入：手动同步与自动同步可能同时触发
var mpSyncing atomic.Bool

// MPSourceStatus 读当前状态
func (s *Service) MPSourceStatus() MPSourceStatus {
	cfg := s.store.Get().MoviePilot
	status := MPSourceStatus{
		Enabled:         cfg.Enabled,
		BaseURL:         cfg.BaseURL,
		TokenSet:        strings.TrimSpace(cfg.Token) != "",
		IntervalMinutes: mpInterval(cfg.IntervalMinutes),
		LastSyncAt:      cfg.LastSyncAt,
		LastError:       cfg.LastError,
		LastCount:       cfg.LastCount,
		LastMessage:     cfg.LastMessage,
	}
	sites := map[string]struct{}{}
	for _, it := range s.snaps.all() {
		if it.Source == SnapshotSourceAuto {
			status.SnapshotCount++
			sites[it.Site] = struct{}{}
		}
	}
	status.SiteCount = len(sites)
	return status
}

// SaveMPSource 保存配置并返回最新状态。
// 令牌留空表示「不改动」——界面上永远显示的是掩码，不能让一次保存把令牌抹掉。
func (s *Service) SaveMPSource(in MPSourceConfig) (MPSourceStatus, error) {
	base := strings.TrimSpace(in.BaseURL)
	if base != "" {
		normalized, err := normalizeMPBase(base)
		if err != nil {
			return s.MPSourceStatus(), err
		}
		base = normalized
	}
	if in.Enabled && base == "" {
		return s.MPSourceStatus(), errors.New("启用数据源前请填写 MoviePilot 地址")
	}
	interval := mpInterval(in.IntervalMinutes)

	err := s.store.Update(func(st *state.State) {
		st.MoviePilot.Enabled = in.Enabled
		st.MoviePilot.BaseURL = base
		st.MoviePilot.IntervalMinutes = interval
		if in.ClearToken {
			st.MoviePilot.Token = ""
		} else if token := strings.TrimSpace(in.Token); token != "" {
			st.MoviePilot.Token = token
		}
		// 地址或开关变化后，旧的失败原因已经无意义
		st.MoviePilot.LastError = ""
	})
	if err != nil {
		return s.MPSourceStatus(), fmt.Errorf("保存数据源配置失败: %w", err)
	}
	return s.MPSourceStatus(), nil
}

func mpInterval(v int) int {
	if v <= 0 {
		return mpDefaultIntervalMinutes
	}
	if v < mpMinIntervalMinutes {
		return mpMinIntervalMinutes
	}
	if v > mpMaxIntervalMinutes {
		return mpMaxIntervalMinutes
	}
	return v
}

// normalizeMPBase 容忍用户把别的文档地址整条粘进来。常见三种：
//
//	http://host:3000                                   → 原样
//	http://host:3000/api/v1/site/statistic             → 去掉接口路径
//	http://host:3000/api/v1/mcp                        → 去掉 MCP 端点（用户手上往往只有这一条）
//
// 反代有前缀时也要保留前缀：`https://host/mp/api/v1/mcp` → `https://host/mp`。
// 因此按 "/api/v1" 截断而不是按路径首段截断。
func normalizeMPBase(raw string) (string, error) {
	u, err := url.Parse(raw)
	if err != nil {
		return "", errors.New("MoviePilot 地址无法解析")
	}
	if u.Scheme != "http" && u.Scheme != "https" {
		return "", errors.New("MoviePilot 地址必须以 http:// 或 https:// 开头")
	}
	if u.Host == "" {
		return "", errors.New("MoviePilot 地址缺少主机名")
	}
	path := strings.TrimRight(u.Path, "/")
	// 先按 /api/v1 截断（覆盖 /api/v1/mcp、/api/v1/mcp/...、/api/v1/site/...）
	if i := strings.Index(path, "/api/v1"); i >= 0 {
		path = path[:i]
	} else if strings.HasSuffix(path, "/api") {
		path = strings.TrimSuffix(path, "/api")
	}
	u.Path = path
	u.RawQuery = ""
	u.Fragment = ""
	return strings.TrimRight(u.String(), "/"), nil
}

// RunMPSource 后台循环：每分钟检查一次「到点没有」，到点就同步。
// 同步失败只记 LastError（界面上可见），不阻塞其它引擎。
func (s *Service) RunMPSource(ctx context.Context) {
	ticker := time.NewTicker(time.Minute)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
		cfg := s.store.Get().MoviePilot
		if !cfg.Enabled || strings.TrimSpace(cfg.BaseURL) == "" {
			continue
		}
		due := cfg.LastSyncAt + int64(mpInterval(cfg.IntervalMinutes))*60
		if time.Now().Unix() < due {
			continue
		}
		if _, err := s.SyncMPSource(ctx); err != nil {
			slog.Warn("MoviePilot 数据源同步失败", "err", err)
		}
	}
}

// SyncMPSource 自动同步（后台循环用）：未启用直接跳过，不打网络。
func (s *Service) SyncMPSource(ctx context.Context) (MPSyncResult, error) {
	cfg := s.store.Get().MoviePilot
	if !cfg.Enabled {
		return MPSyncResult{At: time.Now().Unix()}, errors.New("数据源未启用")
	}
	return s.syncMP(ctx, cfg)
}

// SyncMPSourceNow 手动同步：**不受「启用自动同步」开关限制**。
//
// 理由：用户点「立即同步」就是在明确要求拉一次——这恰恰是「先试通、再决定要不要
// 开自动同步」的正常路径。若因为复选框没勾就什么都不做，界面只会表现为
// 「点了没反应」，而这正是最容易被误判成「连不上」的形态。
// 手动同步仍然要求地址与令牌，且不会把 Enabled 改成 true。
func (s *Service) SyncMPSourceNow(ctx context.Context) (MPSyncResult, error) {
	return s.syncMP(ctx, s.store.Get().MoviePilot)
}

func (s *Service) syncMP(ctx context.Context, cfg state.MoviePilotSource) (MPSyncResult, error) {
	if !mpSyncing.CompareAndSwap(false, true) {
		return MPSyncResult{At: time.Now().Unix(), Message: "已有一次同步在进行中"}, nil
	}
	defer mpSyncing.Store(false)

	mpSyncMu.Lock()
	defer mpSyncMu.Unlock()

	if strings.TrimSpace(cfg.BaseURL) == "" {
		return MPSyncResult{At: time.Now().Unix()}, errors.New("尚未配置 MoviePilot 地址")
	}
	if strings.TrimSpace(cfg.Token) == "" {
		return MPSyncResult{At: time.Now().Unix()}, errors.New("尚未配置 MoviePilot 接入令牌")
	}

	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()

	items, source, err := fetchMPSiteStats(ctx, cfg.BaseURL, cfg.Token)
	now := time.Now().Unix()
	if err != nil {
		s.recordMPSyncError(err)
		return MPSyncResult{At: now}, err
	}
	if len(items) == 0 {
		err := errors.New("MoviePilot 返回了 0 个站点；请确认其站点已配置完成且令牌有权限")
		s.recordMPSyncError(err)
		return MPSyncResult{At: now}, err
	}

	profiles := s.store.Get().SiteProfiles
	latest := s.snaps.latest()
	result := MPSyncResult{At: now, Sites: make([]string, 0, len(items))}
	var lastErr error
	var unusable, deduped int
	for _, raw := range items {
		snap, ok := mpSnapshotFrom(raw, profiles, now)
		if !ok {
			// 解析不出快照单独计数：与「数值没变被去重」是两件事，
			// 混成一句「跳过 N 条」会让字段选取错误看起来像正常去重。
			unusable++
			result.Skipped++
			continue
		}
		if skipMPDuplicate(latest, snap, now) {
			deduped++
			result.Skipped++
			continue
		}
		if _, err := s.snaps.add(snap); err != nil {
			lastErr = err
			result.Skipped++
			continue
		}
		result.Written++
		result.Sites = append(result.Sites, snap.Site)
		latest[snap.Site] = snap
	}

	if lastErr != nil {
		s.recordMPSyncError(lastErr)
		return result, fmt.Errorf("部分快照写入失败: %w", lastErr)
	}

	// 结果说明先拼好再落盘：界面读的是落盘的那一份，晚一步赋值会让「最近一次同步」
	// 永远显示空字符串——而写入 0 条时，这句话恰恰是唯一能指着查的线索。
	result.Message = mpSyncMessage(source, len(items), result.Written, deduped, unusable)
	err = s.store.Update(func(st *state.State) {
		st.MoviePilot.LastSyncAt = now
		st.MoviePilot.LastError = ""
		st.MoviePilot.LastCount = result.Written
		st.MoviePilot.LastMessage = result.Message
	})
	if err != nil {
		slog.Warn("MoviePilot 同步状态落盘失败", "err", err)
	}
	return result, nil
}

// mpSyncMessage 把一次同步的四个数拼成人话。
//
// 为什么要分开说「去重跳过」与「认不出字段」：两者在界面上的处理完全不同——
// 前者是正常（数值没变，等心跳间隔），后者是数据源给错了接口或换了字段名。
// 混成一句「跳过 N 条」，用户没法判断到底该不该管。
func mpSyncMessage(source string, read, written, deduped, unusable int) string {
	msg := fmt.Sprintf("从 %s 读取 %d 个站点，写入 %d 条快照", source, read, written)
	if deduped > 0 {
		msg += fmt.Sprintf("，%d 条数值没变未重复写", deduped)
	}
	if unusable > 0 {
		msg += fmt.Sprintf("，%d 条没有任何可用数值（或字段名没认出来）", unusable)
	}
	return msg
}

func (s *Service) recordMPSyncError(err error) {
	msg := err.Error()
	if len(msg) > 300 {
		msg = msg[:300]
	}
	if e := s.store.Update(func(st *state.State) { st.MoviePilot.LastError = msg }); e != nil {
		slog.Warn("MoviePilot 失败原因落盘失败", "err", e)
	}
}

// skipMPDuplicate 去重：数值完全没变且距上一条不足心跳间隔 → 不写；
// 数值变了但间隔过近 → 也不写（避免手动连点把文件灌满）。
func skipMPDuplicate(latest map[string]SiteSnapshot, snap SiteSnapshot, now int64) bool {
	prev, ok := latest[snap.Site]
	if !ok {
		return false
	}
	same := prev.Uploaded == snap.Uploaded &&
		prev.Downloaded == snap.Downloaded &&
		prev.Bonus == snap.Bonus &&
		prev.SeedBonus == snap.SeedBonus
	if same {
		return now-prev.At < mpHeartbeatHours*3600
	}
	return now-prev.At < mpMinGateSeconds()
}

func mpMinGateSeconds() int64 { return mpMinGapMinutes * 60 }

// ---- HTTP 层 ----

// mpEnvelope MoviePilot 的统一响应包装。字段名先按最常见形态取，
// 取不到再退回「顶层直接是数组」的形态。
type mpEnvelope struct {
	Success *bool           `json:"success"`
	Message string          `json:"message"`
	Data    json.RawMessage `json:"data"`
	// Collection MP 的分页元数据；只在知道精确总数时给 total_count
	Collection json.RawMessage `json:"collection"`
}

// mpConnHint 给「连不上」补一句能直接照做的提示。
//
// 这两种错最常见，而且用户往往不知道下一步查什么：
//   - activly refused：主机在、端口没人监听 → 端口映射填错了（MP 文档默认 3000，
//     但 docker-compose 里经常映射成别的宿主端口）；
//   - timeout / i/o timeout：主机不可达 → 地址写错、跨网段被拦、或容器内用了 127.0.0.1。
func mpConnHint(err error) string {
	if err == nil {
		return ""
	}
	msg := strings.ToLower(err.Error())
	switch {
	case strings.Contains(msg, "actively refused"), strings.Contains(msg, "connection refused"):
		return "（该端口没有服务在监听：同机部署请用 127.0.0.1:<MP 实际端口，飞牛原生应用默认 3002，可被 app.env 的 PORT 覆盖>；" +
			"跨机部署看 MP 容器/应用的宿主端口映射，别直接用文档默认的 3000）"
	case strings.Contains(msg, "timeout"), strings.Contains(msg, "i/o timeout"), strings.Contains(msg, "no route to host"):
		return "（主机不可达：确认地址与网段；SeedArk 在容器里时不要用 127.0.0.1，要用宿主内网 IP 或 host.docker.internal；" +
			"反过来，若两者同机且 MP 只绑回环，则只能用 127.0.0.1）"
	}
	return ""
}

// MoviePilot 的分页上限：`count` 超过 200 会直接 422（
// 「Input should be less than or equal to 200」）。所以按 200 一页翻，
// 站多的实例也不会漏站点。
const (
	mpPageSize = 200
	mpMaxPages = 50 // 200×50 = 10000 个站点，够任何个人实例
)

// mpEndpoint MoviePilot 上「账号数据」的一个候选入口。
//
// 为什么需要候选：MoviePilot 把「站点访问统计」和「站点账号数据」拆成了两张表两个接口，
// 而**不同版本把账号数据放在不同端点**：
//
//	v3：GET /api/v1/site/userdata/latest  → SiteUserData（bonus / upload / download / ratio / seeding / seeding_size）
//	    GET /api/v1/site/statistic        → SiteStatistic（success / fail / seconds / lst_state，**没有魔力也没有流量**）
//	v2：GET /api/v1/site/statistic        → 直接就是 SiteUserData
//
// 只认 `/site/statistic` 会在 v3 上拿到一页「访问成功率」，逐条解析全是 0，
// 然后被「至少一个有意义数值」挡掉——界面表现为「同步成功，但一条快照都没写」，
// 时魔自然永远不显示。因此这里按「v3 账号接口 → v2 老接口」顺序取，
// 并且**先检查响应里到底有没有账号字段**，而不是只看 HTTP 200。
type mpEndpoint struct {
	path  string // REST 相对路径
	op    string // MCP operation_id（REST 401/403 时的兜底通道）
	label string // 出现在同步结果里，用户能看出这次读的是哪个接口
}

var mpUserEndpoints = []mpEndpoint{
	{path: "/api/v1/site/userdata/latest", op: "site.userdata.latest", label: "/site/userdata/latest"},
	{path: "/api/v1/site/statistic", op: "site.statistics", label: "/site/statistic"},
}

// fetchMPSiteStats 拉全部站点的账号数据（自动翻页），返回实际生效的端点名。
//
// 两条通道都实现了翻页：REST 与 MCP。单页拉完就 `len(items) < mpPageSize` 停止；
// 有 `total_count` 时以它为准提前收尾。
func fetchMPSiteStats(ctx context.Context, base, token string) ([]map[string]any, string, error) {
	var lastErr error
	var sawAccessOnly bool
	for _, ep := range mpUserEndpoints {
		items, _, err := collectMPPages(func(page int) ([]map[string]any, int, error) {
			return fetchMPPage(ctx, base, token, ep, page)
		})
		if err != nil {
			// 404 说明这个版本没有该端点（例如 v3 之前没有 userdata/latest），继续试下一个；
			// 其它错误（连不上、令牌被拒）记下来，最后统一报。
			lastErr = err
			continue
		}
		if len(items) == 0 {
			continue
		}
		if !mpItemsHaveAccountData(items) {
			sawAccessOnly = true
			continue
		}
		return items, ep.label, nil
	}
	if sawAccessOnly {
		return nil, "", errors.New("MoviePilot 只返回了站点访问统计（成功/失败/耗时），没有账号数据（魔力/上传/下载）。" +
			"MP v3 的账号数据在 /api/v1/site/userdata/latest；若该接口为空，说明 MP 还没采集过站点数据——" +
			"到 MP 的「站点」页对某个站点点一次刷新（或等它的定时任务跑完）后重试")
	}
	if lastErr != nil {
		return nil, "", lastErr
	}
	return nil, "", errors.New("MoviePilot 没有返回任何站点数据")
}

// mpItemHasAccountData 这条响应里有没有「账号数据」字段。
//
// 判据只看**只在账号数据里出现**的键：bonus / upload(ed) / download(ed) / ratio / seeding(_size)。
// 访问统计那套（success / fail / seconds）刻意不算——它就是最容易被误当成站点数据的那个。
func mpItemHasAccountData(item map[string]any) bool {
	for _, k := range []string{"bonus", "bonus_value", "magic", "upload", "uploaded", "download", "downloaded", "ratio", "seeding", "seeding_size", "seedingCount"} {
		if _, ok := item[k]; ok {
			return true
		}
	}
	return false
}

func mpItemsHaveAccountData(items []map[string]any) bool {
	for _, it := range items {
		if mpItemHasAccountData(it) {
			return true
		}
	}
	return false
}

// collectMPPages 通用翻页：fetch 返回「本页条目 + 服务端声明的总数（0=未知）」。
func collectMPPages(fetch func(page int) ([]map[string]any, int, error)) ([]map[string]any, int, error) {
	all := make([]map[string]any, 0, mpPageSize)
	total := 0
	for page := 1; page <= mpMaxPages; page++ {
		items, pageTotal, err := fetch(page)
		if err != nil {
			// 第一页就失败必须报错；后续页失败则保留已拿到的，避免「一个坏页让整次同步空手」
			if page == 1 {
				return nil, 0, err
			}
			break
		}
		if pageTotal > 0 {
			total = pageTotal
		}
		all = append(all, items...)
		if len(items) < mpPageSize {
			break
		}
		if total > 0 && len(all) >= total {
			break
		}
	}
	return all, total, nil
}

// fetchMPPage 取一页账号数据（REST），401/403 时自动换认证头，都拒则改走 MCP。
func fetchMPPage(ctx context.Context, base, token string, ep mpEndpoint, page int) ([]map[string]any, int, error) {
	endpoint := fmt.Sprintf("%s%s?page=%d&count=%d", base, ep.path, page, mpPageSize)

	// 认证方式按 MoviePilot 官方文档的优先顺序试：
	//
	//   1. `X-API-KEY: <API_TOKEN>` —— 文档里「REST 兼容集成接口」与 MCP 端点都写的是这个；
	//   2. `Authorization: Bearer <API_TOKEN>` —— 部分版本/网关把 API token 当普通 Bearer 收。
	//
	// 只有 401/403 才换下一种；其它错误（422 参数不对、404、5xx）直接返回——
	// 那说明是版本或参数问题，换认证头重试只会把真正的错误埋掉。
	var lastErr error
	for _, style := range []string{"x-api-key", "bearer"} {
		body, status, err := mpGet(ctx, endpoint, token, style)
		if err != nil {
			return nil, 0, err
		}
		if status == http.StatusUnauthorized || status == http.StatusForbidden {
			lastErr = fmt.Errorf("MoviePilot 拒绝访问（HTTP %d，%s）：%s", status, authStyleName(style), mpAuthHint(body))
			continue
		}
		return parseMPStats(body, status, ep)
	}

	// 两种 REST 认证都被拒时的兜底：走 MoviePilot 的 **MCP 端点**。
	//
	// 为什么值得加：站点数据接口在 MP 里是「登录用户」级接口，部分版本只认网页登录的
	// Bearer JWT，不认 API_TOKEN；而 `/api/v1/mcp` 是明确为程序化调用设计的入口，
	// 文档写明用 `X-API-KEY` 认证。实测发现「令牌正确但 REST 401」时，这条路径能通。
	if items, total, err := fetchMPPageViaMCP(ctx, base, token, ep, page); err == nil {
		return items, total, nil
	} else if lastErr == nil {
		lastErr = err
	} else {
		lastErr = fmt.Errorf("%w；MCP 通道（%s）同样失败：%v", lastErr, ep.op, err)
	}
	return nil, 0, lastErr
}

// authStyleName 把内部标识翻成用户能看懂的说法（错误信息里会带上）
func authStyleName(style string) string {
	if style == "x-api-key" {
		return "X-API-KEY"
	}
	return "Bearer"
}

// mpAuthHint 从 401 响应体里抠一句原因。MoviePilot 在凭据错误时返回的是
// 「认证失败，请检查用户名和密码」这类文案——它恰好能告诉用户「你填的是密码不是令牌」。
func mpAuthHint(body []byte) string {
	var env struct {
		Message string `json:"message"`
		Detail  string `json:"detail"`
	}
	_ = json.Unmarshal(body, &env)
	msg := env.Detail
	if msg == "" {
		msg = env.Message
	}
	msg = strings.TrimSpace(msg)
	if msg == "" {
		msg = strings.TrimSpace(clip(string(body), 120))
	}
	if msg == "" {
		msg = "令牌无效"
	}
	return msg + "（提示：这里要填 MoviePilot 的 API_TOKEN，不是网页登录的用户名/密码；且该令牌需属于超级管理员）"
}

// fetchMPPageViaMCP 经 MoviePilot 的 MCP 端点取一页站点数据。
//
// `tools/call` 的参数是 `{name:"moviepilot_api", arguments:{operation_id:"site.userdata.latest",
// query:{page,count}}}`；业务结果在 `result.content[].text` 里的 JSON 字符串中，
// 结构与我们 REST 路径吃的那份一致（success/data/collection），所以复用同一套解析。
// `count` 同样是 200 上限（REST 侧 422 已证实），翻页交给 collectMPPages。
func fetchMPPageViaMCP(ctx context.Context, base, token string, ep mpEndpoint, page int) ([]map[string]any, int, error) {
	endpoint := base + "/api/v1/mcp"

	call := map[string]any{
		"jsonrpc": "2.0",
		"id":      1,
		"method":  "tools/call",
		"params": map[string]any{
			"name": "moviepilot_api",
			"arguments": map[string]any{
				"operation_id": ep.op,
				"query":        map[string]any{"page": page, "count": mpPageSize},
			},
		},
	}

	// 与 REST 路径同样的双认证策略：不同版本的 MP 对 MCP 端点的鉴权依赖不一样
	// （实测有的版本用 X-API-KEY，有的中间件只认 Authorization: Bearer）。
	var lastErr error
	for _, style := range []string{"x-api-key", "bearer"} {
		body, status, err := mpPostJSON(ctx, endpoint, token, style, call)
		if err != nil {
			return nil, 0, err
		}
		if status == http.StatusUnauthorized || status == http.StatusForbidden {
			lastErr = fmt.Errorf("MCP 通道被拒（HTTP %d，%s）：%s", status, authStyleName(style), mpAuthHint(body))
			continue
		}
		if status != http.StatusOK {
			return nil, 0, fmt.Errorf("MCP 端点返回 HTTP %d：%s", status, mpAPIErrorText(body, status))
		}
		text, rpcErr := mpExtractMCPText(body)
		if rpcErr != "" {
			return nil, 0, errors.New(rpcErr)
		}
		// text 就是业务 JSON；复用 REST 路径的解析（外层可能有 success/data/collection）
		return parseMPStats([]byte(text), http.StatusOK, ep)
	}
	return nil, 0, lastErr
}

// mpExtractMCPText 从 JSON-RPC 响应里取出 content[0].text
func mpExtractMCPText(body []byte) (string, string) {
	var env struct {
		Error  *struct{ Message string `json:"message"` } `json:"error"`
		Result *struct {
			IsError bool `json:"isError"`
			Content []struct {
				Type string `json:"type"`
				Text string `json:"text"`
			} `json:"content"`
		} `json:"result"`
	}
	if err := json.Unmarshal(body, &env); err != nil {
		return "", fmt.Sprintf("MCP 响应不是合法 JSON: %v", err)
	}
	if env.Error != nil && env.Error.Message != "" {
		return "", "MCP 返回错误: " + clip(env.Error.Message, 160)
	}
	if env.Result == nil || len(env.Result.Content) == 0 {
		return "", "MCP 响应缺少 result.content"
	}
	if env.Result.IsError {
		return "", "MCP 调用返回 isError: " + clip(env.Result.Content[0].Text, 160)
	}
	return env.Result.Content[0].Text, ""
}

// mpPostJSON 发一次 JSON POST，返回原始响应体与状态码（不在此判业务成败）
func mpPostJSON(ctx context.Context, endpoint, token, style string, payload any) ([]byte, int, error) {
	raw, err := json.Marshal(payload)
	if err != nil {
		return nil, 0, fmt.Errorf("构造请求体失败: %w", err)
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, bytes.NewReader(raw))
	if err != nil {
		return nil, 0, fmt.Errorf("构造请求失败: %w", err)
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Accept", "application/json, text/event-stream")
	switch style {
	case "x-api-key":
		req.Header.Set("X-API-KEY", strings.TrimSpace(token))
	default:
		req.Header.Set("Authorization", "Bearer "+strings.TrimSpace(token))
	}

	client := &http.Client{Timeout: 25 * time.Second}
	resp, err := client.Do(req)
	if err != nil {
		return nil, 0, fmt.Errorf("连接 MoviePilot MCP 失败: %w%s", err, mpConnHint(err))
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(io.LimitReader(resp.Body, mpMaxBody))
	if err != nil {
		return nil, resp.StatusCode, fmt.Errorf("读取 MCP 响应失败: %w", err)
	}
	return body, resp.StatusCode, nil
}

// mpGet 发一次 GET，返回原始响应体与状态码。4xx/5xx 不在这里判错，
// 由调用方决定哪些该换认证重试、哪些该直接报错。
func mpGet(ctx context.Context, endpoint, token, style string) ([]byte, int, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint, nil)
	if err != nil {
		return nil, 0, fmt.Errorf("构造请求失败: %w", err)
	}
	req.Header.Set("Accept", "application/json")
	req.Header.Set("Content-Type", "application/json")
	switch style {
	case "x-api-key":
		req.Header.Set("X-API-KEY", strings.TrimSpace(token))
	default:
		req.Header.Set("Authorization", "Bearer "+strings.TrimSpace(token))
	}

	client := &http.Client{Timeout: 25 * time.Second}
	resp, err := client.Do(req)
	if err != nil {
		return nil, 0, fmt.Errorf("连接 MoviePilot 失败: %w%s", err, mpConnHint(err))
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(io.LimitReader(resp.Body, mpMaxBody))
	if err != nil {
		return nil, resp.StatusCode, fmt.Errorf("读取响应失败: %w", err)
	}
	return body, resp.StatusCode, nil
}

// parseMPStats 解析一页站点数据。返回值第二位是服务端声明的总数（0 = 未声明）。
func parseMPStats(body []byte, status int, ep mpEndpoint) ([]map[string]any, int, error) {
	switch status {
	case http.StatusOK:
	case http.StatusNotFound:
		return nil, 0, fmt.Errorf("MoviePilot 返回 404：该版本没有 %s 接口", ep.path)
	default:
		return nil, 0, fmt.Errorf("MoviePilot 返回 %s", mpAPIErrorText(body, status))
	}

	var env mpEnvelope
	if err := json.Unmarshal(body, &env); err != nil {
		return nil, 0, fmt.Errorf("MoviePilot 响应不是合法 JSON: %w", err)
	}
	if env.Success != nil && !*env.Success {
		return nil, 0, fmt.Errorf("MoviePilot 返回失败: %s", mpAPIErrorText(body, status))
	}

	payload := env.Data
	if len(payload) == 0 || string(payload) == "null" {
		// 退回：顶层就是数组
		payload = body
	}

	var list []map[string]any
	if err := json.Unmarshal(payload, &list); err != nil {
		// 可能是 {items:[...]} 或 {list:[...]}
		var wrapper struct {
			Items []map[string]any `json:"items"`
			List  []map[string]any `json:"list"`
		}
		if err2 := json.Unmarshal(payload, &wrapper); err2 == nil {
			if len(wrapper.Items) > 0 {
				return flattenMPItems(wrapper.Items), env.totalCount(), nil
			}
			if len(wrapper.List) > 0 {
				return flattenMPItems(wrapper.List), env.totalCount(), nil
			}
		}
		return nil, 0, fmt.Errorf("无法解析 MoviePilot 站点统计结构: %w", err)
	}
	return flattenMPItems(list), env.totalCount(), nil
}

// totalCount 读 collection.total_count（MP 只在知道精确总数时给）
func (e mpEnvelope) totalCount() int {
	var c struct {
		Collection *struct {
			TotalCount *int `json:"total_count"`
		} `json:"collection"`
	}
	if len(e.Collection) == 0 {
		return 0
	}
	if err := json.Unmarshal(e.Collection, &c); err != nil || c.Collection == nil || c.Collection.TotalCount == nil {
		return 0
	}
	return *c.Collection.TotalCount
}

// mpAPIErrorText 把 MoviePilot 的错误响应翻成一句能读懂的话。
//
// 两类要分开处理：业务失败只有 `message`；参数校验失败（422）还会在 `data[]` 里
// 逐字段给出 location 与原因（例如 `query.count: Input should be less than or equal to 200`），
// 这种信息必须原样带出来，否则用户只会看到「HTTP 422」而不知道是哪个参数。
func mpAPIErrorText(body []byte, status int) string {
	var env struct {
		Message string `json:"message"`
		Data    []struct {
			Location []string `json:"location"`
			Message  string   `json:"message"`
		} `json:"data"`
	}
	if err := json.Unmarshal(body, &env); err == nil {
		parts := make([]string, 0, 3)
		if msg := strings.TrimSpace(env.Message); msg != "" {
			parts = append(parts, msg)
		}
		for _, d := range env.Data {
			if d.Message == "" {
				continue
			}
			loc := strings.Join(d.Location, ".")
			if loc != "" {
				parts = append(parts, loc+"："+d.Message)
			} else {
				parts = append(parts, d.Message)
			}
		}
		if len(parts) > 0 {
			return fmt.Sprintf("HTTP %d（%s）", status, clip(strings.Join(parts, "；"), 240))
		}
	}
	return fmt.Sprintf("HTTP %d：%s", status, clip(string(body), 200))
}

// flattenMPItems 把嵌套的 userdata 合并到外层，便于统一按别名取值
func flattenMPItems(list []map[string]any) []map[string]any {
	out := make([]map[string]any, 0, len(list))
	for _, item := range list {
		merged := make(map[string]any, len(item)+8)
		for k, v := range item {
			merged[k] = v
		}
		for _, key := range []string{"userdata", "user_data", "user", "statistic", "stats"} {
			if nested, ok := item[key].(map[string]any); ok {
				for k, v := range nested {
					if _, exists := merged[k]; !exists {
						merged[k] = v
					}
				}
			}
		}
		out = append(out, merged)
	}
	return out
}

// ---- 字段映射 ----

// 别名表：只列「语义明确」的键。宁可少取一个字段，也不要取错字段——
// 站点数值一旦错位，倍率与时魔的口径就全歪了。
var (
	mpSiteKeys          = []string{"site", "site_name", "sitename", "name", "nickname"}
	mpDomainKeys        = []string{"domain", "site_domain", "site_url", "siteurl", "url"}
	mpUploadedKeys      = []string{"uploaded", "upload", "uploaded_bytes", "upload_bytes", "total_upload", "uploadedBytes"}
	mpDownloadedKeys    = []string{"downloaded", "download", "downloaded_bytes", "download_bytes", "total_download", "downloadedBytes"}
	mpRatioKeys         = []string{"ratio", "share_ratio", "shareRatio", "upload_ratio"}
	mpBonusKeys         = []string{"bonus", "bonus_value", "magic", "magic_value", "points"}
	mpSeedBonusKeys     = []string{"seeding_point", "seed_bonus", "seedBonus", "seeding_bonus", "seedingPoint"}
	mpLevelKeys         = []string{"level_name", "levelName", "level", "user_level", "userLevel"}
	mpSeedingCountKeys  = []string{"seeding", "seeding_count", "seedingCount", "torrents", "seeding_num"}
	mpSeedingSizeKeys   = []string{"seeding_size", "seedingSize", "seeding_size_bytes", "seed_size"}
	mpHNRUnsatisfiedKey = []string{"hr_unsatisfied", "hnr_unsatisfied", "hnrUnsatisfied", "hr_unsatisfy", "un_satisfied"}
	mpHNRPreWarningKeys = []string{"hr_pre_warning", "hnr_pre_warning", "hnrPreWarning", "hr_prewarn"}
)

// mpSnapshotFrom 把一条 MoviePilot 站点统计映射成快照。
// 站点名会先过一遍本地站点规则（MatchSiteProfile），命中就用规则里的名字——
// 这样自动快照与手工快照落在同一个 key 上，差值/倍率才算得出来。
//
// Domain 一并落盘：MP 的站点名是用户可改的显示名（可能是「馒头」），而下载器给的
// 是 tracker 主机（`kp.m-team.cc`）。没有域名这一层，两边对不上，快照就永远归不到
// 站点分布的那一行上——时魔会一直显示「—」。
func mpSnapshotFrom(raw map[string]any, profiles []state.SiteProfile, now int64) (SiteSnapshot, bool) {
	domain := strings.TrimSpace(pickString(raw, mpDomainKeys...))
	site := strings.TrimSpace(pickString(raw, mpSiteKeys...))
	if site == "" {
		site = domain
	}
	if site == "" {
		return SiteSnapshot{}, false
	}
	if p, ok := matchProfile(profiles, site); ok && strings.TrimSpace(p.Name) != "" {
		site = p.Name
	}

	snap := SiteSnapshot{
		Site:           site,
		Domain:         domain,
		At:             now,
		Source:         SnapshotSourceAuto,
		Note:           "MoviePilot 自动采集",
		Uploaded:       pickBytes(raw, mpUploadedKeys...),
		Downloaded:     pickBytes(raw, mpDownloadedKeys...),
		Ratio:          pickFloat(raw, mpRatioKeys...),
		Bonus:          pickFloat(raw, mpBonusKeys...),
		SeedBonus:      pickFloat(raw, mpSeedBonusKeys...),
		LevelName:      pickString(raw, mpLevelKeys...),
		SeedingCount:   int(pickBytes(raw, mpSeedingCountKeys...)),
		SeedingSize:    pickBytes(raw, mpSeedingSizeKeys...),
		HNRUnsatisfied: int(pickBytes(raw, mpHNRUnsatisfiedKey...)),
		HNRPreWarning:  int(pickBytes(raw, mpHNRPreWarningKeys...)),
	}
	// 一条快照至少要有一个有意义的数值，否则只是「站点在列表里但没有数据」
	if snap.Uploaded == 0 && snap.Downloaded == 0 && snap.Bonus == 0 && snap.SeedBonus == 0 &&
		snap.SeedingCount == 0 && snap.SeedingSize == 0 && snap.Ratio == 0 && snap.LevelName == "" {
		return SiteSnapshot{}, false
	}
	if err := validateSnapshot(snap, time.Unix(now, 0)); err != nil {
		return SiteSnapshot{}, false
	}
	return snap, true
}

func pickString(m map[string]any, keys ...string) string {
	for _, k := range keys {
		if v, ok := m[k]; ok {
			switch t := v.(type) {
			case string:
				if s := strings.TrimSpace(t); s != "" {
					return s
				}
			case float64:
				return strconv.FormatFloat(t, 'f', -1, 64)
			case json.Number:
				return t.String()
			}
		}
	}
	return ""
}

func pickFloat(m map[string]any, keys ...string) float64 {
	for _, k := range keys {
		if v, ok := m[k]; ok {
			if f, ok := anyToFloat(v); ok {
				return f
			}
		}
	}
	return 0
}

func pickBytes(m map[string]any, keys ...string) int64 {
	for _, k := range keys {
		if v, ok := m[k]; ok {
			if n, ok := anyToBytes(v); ok {
				return n
			}
		}
	}
	return 0
}

func anyToFloat(v any) (float64, bool) {
	switch t := v.(type) {
	case float64:
		return t, true
	case float32:
		return float64(t), true
	case int:
		return float64(t), true
	case int64:
		return float64(t), true
	case json.Number:
		f, err := t.Float64()
		return f, err == nil
	case string:
		s := strings.TrimSpace(strings.ReplaceAll(t, ",", ""))
		if s == "" {
			return 0, false
		}
		// "1.25" / "1.25 TB" / "1.25TB"
		fields := strings.Fields(s)
		num := fields[0]
		for i := 0; i < len(num); i++ {
			if (num[i] < '0' || num[i] > '9') && num[i] != '.' && num[i] != '-' {
				num = num[:i]
				break
			}
		}
		f, err := strconv.ParseFloat(num, 64)
		if err != nil {
			return 0, false
		}
		if mult, ok := byteUnitMultiplier(s[len(num):]); ok {
			return f * mult, true
		}
		return f, true
	}
	return 0, false
}

// anyToBytes 容错解析：数字、带单位字符串（1.5 TB / 800 GiB）、带千分位的字符串。
// 站点页面上的流量几乎总是「人类可读」形态，纯数字反而是少数。
func anyToBytes(v any) (int64, bool) {
	f, ok := anyToFloat(v)
	if !ok {
		return 0, false
	}
	if f < 0 {
		return 0, false
	}
	return int64(f), true
}

// byteUnitMultiplier 解析单位后缀（十进制与二进制都按 1000/1024 处理，
// 站点显示的 TB 通常是 1024 进制，差异在 2% 量级，对差值口径无影响）
func byteUnitMultiplier(rest string) (float64, bool) {
	s := strings.ToUpper(strings.TrimSpace(rest))
	s = strings.TrimSuffix(s, "B")
	s = strings.TrimSuffix(s, "B") // KiB / MiB 之类
	s = strings.TrimSpace(s)
	switch s {
	case "":
		return 1, false
	case "K", "KI":
		return 1024, true
	case "M", "MI":
		return 1024 * 1024, true
	case "G", "GI":
		return 1024 * 1024 * 1024, true
	case "T", "TI":
		return 1024 * 1024 * 1024 * 1024, true
	case "P", "PI":
		return 1024 * 1024 * 1024 * 1024 * 1024, true
	}
	return 1, false
}

func clip(s string, n int) string {
	r := []rune(strings.TrimSpace(s))
	if len(r) <= n {
		return string(r)
	}
	return string(r[:n]) + "…"
}
