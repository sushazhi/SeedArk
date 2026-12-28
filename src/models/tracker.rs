//! Tracker 错误口径与「tracker 不可达」判定（迁移自 Go `internal/models/tracker.go`）。
//!
//! 驱动映射、做种策略保护栏、后台告警与 MCP 诊断共用本模块口径，避免多处实现漂移。

use std::borrow::Cow;

use super::TrackerStat;

/// 种子级 Error 中「tracker 错误」的取值。
/// 与 Transmission RPC 的 error=2（tracker error）保持同一语义；
/// 前端状态筛选、侧栏错误分布与错误通知都按 [`active_error`] 判定。
pub const TRACKER_ERROR_CODE: i64 = 2;

/// 下载器没给出具体 tracker 失败文案时的兜底原文，
/// 与 Transmission 的「无法连接 tracker」一致，前端按该文案做本地化映射。
pub const DEFAULT_TRACKER_ERROR_RESULT: &str = "Could not connect to tracker";

/// 是否 tracker 级错误码：1=tracker 警告，2=tracker 连接失败
/// （Transmission RPC 枚举，qBittorrent 驱动回填也使用 2）。本地硬错误（3，如
/// 文件缺失）不属于此类。
pub fn is_tracker_level_error(code: i64) -> bool {
    code == 1 || code == TRACKER_ERROR_CODE
}

/// 该种子当前是否会发起 tracker 宣告。
///
/// 暂停/停止（`status == 0`）的种子不再宣告，tracker 列表里保留的只是暂停前（含
/// Transmission 停止时的 stopped 收尾宣告）的最后结果，属于陈旧状态，不能计入
/// tracker 健康度、告警通知与 MCP 诊断；与 [`active_error`] 对暂停种子的口径保持一致。
pub fn tracker_active(t: &super::Torrent) -> bool {
    t.status != 0
}

/// 种子当前是否存在需要展示与告警的活动错误。
///
/// 暂停/停止（`status == 0`）的种子不再 announce，tracker 级错误只是暂停前残留的
/// 陈旧状态：继续算错误会让暂停种子永久标红，恢复做种后重新由 tracker 状态推导。
/// 本地硬错误（文件缺失等）暂停后仍是真问题，继续算活动错误。
pub fn active_error(t: &super::Torrent) -> bool {
    if t.error <= 0 {
        return false;
    }
    !(t.status == 0 && is_tracker_level_error(t.error))
}

/// 按统一口径判定种子是否「tracker 不可达」：所有非备用 tracker 都没有成功
/// announce 过，且至少一个尝试过（`lastAnnounceTime > 0`）。
/// 命中时同时返回最近一个失败 tracker 的原始结果文案（缺少文案时用兜底文案）。
///
/// Transmission 只在 tracker 级暴露连接失败（种子级 error 仍为 0），qBittorrent 的
/// tracker 失败状态也只体现在 `/torrents/trackers`；驱动映射与做种策略保护栏共用本函数，
/// 避免多处口径漂移。
pub fn tracker_unreachable(stats: &[TrackerStat]) -> (bool, String) {
    let mut attempted = false;
    let mut latest: i64 = -1;
    let mut result = String::new();
    for ts in stats {
        if ts.is_backup {
            continue;
        }
        // qBittorrent 会在 tracker 列表里附带 ** [DHT] ** 等伪 tracker，不参与判定。
        if ts.announce.starts_with("**") {
            continue;
        }
        if ts.last_announce_succeeded {
            return (false, String::new());
        }
        if ts.last_announce_time > 0 {
            attempted = true;
            if !ts.last_announce_result.is_empty() && ts.last_announce_time > latest {
                latest = ts.last_announce_time;
                result = ts.last_announce_result.clone();
            }
        }
    }
    if !attempted {
        return (false, String::new());
    }
    if result.is_empty() {
        result = DEFAULT_TRACKER_ERROR_RESULT.to_string();
    }
    (true, result)
}

