//! 种子映射：qBittorrent 记录 → 面板通用 [`models::Torrent`]，状态 / 优先级 / 站点名换算。

use base64::engine::general_purpose::STANDARD;
use base64::Engine;

use super::types::{TorrentFile, TorrentInfo, TorrentPeer, TorrentProperties, TorrentTracker};
use super::Client;
use crate::models::{self, tracker, FileInfo, FileStat, Peer, Tracker, TrackerStat};

// Transmission 状态码（前端 STATUS_META 的唯一来源，qBittorrent 状态映射到此）。
const TR_STATUS_STOPPED: i64 = 0;
const TR_STATUS_QUEUED_CHK: i64 = 1;
const TR_STATUS_CHECKING: i64 = 2;
const TR_STATUS_QUEUED_DL: i64 = 3;
const TR_STATUS_DOWNLOAD: i64 = 4;
const TR_STATUS_QUEUED_SEED: i64 = 5;
const TR_STATUS_SEEDING: i64 = 6;

/// qBittorrent 能力自述。
pub(crate) fn capabilities() -> models::Capabilities {
    models::Capabilities {
        bandwidth_groups: false,
        blocklist: false,
        free_space: true,
        port_test: false,
        sequential_download: true,
        queue_move: true,
        rename_file: true,
        system_command: true,
        alt_speed_schedule: true,
        tracker_replace: true,
        piece_bitmap: true,
        incomplete_dir: true,
        script_hooks: false,
        global_seed_ratio: true,
        queue_stalled: false,
        peer_limit: false,
        per_torrent_limits: false,
        honors_session_limits: false,
        file_handling: false,
        utp_toggle: false,
        add_sequential: true,
        add_first_last_piece: true,
        add_skip_hash_check: true,
        add_content_layout: true,
        add_speed_limit: true,
        add_category: true,
        add_rename: true,
        add_auto_tmm: true,
        add_download_path: true,
        add_stop_condition: true,
        add_queue_top: true,
        add_forced: true,
        add_share_limits: true,
        add_verify_after_add: false,
    }
}

impl Client {
    /// 列表映射：先建立 ID 映射，保证下面的 `map_torrent` 直接使用预解析的 ID。
    pub(crate) fn map_torrents(&self, list: &[TorrentInfo]) -> Vec<models::Torrent> {
        // 一次遍历预登记并拿到 hash→ID，避免映射阶段每条再查一次 ID 表；
        // 同时省去原先 clone 出一份 hash Vec 的临时分配。
        let ids: Vec<i64> = list.iter().map(|t| self.id_for(&t.hash)).collect();
        list.iter()
            .zip(ids.into_iter())
            .map(|(t, id)| self.map_torrent(t, id))
            .collect()
    }

