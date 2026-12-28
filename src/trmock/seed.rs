//! 初始种子生成，对齐 Go `cmd/trmock/seed.go`。

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::trmock::store::{
    mockFile, mockFileStat, mockPeer, mockTorrent, mockTracker, mockTrackerStat, StoreInner,
    ST_CHECK, ST_CHECK_WAIT, ST_DOWNLOAD, ST_DOWNLOAD_WAIT, ST_ISOLATED, ST_SEED, ST_SEED_WAIT,
    ST_STOPPED,
};
use crate::trmock::util::{clamp01, jitter};

const SAMPLE_SITES: &[(&str, &str)] = &[
    (" example-tracker.org", "https://tracker.example-tracker.org/announce"),
    (" open-mirror.net", "udp://open-mirror.net:6969/announce"),
    (" private-hd.club", "https://private-hd.club/tracker.php"),
    (" public.pushep.com", "udp://public.pushep.com:1337/announce"),
];

const SAMPLE_NAMES: &[&str] = &[
    "ubuntu-24.04-desktop-amd64.iso",
    "Big.Buck.Bunny.2008.1080p.BluRay.x264",
    "The.Wire.S01E01.720p.WEB-DL",
    "debian-12.5.0-amd64-DVD-1.iso",
    "archlinux-2024.06.01-x86_64.iso",
    "Nature.Documentary.Oceans.2160p.HDR",
    "fedora-workstation-live-40.iso",
    "Indie.Game.Soundtrack.FLAC",
    "openSUSE-Tumbleweed-DVD-x86_64.iso",
    "Blender.Foundation.Sintel.4K",
    "KDE.Plasma.Wallpapers.Pack",
    "LibreOffice.Help.Docs.All.Langs",
    "Vintage.Film.Collection.Remastered",
    "Machine.Learning.Course.Notes.PDF",
];

const SAMPLE_LABELS: &[Option<&[&str]>] = &[
    Some(&["linux", "iso"]),
    Some(&["video", "hd"]),
    Some(&["video"]),
    Some(&["iso"]),
    Some(&["linux"]),
    Some(&["video", "4k"]),
    None,
    Some(&["audio", "flac"]),
    Some(&["docs"]),
    None,
    Some(&["wallpapers"]),
    Some(&["docs", "iso"]),
    Some(&["video"]),
    Some(&["docs"]),
];

