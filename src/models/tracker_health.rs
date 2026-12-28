//! 按 tracker 主机聚合的宣告健康度（迁移自 Go `internal/models/tracker_health.go`）。
//!
//! 聚合逻辑放在 models 里，供 MCP 诊断工具与后台告警通知共用，避免两处口径漂移。

use super::tracker;
use crate::models::Torrent;

/// 与前端 `utils/trackerHealth.ts` 的 `DOWN_AFTER_S` 保持一致：
/// 「宣告过的全在失败」且持续超过 10 分钟才算整站不可达（down），否则只是 issues。
pub const TRACKER_DOWN_AFTER: i64 = 10 * 60;

/// 按 tracker 主机聚合后的宣告健康度。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackerHostHealth {
    pub host: String,
    pub torrents: usize,
    pub announced: usize,
    /// tracker 级失败（超时/DNS/5xx + rejected），不含种子级失败。
    pub failing: usize,
    pub rejected: usize,
    /// 种子级失败（未注册/找不到种子，通常意味着站点已删种）。
    pub torrent_level: usize,
    /// `ok | issues | down | rejected`
    pub state: String,
    pub since: i64,
    /// 仅由真实宣告失败时间（排除 qBittorrent 回填的估算时间）得出的故障起点；
    /// 0 表示没有可信时间戳，调用方应自行从首次观察起计时。
    pub reliable_since: i64,
    pub result: String,
}

#[derive(Default)]
struct HostAgg {
    count: usize,
    announced: usize,
    failing: usize,
    rejected: usize,
    torrent_level: usize,
    since: i64,
    reliable_since: i64,
    result: String,
}

#[derive(Default)]
struct HostView {
    announced: bool,
    any_ok: bool,
    failing: bool,
    rejected: bool,
    torrent_level: bool,
    at: i64,
    reliable_at: i64,
    result: String,
}

