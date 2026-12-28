//! qBittorrent Web API v2 客户端，迁移自 Go `internal/qbittorrent`。
//!
//! 认证双通道：
//!   - API Key：qBittorrent ≥ 5.2.0（WebAPI ≥ 2.14.1），密码形如 `qbt_xxxx`（32 位）
//!     时走 `Authorization: Bearer`，不再依赖 cookie；
//!   - 用户名 + 密码：`/api/v2/auth/login` 取 SID cookie，过期（403）自动重登一次。
//!
//! 与 Transmission 的两个关键差异在此抹平：
//!  1. 主键：qBittorrent 用 infohash 寻址，面板统一用 int64 ID，由 FNV-1a 做
//!     确定性 hash→ID 映射（进程重启后同一 hash 仍是同一 ID）；
//!  2. 单位：面板统一 KB/s，qBittorrent Web API 用 bytes/s，换算集中在 mapper。

pub(crate) mod client;
pub(crate) mod compat;
pub(crate) mod mapper;
pub(crate) mod qbprefs;
pub(crate) mod session;
pub(crate) mod torrent;
pub(crate) mod types;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use parking_lot::{Mutex, RwLock};
use reqwest::header::HeaderValue;
use serde_json::{Map, Value};

use crate::driver::{
    AddTorrentOptions, Backend, Kind, SettingsSection, SessionPatch, TorrentFlagPatch,
    TorrentPatch,
};
use crate::models;

// ---------------------------------------------------------------------------
// 内部可变状态
// ---------------------------------------------------------------------------

/// 列表刷新合并飞行记录（对应 Go `torrentListFlight`）。
struct Flight {
    done: Arc<tokio::sync::Notify>,
    result: Mutex<Option<FlightResult>>,
    epoch: Mutex<u64>,
    #[allow(dead_code)]
    force: bool,
    next: Mutex<Option<Arc<Flight>>>,
}

/// flight 最终结果：列表与共享错误（leader 写入一次，等待者只读可见）。
struct FlightResult {
    list: Option<Arc<Vec<models::Torrent>>>,
    err: Option<String>,
}

impl Flight {
    fn new(force: bool, epoch: u64) -> Self {
        Self {
            done: Arc::new(tokio::sync::Notify::new()),
            result: Mutex::new(None),
            epoch: Mutex::new(epoch),
            force,
            next: Mutex::new(None),
        }
    }
}

/// 列表缓存状态（与 Transmission 侧同一策略：写操作后作废）。
struct ListState {
    cache: Option<Arc<Vec<models::Torrent>>>,
    cached_at: Option<Instant>,
    epoch: u64,
    flight: Option<Arc<Flight>>,
}

#[derive(Default)]
struct AlltimeCache {
    at: Option<Instant>,
    dl: i64,
    ul: i64,
}

/// 单个种子的 Tracker 列表缓存：同时记录拉取时刻，按条目 TTL 刷新。
struct TrackerCacheEntry {
    list: Vec<types::TorrentTracker>,
    fetched_at: Instant,
}

#[derive(Default)]
struct TrackerCache {
    trackers: HashMap<String, TrackerCacheEntry>,
}

#[derive(Default)]
struct CompatCache {
    webapi_major: i32,
    webapi_minor: i32,
    webapi_known: bool,
    server_major: i32,
    server_major_known: bool,
}

/// qBittorrent Web API 客户端。
pub struct Client {
    base: String,
    /// `{base}/api/v2/` 前缀，避免每个请求重复拼 URL。
    base_api: String,
    origin: HeaderValue,
    referer: HeaderValue,
    bearer: Option<HeaderValue>,
    user: String,
    pass: String,
    api_key: String,
    http: reqwest::Client,