    /// 单条映射。站点名、块位图等需要额外请求的重字段不在这里填充（由详情接口补齐）。
    pub(crate) fn map_torrent(&self, t: &TorrentInfo, id: i64) -> models::Torrent {
        if !t.hash.is_empty() {
            self.remember_category(&t.hash, &t.category);
        }
        let (status, err_code, err_text) = map_state(&t.state);
        let mut labels = split_tags(&t.tags);
        if !t.category.is_empty() {
            labels.push(t.category.clone());
        }
        let mut eta = t.eta;
        if eta >= 8_640_000 {
            // qBittorrent 用 8640000 表示「未知」。
            eta = -1;
        }

        let mut out = models::Torrent {
            id,
            name: t.name.clone(),
            hash_string: t.hash.clone(),
            creator: t.created_by.clone(),
            total_size: t.total_size,
            size_when_done: t.size,
            percent_done: t.progress,
            status,
            rate_download: t.dl_speed,
            rate_upload: t.up_speed,
            eta,
            uploaded_ever: t.uploaded,
            downloaded_ever: t.downloaded,
            upload_ratio: t.ratio,
            seconds_seeding: t.seeding_time,
            error: err_code,
            error_string: err_text,
            labels: models::normalize_labels(&labels).unwrap_or_default(),
            queue_position: t.priority,
            peers_connected: sum_non_negative(t.num_seeds) + sum_non_negative(t.num_leechs),
            peers_sending_to_us: sum_non_negative(t.num_seeds),
            peers_getting_from_us: sum_non_negative(t.num_leechs),
            download_dir: t.save_path.clone(),
            added_date: t.added_on,
            content_path: (!t.content_path.is_empty()).then(|| t.content_path.clone()),
            done_date: t.completion_on,
            activity_date: t.last_activity,
            is_finished: t.progress >= 1.0,
            is_stalled: t.state.contains("stalled"),
            is_private: t.private,
            left_until_done: t.amount_left,
            comment: t.comment.clone(),
            have_valid: t.completed,
            download_limited: t.dl_limit > 0,
            download_limit: t.dl_limit / 1024,
            upload_limited: t.up_limit > 0,
            upload_limit: t.up_limit / 1024,
            seed_ratio_limit: t.max_ratio,
            seed_idle_limit: t.max_inactive_seeding_time,
            sequential_download: Some(t.sequential_download),
            // qBittorrent 的单种限速是绝对值，不存在「跟随全局」开关，按 false 上报。
            honors_session_limits: false,
            ..Default::default()
        };

        // 分享率模式回读：>= 0 单种覆盖（1）；-1 不限（2）；-2 跟随全局（0）。
        out.seed_ratio_mode = match t.ratio_limit {
            r if r >= 0.0 => 1,
            -1.0 => 2,
            _ => 0,
        };
        // 空闲做种模式同口径回读。
        out.seed_idle_mode = match t.inactive_seeding_time_limit {
            v if v >= 0 => 1,
            -1 => 2,
            _ => 0,
        };

        if !t.tracker.is_empty() {
            out.tracker_stats = Some(vec![TrackerStat {
                id: 0,
                host: host_of(&t.tracker),
                announce: t.tracker.clone(),
                tier: 0,
                seeder_count: sum_non_negative(t.num_complete),
                leecher_count: sum_non_negative(t.num_incomplete),
                ..Default::default()
            }]);
        }
        if out.magnet_link.is_empty() {
            out.magnet_link = magnet_from_hash(&t.hash, &t.infohash_v1, &t.infohash_v2);
        }
        out
    }
}

