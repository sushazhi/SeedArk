package mcpserver

import (
	"context"
	"errors"
	"fmt"
	"sort"
	"strings"
	"time"

	"github.com/modelcontextprotocol/go-sdk/mcp"
	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/rpc"
)

// 只读诊断类工具。
//
// 存在的理由：AI 客户端能读种子、能改设置，但读不到「为什么读不到」——
// 下载器连不上、某台聚合服务器挂了、站点规则没配、数据源同步失败、磁盘要满了。
// 没有这两个工具时，排障只能靠人一句句补上下文；有了之后，
// 「这个种子为什么没速度」可以一路问到「这台 tracker 的宣告到底有没有成功」。

// ---------------------------------------------------------------- tracker 健康度

// trackerDownAfter 与前端 utils/trackerHealth.ts 的 DOWN_AFTER_S 保持一致：
// 「宣告过的全在失败」且持续超过 10 分钟才算整站不可达，否则只是 issues。
const trackerDownAfter = 10 * 60

type trackerHealthOut struct {
	Host         string `json:"host"`
	Label        string `json:"label"`
	Torrents     int    `json:"torrents"`
	Announced    int    `json:"announced"`
	Failing      int    `json:"failing"`
	Rejected     int    `json:"rejected"`
	TorrentLevel int    `json:"torrentLevel"`
	State        string `json:"state"`
	Since        int64  `json:"since,omitempty"`
	Result       string `json:"result,omitempty"`
}

func (s *Server) getTrackerHealth(ctx context.Context, _ *mcp.CallToolRequest, _ emptyIn) (*mcp.CallToolResult, any, error) {
	torrents, err := s.manager.GetTorrents(ctx)
	if err != nil {
		return nil, nil, errors.New(rpc.SanitizeClientMsg(err.Error()))
	}
	out := aggregateTrackerHealth(torrents, time.Now().Unix())

	problems := []trackerHealthOut{}
	for _, h := range out {
		if h.State == "down" || h.State == "rejected" {
			problems = append(problems, h)
		}
	}
	payload := map[string]any{
		"hosts":    out,
		"problems": problems,
		"total":    len(out),
		"note": "口径：只统计「真在用」的 tracker（同种里从未宣告过的备用域不算）；" +
			"持续失败 ≥10 分钟才算 down；rejected=站点拒绝本客户端（白名单/封禁/UA），" +
			"torrentLevel=种子级失败（未注册，通常意味着站点已删种）。本工具不持久化首次失败时间，since 基于最近一次宣告时间",
	}
	if len(problems) == 0 {
		payload["message"] = "没有整站不可达或被拒的 tracker"
	}
	return nil, payload, nil
}

// aggregateTrackerHealth 按 host 聚合宣告健康度（纯函数，便于单测）
func aggregateTrackerHealth(torrents []*models.Torrent, now int64) []trackerHealthOut {
	type hostAgg struct {
		count, announced, failing, rejected, torrentLevel int
		since                                             int64
		result                                            string
	}
	byHost := map[string]*hostAgg{}
	for _, t := range torrents {
		if t == nil {
			continue
		}
		// 同一个种子可能在同一个 host 上有多个 announce 入口（多 tier / 多域名解析）。
		// 先按「种子 × host」收敛成一条结论，再往全局汇总——否则「一条成功一条失败」
		// 会因为遍历顺序不同被判成 down，同一份数据两次调用给出两种答案。
		type hostView struct {
			announced, anyOK, failing, rejected, torrentLevel bool
			at                                                int64
			result                                            string
		}
		perTorrent := map[string]*hostView{}
		for _, ts := range usedTrackerStats(t) {
			host := trackerHost(ts)
			if host == "" {
				continue
			}
			v := perTorrent[host]
			if v == nil {
				v = &hostView{at: now}
				perTorrent[host] = v
			}
			announced := hasAnnounced(ts)
			if announced {
				v.announced = true
			}
			switch classifyTrackerStat(ts) {
			case "ok":
				if announced {
					v.anyOK = true
				}
			case "rejected", "tracker":
				if classifyTrackerStat(ts) == "rejected" {
					v.rejected = true
				} else {
					v.failing = true
				}
				// 失败时间：优先宣告时间；为 0 时退化到种子活动时间，
				// 保证「已持续多久」不会因为缺时间戳变成 0 分钟
				at := ts.LastAnnounceTime
				if at <= 0 {
					at = t.ActivityDate
				}
				if at > 0 && at < v.at {
					v.at = at
				}
				if v.result == "" {
					v.result = ts.LastAnnounceResult
				}
			case "torrent":
				v.torrentLevel = true
				if v.result == "" {
					v.result = ts.LastAnnounceResult
				}
			}
		}

		for host, v := range perTorrent {
			a := byHost[host]
			if a == nil {
				a = &hostAgg{since: now}
				byHost[host] = a
			}
			a.count++
			if v.announced {
				a.announced++
			}
			// 该种子在这个 host 上只要有一个入口成功，就不算这个种子的故障
			if v.anyOK {
				continue
			}
			switch {
			case v.rejected:
				a.failing++
				a.rejected++
			case v.failing:
				a.failing++
			case v.torrentLevel:
				a.torrentLevel++
			}
			if v.at > 0 && v.at < a.since {
				a.since = v.at
			}
			if a.result == "" {
				a.result = v.result
			}
		}
	}

	out := make([]trackerHealthOut, 0, len(byHost))
	for host, a := range byHost {
		allFailing := a.announced > 0 && a.failing == a.announced
		state := "ok"
		switch {
		case a.rejected > 0 && a.rejected == a.announced:
			state = "rejected"
		case allFailing && now-a.since >= trackerDownAfter:
			state = "down"
		case a.failing > 0 || a.torrentLevel > 0:
			state = "issues"
		}
		out = append(out, trackerHealthOut{
			Host:         host,
			Label:        host, // 站点品牌别名在前端表里，服务端原样返回主机名
			Torrents:     a.count,
			Announced:    a.announced,
			Failing:      a.failing + a.torrentLevel,
			Rejected:     a.rejected,
			TorrentLevel: a.torrentLevel,
			State:        state,
			Since:        sinceOrZero(a.since, now),
			Result:       clipText(a.result, 120),
		})
	}
	sort.Slice(out, func(i, j int) bool {
		if out[i].Torrents != out[j].Torrents {
			return out[i].Torrents > out[j].Torrents
		}
		return out[i].Host < out[j].Host
	})
	return out
}

