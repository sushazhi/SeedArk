//! Transmission wire JSON → [`models`] 映射（迁移自 Go `internal/rpc/mapper.go`）。

use serde_json::Value;

use crate::models::{self, tracker};

fn pick<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    for k in keys {
        if let Some(x) = v.get(*k) {
            return Some(x);
        }
    }
    None
}

fn strf(v: &Value, keys: &[&str]) -> String {
    pick(v, keys)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

fn i64f(v: &Value, keys: &[&str]) -> i64 {
    match pick(v, keys) {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::Bool(b)) => *b as i64,
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn f64f(v: &Value, keys: &[&str]) -> f64 {
    match pick(v, keys) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn boolf(v: &Value, keys: &[&str]) -> bool {
    pick(v, keys).and_then(|x| x.as_bool()).unwrap_or(false)
}

fn unix_sec(v: &Value, keys: &[&str]) -> i64 {
    i64f(v, keys)
}

/// 种子体积（字节）。
/// 注意：Go 侧 hekmon 库经 `cunits.ImportInByte` 把字节 ×8 存为 Bits，mapper 再 /8，净效果是原样字节；
/// Rust 直接解析 wire JSON（字节），因此不做换算。
fn wire_bytes(v: &Value, keys: &[&str]) -> i64 {
    i64f(v, keys)
}

fn content_path(download_dir: &str, name: &str) -> String {
    let dir = download_dir.trim();
    let name = name.trim();
    if dir.is_empty() || name.is_empty() {
        return String::new();
    }
    format!("{}/{}", dir.trim_end_matches('/'), name)
}

/// 把单个种子的 wire JSON 映射为模型。`detail` 控制是否填充文件/peer 等详情字段。
pub fn map_torrent(t: &Value, detail: bool) -> models::Torrent {
    let download_dir = strf(t, &["downloadDir", "download-dir"]);
    let name = strf(t, &["name"]);
    let labels_raw: Vec<String> = match t.get("labels") {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|x| x.as_str().map(String::from))
            .collect(),
        _ => Vec::new(),
    };
    let labels = models::normalize_labels(&labels_raw).unwrap_or_default();

    // 顺序下载 / 带宽组：口径与原 `apply_raw_torrent` 一致——
    // `group` 非空字符串 → `Some(vec![group])`；空字符串 → `Some(Vec::new())`；
    // 缺失或类型不符 → `None`；`sequential_download` 非布尔 → `None`。
    let sequential_download = t.get("sequential_download").and_then(|x| x.as_bool());
    let groups = match t.get("group").and_then(|x| x.as_str()) {
        Some(group) if !group.is_empty() => Some(vec![group.to_string()]),
        Some(_) => Some(Vec::new()),
        None => None,
    };

    let mut out = models::Torrent {
        id: i64f(t, &["id"]),
        name: name.clone(),
        hash_string: strf(t, &["hashString"]),
        creator: strf(t, &["creator"]),
        total_size: wire_bytes(t, &["totalSize", "total-size"]),
        size_when_done: wire_bytes(t, &["sizeWhenDone", "size-when-done"]),
        percent_done: f64f(t, &["percentDone", "percentComplete"]),
        status: i64f(t, &["status"]),
        rate_download: i64f(t, &["rateDownload", "rate-download"]),
        rate_upload: i64f(t, &["rateUpload", "rate-upload"]),
        eta: i64f(t, &["eta"]),
        uploaded_ever: i64f(t, &["uploadedEver", "uploaded-ever"]),
        downloaded_ever: i64f(t, &["downloadedEver", "downloaded-ever"]),
        upload_ratio: f64f(t, &["uploadRatio"]),
        seconds_seeding: i64f(t, &["secondsSeeding", "seconds-seeding"]),
        error: i64f(t, &["error"]),
        error_string: strf(t, &["errorString", "error-string"]),
        labels,
        queue_position: i64f(t, &["queuePosition", "queue-position"]),
        peers_connected: i64f(t, &["peersConnected", "peers-connected"]),
        peers_sending_to_us: i64f(t, &["peersSendingToUs", "peers-sending-to-us"]),
        peers_getting_from_us: i64f(t, &["peersGettingFromUs", "peers-getting-from-us"]),
        download_dir: download_dir.clone(),
        added_date: unix_sec(t, &["addedDate", "added-date"]),
        date_created: unix_sec(t, &["dateCreated", "date-created"]),
        content_path: Some(content_path(&download_dir, &name)),
        done_date: unix_sec(t, &["doneDate", "done-date"]),
        activity_date: unix_sec(t, &["activityDate", "activity-date"]),
        is_finished: boolf(t, &["isFinished", "is-finished"]),
        is_stalled: boolf(t, &["isStalled", "is-stalled"]),
        is_private: boolf(t, &["isPrivate", "is-private"]),
        magnet_link: strf(t, &["magnetLink", "magnet-link"]),
        file_count: i64f(t, &["file-count", "fileCount"]),
        have_valid: i64f(t, &["haveValid", "have-valid"]),
        have_unchecked: i64f(t, &["haveUnchecked", "have-unchecked"]),
        left_until_done: i64f(t, &["leftUntilDone", "left-until-done"]),
        comment: strf(t, &["comment"]),
        peer_limit: i64f(t, &["peer-limit", "peerLimit"]),
        seed_idle_limit: i64f(t, &["seedIdleLimit", "seed-idle-limit"]),
        seed_idle_mode: i64f(t, &["seedIdleMode", "seed-idle-mode"]),
        seed_ratio_limit: f64f(t, &["seedRatioLimit"]),
        seed_ratio_mode: i64f(t, &["seedRatioMode"]),
        bandwidth_priority: i64f(t, &["bandwidthPriority", "bandwidth-priority"]),
        download_limited: boolf(t, &["downloadLimited", "download-limited"]),
        download_limit: i64f(t, &["downloadLimit", "download-limit"]),
        upload_limited: boolf(t, &["uploadLimited", "upload-limited"]),
        upload_limit: i64f(t, &["uploadLimit", "upload-limit"]),
        honors_session_limits: boolf(t, &["honorsSessionLimits"]),
        groups,
        server_key: String::new(),
        server_index: None,
        server_name: None,
        kind: None,
        tracker_stats: Some(map_tracker_stats(t)),
        files: None,
        file_stats: None,
        trackers: None,
        peers: None,
        sequential_download,
        pieces: None,
        piece_count: None,
        piece_size: None,
    };

    if detail {
        if let Some(arr) = t.get("files").and_then(|x| x.as_array()) {
            out.files = Some(
                arr.iter()
                    .map(|f| models::FileInfo {
                        bytes_completed: i64f(f, &["bytesCompleted", "bytes-completed"]),
                        length: i64f(f, &["length"]),
                        name: strf(f, &["name"]),
                    })
                    .collect(),
            );
        }
        if let Some(arr) = t.get("fileStats").and_then(|x| x.as_array()) {
            out.file_stats = Some(
                arr.iter()
                    .map(|f| models::FileStat {
                        bytes_completed: i64f(f, &["bytesCompleted", "bytes-completed"]),
                        wanted: boolf(f, &["wanted"]),
                        priority: i64f(f, &["priority"]),
                    })
                    .collect(),
            );
        }
        if let Some(arr) = t.get("trackers").and_then(|x| x.as_array()) {
            out.trackers = Some(
                arr.iter()
                    .map(|x| models::Tracker {
                        announce: strf(x, &["announce"]),
                        id: i64f(x, &["id"]),
                        scrape: strf(x, &["scrape"]),
                        site_name: strf(x, &["sitename", "siteName"]),
                        tier: i64f(x, &["tier"]),
                    })
                    .collect(),
            );
        }
        if let Some(arr) = t.get("peers").and_then(|x| x.as_array()) {
            out.peers = Some(
                arr.iter()
                    .map(|p| models::Peer {
                        address: strf(p, &["address"]),
                        client_name: strf(p, &["clientName", "client-name"]),
                        flag_str: strf(p, &["flagStr", "flag-str"]),
                        progress: f64f(p, &["progress"]),
                        rate_to_client: i64f(p, &["rateToClient", "rate-to-client"]),
                        rate_to_peer: i64f(p, &["rateToPeer", "rate-to-peer"]),
                        is_downloading_from: boolf(p, &["isDownloadingFrom", "is-downloading-from"]),
                        is_uploading_to: boolf(p, &["isUploadingTo", "is-uploading-to"]),
                        is_encrypted: boolf(p, &["isEncrypted", "is-encrypted"]),
                        is_incoming: boolf(p, &["isIncoming", "is-incoming"]),
                        is_utp: boolf(p, &["isUTP", "is-utp"]),
                        port: i64f(p, &["port"]),
                    })
                    .collect(),
            );
        }
    }

    // 暂停/停止的种子不再 announce，tracker 级错误只是暂停前残留的陈旧状态，
    // 不能继续算作错误；恢复后由 tracker 状态重新推导（见 ActiveError 口径）。
    if out.status == 0 && tracker::is_tracker_level_error(out.error) {
        out.error = 0;
        out.error_string = String::new();
    }

    // Transmission 按设计只在 tracker 级暴露连接失败（trackerStats.lastAnnounceSucceeded=false
    // + lastAnnounceResult），种子级 error 仍为 0。这里按统一口径回填种子级错误，
    // 让「错误」筛选、侧栏错误分布与错误通知都能覆盖这类种子；暂停中的种子不回填。
    if out.status != 0 && out.error == 0 {
        let stats = out.tracker_stats.as_deref().unwrap_or_default();
        let (unreachable, err_text) = tracker::tracker_unreachable(stats);
        if unreachable {
            out.error = tracker::TRACKER_ERROR_CODE;
            if out.error_string.is_empty() {
                out.error_string = err_text;
            }
        }
    }

    out
}

fn map_tracker_stats(t: &Value) -> Vec<models::TrackerStat> {
    let Some(arr) = t.get("trackerStats").and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .map(|ts| models::TrackerStat {
            id: i64f(ts, &["id"]),
            host: strf(ts, &["host"]),
            announce: strf(ts, &["announce"]),
            announce_state: i64f(ts, &["announceState", "announce-state"]),
            tier: i64f(ts, &["tier"]),
            is_backup: boolf(ts, &["isBackup", "is-backup"]),
            last_announce_result: strf(ts, &["lastAnnounceResult", "last-announce-result"]),
            last_announce_succeeded: boolf(ts, &["lastAnnounceSucceeded", "last-announce-succeeded"]),
            last_announce_timed_out: boolf(ts, &["lastAnnounceTimedOut", "last-announce-timed-out"]),
            last_announce_time: unix_sec(ts, &["lastAnnounceTime", "last-announce-time"]),
            last_announce_peer_count: i64f(ts, &["lastAnnouncePeerCount", "last-announce-peer-count"]),
            next_announce_time: unix_sec(ts, &["nextAnnounceTime", "next-announce-time"]),
            scrape_state: i64f(ts, &["scrapeState", "scrape-state"]),
            last_scrape_result: strf(ts, &["lastScrapeResult", "last-scrape-result"]),
            last_scrape_succeeded: boolf(ts, &["lastScrapeSucceeded", "last-scrape-succeeded"]),
            last_scrape_time: unix_sec(ts, &["lastScrapeTime", "last-scrape-time"]),
            next_scrape_time: unix_sec(ts, &["nextScrapeTime", "next-scrape-time"]),
            seeder_count: i64f(ts, &["seederCount", "seeder-count"]),
            leecher_count: i64f(ts, &["leecherCount", "leecher-count"]),
            download_count: i64f(ts, &["downloadCount", "download-count"]),
            ..Default::default()
        })
        .collect()
}

/// 会话配置映射。
pub fn map_session(s: &Value) -> models::Session {
    let default_trackers: Vec<String> = match s.get("default-trackers").or_else(|| s.get("defaultTrackers")) {
        Some(Value::Array(arr)) => arr.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        Some(Value::String(st)) => st.split('\n').map(str::to_string).collect(),
        _ => Vec::new(),
    };
    models::Session {
        version: strf(s, &["version"]),
        r#type: String::new(),
        caps: None,
        schema: None,
        rpc_version: i64f(s, &["rpc-version", "rpcVersion"]),
        download_dir: strf(s, &["download-dir", "downloadDir"]),
        speed_limit_down: i64f(s, &["speed-limit-down", "speedLimitDown"]),
        speed_limit_down_on: boolf(s, &["speed-limit-down-enabled", "speedLimitDownEnabled"]),
        speed_limit_up: i64f(s, &["speed-limit-up", "speedLimitUp"]),
        speed_limit_up_on: boolf(s, &["speed-limit-up-enabled", "speedLimitUpEnabled"]),
        alt_speed_down: i64f(s, &["alt-speed-down", "altSpeedDown"]),
        alt_speed_up: i64f(s, &["alt-speed-up", "altSpeedUp"]),
        alt_speed_enabled: boolf(s, &["alt-speed-enabled", "altSpeedEnabled"]),
        peer_limit_global: i64f(s, &["peer-limit-global", "peerLimitGlobal"]),
        peer_port: i64f(s, &["peer-port", "peerPort"]),
        peer_port_random_on_start: boolf(s, &["peer-port-random-on-start", "peerPortRandomOnStart"]),
        pex_enabled: boolf(s, &["pex-enabled", "pexEnabled"]),
        dht_enabled: boolf(s, &["dht-enabled", "dhtEnabled"]),
        lpd_enabled: boolf(s, &["lpd-enabled", "lpdEnabled"]),
        utp_enabled: boolf(s, &["utp-enabled", "utpEnabled"]),
        encryption: strf(s, &["encryption"]),
        seed_ratio_limit: f64f(s, &["seedRatioLimit"]),
        start_added: boolf(s, &["start-added-torrents", "startAddedTorrents"]),
        incomplete_dir: strf(s, &["incomplete-dir", "incompleteDir"]),
        download_queue_size: i64f(s, &["download-queue-size", "downloadQueueSize"]),
        download_queue_enabled: boolf(s, &["download-queue-enabled", "downloadQueueEnabled"]),
        seed_queue_size: i64f(s, &["seed-queue-size", "seedQueueSize"]),
        seed_queue_enabled: boolf(s, &["seed-queue-enabled", "seedQueueEnabled"]),
        queue_stalled_enabled: boolf(s, &["queue-stalled-enabled", "queueStalledEnabled"]),
        queue_stalled_minutes: i64f(s, &["queue-stalled-minutes", "queueStalledMinutes"]),
        blocklist_enabled: boolf(s, &["blocklist-enabled", "blocklistEnabled"]),
        blocklist_url: strf(s, &["blocklist-url", "blocklistURL"]),
        blocklist_size: i64f(s, &["blocklist-size", "blocklistSize"]),
        port_forwarding_enabled: boolf(s, &["port-forwarding-enabled", "portForwardingEnabled"]),
        incomplete_dir_enabled: boolf(s, &["incomplete-dir-enabled", "incompleteDirEnabled"]),
        cache_size_mb: i64f(s, &["cache-size-mb", "cacheSizeMB"]),
        alt_speed_time_enabled: boolf(s, &["alt-speed-time-enabled", "altSpeedTimeEnabled"]),
        alt_speed_time_begin: i64f(s, &["alt-speed-time-begin", "altSpeedTimeBegin"]),
        alt_speed_time_end: i64f(s, &["alt-speed-time-end", "altSpeedTimeEnd"]),
        alt_speed_time_day: i64f(s, &["alt-speed-time-day", "altSpeedTimeDay"]),
        script_torrent_added_enabled: boolf(s, &["script-torrent-added-enabled", "scriptTorrentAddedEnabled"]),
        script_torrent_added_filename: strf(s, &["script-torrent-added-filename", "scriptTorrentAddedFilename"]),
        script_torrent_done_enabled: boolf(s, &["script-torrent-done-enabled", "scriptTorrentDoneEnabled"]),
        script_torrent_done_filename: strf(s, &["script-torrent-done-filename", "scriptTorrentDoneFilename"]),
        script_torrent_done_seeding_enabled: boolf(s, &["script-torrent-done-seeding-enabled", "scriptTorrentDoneSeedingEnabled"]),
        script_torrent_done_seeding_filename: strf(s, &["script-torrent-done-seeding-filename", "scriptTorrentDoneSeedingFilename"]),
        default_trackers,
        rename_partial_files: boolf(s, &["rename-partial-files", "renamePartialFiles"]),
        trash_original_torrent_files: boolf(s, &["trash-original-torrent-files", "trashOriginalTorrentFiles"]),
        idle_seeding_limit_enabled: boolf(s, &["idle-seeding-limit-enabled", "idleSeedingLimitEnabled"]),
        idle_seeding_limit: i64f(s, &["idle-seeding-limit", "idleSeedingLimit"]),
        prefs: None,
        qb: None,
    }
}

fn stats_details(v: &Value) -> models::SessionStatsDetails {
    models::SessionStatsDetails {
        downloaded_bytes: i64f(v, &["downloadedBytes", "downloaded-bytes"]),
        files_added: i64f(v, &["filesAdded", "files-added"]),
        seconds_active: i64f(v, &["secondsActive", "seconds-active"]),
        session_count: i64f(v, &["sessionCount", "session-count"]),
        uploaded_bytes: i64f(v, &["uploadedBytes", "uploaded-bytes"]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn failed(result: &str, at: i64) -> Value {
        json!({
            "lastAnnounceSucceeded": false,
            "lastAnnounceResult": result,
            "lastAnnounceTime": at,
        })
    }

    fn map_case(status: i64, err: i64, msg: &str, stats: Vec<Value>) -> models::Torrent {
        let raw = json!({
            "id": 1,
            "status": status,
            "error": err,
            "errorString": msg,
            "trackerStats": stats,
        });
        map_torrent(&raw, false)
    }

    #[test]
    fn derives_tracker_error_when_all_failed_and_attempted() {
        let out = map_case(6, 0, "", vec![failed("Could not connect to tracker", 1700000100)]);
        assert_eq!(out.error, tracker::TRACKER_ERROR_CODE);
        assert_eq!(out.error_string, "Could not connect to tracker");
    }

    #[test]
    fn picks_latest_failed_message() {
        let out = map_case(
            6,
            0,
            "",
            vec![
                failed("Tracker did not respond", 1700000000),
                failed("Could not connect to tracker", 1700000100),
            ],
        );
        assert_eq!(out.error, tracker::TRACKER_ERROR_CODE);
        assert_eq!(out.error_string, "Could not connect to tracker");
    }

    #[test]
    fn backup_success_does_not_save_unreachable_primary() {
        // 主 tracker 失败、备用 tracker 成功：备用成功不兜底，主 tracker 仍判不可达。
        let backup_success = json!({"lastAnnounceSucceeded": true, "isBackup": true, "lastAnnounceTime": 1700000000});
        let out = map_case(6, 0, "", vec![failed("Could not connect to tracker", 1700000100), backup_success]);
        assert_eq!(out.error, tracker::TRACKER_ERROR_CODE);
    }

    #[test]
    fn primary_success_is_reachable() {
        let out = map_case(
            6,
            0,
            "",
            vec![
                failed("Could not connect to tracker", 1700000100),
                json!({"lastAnnounceSucceeded": true, "lastAnnounceTime": 1700000100}),
            ],
        );
        assert_eq!(out.error, 0);
        assert_eq!(out.error_string, "");
    }

    #[test]
    fn never_announced_is_not_unreachable() {
        let out = map_case(
            6,
            0,
            "",
            vec![json!({"lastAnnounceSucceeded": false, "lastAnnounceTime": 0})],
        );
        assert_eq!(out.error, 0);
    }

    #[test]
    fn existing_local_error_is_not_overwritten() {
        let out = map_case(6, 3, "No data found!", vec![failed("Could not connect to tracker", 1700000100)]);
        assert_eq!(out.error, 3);
        assert_eq!(out.error_string, "No data found!");
    }

    #[test]
    fn paused_torrent_backfills_no_tracker_error() {
        let out = map_case(0, 0, "", vec![failed("Could not connect to tracker", 1700000100)]);
        assert_eq!(out.error, 0);
        assert_eq!(out.error_string, "");
    }

    #[test]
    fn paused_tracker_level_error_is_cleared() {
        let out = map_case(0, 2, "Could not connect to tracker", vec![failed("Could not connect to tracker", 1700000100)]);
        assert_eq!(out.error, 0);
        assert_eq!(out.error_string, "");
    }

    #[test]
    fn paused_local_error_is_kept() {
        let out = map_case(0, 3, "No data found!", vec![failed("Could not connect to tracker", 1700000100)]);
        assert_eq!(out.error, 3);
        assert_eq!(out.error_string, "No data found!");
    }

    #[test]
    fn maps_sequential_and_group_from_main_response() {
        // 非空组 + 顺序下载开启：与原 apply_raw_torrent 口径一致。
        let raw = json!({
            "id": 1,
            "sequential_download": true,
            "group": "movies",
        });
        let out = map_torrent(&raw, false);
        assert_eq!(out.sequential_download, Some(true));
        assert_eq!(out.groups, Some(vec!["movies".to_string()]));
    }

    #[test]
    fn maps_empty_group_as_empty_vec() {
        // 空字符串组 → Some(Vec::new())；顺序下载关闭 → Some(false)。
        let raw = json!({
            "id": 1,
            "sequential_download": false,
            "group": "",
        });
        let out = map_torrent(&raw, false);
        assert_eq!(out.sequential_download, Some(false));
        assert_eq!(out.groups, Some(Vec::new()));
    }

    #[test]
    fn missing_group_and_sequential_stay_none() {
        let raw = json!({ "id": 1 });
        let out = map_torrent(&raw, false);
        assert_eq!(out.sequential_download, None);
        assert_eq!(out.groups, None);
    }

    #[test]
    fn non_string_group_and_non_bool_sequential_stay_none() {
        // 类型不符（数字/数组等）保持 None，不强行转换。
        let raw = json!({
            "id": 1,
            "sequential_download": 1,
            "group": 123,
        });
        let out = map_torrent(&raw, false);
        assert_eq!(out.sequential_download, None);
        assert_eq!(out.groups, None);
    }
}

/// 会话统计映射。
pub fn map_stats(raw: &Value) -> models::SessionStats {
    let cumulative = raw
        .get("cumulative-stats")
        .or_else(|| raw.get("cumulativeStats"))
        .map(stats_details)
        .unwrap_or_default();
    let current = raw
        .get("current-stats")
        .or_else(|| raw.get("currentStats"))
        .map(stats_details)
        .unwrap_or_default();
    models::SessionStats {
        active_torrent_count: i64f(raw, &["activeTorrentCount"]),
        download_speed: i64f(raw, &["downloadSpeed"]),
        paused_torrent_count: i64f(raw, &["pausedTorrentCount"]),
        torrent_count: i64f(raw, &["torrentCount"]),
        upload_speed: i64f(raw, &["uploadSpeed"]),
        cumulative,
        current,
    }
}