/// 合并 `/torrents/properties` 的详情字段。
pub(crate) fn apply_properties(t: &mut models::Torrent, p: &TorrentProperties) {
        if p.piece_size > 0 {
            t.piece_size = Some(p.piece_size);
        }
        if p.pieces_num > 0 {
            t.piece_count = Some(p.pieces_num);
        }
        if !p.comment.is_empty() {
            t.comment = p.comment.clone();
        }
        if !p.save_path.is_empty() {
            t.download_dir = p.save_path.clone();
        }
        if !p.created_by.is_empty() {
            t.creator = p.created_by.clone();
        }
        if p.nb_connections_limit > 0 {
            t.peer_limit = p.nb_connections_limit;
        }
        if p.is_private {
            t.is_private = true;
        }
        if p.up_limit > 0 {
            t.upload_limited = true;
            t.upload_limit = p.up_limit / 1024;
        }
        if p.dl_limit > 0 {
            t.download_limited = true;
            t.download_limit = p.dl_limit / 1024;
        }
    }

    /// 合并文件列表与文件统计。
    pub(crate) fn apply_files(t: &mut models::Torrent, files: &[TorrentFile]) {
        t.file_count = i64::try_from(files.len()).unwrap_or(0);
        let mut file_infos = Vec::with_capacity(files.len());
        let mut file_stats = Vec::with_capacity(files.len());
        for f in files {
            let done = (f.size as f64 * f.progress) as i64;
            file_infos.push(FileInfo {
                bytes_completed: done,
                length: f.size,
                name: f.name.clone(),
            });
            file_stats.push(FileStat {
                bytes_completed: done,
                wanted: f.priority != 0,
                priority: map_file_priority(f.priority),
            });
        }
        t.files = Some(file_infos);
        t.file_stats = Some(file_stats);
    }

    /// 合并 Tracker 列表与状态。
    pub(crate) fn apply_trackers(t: &mut models::Torrent, list: &[TorrentTracker]) {
        let mut trackers = Vec::with_capacity(list.len());
        let mut stats = Vec::with_capacity(list.len());
        for (i, tr) in list.iter().enumerate() {
            if tr.url.is_empty() {
                continue;
            }
            trackers.push(Tracker {
                announce: tr.url.clone(),
                id: i as i64,
                scrape: String::new(),
                site_name: site_name(&tr.url),
                tier: tr.tier,
            });
            let ok = tr.status == 2 || tr.status == 3;
            // 已联系过但当前未成功的状态码反推「尝试过」：3/4/5/6 表示尝试过且未成功。
            // 时间戳取该种子的最近活动时间，保证详情面板渲染出来是合理日期而非 1970；
            // 该时间不是真实 announce 时间，标记 estimated 供前端计时忽略。
            let attempted = if !ok && tr.status >= 3 {
                if t.activity_date > 0 {
                    t.activity_date
                } else {
                    t.added_date
                }
            } else {
                0
            };
            let estimated = attempted > 0;
            stats.push(TrackerStat {
                id: i as i64,
                host: host_of(&tr.url),
                announce: tr.url.clone(),
                announce_state: tr.status,
                tier: tr.tier,
                last_announce_result: tr.msg.clone(),
                last_announce_succeeded: ok,
                last_announce_time: attempted,
                last_announce_time_estimated: Some(estimated),
                seeder_count: tr.num_seeds,
                leecher_count: tr.num_leechers,
                download_count: tr.num_downloaded,
                ..Default::default()
            });
        }
        t.trackers = Some(trackers);
        t.tracker_stats = Some(stats);

        // qBittorrent 的 tracker 连接失败（status 4/5/6）同样只体现在 tracker 级；
        // 种子级尚未报错时按统一口径回填，和 Transmission 共用同一套错误口径。
        // 暂停/停止的种子不再 announce，tracker 失败停留在暂停前的状态，不回填错误
        // （本地硬错误由 mapState 给出 Error=3，不受影响）；恢复后重新推导。
        if t.status != TR_STATUS_STOPPED && t.error == 0 {
            let stats = t.tracker_stats.as_deref().unwrap_or_default();
            let (unreachable, err_text) = tracker::tracker_unreachable(stats);
            if unreachable {
                t.error = tracker::TRACKER_ERROR_CODE;
                if t.error_string.is_empty() {
                    t.error_string = err_text;
                }
            }
        }
    }

    /// 合并 Peer 信息。
    pub(crate) fn apply_peers(t: &mut models::Torrent, peers: &std::collections::HashMap<String, TorrentPeer>) {
        let mut out = Vec::with_capacity(peers.len());
        for p in peers.values() {
            // flags 与 flags_desc 拼接后小写；desc 为空时省去一次字符串拼接分配。
            let combined: String = if p.flags_desc.is_empty() {
                p.flags.clone()
            } else {
                format!("{}{}", p.flags, p.flags_desc)
            };
            let flags = combined.to_lowercase();
            out.push(Peer {
                address: p.ip.clone(),
                client_name: p.client.clone(),
                flag_str: p.flags.clone(),
                progress: p.progress,
                rate_to_client: p.dl_speed,
                rate_to_peer: p.up_speed,
                is_downloading_from: p.dl_speed > 0,
                is_uploading_to: p.up_speed > 0,
                is_encrypted: flags.contains('e') || p.connection.contains("encrypted"),
                is_incoming: flags.contains('i'),
                is_utp: p.connection.contains("utp"),
                port: p.port,
            });
        }
        t.peers = Some(out);
}