    /// 登录互斥锁：贯穿整个登录 HTTP 流程（tokio Mutex，守卫可跨 await），
    /// 对齐 Go loginMu 串行化，避免并发首登录重复打 auth 端点 / SID 最后写覆盖。
    login_mu: tokio::sync::Mutex<()>,
    logged_in: RwLock<bool>,
    /// 预构造的 SID Cookie 头值；登录成功后一次性构造，请求路径只做廉价克隆。
    sid: RwLock<Option<HeaderValue>>,

    hash_to_id: RwLock<HashMap<String, i64>>,
    id_to_hash: RwLock<HashMap<i64, String>>,

    list_mu: Mutex<ListState>,
    alltime_mu: RwLock<AlltimeCache>,

    cat_mu: RwLock<HashMap<String, String>>,
    tracker_mu: RwLock<TrackerCache>,

    gone_mu: RwLock<HashMap<String, Instant>>,
    compat_mu: Mutex<CompatCache>,
}

/// 构造客户端。规范化 WebUI 地址；密码为 `qbt_` 前缀共 32 位时按 5.2 API Key 处理。
pub fn new(raw_url: &str, user: &str, pass: &str) -> anyhow::Result<Client> {
    let base = client::normalize_base(raw_url)?;
    let http = client::build_http_client()?;
    let api_key = if client::is_api_key(pass) {
        pass.to_string()
    } else {
        String::new()
    };
    let base_api = format!("{base}/api/v2/");
    let origin = HeaderValue::from_str(&base).unwrap_or_else(|_| HeaderValue::from_static(""));
    let referer = HeaderValue::from_str(&format!("{base}/")).unwrap_or_else(|_| HeaderValue::from_static(""));
    let bearer = if !api_key.is_empty() {
        HeaderValue::from_str(&format!("Bearer {api_key}")).ok()
    } else {
        None
    };
    Ok(Client {
        base,
        base_api,
        origin,
        referer,
        bearer,
        user: user.to_string(),
        pass: pass.to_string(),
        api_key,
        http,
        login_mu: tokio::sync::Mutex::new(()),
        logged_in: RwLock::new(false),
        sid: RwLock::new(None),
        hash_to_id: RwLock::new(HashMap::new()),
        id_to_hash: RwLock::new(HashMap::new()),
        list_mu: Mutex::new(ListState {
            cache: None,
            cached_at: None,
            epoch: 0,
            flight: None,
        }),
        alltime_mu: RwLock::new(AlltimeCache::default()),
        cat_mu: RwLock::new(HashMap::new()),
        tracker_mu: RwLock::new(TrackerCache::default()),
        gone_mu: RwLock::new(HashMap::new()),
        compat_mu: Mutex::new(CompatCache::default()),
    })
}

// ---------------------------------------------------------------------------
// ID 映射（FNV-1a 64 确定性）
// ---------------------------------------------------------------------------

const MAX_LOCAL_ID: i64 = 1 << 40;

fn fnv1a64(s: &str) -> u64 {
    const OFFSET: u64 = 14695981039346656037;
    const PRIME: u64 = 1099511628211;
    let mut h = OFFSET;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(PRIME);
    }
    h
}

impl Client {
    /// infohash → 面板 int64 ID。
    pub fn id_for(&self, hash: &str) -> i64 {
        if hash.is_empty() {
            return 0;
        }
        if let Some(id) = self.hash_to_id.read().get(hash) {
            return *id;
        }
        self.assign_id(hash)
    }

    /// 面板 ID → infohash（空串表示未知）。
    pub fn hash_for(&self, id: i64) -> String {
        self.id_to_hash
            .read()
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }

    /// 该种子记录的分类。
    pub fn category_of(&self, hash: &str) -> String {
        self.cat_mu
            .read()
            .get(hash)
            .cloned()
            .unwrap_or_default()
    }

