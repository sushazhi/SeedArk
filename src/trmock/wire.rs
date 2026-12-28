//! RPC wire 构造，对齐 Go `cmd/trmock/rpc.go`。
//!
//! 键名沿用客户端请求的原始拼写，值由字段映射解析；尺寸字节、日期 unix 秒。

use base64::Engine;
use serde_json::{Map, Value};

use crate::trmock::store::{mockSession, mockTorrent};

const DEFAULT_LIST_FIELDS: &[&str] = &[
    "id",
    "name",
    "hashString",
    "totalSize",
    "percentDone",
    "status",
    "rateDownload",
    "rateUpload",
    "eta",
    "error",
    "errorString",
    "labels",
    "downloadDir",
    "addedDate",
    "uploadRatio",
    "queuePosition",
];

/// 按请求的 fields 逐项构造 wire map；id 恒返回。
pub(crate) fn torrent_wire(t: &mockTorrent, fields: &[String]) -> Value {
    let fields: Vec<String> = if fields.is_empty() {
        DEFAULT_LIST_FIELDS.iter().map(|s| s.to_string()).collect()
    } else {
        fields.to_vec()
    };
    let mut out: Map<String, Value> = Map::new();
    for f in &fields {
        if let Some(v) = field(t, f) {
            out.insert(f.clone(), v);
        }
    }
    if !out.contains_key("id") {
        out.insert("id".to_string(), Value::from(t.id));
    }
    Value::Object(out)
}

fn num(v: i64) -> Value {
    Value::from(v)
}

fn fnum(v: f64) -> Value {
    Value::Number(serde_json::Number::from_f64(v).unwrap_or(serde_json::Number::from(0)))
}