/// 生成覆盖各状态/体量/标签/站点/目录/错误的初始数据。
pub(crate) fn seed_torrents(inner: &mut StoreInner, n: i64) {
    let now_ns = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut rng = StdRng::seed_from_u64(now_ns + 1);
    let dirs = ["/downloads", "/downloads/media", "/volume1/video"];
    let now = chrono::Utc::now();

    for i in 0..n {
        let name = SAMPLE_NAMES[(i as usize) % SAMPLE_NAMES.len()].to_string();
        let size = 200 * 1024 * 1024 + rng.gen_range(0..30 * 1024 * 1024 * 1024);
        let labels = SAMPLE_LABELS[(i as usize) % SAMPLE_LABELS.len()]
            .map(|l| l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let mut t = mockTorrent {
            id: inner.next_id,
            name: name.clone(),
            hash_string: fake_hash(&mut rng),
            creator: format!("Transmission {}.{}", 4, rng.gen_range(0..2)),
            total_size: size,
            added_date: (now - chrono::Duration::hours(rng.gen_range(0..60 * 24)))
                .timestamp(),
            download_dir: dirs[rng.gen_range(0..dirs.len())].to_string(),
            labels,
            queue_position: i,
            peer_limit: 60,
            comment: "mock torrent for development".to_string(),
            honors_session_limits: true,
            base_down: 1 * 1024 * 1024 + rng.gen_range(0..10 * 1024 * 1024),
            base_up: 128 * 1024 + rng.gen_range(0..2 * 1024 * 1024),
            piece_count: size / (16 * 1024 * 1024) + 1,
            piece_size: 16 * 1024 * 1024,
            is_private: rng.gen_range(0..4) == 0,
            ..Default::default()
        };
        inner.next_id += 1;

        // 站点分布
        let site = SAMPLE_SITES[rng.gen_range(0..SAMPLE_SITES.len())];
        t.trackers = vec![mockTracker {
            id: 0,
            announce: site.1.to_string(),
            scrape: site.1.replacen("announce", "scrape", 1),
            site_name: site.0.trim().to_string(),
            tier: 0,
        }];
        t.tracker_stats = tracker_stats_from_trackers(&t.trackers);
        t.peers = gen_peers(&mut rng);

        // 按索引分配状态，确保覆盖全部 8 种
        assign_state(&mut t, i % 8, &mut rng, now);

        // 少量错误样本
        if i % 9 == 7 {
            t.error = 2;
            t.error_string = "could not connect to tracker".to_string();
        }
        // 少量「种子级 error=0 但 tracker 全部宣告失败」样本：
        // Transmission 按设计只在 tracker 级暴露连接失败，用于验证驱动推导种子级错误。
        if i % 10 == 6 && t.error == 0 {
            if let Some(ts) = t.tracker_stats.first_mut() {
                ts.last_announce_succeeded = false;
                ts.last_announce_result = "Could not connect to tracker".to_string();
                ts.last_announce_time =
                    (now - chrono::Duration::minutes(1 + rng.gen_range(0..5))).timestamp();
                ts.last_announce_peer_count = 0;
            }
        }
        if i % 11 == 9 {
            t.is_stalled = true;
        }

        build_files(&mut t, &mut rng);
        inner.torrents.push(t);
    }
}

/// 按状态码布置进度/速率/时间字段。
fn assign_state(
    t: &mut mockTorrent,
    status: i64,
    rng: &mut StdRng,
    now: chrono::DateTime<chrono::Utc>,
) {
    t.status = status;
    match status {
        ST_STOPPED => {
            t.percent_done = clamp01(rng.gen::<f64>() * 0.9);
            t.have_valid = (t.total_size as f64 * t.percent_done) as i64;
            t.downloaded_ever = t.have_valid;
            t.eta = -1;
        }
        ST_CHECK_WAIT | ST_CHECK => {
            t.percent_done = clamp01(rng.gen::<f64>());
            t.have_valid = (t.total_size as f64 * t.percent_done) as i64;
            t.downloaded_ever = t.have_valid;
            if status == ST_CHECK {
                t.recheck_progress = rng.gen::<f64>() * 0.5;
            }
        }
        ST_DOWNLOAD_WAIT | ST_DOWNLOAD => {
            t.percent_done = clamp01(rng.gen::<f64>() * 0.85);
            t.have_valid = (t.total_size as f64 * t.percent_done) as i64;
            t.downloaded_ever = t.have_valid;
            if status == ST_DOWNLOAD {
                t.rate_download = jitter(rng, t.base_down);
                t.rate_upload = jitter(rng, t.base_up / 4);
                t.peers_sending_to_us = 3 + rng.gen_range(0..12);
                t.peers_connected = t.peers_sending_to_us + rng.gen_range(0..6);
                let left = t.left_until_done();
                if t.rate_download > 0 {
                    t.eta = left / t.rate_download;
                }
            } else {
                t.eta = -2;
            }
        }
        ST_SEED_WAIT | ST_SEED => {
            t.percent_done = 1.0;
            t.have_valid = t.total_size;
            t.downloaded_ever = t.total_size;
            t.done_date = (now - chrono::Duration::hours(rng.gen_range(0..72))).timestamp();
            t.is_finished = true;
            t.eta = -1;
            t.uploaded_ever = (t.total_size as f64 * rng.gen::<f64>() * 3.0) as i64;
            t.seconds_seeding = rng.gen_range(0..50 * 3600);
            if t.total_size > 0 {
                t.upload_ratio = t.uploaded_ever as f64 / t.total_size as f64;
            }
            if status == ST_SEED {
                t.rate_upload = jitter(rng, t.base_up);
                t.peers_getting_from_us = 2 + rng.gen_range(0..10);
                t.peers_connected = t.peers_getting_from_us + rng.gen_range(0..4);
            }
        }
        ST_ISOLATED => {
            t.percent_done = clamp01(rng.gen::<f64>());
            t.have_valid = (t.total_size as f64 * t.percent_done) as i64;
            t.downloaded_ever = t.have_valid;
            t.eta = -2;
        }
        _ => {}
    }
    t.activity_date = now.timestamp();
}

fn build_files(t: &mut mockTorrent, rng: &mut StdRng) {
    let count = 1 + rng.gen_range(0..4);
    let mut files: Vec<mockFile> = Vec::with_capacity(count);
    let mut stats: Vec<mockFileStat> = Vec::with_capacity(count);
    let mut remaining = t.total_size;
    for i in 0..count {
        let flen = if i == count - 1 {
            remaining
        } else {
            let v = remaining / (count - i) as i64;
            remaining -= v;
            v
        };
        let completed = (flen as f64 * t.percent_done) as i64;
        files.push(mockFile {
            name: format!("{}/file-{:02}.bin", t.name, i + 1),
            length: flen,
            bytes_completed: completed,
        });
        stats.push(mockFileStat {
            bytes_completed: completed,
            wanted: true,
            priority: 0,
        });
    }
    t.files = files;
    t.file_stats = stats;
    t.file_count = t.files.len() as i64;
}

fn gen_peers(rng: &mut StdRng) -> Vec<mockPeer> {
    let n = 1 + rng.gen_range(0..5);
    let clients = [
        "qBittorrent/4.6.2",
        "Transmission/4.0",
        "Deluge/2.1",
        "libtorrent/2.0",
    ];
    let mut peers = Vec::with_capacity(n);
    for _ in 0..n {
        peers.push(mockPeer {
            address: format!("192.168.1.{}", 2 + rng.gen_range(0..250)),
            client_name: clients[rng.gen_range(0..clients.len())].to_string(),
            flag_str: "UEH".to_string(),
            progress: rng.gen::<f64>(),
            rate_to_client: rng.gen_range(0..500 * 1024),
            rate_to_peer: rng.gen_range(0..200 * 1024),
            is_downloading_from: true,
            is_uploading_to: false,
            is_encrypted: rng.gen_range(0..2) == 0,
            is_incoming: rng.gen_range(0..2) == 0,
            is_utp: false,
            port: 51413 + rng.gen_range(0..100),
        });
    }
    peers
}

/// 生成 40 位十六进制伪哈希。
pub fn fake_hash(rng: &mut StdRng) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    (0..40)
        .map(|_| HEX[rng.gen_range(0..HEX.len())] as char)
        .collect()
}