    fn assign_id(&self, hash: &str) -> i64 {
        let mut h2i = self.hash_to_id.write();
        if let Some(id) = h2i.get(hash) {
            return *id;
        }
        let mut id = i64::try_from(fnv1a64(hash) & (MAX_LOCAL_ID as u64 - 1)).unwrap_or(1);
        if id == 0 {
            id = 1;
        }
        let mut i2h = self.id_to_hash.write();
        // 极小概率碰撞：线性探测到空闲槽
        for i in 0.. {
            let mut cand = id + i;
            if cand >= MAX_LOCAL_ID {
                cand %= MAX_LOCAL_ID - 1;
                if cand == 0 {
                    cand = 1;
                }
            }
            match i2h.get(&cand) {
                None => {
                    id = cand;
                    break;
                }
                Some(other) if other == hash => {
                    id = cand;
                    break;
                }
                _ => continue,
            }
        }
        h2i.insert(hash.to_string(), id);
        i2h.insert(id, hash.to_string());
        id
    }

    pub(crate) fn sync_ids(&self, hashes: &[String]) {
        for h in hashes {
            if h.is_empty() {
                continue;
            }
            if !self.hash_to_id.read().contains_key(h) {
                self.assign_id(h);
            }
        }
    }

    /// 校验这批 ID 都能解析出 hash。
    pub(crate) fn require_hashes(&self, ids: &[i64]) -> anyhow::Result<String> {
        if ids.is_empty() {
            return Ok("all".to_string());
        }
        let mut parts: Vec<String> = Vec::with_capacity(ids.len());
        for id in ids {
            let h = self.hash_for(*id);
            if h.is_empty() {
                anyhow::bail!("种子 {id} 不存在（可能已删除，请刷新列表）");
            }
            parts.push(h);
        }
        Ok(parts.join("|"))
    }

    pub(crate) fn remember_category(&self, hash: &str, category: &str) {
        // 读锁先比对：未变化（含「本就为空」）时跳过写锁，减少刷新路径上的写锁竞争。
        if self.cat_mu.read().get(hash).map(String::as_str) == Some(category) {
            return;
        }
        let mut cat = self.cat_mu.write();
        if category.is_empty() {
            cat.remove(hash);
        } else {
            cat.insert(hash.to_string(), category.to_string());
        }
    }
}

// ---------------------------------------------------------------------------
// Backend 实现
// ---------------------------------------------------------------------------

#[async_trait]
impl Backend for Client {
    fn kind(&self) -> Kind {
        crate::driver::KIND_QBITTORRENT.clone()
    }

    fn capabilities(&self) -> models::Capabilities {
        mapper::capabilities()
    }

    async fn ping(&self) -> Result<String, anyhow::Error> {
        session::ping(self).await
    }

    async fn get_torrents(&self) -> Result<Arc<Vec<models::Torrent>>, anyhow::Error> {
        torrent::get_torrents(self, false).await
    }

    async fn get_torrents_fresh(&self) -> Result<Arc<Vec<models::Torrent>>, anyhow::Error> {
        torrent::get_torrents(self, true).await
    }

    async fn get_torrent_detail(&self, id: i64) -> Result<models::Torrent, anyhow::Error> {
        torrent::get_torrent_detail(self, id).await
    }

    async fn get_torrent_sites(
        &self,
    ) -> Result<HashMap<i64, Vec<String>>, anyhow::Error> {
        torrent::get_torrent_sites(self).await
    }

    async fn add_torrent_by_file(
        &self,
        data: Vec<u8>,
        download_dir: String,
        paused: bool,
        labels: Vec<String>,
        priority: Option<i64>,
        files_wanted: Vec<i64>,
        files_unwanted: Vec<i64>,
        opts: Option<&AddTorrentOptions>,
    ) -> Result<i64, anyhow::Error> {
        torrent::add_torrent_by_file(
            self,
            data,
            download_dir,
            paused,
            labels,
            priority,
            files_wanted,
            files_unwanted,
            opts,
        )
        .await
    }

