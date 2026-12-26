package models

import (
	"sort"
	"strings"
)

// TrackerDownAfter 与前端 utils/trackerHealth.ts 的 DOWN_AFTER_S 保持一致：
// 「宣告过的全在失败」且持续超过 10 分钟才算整站不可达（down），否则只是 issues。
const TrackerDownAfter int64 = 10 * 60

// TrackerHostHealth 按 tracker 主机聚合后的宣告健康度。
// 聚合逻辑放在 models 里，供 MCP 诊断工具与后台告警通知共用，避免两处口径漂移。
type TrackerHostHealth struct {
	Host         string
	Torrents     int
	Announced    int
	Failing      int // tracker 级失败（超时/DNS/5xx + rejected），不含种子级失败
	Rejected     int
	TorrentLevel int    // 种子级失败（未注册/找不到种子，通常意味着站点已删种）
	State        string // ok | issues | down | rejected
	Since        int64
	// ReliableSince 仅由真实宣告失败时间（排除 qBittorrent 回填的估算时间）得出的
	// 故障起点；0 表示没有可信时间戳，调用方应自行从首次观察起计时。
	ReliableSince int64
	Result        string
}

// AggregateTrackerHealth 按 host 聚合宣告健康度（纯函数，便于单测）。
// 暂停/停止的种子不参与聚合：它们不再宣告，tracker 结果是暂停前的残留。
func AggregateTrackerHealth(torrents []*Torrent, now int64) []TrackerHostHealth {
	type hostAgg struct {
		count, announced, failing, rejected, torrentLevel int
		since, reliableSince                              int64
		result                                            string
	}
	byHost := map[string]*hostAgg{}
	for _, t := range torrents {
		// 暂停/停止的种子不再宣告，tracker 列表里的失败只是暂停前（或 Transmission
		// 停止时 stopped 收尾宣告）的残留结果，不能当成站点正在故障来统计与告警。
		if !TrackerActive(t) {
			continue
		}
		// 同一个种子可能在同一个 host 上有多个 announce 入口（多 tier / 多域名解析）。
		// 先按「种子 × host」收敛成一条结论，再往全局汇总——否则「一条成功一条失败」
		// 会因为遍历顺序不同被判成 down，同一份数据两次调用给出两种答案。
		type hostView struct {
			announced, anyOK, failing, rejected, torrentLevel bool
			at, reliableAt                                    int64
			result                                            string
		}
		perTorrent := map[string]*hostView{}
		for _, ts := range UsedTrackerStats(t) {
			host := TrackerHost(ts)
			if host == "" {
				continue
			}
			v := perTorrent[host]
			if v == nil {
				v = &hostView{at: now}
				perTorrent[host] = v
			}
			announced := HasAnnounced(ts)
			if announced {
				v.announced = true
			}
			switch ClassifyTrackerStat(ts) {
			case "ok":
				if announced {
					v.anyOK = true
				}
			case "rejected", "tracker":
				if ClassifyTrackerStat(ts) == "rejected" {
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
				// 只有真实的宣告时间才能作为故障起点；qBittorrent 的 LastAnnounceTime
				// 是活动/添加时间的估算值，拿它计时会刚失败就显示成持续数小时。
				if !ts.LastAnnounceTimeEstimated && ts.LastAnnounceTime > 0 {
					if v.reliableAt == 0 || ts.LastAnnounceTime < v.reliableAt {
						v.reliableAt = ts.LastAnnounceTime
					}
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
			if v.reliableAt > 0 && (a.reliableSince == 0 || v.reliableAt < a.reliableSince) {
				a.reliableSince = v.reliableAt
			}
			if a.result == "" {
				a.result = v.result
			}
		}
	}

	out := make([]TrackerHostHealth, 0, len(byHost))
	for host, a := range byHost {
		allFailing := a.announced > 0 && a.failing == a.announced
		state := "ok"
		switch {
		case a.rejected > 0 && a.rejected == a.announced:
			state = "rejected"
		case allFailing && now-a.since >= TrackerDownAfter:
			state = "down"
		case a.failing > 0 || a.torrentLevel > 0:
			state = "issues"
		}
		since := int64(0)
		if a.since > 0 && a.since <= now {
			since = a.since
		}
		reliableSince := int64(0)
		if a.reliableSince > 0 && a.reliableSince <= now {
			reliableSince = a.reliableSince
		}
		out = append(out, TrackerHostHealth{
			Host:          host,
			Torrents:      a.count,
			Announced:     a.announced,
			Failing:       a.failing,
			Rejected:      a.rejected,
			TorrentLevel:  a.torrentLevel,
			State:         state,
			Since:         since,
			ReliableSince: reliableSince,
			Result:        a.result,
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

// UsedTrackerStats 「真在用」的 tracker：同种里存在宣告过的，就只看宣告过的；
// 一个都没有宣告（例如刚添加还没到宣告点）时保留全部，避免把未宣告状态误报成故障。
// 暂停/停止的种子由调用方先用 TrackerActive 过滤，不进入聚合。
func UsedTrackerStats(t *Torrent) []TrackerStat {
	stats := t.TrackerStats
	if len(stats) == 0 {
		return nil
	}
	announced := make([]TrackerStat, 0, len(stats))
	for _, ts := range stats {
		if HasAnnounced(ts) {
			announced = append(announced, ts)
		}
	}
	if len(announced) == 0 {
		return stats
	}
	return announced
}

// HasAnnounced 该 tracker 是否尝试过宣告（qBittorrent 的成功态不给时间戳，只能看状态码）。
func HasAnnounced(ts TrackerStat) bool {
	return ts.AnnounceState > 0 || ts.LastAnnounceTime > 0
}

// ClassifyTrackerStat 把一次 tracker 宣告结果归为 ok / tracker / rejected / torrent。
func ClassifyTrackerStat(ts TrackerStat) string {
	if !HasAnnounced(ts) || ts.LastAnnounceSucceeded {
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

// TrackerHost 取 tracker 主机名，缺失时从 announce URL 提取。
func TrackerHost(ts TrackerStat) string {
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