/// 解析 torrent-set 的 trackerList（每行一个，空行分隔 tier）。
pub(crate) fn trackers_from_list(list: &str) -> Vec<mockTracker> {
    let mut out: Vec<mockTracker> = Vec::new();
    let mut tier: i64 = 0;
    let mut id: i64 = 0;
    for line in list.split('\n') {
        let line = line.trim();
        if line.is_empty() {
            tier += 1;
            continue;
        }
        out.push(mockTracker {
            id,
            announce: line.to_string(),
            scrape: line.replacen("announce", "scrape", 1),
            site_name: host_of(line),
            tier,
        });
        id += 1;
    }
    out
}

pub(crate) fn tracker_stats_from_trackers(trackers: &[mockTracker]) -> Vec<mockTrackerStat> {
    let now = chrono::Utc::now().timestamp();
    trackers
        .iter()
        .map(|tr| mockTrackerStat {
            id: tr.id,
            host: tr.site_name.clone(),
            announce: tr.announce.clone(),
            announce_state: 1,
            tier: tr.tier,
            is_backup: false,
            last_announce_result: "Success".to_string(),
            last_announce_succeeded: true,
            last_announce_timed_out: false,
            last_announce_time: now - 300,
            last_announce_peer_count: 25,
            next_announce_time: now + 1500,
            scrape_state: 1,
            last_scrape_result: "Success".to_string(),
            last_scrape_succeeded: true,
            last_scrape_time: now - 300,
            next_scrape_time: now + 1500,
            seeder_count: 12,
            leecher_count: 7,
            download_count: 128,
        })
        .collect()
}

fn host_of(announce: &str) -> String {
    let u = announce;
    let u = match u.find("://") {
        Some(i) => &u[i + 3..],
        None => u,
    };
    match u.find(|c: char| c == ':' || c == '/') {
        Some(i) => u[..i].to_string(),
        None => u.to_string(),
    }
}