// usedTrackerStats 「真在用」的 tracker：同种里存在宣告过的，就只看宣告过的；
// 一个都没有宣告（例如全部暂停）时保留全部，避免把停止状态误报成故障。
func usedTrackerStats(t *models.Torrent) []models.TrackerStat {
	stats := t.TrackerStats
	if len(stats) == 0 {
		return nil
	}
	announced := make([]models.TrackerStat, 0, len(stats))
	for _, ts := range stats {
		if hasAnnounced(ts) {
			announced = append(announced, ts)
		}
	}
	if len(announced) == 0 {
		return stats
	}
	return announced
}

func hasAnnounced(ts models.TrackerStat) bool {
	return ts.AnnounceState > 0 || ts.LastAnnounceTime > 0
}

func classifyTrackerStat(ts models.TrackerStat) string {
	if !hasAnnounced(ts) || ts.LastAnnounceSucceeded {
		return "ok"
	}
	r := strings.ToLower(ts.LastAnnounceResult)
	switch {
	case strings.Contains(r, "whitelist"), strings.Contains(r, "banned"),
		strings.Contains(r, "not allowed"), strings.Contains(r, "unsupported"),
		strings.Contains(r, "user agent"), strings.Contains(r, "user-agent"):
		return "rejected"
	case strings.Contains(r, "unregistered"), strings.Contains(r, "not registered"),
		strings.Contains(r, "not found"), strings.Contains(r, "not exist"),
		strings.Contains(r, "unknown torrent"), strings.Contains(r, "torrent not"):
		return "torrent"
	}
	return "tracker"
}

func trackerHost(ts models.TrackerStat) string {
	if h := strings.TrimSpace(ts.Host); h != "" {
		return h
	}
	a := strings.TrimSpace(ts.Announce)
	if a == "" {
		return ""
	}
	if i := strings.Index(a, "://"); i >= 0 {
		a = a[i+3:]
	}
	if i := strings.IndexAny(a, "/:"); i >= 0 {
		a = a[:i]
	}
	return a
}

func sinceOrZero(since, now int64) int64 {
	if since <= 0 || since > now {
		return 0
	}
	return since
}

// ---------------------------------------------------------------- 诊断