/// 取 tracker 主机名，缺失时从 announce URL 提取。
pub fn tracker_host(ts: &TrackerStat) -> String {
    let h = ts.host.trim();
    if !h.is_empty() {
        return h.to_string();
    }
    let a = ts.announce.trim();
    if a.is_empty() {
        return String::new();
    }
    let after = match a.split_once("://") {
        Some((_, rest)) => rest,
        None => a,
    };
    let host = match after.find(|c| c == '/' || c == ':') {
        Some(i) => &after[..i],
        None => after,
    };
    host.to_string()
}

/// 该 tracker 是否尝试过宣告（qBittorrent 的成功态不给时间戳，只能看状态码）。
pub fn has_announced(ts: &TrackerStat) -> bool {
    ts.announce_state > 0 || ts.last_announce_time > 0
}

/// 「真在用」的 tracker：同种里存在宣告过的，就只看宣告过的；
/// 一个都没有宣告（例如刚添加还没到宣告点）时保留全部，避免把未宣告状态误报成故障。
/// 暂停/停止的种子由调用方先用 [`tracker_active`] 过滤，不进入聚合。
pub fn used_tracker_stats(t: &super::Torrent) -> Cow<'_, [TrackerStat]> {
    let Some(stats) = &t.tracker_stats else {
        return Cow::Borrowed(&[]);
    };
    if stats.is_empty() {
        return Cow::Borrowed(stats.as_slice());
    }
    let announced: Vec<TrackerStat> = stats.iter().filter(|ts| has_announced(ts)).cloned().collect();
    if announced.is_empty() {
        Cow::Borrowed(stats.as_slice())
    } else {
        Cow::Owned(announced)
    }
}

/// 把一次 tracker 宣告结果归为 `ok` / `tracker` / `rejected` / `torrent`。
pub fn classify_tracker_stat(ts: &TrackerStat) -> &'static str {
    if !has_announced(ts) || ts.last_announce_succeeded {
        return "ok";
    }
    let r = ts.last_announce_result.to_lowercase();
    const REJECTED: [&str; 6] = [
        "whitelist",
        "banned",
        "not allowed",
        "unsupported",
        "user agent",
        "user-agent",
    ];
    const TORRENT: [&str; 5] = [
        "unregistered",
        "not registered",
        "not found",
        "not exist",
        "unknown torrent",
    ];
    if REJECTED.iter().any(|k| r.contains(k)) {
        return "rejected";
    }
    if TORRENT.iter().any(|k| r.contains(k)) || r.contains("torrent not") {
        return "torrent";
    }
    "tracker"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TrackerStat;

    #[test]
    fn tracker_level_error_codes() {
        assert!(is_tracker_level_error(1));
        assert!(is_tracker_level_error(2));
        assert!(!is_tracker_level_error(3));
        assert!(!is_tracker_level_error(0));
    }

    #[test]
    fn active_error_skips_paused_tracker_error() {
        let mut t = super::super::Torrent::default();
        t.status = 0;
        t.error = 2;
        assert!(!active_error(&t));
        t.status = 6;
        assert!(active_error(&t));
        // 本地硬错误暂停后仍是活动错误
        t.status = 0;
        t.error = 3;
        assert!(active_error(&t));
    }

    #[test]
    fn unreachable_skips_backup_and_dht() {
        let stats = vec![
            TrackerStat {
                host: "dht.example".into(),
                announce: "** [DHT] **".into(),
                last_announce_time: 100,
                ..Default::default()
            },
            TrackerStat {
                host: "site.example".into(),
                announce: "https://site.example/announce".into(),
                last_announce_time: 100,
                last_announce_result: "Timeout".into(),
                ..Default::default()
            },
        ];
        let (unreachable, result) = tracker_unreachable(&stats);
        assert!(unreachable);
        assert_eq!(result, "Timeout");
    }
}