    async fn add_torrent_by_url(
        &self,
        link: String,
        download_dir: String,
        paused: bool,
        labels: Vec<String>,
        priority: Option<i64>,
        opts: Option<&AddTorrentOptions>,
    ) -> Result<i64, anyhow::Error> {
        torrent::add_torrent_by_url(self, link, download_dir, paused, labels, priority, opts)
            .await
    }

    async fn start_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        torrent::start_torrents(self, &ids).await
    }

    async fn start_torrents_now(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        torrent::start_torrents_now(self, &ids).await
    }

    async fn stop_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        torrent::stop_torrents(self, &ids).await
    }

    async fn verify_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        torrent::verify_torrents(self, &ids).await
    }

    async fn reannounce_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        torrent::reannounce_torrents(self, &ids).await
    }

    async fn remove_torrents(
        &self,
        ids: Vec<i64>,
        delete_data: bool,
    ) -> Result<(), anyhow::Error> {
        torrent::remove_torrents(self, &ids, delete_data).await
    }

    async fn set_torrent(
        &self,
        ids: Vec<i64>,
        patch: TorrentPatch,
    ) -> Result<(), anyhow::Error> {
        torrent::set_torrent(self, &ids, patch).await
    }

    async fn set_torrent_flags(
        &self,
        ids: Vec<i64>,
        flags: TorrentFlagPatch,
    ) -> Result<(), anyhow::Error> {
        torrent::set_torrent_flags(self, &ids, flags).await
    }

    async fn set_torrent_location(
        &self,
        id: i64,
        location: String,
        r#move: bool,
    ) -> Result<(), anyhow::Error> {
        torrent::set_torrent_location(self, id, location, r#move).await
    }

    async fn queue_move(&self, ids: Vec<i64>, direction: String) -> Result<(), anyhow::Error> {
        torrent::queue_move(self, &ids, &direction).await
    }

    async fn rename_file(
        &self,
        id: i64,
        path: String,
        name: String,
    ) -> Result<(), anyhow::Error> {
        torrent::rename_file(self, id, path, name).await
    }

    async fn replace_tracker(
        &self,
        from: String,
        to: String,
        append_mode: bool,
    ) -> Result<(i64, Vec<String>), anyhow::Error> {
        torrent::replace_tracker(self, &from, &to, append_mode).await
    }

    async fn get_session(&self) -> Result<models::Session, anyhow::Error> {
        session::get_session(self).await
    }

    async fn set_session(&self, patch: SessionPatch) -> Result<(), anyhow::Error> {
        session::set_session(self, patch).await
    }

    async fn settings_schema(&self) -> Vec<SettingsSection> {
        qbprefs::settings_schema(self)
    }

    async fn get_session_stats(&self) -> Result<models::SessionStats, anyhow::Error> {
        session::get_session_stats(self).await
    }

    async fn test_port(&self) -> Result<bool, anyhow::Error> {
        session::test_port(self).await
    }

    async fn update_blocklist(&self) -> Result<i64, anyhow::Error> {
        session::update_blocklist(self).await
    }

    async fn get_free_space(&self, path: String) -> Result<(i64, i64), anyhow::Error> {
        session::get_free_space(self, &path).await
    }

    async fn get_session_groups(
        &self,
    ) -> Result<Vec<models::BandwidthGroup>, anyhow::Error> {
        session::get_session_groups(self).await
    }

    async fn set_session_group(
        &self,
        name: String,
        fields: Map<String, Value>,
    ) -> Result<(), anyhow::Error> {
        session::set_session_group(self, &name, fields).await
    }

    async fn system_command(&self, action: String) -> Result<(), anyhow::Error> {
        session::system_command(self, &action).await
    }
}

// 保留 Go 导出名，便于其它模块按习惯调用。
impl Client {
    /// Web API 版本（诊断用）。
    pub async fn webapi_version(&self) -> anyhow::Result<String> {
        self.get_text("app/webapiVersion").await
    }
}
