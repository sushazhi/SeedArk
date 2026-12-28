//! trmock 内部状态与变更操作，对齐 Go `cmd/trmock/store.go`。
//!
//! 尺寸一律字节、日期一律 unix 秒、速率 B/s，与 Transmission RPC wire 语义一致。

#![allow(non_camel_case_types)]

use std::collections::HashMap;

use chrono::Duration as ChronoDuration;
use parking_lot::Mutex;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde_json::{Map, Value};

use crate::trmock::seed;
use crate::trmock::util::{bool_field, cap_rate, float_field, jitter, num_field, str_field};
use crate::trmock::wire;

// Transmission 状态码（与 rpc-spec 一致）
pub const ST_STOPPED: i64 = 0;
pub const ST_CHECK_WAIT: i64 = 1;
pub const ST_CHECK: i64 = 2;
pub const ST_DOWNLOAD_WAIT: i64 = 3;
pub const ST_DOWNLOAD: i64 = 4;
pub const ST_SEED_WAIT: i64 = 5;
pub const ST_SEED: i64 = 6;
pub const ST_ISOLATED: i64 = 7;

#[derive(Debug, Clone, Default)]
pub(crate) struct mockFile {
    pub name: String,
    pub length: i64,
    pub bytes_completed: i64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct mockFileStat {
    pub bytes_completed: i64,
    pub wanted: bool,
    pub priority: i64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct mockTracker {
    pub id: i64,
    pub announce: String,
    pub scrape: String,
    pub site_name: String,
    pub tier: i64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct mockTrackerStat {
    pub id: i64,
    pub host: String,
    pub announce: String,
    pub announce_state: i64,
    pub tier: i64,
    pub is_backup: bool,
    pub last_announce_result: String,
    pub last_announce_succeeded: bool,
    pub last_announce_timed_out: bool,
    pub last_announce_time: i64,
    pub last_announce_peer_count: i64,
    pub next_announce_time: i64,
    pub scrape_state: i64,
    pub last_scrape_result: String,
    pub last_scrape_succeeded: bool,
    pub last_scrape_time: i64,
    pub next_scrape_time: i64,
    pub seeder_count: i64,
    pub leecher_count: i64,
    pub download_count: i64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct mockPeer {
    pub address: String,
    pub client_name: String,
    pub flag_str: String,
    pub progress: f64,
    pub rate_to_client: i64,
    pub rate_to_peer: i64,
    pub is_downloading_from: bool,
    pub is_uploading_to: bool,
    pub is_encrypted: bool,
    pub is_incoming: bool,
    pub is_utp: bool,
    pub port: i64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct mockTorrent {
    pub id: i64,
    pub name: String,
    pub hash_string: String,
    pub creator: String,
    pub total_size: i64,
    pub percent_done: f64,
    pub status: i64,
    pub rate_download: i64,
    pub rate_upload: i64,
    pub eta: i64,
    pub uploaded_ever: i64,
    pub downloaded_ever: i64,
    pub upload_ratio: f64,
    pub seconds_seeding: i64,
    pub seconds_downloading: i64,
    pub error: i64,
    pub error_string: String,
    pub labels: Option<Vec<String>>,
    pub queue_position: i64,
    pub peers_connected: i64,
    pub peers_sending_to_us: i64,
    pub peers_getting_from_us: i64,
    pub download_dir: String,
    pub added_date: i64,
    pub done_date: i64,
    pub activity_date: i64,
    pub start_date: i64,
    pub is_finished: bool,
    pub is_stalled: bool,
    pub is_private: bool,
    pub magnet_link: String,
    pub file_count: i64,
    pub have_valid: i64,
    pub have_unchecked: i64,
    pub comment: String,
    pub peer_limit: i64,
    pub sequential: bool,
    pub group: String,
    pub seed_idle_limit: i64,
    pub seed_idle_mode: i64,
    pub seed_ratio_limit: f64,
    pub seed_ratio_mode: i64,
    pub bandwidth_priority: i64,
    pub download_limited: bool,
    pub download_limit: i64,
    pub upload_limited: bool,
    pub upload_limit: i64,
    pub honors_session_limits: bool,
    pub recheck_progress: f64,

    pub files: Vec<mockFile>,
    pub file_stats: Vec<mockFileStat>,
    pub trackers: Vec<mockTracker>,
    pub tracker_stats: Vec<mockTrackerStat>,
    pub peers: Vec<mockPeer>,

    pub piece_count: i64,
    pub piece_size: i64,

    /// 模拟参数：目标速度（B/s），tick 时围绕其抖动。
    pub(crate) base_down: i64,
    pub(crate) base_up: i64,
}

impl mockTorrent {
    pub fn have_valid_calc(&self) -> i64 {
        (self.total_size as f64 * self.percent_done) as i64
    }

    pub fn left_until_done(&self) -> i64 {
        self.total_size - self.have_valid_calc()
    }

    pub fn size_when_done(&self) -> i64 {
        self.total_size
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct mockSession {
    pub download_dir: String,
    pub speed_limit_down: i64,
    pub speed_limit_down_on: bool,
    pub speed_limit_up: i64,
    pub speed_limit_up_on: bool,
    pub alt_speed_down: i64,
    pub alt_speed_up: i64,
    pub alt_speed_enabled: bool,
    pub peer_limit_global: i64,
    pub peer_port: i64,
    pub pex_enabled: bool,
    pub dht_enabled: bool,
    pub lpd_enabled: bool,
    pub utp_enabled: bool,
    pub encryption: String,
    pub seed_ratio_limit: f64,
    pub start_added: bool,
    pub download_queue_size: i64,
    pub download_queue_enabled: bool,
    pub seed_queue_size: i64,
    pub seed_queue_enabled: bool,
    pub blocklist_enabled: bool,
    pub blocklist_size: i64,
    pub cache_size_mb: i64,
    /// Extra 记录 session-set 收到的全部键值（含未建模的），session-get 叠加回显。
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct mockBandwidthGroup {
    pub name: String,
    pub down_kb: i64,
    pub up_kb: i64,
    pub down_enabled: bool,
    pub up_enabled: bool,
    pub honors_session_limits: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct StatsDetails {
    pub downloaded_bytes: i64,
    pub uploaded_bytes: i64,
    pub files_added: i64,
    pub seconds_active: i64,
    pub session_count: i64,
}

pub(crate) struct StoreInner {
    pub(crate) torrents: Vec<mockTorrent>,
    pub(crate) groups: HashMap<String, mockBandwidthGroup>,
    pub(crate) next_id: i64,
    pub(crate) session: mockSession,
    pub(crate) cumulative: StatsDetails,
    pub(crate) current: StatsDetails,
    pub(crate) rng: StdRng,
}

/// Store 持有 mock 全部可变状态；所有读写经内部锁串行化。
pub struct Store {
    inner: Mutex<StoreInner>,
}

fn default_session() -> mockSession {
    mockSession {
        download_dir: "/downloads".to_string(),
        speed_limit_down: 1000,
        speed_limit_down_on: false,
        speed_limit_up: 500,
        speed_limit_up_on: false,
        alt_speed_down: 200,
        alt_speed_up: 100,
        alt_speed_enabled: false,
        peer_limit_global: 200,
        peer_port: 51413,
        pex_enabled: true,
        dht_enabled: true,
        lpd_enabled: true,
        utp_enabled: true,
        encryption: "preferred".to_string(),
        seed_ratio_limit: 2.0,
        start_added: true,
        download_queue_size: 5,
        download_queue_enabled: true,
        seed_queue_size: 10,
        seed_queue_enabled: false,
        blocklist_enabled: false,
        blocklist_size: 12345,
        cache_size_mb: 64,
        extra: Map::new(),
    }
}

impl Store {
    /// 生成初始种子并返回就绪的 Store。
    pub fn new(seed_count: i64) -> Store {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let mut inner = StoreInner {
            torrents: Vec::new(),
            groups: HashMap::new(),
            next_id: 1,
            session: default_session(),
            cumulative: StatsDetails::default(),
            current: StatsDetails::default(),
            rng: StdRng::seed_from_u64(now),
        };
        seed::seed_torrents(&mut inner, seed_count);
        inner.current.session_count = 1;
        inner.cumulative.session_count = 1;
        Store {
            inner: Mutex::new(inner),
        }
    }

    /// 推进一次模拟（由 ticker 周期调用）。
    pub fn step(&self, dt: ChronoDuration) {
        let mut inner = self.inner.lock();
        let sec = dt.num_seconds().max(1);
        let now = chrono::Utc::now().timestamp();
        let mut down_bytes: i64 = 0;
        let mut up_bytes: i64 = 0;

        let StoreInner {
            torrents,
            rng,
            current,
            cumulative,
            ..
        } = &mut *inner;

        for t in torrents.iter_mut() {
            match t.status {
                ST_DOWNLOAD => {
                    let rate = cap_rate(jitter(rng, t.base_down), t.download_limited, t.download_limit);
                    t.rate_download = rate;
                    t.rate_upload = cap_rate(
                        jitter(rng, t.base_up / 4),
                        t.upload_limited,
                        t.upload_limit,
                    );
                    let added = rate * sec;
                    t.downloaded_ever += added;
                    t.have_valid += added;
                    t.seconds_downloading += sec;
                    t.activity_date = now;
                    if t.total_size > 0 {
                        t.percent_done = crate::trmock::util::clamp01(
                            t.have_valid as f64 / t.total_size as f64,
                        );
                    }
                    let left = t.left_until_done();
                    if rate > 0 {
                        t.eta = left / rate;
                    } else {
                        t.eta = -2;
                    }
                    if t.percent_done >= 1.0 {
                        t.percent_done = 1.0;
                        t.have_valid = t.total_size;
                        t.status = ST_SEED;
                        t.done_date = now;
                        t.is_finished = true;
                        t.eta = -1;
                        t.rate_download = 0;
                    }
                    down_bytes += added;
                    up_bytes += t.rate_upload * sec;
                }
                ST_SEED => {
                    let rate = cap_rate(jitter(rng, t.base_up), t.upload_limited, t.upload_limit);
                    t.rate_upload = rate;
                    t.rate_download = 0;
                    t.uploaded_ever += rate * sec;
                    t.seconds_seeding += sec;
                    t.activity_date = now;
                    if t.total_size > 0 {
                        t.upload_ratio = t.uploaded_ever as f64 / t.total_size as f64;
                    }
                    t.eta = -1;
                    up_bytes += rate * sec;
                }
                ST_CHECK => {
                    t.recheck_progress += sec as f64 / 10.0;
                    t.activity_date = now;
                    if t.recheck_progress >= 1.0 {
                        t.recheck_progress = 0.0;
                        if t.percent_done >= 1.0 {
                            t.status = ST_SEED;
                        } else {
                            t.status = ST_DOWNLOAD;
                        }
                    }
                }
                _ => {
                    t.rate_download = 0;
                    t.rate_upload = 0;
                }
            }
        }

        current.downloaded_bytes += down_bytes;
        current.uploaded_bytes += up_bytes;
        current.seconds_active += sec;
        cumulative.downloaded_bytes += down_bytes;
        cumulative.uploaded_bytes += up_bytes;
        cumulative.seconds_active += sec;
    }

    fn find_by_ids<'a>(&self, inner: &'a mut StoreInner, ids: &[i64]) -> Vec<&'a mut mockTorrent> {
        if ids.is_empty() {
            return inner.torrents.iter_mut().collect();
        }
        let set: std::collections::HashSet<&i64> = ids.iter().collect();
        inner
            .torrents
            .iter_mut()
            .filter(|t| set.contains(&t.id))
            .collect()
    }

    pub fn start(&self, ids: &[i64], _now: bool) {
        let mut inner = self.inner.lock();
        let now = chrono::Utc::now().timestamp();
        for t in self.find_by_ids(&mut inner, ids) {
            if t.error > 0 {
                t.error = 0;
                t.error_string = String::new();
            }
            if t.percent_done >= 1.0 {
                t.status = ST_SEED;
            } else {
                t.status = ST_DOWNLOAD;
                if t.eta < 0 {
                    t.eta = 0;
                }
            }
            t.start_date = now;
        }
    }

    pub fn stop(&self, ids: &[i64]) {
        let mut inner = self.inner.lock();
        for t in self.find_by_ids(&mut inner, ids) {
            t.status = ST_STOPPED;
            t.rate_download = 0;
            t.rate_upload = 0;
            t.eta = -1;
        }
    }

    pub fn verify(&self, ids: &[i64]) {
        let mut inner = self.inner.lock();
        for t in self.find_by_ids(&mut inner, ids) {
            t.status = ST_CHECK;
            t.recheck_progress = 0.0;
        }
    }

    pub fn reannounce(&self, ids: &[i64]) {
        let mut inner = self.inner.lock();
        let now = chrono::Utc::now().timestamp();
        for t in self.find_by_ids(&mut inner, ids) {
            for ts in t.tracker_stats.iter_mut() {
                ts.last_announce_time = now;
                ts.last_announce_succeeded = true;
                ts.last_announce_result = "Success".to_string();
            }
        }
    }

    pub fn remove(&self, ids: &[i64]) {
        let mut inner = self.inner.lock();
        let set: std::collections::HashSet<&i64> = ids.iter().collect();
        inner.torrents.retain(|t| !set.contains(&t.id));
    }

    fn add_locked(
        inner: &mut StoreInner,
        name: String,
        download_dir: String,
        paused: bool,
        labels: Vec<String>,
    ) -> mockTorrent {
        let now = chrono::Utc::now().timestamp();
        let id = inner.next_id;
        inner.next_id += 1;
        let size = 500 * 1024 * 1024 + inner.rng.gen_range(0..4 * 1024 * 1024 * 1024);
        let mut t = mockTorrent {
            id,
            name,
            hash_string: seed::fake_hash(&mut inner.rng),
            total_size: size,
            status: ST_DOWNLOAD,
            download_dir: download_dir,
            added_date: now,
            activity_date: now,
            start_date: now,
            labels: Some(labels),
            queue_position: inner.torrents.len() as i64,
            peer_limit: 60,
            base_down: 2 * 1024 * 1024 + inner.rng.gen_range(0..8 * 1024 * 1024),
            base_up: 256 * 1024 + inner.rng.gen_range(0..1024 * 1024),
            piece_count: size / (16 * 1024 * 1024) + 1,
            piece_size: 16 * 1024 * 1024,
            ..Default::default()
        };
        if t.download_dir.is_empty() {
            t.download_dir = inner.session.download_dir.clone();
        }
        if paused {
            t.status = ST_STOPPED;
        }
        t.files = vec![mockFile {
            name: t.name.clone(),
            length: size,
            bytes_completed: 0,
        }];
        t.file_stats = vec![mockFileStat {
            bytes_completed: 0,
            wanted: true,
            priority: 0,
        }];
        t.file_count = t.files.len() as i64;
        inner.torrents.push(t.clone());
        inner.current.files_added += 1;
        inner.cumulative.files_added += 1;
        t
    }

    /// 新增种子并返回用于 torrent-added 的精简 wire。
    pub fn add_wire(
        &self,
        name: String,
        download_dir: String,
        paused: bool,
        labels: Vec<String>,
    ) -> Value {
        let mut inner = self.inner.lock();
        let t = Self::add_locked(&mut inner, name, download_dir, paused, labels);
        wire::torrent_wire(
            &t,
            &[
                "id".to_string(),
                "name".to_string(),
                "hashString".to_string(),
                "totalSize".to_string(),
                "status".to_string(),
            ],
        )
    }

    /// 按 ids 过滤（空为全部）构造 torrent-get 的 wire 列表。
    pub fn torrents_wire(&self, ids: &[i64], fields: &[String]) -> Value {
        let inner = self.inner.lock();
        let list = if ids.is_empty() {
            inner.torrents.iter().collect::<Vec<_>>()
        } else {
            let set: std::collections::HashSet<&i64> = ids.iter().collect();
            inner.torrents.iter().filter(|t| set.contains(&t.id)).collect()
        };
        Value::Array(
            list.iter()
                .map(|t| wire::torrent_wire(*t, fields))
                .collect(),
        )
    }

    /// 复制 session（含 Extra 浅拷贝）后构造 session-get 的 wire。
    pub fn session_wire(&self, session_id: &str) -> Value {
        let inner = self.inner.lock();
        let extra: Map<String, Value> = inner.session.extra.clone();
        wire::session_wire(&inner.session, &extra, session_id)
    }

    /// 应用 torrent-set 的可识别字段。
    pub fn set(&self, ids: &[i64], fields: &Map<String, Value>) {
        let mut inner = self.inner.lock();
        for t in self.find_by_ids(&mut inner, ids) {
            if let Some(Value::Array(_)) = fields.get("labels") {
                t.labels = Some(crate::trmock::util::to_string_slice(
                    fields.get("labels").unwrap(),
                ));
            }
            if let (v, true) = num_field(fields, "queuePosition") {
                t.queue_position = v;
            }
            if let (v, true) = str_field(fields, "location") {
                t.download_dir = v;
            }
            if let (v, true) = num_field(fields, "bandwidthPriority") {
                t.bandwidth_priority = v;
            }
            if let (v, true) = num_field(fields, "downloadLimit") {
                t.download_limit = v;
            }
            if let (v, true) = bool_field(fields, "downloadLimited") {
                t.download_limited = v;
            }
            if let (v, true) = num_field(fields, "uploadLimit") {
                t.upload_limit = v;
            }
            if let (v, true) = bool_field(fields, "uploadLimited") {
                t.upload_limited = v;
            }
            if let (v, true) = bool_field(fields, "honorsSessionLimits") {
                t.honors_session_limits = v;
            }
            if let (v, true) = bool_field(fields, "sequential_download") {
                t.sequential = v;
            }
            if let (v, true) = str_field(fields, "group") {
                t.group = v;
            }
            if let (v, true) = num_field(fields, "peer-limit") {
                t.peer_limit = v;
            }
            if let (v, true) = float_field(fields, "seedRatioLimit") {
                t.seed_ratio_limit = v;
            }
            if let (v, true) = num_field(fields, "seedRatioMode") {
                t.seed_ratio_mode = v;
            }
            if let (v, true) = str_field(fields, "trackerList") {
                t.trackers = seed::trackers_from_list(&v);
                t.tracker_stats = seed::tracker_stats_from_trackers(&t.trackers);
            }
        }
    }

    pub fn set_location(&self, ids: &[i64], location: String) {
        let mut inner = self.inner.lock();
        for t in self.find_by_ids(&mut inner, ids) {
            t.download_dir = location.clone();
        }
    }

    pub fn rename_path(&self, ids: &[i64], path: String, name: String) {
        let mut inner = self.inner.lock();
        for t in self.find_by_ids(&mut inner, ids) {
            for f in t.files.iter_mut() {
                if f.name == path {
                    f.name = name.clone();
                }
            }
            if t.name == path {
                t.name = name.clone();
            }
        }
    }

    /// 队列位置调整：top/bottom 归边，up/down 与相邻非目标位互换；重排后重新编号。
    pub fn queue_move(&self, ids: &[i64], direction: &str) {
        let mut inner = self.inner.lock();
        if ids.is_empty() {
            return;
        }
        let targets: std::collections::HashSet<&i64> = ids.iter().collect();
        let mut ordered: Vec<&mut mockTorrent> = inner.torrents.iter_mut().collect();
        ordered.sort_by(|a, b| a.queue_position.cmp(&b.queue_position));

        match direction {
            "top" | "bottom" => {
                let mut rest: Vec<&mut mockTorrent> = Vec::new();
                let mut picked: Vec<&mut mockTorrent> = Vec::new();
                for t in ordered {
                    if targets.contains(&t.id) {
                        picked.push(t);
                    } else {
                        rest.push(t);
                    }
                }
                if direction == "top" {
                    ordered = picked;
                    ordered.append(&mut rest);
                } else {
                    ordered = rest;
                    ordered.append(&mut picked);
                }
            }
            "up" | "down" => {
                let mut moved: Vec<bool> = ordered.iter().map(|t| targets.contains(&t.id)).collect();
                if direction == "up" {
                    for i in 1..ordered.len() {
                        if moved[i] && !moved[i - 1] {
                            ordered.swap(i, i - 1);
                            moved.swap(i, i - 1);
                        }
                    }
                } else {
                    for i in (0..ordered.len().saturating_sub(1)).rev() {
                        if moved[i] && !moved[i + 1] {
                            ordered.swap(i, i + 1);
                            moved.swap(i, i + 1);
                        }
                    }
                }
            }
            _ => return,
        }

        for (i, t) in ordered.into_iter().enumerate() {
            t.queue_position = i as i64;
        }
    }

    /// session-set 不应改变的只读/派生键。
    const READONLY_KEYS: &'static [&'static str] = &[
        "fields",
        "session-id",
        "version",
        "rpc-version",
        "rpc-version-semver",
        "rpc-version-minimum",
        "config-dir",
        "units",
        "blocklist-size",
    ];

    /// 应用 session-set 的可识别键；全部键值另存入 Extra 供回显。
    pub fn set_session(&self, fields: &Map<String, Value>) {
        let mut inner = self.inner.lock();
        if let (v, true) = str_field(fields, "download-dir") {
            inner.session.download_dir = v;
        }
        if let (v, true) = num_field(fields, "speed-limit-down") {
            inner.session.speed_limit_down = v;
        }
        if let (v, true) = bool_field(fields, "speed-limit-down-enabled") {
            inner.session.speed_limit_down_on = v;
        }
        if let (v, true) = num_field(fields, "speed-limit-up") {
            inner.session.speed_limit_up = v;
        }
        if let (v, true) = bool_field(fields, "speed-limit-up-enabled") {
            inner.session.speed_limit_up_on = v;
        }
        if let (v, true) = bool_field(fields, "alt-speed-enabled") {
            inner.session.alt_speed_enabled = v;
        }
        if let (v, true) = num_field(fields, "peer-limit-global") {
            inner.session.peer_limit_global = v;
        }
        if let (v, true) = num_field(fields, "peer-port") {
            inner.session.peer_port = v;
        }
        if let (v, true) = bool_field(fields, "blocklist-enabled") {
            inner.session.blocklist_enabled = v;
        }
        for (k, v) in fields.iter() {
            if Self::READONLY_KEYS.contains(&k.as_str()) {
                continue;
            }
            inner.session.extra.insert(k.clone(), v.clone());
        }
    }

    /// group-get 的 wire 列表（真实 4.1.5 键）。
    pub fn groups_wire(&self, name: &str) -> Value {
        let inner = self.inner.lock();
        let mut names: Vec<&String> = inner
            .groups
            .keys()
            .filter(|n| name.is_empty() || n.as_str() == name)
            .collect();
        names.sort();
        let out: Vec<Value> = names
            .iter()
            .map(|n| {
                let g = &inner.groups[*n];
                let mut m = Map::new();
                m.insert("name".to_string(), Value::String(g.name.clone()));
                m.insert("speed-limit-down".to_string(), Value::from(g.down_kb));
                m.insert("speed-limit-up".to_string(), Value::from(g.up_kb));
                m.insert("speed-limit-down-enabled".to_string(), Value::Bool(g.down_enabled));
                m.insert("speed-limit-up-enabled".to_string(), Value::Bool(g.up_enabled));
                m.insert(
                    "honorsSessionLimits".to_string(),
                    Value::Bool(g.honors_session_limits),
                );
                Value::Object(m)
            })
            .collect();
        Value::Array(out)
    }

    /// 创建或更新带宽组；未传字段保持原值（新建组默认继承会话限速）。
    pub fn set_group(&self, name: &str, fields: &Map<String, Value>) {
        let mut inner = self.inner.lock();
        let g = inner.groups.entry(name.to_string()).or_insert_with(|| mockBandwidthGroup {
            name: name.to_string(),
            honors_session_limits: true,
            ..Default::default()
        });
        if let (v, true) = num_field(fields, "speed-limit-down") {
            g.down_kb = v;
        }
        if let (v, true) = num_field(fields, "speed-limit-up") {
            g.up_kb = v;
        }
        if let (v, true) = bool_field(fields, "speed-limit-down-enabled") {
            g.down_enabled = v;
        }
        if let (v, true) = bool_field(fields, "speed-limit-up-enabled") {
            g.up_enabled = v;
        }
        if let (v, true) = bool_field(fields, "honorsSessionLimits") {
            g.honors_session_limits = v;
        }
    }

    /// 返回一个增长后的规则数。
    pub fn blocklist_update(&self) -> i64 {
        let mut inner = self.inner.lock();
        inner.session.blocklist_size += 1000;
        inner.session.blocklist_size
    }

    /// session-stats：实时聚合当前状态与累计/当前统计。
    pub fn stats_wire(&self) -> Value {
        let inner = self.inner.lock();
        let mut active: i64 = 0;
        let mut paused: i64 = 0;
        let mut down: i64 = 0;
        let mut up: i64 = 0;
        for t in inner.torrents.iter() {
            match t.status {
                ST_DOWNLOAD | ST_SEED | ST_CHECK => active += 1,
                ST_STOPPED => paused += 1,
                _ => {}
            }
            down += t.rate_download;
            up += t.rate_upload;
        }
        let details = |d: &StatsDetails| {
            let mut m = Map::new();
            m.insert("downloadedBytes".to_string(), Value::from(d.downloaded_bytes));
            m.insert("uploadedBytes".to_string(), Value::from(d.uploaded_bytes));
            m.insert("filesAdded".to_string(), Value::from(d.files_added));
            m.insert("secondsActive".to_string(), Value::from(d.seconds_active));
            m.insert("sessionCount".to_string(), Value::from(d.session_count));
            Value::Object(m)
        };
        let mut m = Map::new();
        m.insert("activeTorrentCount".to_string(), Value::from(active));
        m.insert("downloadSpeed".to_string(), Value::from(down));
        m.insert("pausedTorrentCount".to_string(), Value::from(paused));
        m.insert("torrentCount".to_string(), Value::from(inner.torrents.len() as i64));
        m.insert("uploadSpeed".to_string(), Value::from(up));
        m.insert("cumulative-stats".to_string(), details(&inner.cumulative));
        m.insert("current-stats".to_string(), details(&inner.current));
        Value::Object(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trmock::util::cap_rate;

    #[test]
    fn cap_rate_respects_limit() {
        assert_eq!(cap_rate(200_000, true, 100), 100 * 1024);
        assert_eq!(cap_rate(50, true, 100), 50);
        assert_eq!(cap_rate(200_000, false, 100), 200_000);
        assert_eq!(cap_rate(200_000, true, 0), 200_000);
    }

    #[test]
    fn step_respects_upload_limit() {
        let store = Store::new(7);
        {
            let mut inner = store.inner.lock();
            for t in inner.torrents.iter_mut() {
                t.status = ST_STOPPED;
            }
            let down = &mut inner.torrents[0];
            down.status = ST_DOWNLOAD;
            down.percent_done = 0.1;
            down.have_valid = down.total_size / 10;
            down.base_down = 5 * 1024 * 1024;
            down.base_up = 5 * 1024 * 1024;
            down.upload_limited = true;
            down.upload_limit = 100;
            let seed = &mut inner.torrents[1];
            seed.status = ST_SEED;
            seed.base_up = 5 * 1024 * 1024;
            seed.upload_limited = true;
            seed.upload_limit = 200;
        }
        store.step(ChronoDuration::seconds(1));
        store.step(ChronoDuration::seconds(1));
        let inner = store.inner.lock();
        // 下载中与做种两种状态的上传速率都被单种 uploadLimit 压住。
        assert_eq!(inner.torrents[0].rate_upload, 100 * 1024);
        assert_eq!(inner.torrents[1].rate_upload, 200 * 1024);
    }
}