func (s *Server) getDiagnostics(ctx context.Context, _ *mcp.CallToolRequest, _ emptyIn) (*mcp.CallToolResult, any, error) {
	st := s.store.Get()
	warnings := make([]string, 0, 6)

	out := map[string]any{
		"version":       version(),
		"uptime":        time.Since(s.startedAt).Round(time.Second).String(),
		"platform":      s.plat.ID(),
		"downloaderKind": string(s.manager.Kind()),
	}

	// 下载器：连接状态 + 版本 + 会话
	sess, sessErr := s.manager.GetSession(ctx)
	if sessErr != nil {
		warnings = append(warnings, "读取下载器会话失败，面板大概率显示为未连接："+rpc.SanitizeClientMsg(sessErr.Error()))
		out["downloader"] = map[string]any{"connected": false, "error": rpc.SanitizeClientMsg(sessErr.Error())}
	} else {
		stats, statsErr := s.manager.GetSessionStats(ctx)
		dl := map[string]any{
			"connected":   true,
			"version":     sess.Version,
			"rpcVersion":  sess.RPCVersion,
			"type":        sess.Type,
			"downloadDir": sess.DownloadDir,
			"speedLimit": map[string]any{
				"downloadOn": sess.SpeedLimitDownOn, "download": sess.SpeedLimitDown,
				"uploadOn": sess.SpeedLimitUpOn, "upload": sess.SpeedLimitUp,
			},
		}
		if statsErr == nil {
			dl["torrents"] = stats.TorrentCount
			dl["active"] = stats.ActiveTorrentCount
			dl["paused"] = stats.PausedTorrentCount
			dl["cumulative"] = stats.Cumulative
		}
		if sess.DownloadDir != "" {
			if free, total, ferr := s.manager.GetFreeSpace(ctx, sess.DownloadDir); ferr == nil {
				dl["freeSpace"] = map[string]any{"path": sess.DownloadDir, "free": free, "total": total}
				// 低于 10GB 才提示：这是「添加种子前该看一眼」的阈值，不是硬性规则
				if free > 0 && free < 10<<30 {
					warnings = append(warnings, fmt.Sprintf("下载目录剩余空间偏低（%.1f GB）：%s",
						float64(free)/(1<<30), sess.DownloadDir))
				}
			}
		}
		out["downloader"] = dl
	}

	// 聚合视图：哪几台在、哪几台出错
	agg := map[string]any{"enabled": s.manager.AggregateEnabled()}
	if s.manager.AggregateEnabled() {
		idx := s.manager.AggregateIndexes()
		agg["servers"] = len(idx)
		errs := s.manager.AggregateErrors()
		if len(errs) > 0 {
			flat := make([]map[string]any, 0, len(errs))
			for i, msg := range errs {
				flat = append(flat, map[string]any{"index": i, "error": rpc.SanitizeClientMsg(msg)})
			}
			sort.Slice(flat, func(a, b int) bool { return flat[a]["index"].(int) < flat[b]["index"].(int) })
			agg["errors"] = flat
			warnings = append(warnings, fmt.Sprintf("聚合视图中有 %d 台服务器连接异常，其种子数据不完整", len(errs)))
		}
	}
	out["aggregate"] = agg

	// 本地配置规模：直接回答「是不是根本没配站点规则」
	out["config"] = map[string]any{
		"servers":          len(st.Servers),
		"activeServer":     st.ActiveServer,
		"siteProfiles":     len(st.SiteProfiles),
		"seedPolicyRules":  len(st.SeedPolicyRules),
		"speedPolicyRules": len(st.SpeedPolicyRules),
		"autoMoveRules":    len(st.AutoMoveRules),
	}
	if len(st.SiteProfiles) == 0 {
		warnings = append(warnings, "尚未配置 PT 站点规则：释放日历、H&R 风险与做种策略都无法定期")
	}

	// 数据源（MoviePilot）状态：同步失败必须能被问出来
	mp := map[string]any{"enabled": st.MoviePilot.Enabled, "baseUrl": st.MoviePilot.BaseURL,
		"tokenSet": strings.TrimSpace(st.MoviePilot.Token) != "", "lastSyncAt": st.MoviePilot.LastSyncAt,
		"lastError": st.MoviePilot.LastError}
	out["dataSource"] = mp
	if st.MoviePilot.Enabled && st.MoviePilot.LastError != "" {
		warnings = append(warnings, "MoviePilot 数据源上次同步失败："+clipText(st.MoviePilot.LastError, 160))
	}
	if st.MoviePilot.Enabled && st.MoviePilot.LastSyncAt == 0 {
		warnings = append(warnings, "MoviePilot 数据源已启用但从未成功同步：检查地址与接入令牌")
	}

	// 保种台可用性与规模
	out["pt"] = map[string]any{"available": s.ptSvc != nil}
	if s.ptSvc != nil {
		status := s.ptSvc.MPSourceStatus()
		out["pt"] = map[string]any{
			"available":        true,
			"autoSnapshots":    status.SnapshotCount,
			"autoSnapshotSites": status.SiteCount,
		}
	} else {
		warnings = append(warnings, "PT 数据目录不可写，保种台相关工具未注册（台账/日历/档案库不可用）")
	}

	// MCP 的写权限姿态：AI 客户端据此判断自己能不能执行写操作
	out["mcp"] = map[string]any{
		"allowDelete":    s.allowDelete != nil && s.allowDelete.Load(),
		"allowDangerous": s.allowDangerous != nil && s.allowDangerous.Load(),
	}

	out["warnings"] = warnings
	if len(warnings) == 0 {
		out["status"] = "ok"
	} else {
		out["status"] = "degraded"
	}
	return nil, out, nil
}

func clipText(s string, n int) string {
	s = strings.TrimSpace(s)
	r := []rune(s)
	if len(r) <= n {
		return s
	}
	return string(r[:n]) + "…"
}
