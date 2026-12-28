//! Tracker 故障按主机聚合告警（迁移自 Go `internal/api/tracker_alerts.go`）。
//!
//! 整站不可达（持续 ≥10 分钟）与「被站点拒绝」各发一条通知；同一场故障只发一条，
//! 恢复后再次故障才会重新提醒。逐种子的 tracker 级错误不再走 `torrent.error`，
//! 避免一个站挂掉时按种子数量刷屏。

use std::collections::HashMap;

use crate::models;
use crate::notify::{self, Notification};

/// 与前端 `useTrackerHealth` 的失败记忆陈旧阈值一致（90 秒）：
/// 轮询中断期间 tracker 可能已恢复并再次失败，超过该时长未确认的旧记忆不能沿用。
const TRACKER_ALERT_STALE_S: i64 = 90;

/// 一个 tracker 主机当前这场连续故障的状态。
pub(crate) struct TrackerAlertEpisode {
    /// 本轮连续故障起点（epoch 秒）。
    since: i64,
    /// 最近一次确认该主机仍故障的观察时刻。
    seen_at: i64,
    /// 本轮故障是否已发过通知。
    notified: bool,
}

impl TrackerAlertEpisode {
    fn new(since: i64) -> Self {
        Self {
            since,
            seen_at: 0,
            notified: false,
        }
    }
}

impl super::websocket::Hub {
    /// 按主机聚合 tracker 健康度，对「整站不可达（持续 ≥10 分钟）」与「被站点拒绝」
    /// 各发一条通知。
    pub(super) fn detect_tracker_alerts(&self, torrents: &[models::Torrent], now: i64) {
        let Some(notify) = self.notify.read().clone() else { return };
        if torrents.is_empty() {
            return;
        }
        let health = models::tracker_health::aggregate_tracker_health(torrents, now);
        let pending = detect_alerts(&mut self.tracker_alerts.lock(), &health, now);
        for n in pending {
            notify.add(n);
        }
    }
}

/// 纯函数：在内存中的故障 episode 表上推进一轮检测，返回本轮需要发出的通知。
fn detect_alerts(
    episodes: &mut HashMap<String, TrackerAlertEpisode>,
    health: &[models::tracker_health::TrackerHostHealth],
    now: i64,
) -> Vec<Notification> {
    let mut pending: Vec<Notification> = Vec::new();
    let mut active: HashMap<String, ()> = HashMap::new();
    for hh in health {
        // 从没宣告过的备用域/暂停种子不计故障（聚合口径里归为 ok）。
        if hh.announced == 0 {
            continue;
        }
        let rejected = hh.rejected > 0 && hh.rejected == hh.announced;
        let all_failing = hh.failing == hh.announced;
        if !all_failing && !rejected {
            continue;
        }
        active.insert(hh.host.clone(), ());
        // 故障起点：可信宣告时间与记忆中首次观察时刻取更早者。
        // qBittorrent 不返回真实宣告时间（`reliable_since=0`），只能从首次观察起计时，
        // 与前端横幅口径一致，不会按旧活动时间把刚发生的失败判成持续数小时。
        let mut candidate = now;
        if hh.reliable_since > 0 && hh.reliable_since <= now {
            candidate = hh.reliable_since;
        }
        let episode = episodes.entry(hh.host.clone()).or_insert_with(|| {
            let mut ep = TrackerAlertEpisode::new(candidate);
            ep.seen_at = now;
            ep
        });
        if now - episode.seen_at > TRACKER_ALERT_STALE_S {
            *episode = TrackerAlertEpisode::new(candidate);
        } else if candidate < episode.since {
            episode.since = candidate;
        }
        episode.seen_at = now;
        if episode.notified {
            continue;
        }
        let state: &str = if rejected {
            "rejected"
        } else if all_failing && now - episode.since >= models::tracker_health::TRACKER_DOWN_AFTER {
            "down"
        } else {
            ""
        };
        if state.is_empty() {
            continue;
        }
        episode.notified = true;
        pending.push(tracker_alert_notification(hh, state, now - episode.since));
    }
    // 已恢复或不再有种子使用的主机清掉记录，下一场故障重新提醒。
    episodes.retain(|host, _| active.contains_key(host));
    pending
}