/// 字段名（不区分大小写；保留 file-count / peer-limit 这类连字符与
/// sequential_download 下划线）映射到内部值。
fn field(t: &mockTorrent, raw: &str) -> Option<Value> {
    let k = raw.trim().to_lowercase();
    Some(match k.as_str() {
        "id" => num(t.id),
        "name" => Value::String(t.name.clone()),
        "hashstring" => Value::String(t.hash_string.clone()),
        "creator" => Value::String(t.creator.clone()),
        "comment" => Value::String(t.comment.clone()),
        "totalsize" => num(t.total_size),
        "sizewhendone" => num(t.size_when_done()),
        "percentdone" | "percentcomplete" => fnum(t.percent_done),
        "status" => num(t.status),
        "ratedownload" => num(t.rate_download),
        "rateupload" => num(t.rate_upload),
        "eta" => num(t.eta),
        "uploadedever" => num(t.uploaded_ever),
        "downloadedever" => num(t.downloaded_ever),
        "uploadratio" => fnum(t.upload_ratio),
        "secondsseeding" => num(t.seconds_seeding),
        "secondsdownloading" => num(t.seconds_downloading),
        "error" => num(t.error),
        "errorstring" => Value::String(t.error_string.clone()),
        "labels" => Value::Array(
            t.labels
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
        "queueposition" => num(t.queue_position),
        "peersconnected" => num(t.peers_connected),
        "peerssendingtous" => num(t.peers_sending_to_us),
        "peersgettingfromus" => num(t.peers_getting_from_us),
        "downloaddir" => Value::String(t.download_dir.clone()),
        "addeddate" => num(t.added_date),
        "donedate" => num(t.done_date),
        "activitydate" => num(t.activity_date),
        "startdate" => num(t.start_date),
        "isfinished" => Value::Bool(t.is_finished),
        "isstalled" => Value::Bool(t.is_stalled),
        "isprivate" => Value::Bool(t.is_private),
        "magnetlink" => Value::String(t.magnet_link.clone()),
        "file-count" => num(t.file_count),
        "havevalid" => num(t.have_valid),
        "haveunchecked" => num(t.have_unchecked),
        "leftuntildone" => num(t.left_until_done()),
        "peer-limit" => num(t.peer_limit),
        "seedidlelimit" => num(t.seed_idle_limit),
        "seedidlemode" => num(t.seed_idle_mode),
        "seedratiolimit" => fnum(t.seed_ratio_limit),
        "seedratiomode" => num(t.seed_ratio_mode),
        "bandwidthpriority" => num(t.bandwidth_priority),
        "downloadlimited" => Value::Bool(t.download_limited),
        "downloadlimit" => num(t.download_limit),
        "uploadlimited" => Value::Bool(t.upload_limited),
        "uploadlimit" => num(t.upload_limit),
        "honorsessionlimits" => Value::Bool(t.honors_session_limits),
        "sequential_download" => Value::Bool(t.sequential),
        "group" => Value::String(t.group.clone()),
        "recheckprogress" => fnum(t.recheck_progress),
        "files" => files_wire(t),
        "filestats" => file_stats_wire(t),
        "trackers" => trackers_wire(t),
        "trackerstats" => tracker_stats_wire(t),
        "peers" => peers_wire(t),
        "pieces" => Value::String(pieces_base64(t)),
        "piececount" => num(t.piece_count),
        "piecesize" => num(t.piece_size),
        "maxconnectedpeers" => num(t.peer_limit),
        "metadatapercentcomplete" => fnum(1.0),
        "webseeds" => Value::Array(Vec::new()),
        _ => return None,
    })
}

fn files_wire(t: &mockTorrent) -> Value {
    Value::Array(
        t.files
            .iter()
            .map(|f| {
                let mut m = Map::new();
                m.insert("bytesCompleted".to_string(), num(f.bytes_completed));
                m.insert("length".to_string(), num(f.length));
                m.insert("name".to_string(), Value::String(f.name.clone()));
                Value::Object(m)
            })
            .collect(),
    )
}

fn file_stats_wire(t: &mockTorrent) -> Value {
    Value::Array(
        t.file_stats
            .iter()
            .map(|fs| {
                let mut m = Map::new();
                m.insert("bytesCompleted".to_string(), num(fs.bytes_completed));
                m.insert("wanted".to_string(), Value::Bool(fs.wanted));
                m.insert("priority".to_string(), num(fs.priority));
                Value::Object(m)
            })
            .collect(),
    )
}

fn trackers_wire(t: &mockTorrent) -> Value {
    Value::Array(
        t.trackers
            .iter()
            .map(|tr| {
                let mut m = Map::new();
                m.insert("announce".to_string(), Value::String(tr.announce.clone()));
                m.insert("id".to_string(), num(tr.id));
                m.insert("scrape".to_string(), Value::String(tr.scrape.clone()));
                m.insert("sitename".to_string(), Value::String(tr.site_name.clone()));
                m.insert("tier".to_string(), num(tr.tier));
                Value::Object(m)
            })
            .collect(),
    )
}

fn tracker_stats_wire(t: &mockTorrent) -> Value {
    Value::Array(
        t.tracker_stats
            .iter()
            .map(|ts| {
                let mut m = Map::new();
                m.insert("id".to_string(), num(ts.id));
                m.insert("announce".to_string(), Value::String(ts.announce.clone()));
                m.insert(
                    "scrape".to_string(),
                    Value::String(ts.announce.replacen("announce", "scrape", 1)),
                );
                m.insert("host".to_string(), Value::String(ts.host.clone()));
                m.insert("sitename".to_string(), Value::String(ts.host.clone()));
                m.insert("tier".to_string(), num(ts.tier));
                m.insert("announceState".to_string(), num(ts.announce_state));
                m.insert("isBackup".to_string(), Value::Bool(ts.is_backup));
                m.insert("lastAnnounceResult".to_string(), Value::String(ts.last_announce_result.clone()));
                m.insert(
                    "lastAnnounceSucceeded".to_string(),
                    Value::Bool(ts.last_announce_succeeded),
                );
                m.insert(
                    "lastAnnounceTimedOut".to_string(),
                    Value::Bool(ts.last_announce_timed_out),
                );
                m.insert("lastAnnounceTime".to_string(), num(ts.last_announce_time));
                m.insert(
                    "lastAnnounceStartTime".to_string(),
                    num(ts.last_announce_time),
                );
                m.insert("lastAnnouncePeerCount".to_string(), num(ts.last_announce_peer_count));
                m.insert("nextAnnounceTime".to_string(), num(ts.next_announce_time));
                m.insert("scrapeState".to_string(), num(ts.scrape_state));
                m.insert("lastScrapeResult".to_string(), Value::String(ts.last_scrape_result.clone()));
                m.insert(
                    "lastScrapeSucceeded".to_string(),
                    Value::Bool(ts.last_scrape_succeeded),
                );
                m.insert("lastScrapeTime".to_string(), num(ts.last_scrape_time));
                m.insert(
                    "lastScrapeStartTime".to_string(),
                    num(ts.last_scrape_time),
                );
                m.insert("lastScrapeTimedOut".to_string(), Value::Bool(false));
                m.insert("nextScrapeTime".to_string(), num(ts.next_scrape_time));
                m.insert("seederCount".to_string(), num(ts.seeder_count));
                m.insert("leecherCount".to_string(), num(ts.leecher_count));
                m.insert("downloadCount".to_string(), num(ts.download_count));
                m.insert("hasAnnounced".to_string(), Value::Bool(ts.last_announce_succeeded));
                m.insert("hasScraped".to_string(), Value::Bool(ts.last_scrape_succeeded));
                Value::Object(m)
            })
            .collect(),
    )
}

fn peers_wire(t: &mockTorrent) -> Value {
    Value::Array(
        t.peers
            .iter()
            .map(|p| {
                let mut m = Map::new();
                m.insert("address".to_string(), Value::String(p.address.clone()));
                m.insert("clientName".to_string(), Value::String(p.client_name.clone()));
                m.insert("flagStr".to_string(), Value::String(p.flag_str.clone()));
                m.insert(
                    "isDownloadingFrom".to_string(),
                    Value::Bool(p.is_downloading_from),
                );
                m.insert("isEncrypted".to_string(), Value::Bool(p.is_encrypted));
                m.insert("isIncoming".to_string(), Value::Bool(p.is_incoming));
                m.insert("isUploadingTo".to_string(), Value::Bool(p.is_uploading_to));
                m.insert("isUTP".to_string(), Value::Bool(p.is_utp));
                m.insert("port".to_string(), num(p.port));
                m.insert("progress".to_string(), fnum(p.progress));
                m.insert("rateToClient".to_string(), num(p.rate_to_client));
                m.insert("rateToPeer".to_string(), num(p.rate_to_peer));
                m.insert("clientIsChoked".to_string(), Value::Bool(false));
                m.insert("clientIsInterested".to_string(), Value::Bool(true));
                m.insert("peerIsChoked".to_string(), Value::Bool(false));
                m.insert("peerIsInterested".to_string(), Value::Bool(true));
                Value::Object(m)
            })
            .collect(),
    )
}

/// 按当前进度生成块位图的 base64（前 percentDone 的块置 1）。
fn pieces_base64(t: &mockTorrent) -> String {
    if t.piece_count <= 0 {
        return String::new();
    }
    let n = ((t.piece_count + 7) / 8) as usize;
    let mut buf = vec![0u8; n];
    let done = (t.percent_done * t.piece_count as f64) as i64;
    for i in 0..done.min(t.piece_count) {
        buf[(i / 8) as usize] |= 1u8 << (7 - (i % 8) as u32);
    }
    base64::engine::general_purpose::STANDARD.encode(buf)
}

/// session-get 的连字符键名输出；extra 为 session-set 以来的运行时覆盖。
pub(crate) fn session_wire(s: &mockSession, extra: &Map<String, Value>, session_id: &str) -> Value {
    let mut wire: Map<String, Value> = Map::new();
    let mut put = |k: &str, v: Value| {
        wire.insert(k.to_string(), v);
    };
    put("version", Value::String("4.1.5 (trmock)".to_string()));
    put("rpc-version", num(19));
    put("rpc-version-semver", Value::String("6.0.1".to_string()));
    put("rpc-version-minimum", num(14));
    put("session-id", Value::String(session_id.to_string()));
    put("config-dir", Value::String("/config/transmission".to_string()));
    put("download-dir", Value::String(s.download_dir.clone()));
    put(
        "incomplete-dir",
        Value::String(format!("{}/incomplete", s.download_dir)),
    );
    put("incomplete-dir-enabled", Value::Bool(false));
    put("speed-limit-down", num(s.speed_limit_down));
    put("speed-limit-down-enabled", Value::Bool(s.speed_limit_down_on));
    put("speed-limit-up", num(s.speed_limit_up));
    put("speed-limit-up-enabled", Value::Bool(s.speed_limit_up_on));
    put("alt-speed-down", num(s.alt_speed_down));
    put("alt-speed-up", num(s.alt_speed_up));
    put("alt-speed-enabled", Value::Bool(s.alt_speed_enabled));
    put("alt-speed-time-enabled", Value::Bool(false));
    put("alt-speed-time-begin", num(540));
    put("alt-speed-time-end", num(1020));
    put("alt-speed-time-day", num(127));
    put("peer-limit-global", num(s.peer_limit_global));
    put("peer-limit-per-torrent", num(60));
    put("peer-port", num(s.peer_port));
    put("peer-port-random-on-start", Value::Bool(false));
    put("pex-enabled", Value::Bool(s.pex_enabled));
    put("dht-enabled", Value::Bool(s.dht_enabled));
    put("lpd-enabled", Value::Bool(s.lpd_enabled));
    put("utp-enabled", Value::Bool(s.utp_enabled));
    put("encryption", Value::String(s.encryption.clone()));
    put("seedRatioLimit", fnum(s.seed_ratio_limit));
    put("seedRatioLimited", Value::Bool(true));
    put("start-added-torrents", Value::Bool(s.start_added));
    put("trash-original-torrent-files", Value::Bool(false));
    put("download-queue-enabled", Value::Bool(s.download_queue_enabled));
    put("download-queue-size", num(s.download_queue_size));
    put("seed-queue-enabled", Value::Bool(s.seed_queue_enabled));
    put("seed-queue-size", num(s.seed_queue_size));
    put("queue-stalled-enabled", Value::Bool(true));
    put("queue-stalled-minutes", num(30));
    put("blocklist-enabled", Value::Bool(s.blocklist_enabled));
    put("blocklist-url", Value::String("http://www.example.com/blocklist".to_string()));
    put("blocklist-size", num(s.blocklist_size));
    put("port-forwarding-enabled", Value::Bool(true));
    put("cache-size-mb", num(s.cache_size_mb));
    put("rename-partial-files", Value::Bool(true));
    put("idle-seeding-limit-enabled", Value::Bool(false));
    put("idle-seeding-limit", num(30));
    put("default-trackers", Value::String(String::new()));

    let mut units: Map<String, Value> = Map::new();
    units.insert(
        "speed-units".to_string(),
        Value::Array(vec![
            Value::String("kB/s".to_string()),
            Value::String("MB/s".to_string()),
            Value::String("GB/s".to_string()),
            Value::String("TB/s".to_string()),
        ]),
    );
    units.insert("speed-bytes".to_string(), num(1000));
    units.insert(
        "size-units".to_string(),
        Value::Array(vec![
            Value::String("kB".to_string()),
            Value::String("MB".to_string()),
            Value::String("GB".to_string()),
            Value::String("TB".to_string()),
        ]),
    );
    units.insert("size-bytes".to_string(), num(1000));
    units.insert(
        "memory-units".to_string(),
        Value::Array(vec![
            Value::String("KiB".to_string()),
            Value::String("MiB".to_string()),
            Value::String("GiB".to_string()),
            Value::String("TiB".to_string()),
        ]),
    );
    units.insert("memory-bytes".to_string(), num(1024));
    put("units", Value::Object(units));

    // 叠加 session-set 的运行时变更
    for (k, v) in extra {
        let Some(current) = wire.get_mut(k) else {
            continue;
        };
        let mut v = v.clone();
        if k == "default-trackers" {
            if let Some(arr) = v.as_array() {
                v = Value::String(
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
        }
        *current = v;
    }

    Value::Object(wire)
}

/// 返回一个稳定的假可用空间（800GB 总量、按 62% 派生余量）。
pub fn free_space_wire(path: &str) -> Value {
    const TOTAL: i64 = 800 * 1024 * 1024 * 1024;
    let free = TOTAL * 62 / 100;
    let mut m = Map::new();
    m.insert("path".to_string(), Value::String(path.to_string()));
    m.insert("size-bytes".to_string(), num(free));
    m.insert("total_size".to_string(), num(TOTAL));
    Value::Object(m)
}