/// qBittorrent 文件优先级 → Transmission 优先级（-1 低 / 0 普通 / 1 高）。
fn map_file_priority(p: i64) -> i64 {
    match p {
        0 => 0, // 不下载（Transmission 用 fileStats.wanted=false 表达）
        2 => -1, // 低
        6 | 7 => 1, // 高 / 最高
        _ => 0,
    }
}

/// 把 pieceStates（0 未下载 / 1 下载中 / 2 已下载）编码为 base64 位图（高位在前，1 = 已下载）。
pub(crate) fn encode_pieces(states: &[i64]) -> String {
    if states.is_empty() {
        return String::new();
    }
    let mut buf = vec![0u8; (states.len() + 7) / 8];
    for (i, s) in states.iter().enumerate() {
        if *s == 2 {
            buf[i / 8] |= 1 << (7 - (i % 8));
        }
    }
    STANDARD.encode(buf)
}

/// qBittorrent 状态 → Transmission 状态码 + 错误标记。
fn map_state(state: &str) -> (i64, i64, String) {
    match state {
        "downloading" | "forcedDL" | "metaDL" | "stalledDL" | "allocating" => {
            (TR_STATUS_DOWNLOAD, 0, String::new())
        }
        "uploading" | "forcedUP" | "stalledUP" => (TR_STATUS_SEEDING, 0, String::new()),
        "queuedDL" => (TR_STATUS_QUEUED_DL, 0, String::new()),
        "checkingDL" => (TR_STATUS_CHECKING, 0, String::new()),
        "queuedUP" => (TR_STATUS_QUEUED_SEED, 0, String::new()),
        "checkingUP" | "checkingResumeData" => (TR_STATUS_CHECKING, 0, String::new()),
        "pausedDL" | "pausedUP" | "stoppedDL" | "stoppedUP" => {
            (TR_STATUS_STOPPED, 0, String::new())
        }
        "moving" => (TR_STATUS_QUEUED_CHK, 0, String::new()),
        "error" => (TR_STATUS_STOPPED, 3, "qBittorrent 报告该任务出错".to_string()),
        "missingFiles" => (TR_STATUS_STOPPED, 3, "本地文件缺失".to_string()),
        _ => (TR_STATUS_STOPPED, 0, String::new()),
    }
}

/// Tracker URL 列表 → 站点名（去协议、去端口、去路径，去重保序）。
pub(crate) fn site_names(urls: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for u in urls {
        let name = site_name(u);
        if name.is_empty() || !seen.insert(name.clone()) {
            continue;
        }
        out.push(name);
    }
    out
}

/// 单个 Tracker URL → 站点名。
pub(crate) fn site_name(raw: &str) -> String {
    let host = host_of(raw);
    if host.is_empty() {
        return String::new();
    }
    host.strip_prefix("www.").unwrap_or(&host).to_string()
}

/// 取 URL 的主机名（失败时返回原串）。
pub(crate) fn host_of(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    if raw.contains("://") {
        match url::Url::parse(raw) {
            Ok(u) => u.host_str().unwrap_or_default().to_string(),
            Err(_) => String::new(),
        }
    } else {
        let fallback = format!("http://{raw}");
        match url::Url::parse(&fallback) {
            Ok(u) => u.host_str().unwrap_or_default().to_string(),
            Err(_) => String::new(),
        }
    }
}

/// qBittorrent 用 -1 表示「未知」，求和前必须过滤。
pub(crate) fn sum_non_negative(v: i64) -> i64 {
    if v < 0 {
        0
    } else {
        v
    }
}

/// 构造磁力链接（优先 v1 infohash；混合种子的 btih 必须是 v1）。
pub(crate) fn magnet_from_hash(hash: &str, v1: &str, _v2: &str) -> String {
    let mut h = v1.trim().to_lowercase();
    if h.is_empty() {
        h = hash.trim().to_lowercase();
    }
    if h.is_empty() || (h.len() != 40 && h.len() != 64) {
        return String::new();
    }
    format!("magnet:?xt=urn:btih:{h}")
}