/// 构造一条按主机聚合的 tracker 故障通知。
fn tracker_alert_notification(
    hh: &models::tracker_health::TrackerHostHealth,
    state: &str,
    elapsed: i64,
) -> Notification {
    let count = hh.torrents.to_string();
    if state == "rejected" {
        let mut result = hh.result.clone();
        if result.is_empty() {
            result = "Tracker rejected this client".to_string();
        }
        let mut n = Notification::new();
        n.level = notify::LEVEL_WARNING.to_string();
        n.category = notify::CATEGORY_TORRENT.to_string();
        n.event = Some("tracker.rejected".into());
        n.title = "Tracker 拒绝本客户端".into();
        n.message = format!("「{}」拒绝本客户端：{}（影响 {} 个种子）", hh.host, result, count);
        n.params = Some(HashMap::from([
            ("host".into(), hh.host.clone()),
            ("count".into(), count),
            ("result".into(), result),
        ]));
        return n;
    }
    let mut minutes = elapsed / 60;
    if minutes < 1 {
        minutes = 1;
    }
    let mins = minutes.to_string();
    let mut n = Notification::new();
    n.level = notify::LEVEL_WARNING.to_string();
    n.category = notify::CATEGORY_TORRENT.to_string();
    n.event = Some("tracker.down".into());
    n.title = "Tracker 无法连接".into();
    n.message = format!(
        "「{}」已持续 {} 分钟无法连接，影响 {} 个种子",
        hh.host, mins, count
    );
    n.params = Some(HashMap::from([
        ("host".into(), hh.host.clone()),
        ("count".into(), count),
        ("minutes".into(), mins),
    ]));
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Torrent;

    fn stat(host: &str, ok: bool, result: &str, at: i64, estimated: bool) -> models::TrackerStat {
        models::TrackerStat {
            host: host.into(),
            announce: format!("https://{host}/announce"),
            announce_state: if ok { 2 } else { 3 },
            last_announce_succeeded: ok,
            last_announce_result: result.into(),
            last_announce_time: at,
            last_announce_time_estimated: Some(estimated),
            ..Default::default()
        }
    }

    fn torrent(id: i64, status: i64, activity: i64, stats: Vec<models::TrackerStat>) -> Torrent {
        Torrent {
            id,
            status,
            activity_date: activity,
            tracker_stats: Some(stats),
            ..Default::default()
        }
    }

    fn health_of(torrents: &[Torrent], now: i64) -> Vec<models::tracker_health::TrackerHostHealth> {
        models::tracker_health::aggregate_tracker_health(torrents, now)
    }

    #[test]
    fn rejected_notifies_immediately_and_once() {
        const NOW: i64 = 1_700_000_000;
        let torrents = vec![
            torrent(1, 6, NOW, vec![stat("pta.example", false, "Your client is banned", NOW, false)]),
            torrent(2, 6, NOW, vec![stat("pta.example", false, "Your client is banned", NOW, false)]),
        ];
        let mut episodes = HashMap::new();
        let first = detect_alerts(&mut episodes, &health_of(&torrents, NOW), NOW);
        assert_eq!(first.len(), 1);
        let n = &first[0];
        assert_eq!(n.event.as_deref(), Some("tracker.rejected"));
        assert_eq!(n.params.as_ref().expect("params")["count"], "2");
        assert_eq!(n.params.as_ref().expect("params")["result"], "Your client is banned");

        // 同一场故障持续期间不重复通知。
        let again = detect_alerts(&mut episodes, &health_of(&torrents, NOW), NOW + 30);
        assert!(again.is_empty());
    }

    #[test]
    fn down_waits_ten_minutes() {
        const NOW: i64 = 1_700_000_000;
        let torrents = vec![
            torrent(1, 6, NOW, vec![stat("site.example", false, "Could not connect to tracker", NOW - 60, false)]),
            torrent(2, 6, NOW, vec![stat("site.example", false, "Timeout", NOW - 30, false)]),
        ];
        let mut episodes = HashMap::new();
        assert!(detect_alerts(&mut episodes, &health_of(&torrents, NOW), NOW).is_empty());
        assert!(detect_alerts(&mut episodes, &health_of(&torrents, NOW + 539), NOW + 539).is_empty());
        let down = detect_alerts(&mut episodes, &health_of(&torrents, NOW + 540), NOW + 540);
        assert_eq!(down.len(), 1);
        assert_eq!(down[0].event.as_deref(), Some("tracker.down"));
        assert_eq!(down[0].params.as_ref().expect("params")["minutes"], "10");
    }

    #[test]
    fn paused_torrents_are_skipped() {
        const NOW: i64 = 1_700_000_000;
        let torrents = vec![
            torrent(1, 0, NOW - 3600, vec![stat("paused.example", false, "Timeout", NOW - 3600, false)]),
        ];
        let mut episodes = HashMap::new();
        assert!(detect_alerts(&mut episodes, &health_of(&torrents, NOW), NOW).is_empty());
    }
}