/// 按 host 聚合宣告健康度（纯函数，便于单测）。
///
/// 暂停/停止的种子不参与聚合：它们不再宣告，tracker 结果是暂停前的残留。
pub fn aggregate_tracker_health(torrents: &[Torrent], now: i64) -> Vec<TrackerHostHealth> {
    let mut by_host: std::collections::HashMap<String, HostAgg> = std::collections::HashMap::new();

    for t in torrents {
        // 暂停/停止的种子不再宣告，tracker 列表里的失败只是暂停前（或 Transmission
        // 停止时 stopped 收尾宣告）的残留结果，不能当成站点正在故障来统计与告警。
        if !tracker::tracker_active(t) {
            continue;
        }

        // 同一个种子可能在同一个 host 上有多个 announce 入口（多 tier / 多域名解析）。
        // 先按「种子 × host」收敛成一条结论，再往全局汇总——否则「一条成功一条失败」
        // 会因为遍历顺序不同被判成 down，同一份数据两次调用给出两种答案。
        let mut per_torrent: std::collections::HashMap<String, HostView> = std::collections::HashMap::new();
        for ts in tracker::used_tracker_stats(t).as_ref() {
            let host = tracker::tracker_host(ts);
            if host.is_empty() {
                continue;
            }
            let v = per_torrent.entry(host).or_insert(HostView {
                at: now,
                ..Default::default()
            });
            let announced = tracker::has_announced(ts);
            if announced {
                v.announced = true;
            }
            let class = tracker::classify_tracker_stat(ts);
            match class {
                "ok" => {
                    if announced {
                        v.any_ok = true;
                    }
                }
                "rejected" => v.rejected = true,
                "torrent" => {
                    v.torrent_level = true;
                    if v.result.is_empty() {
                        v.result = ts.last_announce_result.clone();
                    }
                }
                _ => v.failing = true,
            }
            // 失败时间：优先宣告时间；为 0 时退化到种子活动时间，
            // 保证「已持续多久」不会因为缺时间戳变成 0 分钟。
            if class == "rejected" || class == "tracker" {
                let mut at = ts.last_announce_time;
                if at <= 0 {
                    at = t.activity_date;
                }
                if at > 0 && at < v.at {
                    v.at = at;
                }
                // 只有真实的宣告时间才能作为故障起点；qBittorrent 的 LastAnnounceTime
                // 是活动/添加时间的估算值，拿它计时会刚失败就显示成持续数小时。
                if !ts.last_announce_time_estimated.unwrap_or(false) && ts.last_announce_time > 0 {
                    if v.reliable_at == 0 || ts.last_announce_time < v.reliable_at {
                        v.reliable_at = ts.last_announce_time;
                    }
                }
                if v.result.is_empty() {
                    v.result = ts.last_announce_result.clone();
                }
            }
        }

        for (host, v) in per_torrent {
            let a = by_host.entry(host).or_insert(HostAgg {
                since: now,
                ..Default::default()
            });
            a.count += 1;
            if v.announced {
                a.announced += 1;
            }
            // 该种子在这个 host 上只要有一个入口成功，就不算这个种子的故障。
            if v.any_ok {
                continue;
            }
            match () {
                _ if v.rejected => {
                    a.failing += 1;
                    a.rejected += 1;
                }
                _ if v.failing => a.failing += 1,
                _ if v.torrent_level => a.torrent_level += 1,
                _ => {}
            }
            if v.at > 0 && v.at < a.since {
                a.since = v.at;
            }
            if v.reliable_at > 0 && (a.reliable_since == 0 || v.reliable_at < a.reliable_since) {
                a.reliable_since = v.reliable_at;
            }
            if a.result.is_empty() {
                a.result = v.result;
            }
        }
    }

    let mut out: Vec<TrackerHostHealth> = by_host
        .into_iter()
        .map(|(host, a)| {
            let all_failing = a.announced > 0 && a.failing == a.announced;
            let state = if a.rejected > 0 && a.rejected == a.announced {
                "rejected"
            } else if all_failing && now - a.since >= TRACKER_DOWN_AFTER {
                "down"
            } else if a.failing > 0 || a.torrent_level > 0 {
                "issues"
            } else {
                "ok"
            };
            let since = if a.since > 0 && a.since <= now { a.since } else { 0 };
            let reliable_since = if a.reliable_since > 0 && a.reliable_since <= now {
                a.reliable_since
            } else {
                0
            };
            TrackerHostHealth {
                host,
                torrents: a.count,
                announced: a.announced,
                failing: a.failing,
                rejected: a.rejected,
                torrent_level: a.torrent_level,
                state: state.to_string(),
                since,
                reliable_since,
                result: a.result,
            }
        })
        .collect();

    out.sort_by(|a, b| {
        b.torrents
            .cmp(&a.torrents)
            .then_with(|| a.host.cmp(&b.host))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TrackerStat;

    fn failing_stat(host: &str, at: i64, estimated: bool) -> TrackerStat {
        TrackerStat {
            host: host.into(),
            announce: format!("https://{host}/announce"),
            announce_state: 3,
            last_announce_result: "Timeout".into(),
            last_announce_time: at,
            last_announce_time_estimated: Some(estimated),
            ..Default::default()
        }
    }

    fn failing_torrent(id: i64, status: i64, activity: i64, stat: TrackerStat) -> Torrent {
        Torrent {
            id,
            status,
            activity_date: activity,
            tracker_stats: Some(vec![stat]),
            ..Default::default()
        }
    }

    #[test]
    fn reliable_since_real_timestamp() {
        const NOW: i64 = 1_700_000_000;
        let got = aggregate_tracker_health(
            &[failing_torrent(1, 6, NOW, failing_stat("t.example", NOW - 120, false))],
            NOW,
        );
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].state, "issues");
        assert_eq!(got[0].since, NOW - 120);
        assert_eq!(got[0].reliable_since, NOW - 120);
    }

    #[test]
    fn estimated_timestamp_is_not_reliable_since() {
        const NOW: i64 = 1_700_000_000;
        let got = aggregate_tracker_health(
            &[failing_torrent(1, 6, NOW, failing_stat("t.example", NOW - 7200, true))],
            NOW,
        );
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].since, NOW - 7200);
        assert_eq!(got[0].reliable_since, 0);
    }

    #[test]
    fn skips_paused_torrents() {
        const NOW: i64 = 1_700_000_000;
        let paused = failing_torrent(1, 0, NOW - 3600, failing_stat("t.example", NOW - 3600, false));
        assert!(aggregate_tracker_health(&[paused], NOW).is_empty());

        let running = failing_torrent(2, 6, NOW, failing_stat("t.example", NOW - 3600, false));
        let got = aggregate_tracker_health(
            &[failing_torrent(1, 0, NOW - 3600, failing_stat("t.example", NOW - 3600, false)), running],
            NOW,
        );
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].state, "down");
        assert_eq!(got[0].torrents, 1);
        assert_eq!(got[0].announced, 1);
        assert_eq!(got[0].failing, 1);
    }
}