// ---------------------------------------------------------------------------
// 通用小工具
// ---------------------------------------------------------------------------

pub(crate) fn bool_str(b: bool) -> &'static str {
    if b {
        "true"
    } else {
        "false"
    }
}

/// 逗号分隔标签 → 去空白切片。
pub(crate) fn split_tags(s: &str) -> Vec<String> {
    s.split(',')
        .map(|p| p.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

pub(crate) fn contains(list: &[String], s: &str) -> bool {
    list.iter().any(|v| v == s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qbittorrent::types::TorrentTracker;

    #[test]
    fn file_priority_readback() {
        let cases: [(i64, i64); 6] = [(0, 0), (2, -1), (6, 1), (7, 1), (1, 0), (9, 0)];
        for (raw, want) in cases {
            assert_eq!(map_file_priority(raw), want, "priority {raw}");
        }
    }

    fn stat(succeeded: bool, time: i64, result: &str, announce: &str, is_backup: bool) -> TrackerStat {
        TrackerStat {
            announce: announce.to_string(),
            last_announce_succeeded: succeeded,
            last_announce_time: time,
            last_announce_result: result.to_string(),
            is_backup,
            ..Default::default()
        }
    }

    #[test]
    fn unreachable_all_failed() {
        let stats = vec![stat(false, 1700000100, "Could not connect to tracker", "https://a/announce", false)];
        assert_eq!(
            tracker::tracker_unreachable(&stats),
            (true, "Could not connect to tracker".to_string())
        );
    }

    #[test]
    fn reachable_on_success() {
        let stats = vec![stat(true, 1700000100, "Success", "https://a/announce", false)];
        assert!(!tracker::tracker_unreachable(&stats).0);
    }

    #[test]
    fn pseudo_tracker_and_backup_are_ignored() {
        let stats = vec![
            stat(false, 1700000100, "x", "** [DHT] **", false),
            stat(false, 1700000100, "x", "https://b/announce", true),
        ];
        assert!(!tracker::tracker_unreachable(&stats).0);
    }

    #[test]
    fn never_attempted_not_unreachable() {
        let stats = vec![stat(false, 0, "", "https://a/announce", false)];
        assert!(!tracker::tracker_unreachable(&stats).0);
    }

    #[test]
    fn unreachable_without_result_uses_default() {
        let stats = vec![stat(false, 1700000100, "", "https://a/announce", false)];
        assert_eq!(
            tracker::tracker_unreachable(&stats).1,
            tracker::DEFAULT_TRACKER_ERROR_RESULT
        );
    }

    fn failed_list(msg: &str) -> Vec<TorrentTracker> {
        vec![TorrentTracker {
            url: "https://t.example/a".to_string(),
            status: 5,
            msg: msg.to_string(),
            ..Default::default()
        }]
    }

    #[test]
    fn apply_trackers_paused_does_not_backfill() {
        let mut t = crate::models::Torrent {
            status: TR_STATUS_STOPPED,
            activity_date: 1700000000,
            added_date: 1699999900,
            ..Default::default()
        };
        apply_trackers(&mut t, &failed_list("Could not connect to tracker"));
        assert_eq!(t.error, 0);
        assert_eq!(t.error_string, "");
    }

    #[test]
    fn apply_trackers_active_backfills_tracker_error() {
        let mut t = crate::models::Torrent {
            status: TR_STATUS_SEEDING,
            activity_date: 1700000000,
            added_date: 1699999900,
            ..Default::default()
        };
        apply_trackers(&mut t, &failed_list("Could not connect to tracker"));
        assert_eq!(t.error, tracker::TRACKER_ERROR_CODE);
        assert_eq!(t.error_string, "Could not connect to tracker");
    }
}
