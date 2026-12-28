//! 下载器后端管理：凭据热切换、多服务器聚合、按种子 ID 路由（迁移自 Go `internal/rpc/manager.go` / `router.go`）。

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use futures_util::stream::{self, StreamExt};
use parking_lot::{Mutex, RwLock};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use super::sanitize;
use super::transmission;
use crate::driver::{
    AddTorrentOptions, Backend, Kind, SessionPatch, TorrentFlagPatch, TorrentPatch,
};
use crate::models;

// ---------------------------------------------------------------------------
// 公开类型与常量
// ---------------------------------------------------------------------------

/// 聚合模式下种子 ID 的服务器编号位移（低 40 位放本地 ID）。
const ID_SHIFT: u32 = 40;
/// 本地 ID 上限（1 << 40）。
const MAX_LOCAL_ID: i64 = 1 << ID_SHIFT;

/// 表示聚合请求执行期间服务器拓扑发生变化，调用方应在下一轮重新拉取。
#[derive(Debug, thiserror::Error, Clone, Copy)]
#[error("下载器配置已变更，丢弃过期的聚合结果")]
pub struct ErrTargetsChanged;

/// 当前活动连接的凭据。
#[derive(Debug, Clone)]
pub struct Credentials {
    pub kind: Kind,
    pub url: String,
    pub user: String,
    pub pass: String,
}

/// 一台可聚合的下载器（来自持久化的服务器列表）。
#[derive(Debug, Clone)]
pub struct Target {
    pub server_id: String,
    pub index: i32,
    pub kind: Kind,
    pub name: String,
    pub url: String,
    pub user: String,
    pub pass: String,
    pub enabled: bool,
}

impl Target {
    /// 展示名（未命名时回落到「服务器 N」）。
    pub fn label(&self) -> String {
        if !self.name.is_empty() {
            self.name.clone()
        } else {
            format!("服务器 {}", self.index + 1)
        }
    }
}

/// 同一后端上的一批本地 ID。
pub struct IDGroup {
    pub backend: Arc<dyn Backend>,
    pub ids: Vec<i64>,
}

// ---------------------------------------------------------------------------
// 内部类型
// ---------------------------------------------------------------------------

struct Member {
    target: Target,
    backend: Arc<dyn Backend>,
}

/// 一次聚合飞行合并的共享结果。leader 任务写入后对所有等待者只读可见。
struct AggFlight {
    done: Arc<Notify>,
    result: Mutex<Option<FlightResult>>,
    version: u64,
}

/// flight 的最终结果：列表、拓扑版本与共享错误（非破坏性，所有等待者读到同一份）。
struct FlightResult {
    list: Arc<Vec<models::Torrent>>,
    fetched_version: u64,
    err: Option<String>,
}

struct ManagerInner {
    client: Arc<dyn Backend>,
    cred: Credentials,
    members: HashMap<i32, Arc<Member>>,
    agg_index: Vec<i32>,
    last_err: HashMap<i32, String>,
    last_seen: HashMap<i32, Instant>,
    agg_list: Option<Arc<Vec<models::Torrent>>>,
    agg_at: Option<Instant>,
    /// 单后端模式下按「后端快照指针 + 拓扑版本」缓存已打归属标签的快照，避免每次请求深拷贝整表。
    single_tag_cache: Option<(u64, i32, Arc<Vec<models::Torrent>>, Arc<Vec<models::Torrent>>)>,
    agg_flight: Option<Arc<AggFlight>>,
    target_version: u64,
}

/// 管理下载器后端实例，支持运行期热更新连接配置与多服务器聚合。
///
/// 内部状态经 `Arc<RwLock<_>>` 共享：飞行合并的 leader 在独立任务中执行，
/// 需要一份可 move 进任务的句柄，故派生 [`Clone`]（克隆共享同一把锁与状态）。
#[derive(Clone)]
pub struct Manager {
    inner: Arc<RwLock<ManagerInner>>,
}

// ---------------------------------------------------------------------------
// 后端构造与身份比对
// ---------------------------------------------------------------------------

fn new_backend(cred: &Credentials) -> Result<Arc<dyn Backend>, anyhow::Error> {
    // 凭据在此登记，后续错误文本回传时按值抹除（见 sanitize）。
    sanitize::register_secret(&[cred.pass.clone()]);
    match Kind::normalize(cred.kind.as_str()) {
        k if k == *crate::driver::KIND_QBITTORRENT => {
            let c = crate::qbittorrent::new(&cred.url, &cred.user, &cred.pass)?;
            Ok(Arc::new(c))
        }
        _ => {
            let c = transmission::Client::new(&cred.url, &cred.user, &cred.pass)?;
            Ok(Arc::new(c))
        }
    }
}

fn same_target(a: &Target, b: &Target) -> bool {
    a.kind == b.kind && a.url == b.url && a.user == b.user && a.pass == b.pass && a.enabled == b.enabled
}

fn same_backend(t: &Target, c: &Credentials) -> bool {
    t.url == c.url && t.user == c.user && t.kind == Kind::normalize(c.kind.as_str())
}

/// 优先使用持久化服务器 ID；旧调用方未提供 ID 时回退到配置摘要。
fn target_identity(t: &Target) -> String {
    if !t.server_id.is_empty() {
        return t.server_id.clone();
    }
    let mut hasher = Sha256::new();
    hasher.update(t.kind.as_str().as_bytes());
    hasher.update([0u8]);
    hasher.update(t.url.as_bytes());
    hasher.update([0u8]);
    hasher.update(t.user.as_bytes());
    let bytes: [u8; 32] = hasher.finalize().into();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------
// ID 编解码
// ---------------------------------------------------------------------------

/// 把某台服务器上的本地 ID 编码为面板全局 ID。
pub fn encode_id(idx: i32, local_id: i64) -> i64 {
    ((idx as i64 + 1) << ID_SHIFT) | (local_id & (MAX_LOCAL_ID - 1))
}

/// 把面板全局 ID 还原为「服务器索引 + 本地 ID」。
/// 未编码的 ID（低于位移量）返回 idx=-1，表示属于当前活动服务器。
pub fn decode_id(id: i64) -> (i32, i64) {
    if id < MAX_LOCAL_ID {
        return (-1, id);
    }
    (((id >> ID_SHIFT) as i32) - 1, id & (MAX_LOCAL_ID - 1))
}

// ---------------------------------------------------------------------------
// 构造
// ---------------------------------------------------------------------------

/// 创建 Manager 并初始化活动后端。
pub fn new_manager(cred: Credentials) -> Result<Manager, anyhow::Error> {
    let client = new_backend(&cred)?;
    Ok(Manager {
        inner: Arc::new(RwLock::new(ManagerInner {
            client,
            cred,
            members: HashMap::new(),
            agg_index: Vec::new(),
            last_err: HashMap::new(),
            last_seen: HashMap::new(),
            agg_list: None,
            agg_at: None,
            single_tag_cache: None,
            agg_flight: None,
            target_version: 0,
        })),
    })
}

/// 按凭据构造一个一次性后端，用于「保存前先探测连通性」。
pub fn new_probe(cred: Credentials) -> Result<Arc<dyn Backend>, anyhow::Error> {
    new_backend(&cred)
}

impl Manager {
    /// 获取当前活动后端。
    pub fn client(&self) -> Arc<dyn Backend> {
        self.inner.read().client.clone()
    }

    /// 使用新配置重建活动后端；凭据变了，缓存的成员实例整体作废。
    pub fn reconfigure(&self, cred: Credentials) -> Result<(), anyhow::Error> {
        let c = new_backend(&cred)?;
        let mut inner = self.inner.write();
        inner.client = c;
        inner.cred = cred;
        inner.members = HashMap::new();
        inner.last_err = HashMap::new();
        inner.agg_index = Vec::new();
        inner.agg_list = None;
        inner.agg_at = None;
        inner.target_version += 1;
        Ok(())
    }

    /// 返回当前活动连接配置。
    pub fn credentials(&self) -> Credentials {
        self.inner.read().cred.clone()
    }

    /// 同步参与聚合的服务器列表；索引/凭据变化的条目重建实例，其余沿用。
    pub fn set_targets(&self, targets: Vec<Target>) {
        let mut inner = self.inner.write();
        inner.last_err = HashMap::new();

        let mut old_by_server: HashMap<String, Arc<Member>> = HashMap::new();
        for old in inner.members.values() {
            if !old.target.server_id.is_empty() {
                old_by_server.insert(old.target.server_id.clone(), old.clone());
            }
        }
        let mut claimed: HashSet<*const Member> = HashSet::new();
        let mut next: HashMap<i32, Arc<Member>> = HashMap::new();
        let mut index: Vec<i32> = Vec::new();

        for t in targets {
            if !t.enabled || t.url.is_empty() {
                continue;
            }
            let idx = t.index;
            index.push(idx);

            let mut old = old_by_server.get(&t.server_id).cloned();
            if let Some(o) = &old {
                if claimed.contains(&Arc::as_ptr(o)) {
                    old = None;
                }
            }
            if old.is_none() {
                if let Some(fallback) = inner.members.get(&idx) {
                    if !claimed.contains(&Arc::as_ptr(fallback)) {
                        old = Some(fallback.clone());
                    }
                }
            }
            if let Some(o) = &old {
                if same_target(&o.target, &t) {
                    claimed.insert(Arc::as_ptr(o));
                    next.insert(idx, Arc::new(Member {
                        target: t,
                        backend: o.backend.clone(),
                    }));
                    inner.last_err.remove(&idx);
                    continue;
                }
            }
            match new_backend(&Credentials {
                kind: t.kind.clone(),
                url: t.url.clone(),
                user: t.user.clone(),
                pass: t.pass.clone(),
            }) {
                Ok(backend) => {
                    next.insert(idx, Arc::new(Member { target: t, backend }));
                }
                Err(e) => {
                    inner.last_err.insert(idx, e.to_string());
                }
            }
        }
        index.sort_unstable();
        let agg_index = if index.len() >= 2 { index.clone() } else { Vec::new() };
        inner.members = next;
        inner.agg_index = agg_index;
        inner.agg_list = None;
        inner.agg_at = None;
        inner.target_version += 1;
    }

    /// 是否开启了聚合视图。
    pub fn aggregate_enabled(&self) -> bool {
        !self.inner.read().agg_index.is_empty()
    }

    /// 参与聚合的服务器索引（有序副本）。
    pub fn aggregate_indexes(&self) -> Vec<i32> {
        self.inner.read().agg_index.clone()
    }

    /// 各成员最近一次准备失败的原因。
    pub fn aggregate_errors(&self) -> HashMap<i32, String> {
        self.inner.read().last_err.clone()
    }

    /// 取指定服务器索引的聚合成员后端（未聚合或不含该成员时返回 None）。
    pub fn backend_at(&self, idx: i32) -> Option<Arc<dyn Backend>> {
        self.inner.read().members.get(&idx).map(|m| m.backend.clone())
    }

    /// 按种子 ID 路由到对应后端，并返回该后端视角的本地 ID。
    /// 编码 ID 指向的服务器不可用时返回错误，绝不回落到活动服务器（fail closed）。
    pub fn backend_for(&self, id: i64) -> Result<(Arc<dyn Backend>, i64), anyhow::Error> {
        let (idx, local) = decode_id(id);
        if idx < 0 {
            return Ok((self.active_backend(), local));
        }
        let inner = self.inner.read();
        match inner.members.get(&idx) {
            Some(m) => Ok((m.backend.clone(), local)),
            None => bail!("种子 {id} 所属的服务器 {} 未启用或已移除", idx + 1),
        }
    }

    /// 把一批 ID 按目标后端分组（保持输入顺序）。
    pub fn group_ids(&self, ids: &[i64]) -> Result<Vec<IDGroup>, anyhow::Error> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut groups: Vec<IDGroup> = Vec::new();
        for id in ids {
            let (b, local) = self.backend_for(*id)?;
            let i = groups.iter().position(|g| Arc::ptr_eq(&g.backend, &b));
            match i {
                Some(i) => groups[i].ids.push(local),
                None => groups.push(IDGroup { backend: b, ids: vec![local] }),
            }
        }
        Ok(groups)
    }

    // ---- 快照与归属辅助 ----

    fn active_index(&self) -> i32 {
        let inner = self.inner.read();
        for (idx, mb) in &inner.members {
            if same_backend(&mb.target, &inner.cred) {
                return *idx;
            }
        }
        -1
    }

    fn target_at(&self, idx: i32) -> Target {
        let inner = self.inner.read();
        match inner.members.get(&idx) {
            Some(m) => m.target.clone(),
            None => Target {
                server_id: String::new(),
                index: idx,
                kind: inner.cred.kind.clone(),
                name: String::new(),
                url: String::new(),
                user: String::new(),
                pass: String::new(),
                enabled: false,
            },
        }
    }

    fn member_backends(&self) -> Vec<Arc<dyn Backend>> {
        let inner = self.inner.read();
        let mut out = Vec::new();
        for idx in &inner.agg_index {
            if let Some(m) = inner.members.get(idx) {
                out.push(m.backend.clone());
            }
        }
        out
    }

    /// 活动服务器对应的后端实例。聚合开启时返回 members 实例，避免 ID 映射表错配。
    pub fn active_backend(&self) -> Arc<dyn Backend> {
        let inner = self.inner.read();
        for mb in inner.members.values() {
            if same_backend(&mb.target, &inner.cred) {
                return mb.backend.clone();
            }
        }
        inner.client.clone()
    }

    fn tag_torrents_with_target(
        &self,
        list: &[models::Torrent],
        idx: i32,
        active: bool,
        t: &Target,
    ) -> Vec<models::Torrent> {
        // 归属身份 / 展示名 / 类型对整批种子恒定，先算一次，避免逐条重算摘要与字符串。
        let name = t.label();
        let identity = target_identity(t);
        let kind = t.kind.as_str().to_string();
        let mut out = Vec::with_capacity(list.len());
        for item in list {
            let mut cp = item.clone();
            if !active {
                cp.id = encode_id(idx, cp.id);
            }
            cp.server_index = Some(idx as i64);
            cp.server_key = identity.clone();
            cp.server_name = Some(name.clone());
            cp.kind = Some(kind.clone());
            out.push(cp);
        }
        out
    }

    /// 单后端模式：把驱动返回的共享快照打上归属标签。同一个后端快照 Arc 只复制一次，
    /// 后续命中直接共享 Arc（对齐 Go 对缓存的浅拷贝复用，同时保持输出字段完全一致）。
    fn tag_single_cached(
        &self,
        list: Arc<Vec<models::Torrent>>,
        version: u64,
    ) -> Arc<Vec<models::Torrent>> {
        let (idx, target) = {
            let inner = self.inner.read();
            let idx = inner
                .members
                .iter()
                .find(|(_, mb)| same_backend(&mb.target, &inner.cred))
                .map(|(i, _)| *i)
                .unwrap_or(-1);
            if idx < 0 {
                return list;
            }
            if let Some((v, i, src, tagged)) = inner.single_tag_cache.as_ref() {
                if *v == version && *i == idx && Arc::ptr_eq(src, &list) {
                    return tagged.clone();
                }
            }
            let target = match inner.members.get(&idx) {
                Some(m) => m.target.clone(),
                None => Target {
                    server_id: String::new(),
                    index: idx,
                    kind: inner.cred.kind.clone(),
                    name: String::new(),
                    url: String::new(),
                    user: String::new(),
                    pass: String::new(),
                    enabled: false,
                },
            };
            (idx, target)
        };
        let tagged = Arc::new(self.tag_torrents_with_target(list.as_slice(), idx, true, &target));
        let mut inner = self.inner.write();
        if inner.target_version == version {
            inner.single_tag_cache = Some((version, idx, list, tagged.clone()));
        }
        tagged
    }

    fn tag_one(&self, t: &mut models::Torrent, id: i64) {
        let mut idx: i32 = -1;
        if self.aggregate_enabled() {
            let (i, _) = decode_id(id);
            if i >= 0 {
                idx = i;
            }
        }
        if idx < 0 {
            idx = self.active_index();
        }
        if idx < 0 {
            return;
        }
        let target = self.target_at(idx);
        t.server_index = Some(idx as i64);
        t.server_key = target_identity(&target);
        t.server_name = Some(target.label());
        t.kind = Some(target.kind.as_str().to_string());
    }
}

// ---------------------------------------------------------------------------
// 聚合拉取与飞行合并
// ---------------------------------------------------------------------------

impl Manager {
    fn snapshot_version(&self) -> (Vec<i32>, HashMap<i32, Arc<Member>>, i32, u64) {
        let inner = self.inner.read();
        let indexes = inner.agg_index.clone();
        let mut members: HashMap<i32, Arc<Member>> = HashMap::new();
        let mut active_idx = -1;
        for idx in &indexes {
            if let Some(mb) = inner.members.get(idx) {
                members.insert(*idx, mb.clone());
                if active_idx < 0 && same_backend(&mb.target, &inner.cred) {
                    active_idx = *idx;
                }
            }
        }
        (indexes, members, active_idx, inner.target_version)
    }

    fn snapshot(&self) -> (Vec<i32>, HashMap<i32, Arc<Member>>, i32) {
        let (i, m, a, _) = self.snapshot_version();
        (i, m, a)
    }

    /// 并发拉取所有聚合成员的种子并合并为一张列表。
    pub async fn aggregate_torrents(&self) -> Result<Arc<Vec<models::Torrent>>, anyhow::Error> {
        let (list, _) = self.aggregate_torrents_version().await?;
        Ok(list)
    }

    async fn aggregate_torrents_version(
        &self,
    ) -> Result<(Arc<Vec<models::Torrent>>, u64), anyhow::Error> {
        let (indexes, members, active_idx, version) = self.snapshot_version();
        if indexes.is_empty() {
            let list = self.active_backend().get_torrents_fresh().await?;
            let tagged = self.tag_single_cached(list, version);
            if self.inner.read().target_version != version {
                return Err(ErrTargetsChanged.into());
            }
            return Ok((tagged, version));
        }

        let owned_indexes = indexes.clone();
        let tasks = owned_indexes.into_iter().enumerate().map(|(_i, idx)| {
            let mb = members.get(&idx).cloned();
            async move {
                let Some(mb) = mb else {
                    return (
                        idx,
                        Arc::new(Vec::new()),
                        Some(anyhow!("服务器 {} 未就绪", idx + 1)),
                        None,
                    );
                };
                let target = mb.target.clone();
                match mb.backend.get_torrents_fresh().await {
                    Ok(list) => (idx, list, None, Some(target)),
                    Err(e) => (idx, Arc::new(Vec::new()), Some(e), Some(target)),
                }
            }
        });
        let results: Vec<(
            i32,
            Arc<Vec<models::Torrent>>,
            Option<anyhow::Error>,
            Option<Target>,
        )> = stream::iter(tasks).buffer_unordered(8).collect().await;

        let mut inner = self.inner.write();
        if inner.target_version != version {
            return Err(ErrTargetsChanged.into());
        }
        let mut out: Vec<models::Torrent> = Vec::with_capacity(128);
        for (idx, list, err, target) in results {
            if let Some(e) = err {
                inner.last_err.insert(idx, e.to_string());
                tracing::warn!("聚合拉取失败，已跳过该服务器: server={} err={e}", idx + 1);
                continue;
            }
            inner.last_err.remove(&idx);
            inner.last_seen.insert(idx, Instant::now());
            if let Some(t) = target {
                out.extend(self.tag_torrents_with_target(list.as_slice(), idx, idx == active_idx, &t));
            }
        }
        Ok((Arc::new(out), version))
    }

    async fn aggregate_with_fetch(
        &self,
        version: u64,
    ) -> Result<(Arc<Vec<models::Torrent>>, u64), anyhow::Error> {
        let flight: Arc<AggFlight>;
        let start: bool;
        {
            let mut inner = self.inner.write();
            if inner.target_version != version {
                return Err(ErrTargetsChanged.into());
            }
            match &inner.agg_flight {
                Some(f) if f.version == version => {
                    flight = f.clone();
                    start = false;
                }
                _ => {
                    let f = Arc::new(AggFlight {
                        done: Arc::new(Notify::new()),
                        result: Mutex::new(None),
                        version,
                    });
                    inner.agg_flight = Some(f.clone());
                    flight = f;
                    start = true;
                }
            }
        }

        // leader 拉取在独立任务中执行，与调用者任务生命周期解耦：
        // 对照 Go `aggregateTorrentsWithFetch` 的 detached goroutine（Background + 15s 超时）。
        // 调用者任务被取消/断开不会拖垮共享刷新，等待者也不依赖 leader 任务存活。
        if start {
            let this = self.clone();
            let flight = flight.clone();
            tokio::spawn(async move {
                let fetched =
                    tokio::time::timeout(Duration::from_secs(15), this.aggregate_torrents_version())
                        .await;
                let (list, fetched_version, err) = match fetched {
                    Ok(Ok((l, v))) => (l, v, None),
                    Ok(Err(e)) => (Arc::new(Vec::new()), version, Some(e.to_string())),
                    Err(_) => (
                        Arc::new(Vec::new()),
                        version,
                        Some("获取聚合种子列表超时".to_string()),
                    ),
                };
                *flight.result.lock() = Some(FlightResult {
                    list,
                    fetched_version,
                    err,
                });
                {
                    let mut inner = this.inner.write();
                    if let Some(cur) = inner.agg_flight.as_ref() {
                        if Arc::ptr_eq(cur, &flight) {
                            inner.agg_flight = None;
                        }
                    }
                }
                flight.done.notify_waiters();
            });
        }

        // 等待共享结果。先查 `result` 再等通知：迟到到达的等待者读到已落定的结果即可返回，
        // 等价 Go 已关闭 channel 对迟到接收者立即放行的广播语义，避免在 Notify 上永久挂起。
        loop {
            {
                let guard = flight.result.lock();
                if let Some(r) = guard.as_ref() {
                    return match &r.err {
                        Some(e) => Err(anyhow!("{e}")),
                        None => Ok((r.list.clone(), r.fetched_version)),
                    };
                }
            }
            flight.done.notified().await;
        }
    }

    /// 写操作后丢弃聚合列表缓存，避免界面 5 秒内读回旧数据。
    fn drop_agg_cache(&self) {
        let mut inner = self.inner.write();
        inner.agg_list = None;
    }

    // ---- 种子列表（带聚合缓存与飞行合并） ----

    pub async fn get_torrents(&self) -> Result<Arc<Vec<models::Torrent>>, anyhow::Error> {
        let (aggregate, version, cached, at) = {
            let inner = self.inner.read();
            (
                !inner.agg_index.is_empty(),
                inner.target_version,
                inner.agg_list.clone(),
                inner.agg_at,
            )
        };
        if !aggregate {
            let list = self.active_backend().get_torrents().await?;
            let tagged = self.tag_single_cached(list, version);
            if self.inner.read().target_version != version {
                return Err(ErrTargetsChanged.into());
            }
            return Ok(tagged);
        }
        if let Some(list) = cached {
            if at.map_or(false, |t| t.elapsed() < Duration::from_secs(5)) {
                return Ok(list);
            }
        }
        let (fresh, fetched_version) = self.aggregate_with_fetch(version).await?;
        {
            let mut inner = self.inner.write();
            if inner.target_version != fetched_version || fetched_version != version {
                return Err(ErrTargetsChanged.into());
            }
            inner.agg_list = Some(fresh.clone());
            inner.agg_at = Some(Instant::now());
        }
        Ok(fresh)
    }

    pub async fn get_torrents_fresh(&self) -> Result<Arc<Vec<models::Torrent>>, anyhow::Error> {
        let (aggregate, version) = {
            let inner = self.inner.read();
            (!inner.agg_index.is_empty(), inner.target_version)
        };
        if !aggregate {
            let list = self.active_backend().get_torrents_fresh().await?;
            let tagged = self.tag_single_cached(list, version);
            if self.inner.read().target_version != version {
                return Err(ErrTargetsChanged.into());
            }
            return Ok(tagged);
        }
        let (fresh, fetched_version) = self.aggregate_with_fetch(version).await?;
        {
            let mut inner = self.inner.write();
            if inner.target_version != fetched_version || fetched_version != version {
                return Err(ErrTargetsChanged.into());
            }
            inner.agg_list = Some(fresh.clone());
            inner.agg_at = Some(Instant::now());
        }
        Ok(fresh)
    }

    pub async fn get_torrent_detail(
        &self,
        id: i64,
    ) -> Result<models::Torrent, anyhow::Error> {
        let (b, local) = self.backend_for(id)?;
        let mut t = b.get_torrent_detail(local).await?;
        t.id = id;
        self.tag_one(&mut t, id);
        Ok(t)
    }

    pub async fn get_torrent_sites(
        &self,
    ) -> Result<HashMap<i64, Vec<String>>, anyhow::Error> {
        let (indexes, members, active_idx) = self.snapshot();
        if indexes.is_empty() {
            return self.active_backend().get_torrent_sites().await;
        }
        let owned_indexes = indexes.clone();
        let tasks = owned_indexes.into_iter().map(|idx| {
            let mb = members.get(&idx).cloned();
            async move {
                let Some(mb) = mb else { return Vec::new(); };
                match mb.backend.get_torrent_sites().await {
                    Ok(sub) => {
                        let encoded = idx != active_idx;
                        sub.into_iter()
                            .map(|(id, sites)| {
                                if encoded {
                                    (encode_id(idx, id), sites)
                                } else {
                                    (id, sites)
                                }
                            })
                            .collect()
                    }
                    Err(_) => Vec::new(),
                }
            }
        });
        let per_member: Vec<Vec<(i64, Vec<String>)>> =
            stream::iter(tasks).buffer_unordered(8).collect().await;
        let mut out: HashMap<i64, Vec<String>> = HashMap::new();
        for pairs in per_member {
            for (id, sites) in pairs {
                out.insert(id, sites);
            }
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// 路由包装：会话级直通活动后端，种子级按 ID 分组分发
// ---------------------------------------------------------------------------

impl Manager {
    pub fn kind(&self) -> Kind {
        self.client().kind()
    }

    pub fn capabilities(&self) -> models::Capabilities {
        self.client().capabilities()
    }

    pub async fn settings_schema(&self) -> Vec<crate::driver::SettingsSection> {
        self.client().settings_schema().await
    }

    pub async fn ping(&self) -> Result<String, anyhow::Error> {
        self.client().ping().await
    }

    pub async fn get_session(&self) -> Result<models::Session, anyhow::Error> {
        self.client().get_session().await
    }

    pub async fn set_session(&self, patch: SessionPatch) -> Result<(), anyhow::Error> {
        self.client().set_session(patch).await
    }

    pub async fn test_port(&self) -> Result<bool, anyhow::Error> {
        self.client().test_port().await
    }

    pub async fn update_blocklist(&self) -> Result<i64, anyhow::Error> {
        self.client().update_blocklist().await
    }

    pub async fn get_free_space(&self, path: String) -> Result<(i64, i64), anyhow::Error> {
        self.client().get_free_space(path).await
    }

    pub async fn get_session_groups(
        &self,
    ) -> Result<Vec<models::BandwidthGroup>, anyhow::Error> {
        self.client().get_session_groups().await
    }

    pub async fn set_session_group(
        &self,
        name: String,
        fields: Map<String, Value>,
    ) -> Result<(), anyhow::Error> {
        self.client().set_session_group(name, fields).await
    }

    pub async fn system_command(&self, action: String) -> Result<(), anyhow::Error> {
        self.client().system_command(action).await
    }

    pub async fn add_torrent_by_file(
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
        self.client()
            .add_torrent_by_file(data, download_dir, paused, labels, priority, files_wanted, files_unwanted, opts)
            .await
    }

    pub async fn add_torrent_by_url(
        &self,
        link: String,
        download_dir: String,
        paused: bool,
        labels: Vec<String>,
        priority: Option<i64>,
        opts: Option<&AddTorrentOptions>,
    ) -> Result<i64, anyhow::Error> {
        self.client()
            .add_torrent_by_url(link, download_dir, paused, labels, priority, opts)
            .await
    }

    pub async fn raw_call(
        &self,
        method: &str,
        args: Map<String, Value>,
    ) -> Result<Map<String, Value>, anyhow::Error> {
        match self.active_backend().raw_call(method, args).await {
            Err(e) if e.downcast_ref::<crate::driver::ErrUnsupported>().is_some() => {
                bail!(
                    "原始 RPC 透传仅支持 Transmission，当前连接的是 {}",
                    self.client().kind().label()
                );
            }
            other => other,
        }
    }

    pub async fn get_session_stats(&self) -> Result<models::SessionStats, anyhow::Error> {
        let (indexes, members, _) = self.snapshot();
        if indexes.is_empty() {
            return self.active_backend().get_session_stats().await;
        }
        let owned_indexes = indexes.clone();
        let tasks = owned_indexes.into_iter().map(|idx| {
            let mb = members.get(&idx).cloned();
            async move {
                match mb {
                    Some(mb) => match mb.backend.get_session_stats().await {
                        Ok(st) => (idx, Some(st), None),
                        Err(e) => (idx, None, Some(e.to_string())),
                    },
                    None => (idx, None, Some("服务器未就绪".to_string())),
                }
            }
        });
        let results: Vec<(i32, Option<models::SessionStats>, Option<String>)> =
            stream::iter(tasks).buffer_unordered(8).collect().await;

        let total = results.len();
        let mut sum = models::SessionStats::default();
        let mut errs: Vec<String> = Vec::new();
        for (idx, st, err) in results {
            if let Some(e) = err {
                errs.push(format!("服务器{}: {e}", idx + 1));
                continue;
            }
            let st = st.expect("stats present");
            sum.active_torrent_count += st.active_torrent_count;
            sum.paused_torrent_count += st.paused_torrent_count;
            sum.torrent_count += st.torrent_count;
            sum.download_speed += st.download_speed;
            sum.upload_speed += st.upload_speed;
            sum.cumulative.downloaded_bytes += st.cumulative.downloaded_bytes;
            sum.cumulative.uploaded_bytes += st.cumulative.uploaded_bytes;
            sum.cumulative.files_added += st.cumulative.files_added;
            sum.cumulative.session_count += st.cumulative.session_count;
            sum.cumulative.seconds_active = sum.cumulative.seconds_active.max(st.cumulative.seconds_active);
            sum.current.downloaded_bytes += st.current.downloaded_bytes;
            sum.current.uploaded_bytes += st.current.uploaded_bytes;
            sum.current.files_added += st.current.files_added;
            sum.current.session_count += st.current.session_count;
            sum.current.seconds_active = sum.current.seconds_active.max(st.current.seconds_active);
        }
        if !errs.is_empty() && errs.len() == total {
            bail!("{}", errs.join("; "));
        }
        Ok(sum)
    }

    // ---- 种子级：按 ID 路由 ----

    async fn each_ids<F, Fut>(&self, ids: &[i64], f: F) -> Result<(), anyhow::Error>
    where
        F: Fn(Arc<dyn Backend>, Vec<i64>) -> Fut + Clone,
        Fut: Future<Output = Result<(), anyhow::Error>>,
    {
        if ids.is_empty() && !self.aggregate_enabled() {
            return f(self.active_backend(), Vec::new()).await;
        }
        if ids.is_empty() {
            let mut backends = self.member_backends();
            if backends.is_empty() {
                backends = vec![self.active_backend()];
            }
            let mut errs: Vec<String> = Vec::new();
            for b in backends {
                if let Err(e) = f(b, Vec::new()).await {
                    errs.push(e.to_string());
                }
            }
            if !errs.is_empty() {
                bail!("{}", errs.join("; "));
            }
            self.drop_agg_cache();
            return Ok(());
        }

        let groups = self.group_ids(ids)?;
        if groups.len() == 1 {
            let g = &groups[0];
            let r = f(g.backend.clone(), g.ids.clone()).await;
            if r.is_ok() {
                self.drop_agg_cache();
            }
            return r;
        }
        let tasks = groups.into_iter().map(|g| {
            let f = f.clone();
            async move { f(g.backend, g.ids).await }
        });
        let outs: Vec<Result<(), anyhow::Error>> =
            stream::iter(tasks).buffer_unordered(8).collect().await;
        let errs: Vec<String> = outs.into_iter().filter_map(|r| r.err().map(|e| e.to_string())).collect();
        if errs.is_empty() {
            self.drop_agg_cache();
            Ok(())
        } else {
            bail!("{}", errs.join("; "));
        }
    }

    pub async fn start_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        self.each_ids(&ids, |b, l| async move { b.start_torrents(l).await })
            .await
    }

    pub async fn start_torrents_now(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        self.each_ids(&ids, |b, l| async move { b.start_torrents_now(l).await })
            .await
    }

    pub async fn stop_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        self.each_ids(&ids, |b, l| async move { b.stop_torrents(l).await })
            .await
    }

    pub async fn verify_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        self.each_ids(&ids, |b, l| async move { b.verify_torrents(l).await })
            .await
    }

    pub async fn reannounce_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        self.each_ids(&ids, |b, l| async move { b.reannounce_torrents(l).await })
            .await
    }

    pub async fn remove_torrents(
        &self,
        ids: Vec<i64>,
        delete_data: bool,
    ) -> Result<(), anyhow::Error> {
        self.each_ids(&ids, |b, l| async move { b.remove_torrents(l, delete_data).await })
            .await
    }

    pub async fn set_torrent(
        &self,
        ids: Vec<i64>,
        patch: TorrentPatch,
    ) -> Result<(), anyhow::Error> {
        self.each_ids(&ids, |b, l| {
            let patch = patch.clone();
            async move { b.set_torrent(l, patch).await }
        })
        .await
    }

    pub async fn set_torrent_flags(
        &self,
        ids: Vec<i64>,
        flags: TorrentFlagPatch,
    ) -> Result<(), anyhow::Error> {
        self.each_ids(&ids, |b, l| {
            let flags = flags.clone();
            async move { b.set_torrent_flags(l, flags).await }
        })
        .await
    }

    pub async fn queue_move(
        &self,
        ids: Vec<i64>,
        direction: String,
    ) -> Result<(), anyhow::Error> {
        self.each_ids(&ids, |b, l| {
            let direction = direction.clone();
            async move { b.queue_move(l, direction).await }
        })
        .await
    }

    pub async fn set_torrent_location(
        &self,
        id: i64,
        location: String,
        r#move: bool,
    ) -> Result<(), anyhow::Error> {
        let (b, local) = self.backend_for(id)?;
        b.set_torrent_location(local, location, r#move).await
    }

    pub async fn rename_file(
        &self,
        id: i64,
        path: String,
        name: String,
    ) -> Result<(), anyhow::Error> {
        let (b, local) = self.backend_for(id)?;
        b.rename_file(local, path, name).await
    }

    pub async fn replace_tracker(
        &self,
        from: String,
        to: String,
        append_mode: bool,
    ) -> Result<(i64, Vec<String>), anyhow::Error> {
        if !self.aggregate_enabled() {
            return self.active_backend().replace_tracker(from, to, append_mode).await;
        }
        let backends = self.member_backends();
        let mut total: i64 = 0;
        let mut names: Vec<String> = Vec::new();
        let mut errs: Vec<String> = Vec::new();
        for b in backends {
            match b.replace_tracker(from.clone(), to.clone(), append_mode).await {
                Ok((n, ns)) => {
                    total += n;
                    names.extend(ns);
                }
                Err(e) => errs.push(e.to_string()),
            }
        }
        if !errs.is_empty() && errs.len() == self.member_backends().len() {
            bail!("{}", errs.join("; "));
        }
        // 去重并保留顺序，跳过空名。
        let mut seen: HashSet<String> = HashSet::new();
        let mut out: Vec<String> = Vec::new();
        for n in names {
            if n.is_empty() || !seen.insert(n.clone()) {
                continue;
            }
            out.push(n);
        }
        Ok((total, out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::Backend;
    use std::sync::atomic::{AtomicUsize, Ordering};

    enum MockOutcome {
        OkList(Vec<models::Torrent>),
        Err(String),
    }

    struct MockBackend {
        calls: AtomicUsize,
        outcome: Mutex<MockOutcome>,
    }

    impl MockBackend {
        fn new(outcome: MockOutcome) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                outcome: Mutex::new(outcome),
            }
        }

        async fn fetch(&self) -> Result<Vec<models::Torrent>, anyhow::Error> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            match &*self.outcome.lock() {
                MockOutcome::OkList(list) => Ok(list.clone()),
                MockOutcome::Err(e) => Err(anyhow!("{e}")),
            }
        }
    }

    #[async_trait::async_trait]
    impl Backend for MockBackend {
        fn kind(&self) -> Kind {
            Kind::normalize("transmission")
        }
        fn capabilities(&self) -> models::Capabilities {
            models::Capabilities::default()
        }
        async fn ping(&self) -> Result<String, anyhow::Error> {
            Ok("mock".into())
        }
        async fn get_torrents(&self) -> Result<Arc<Vec<models::Torrent>>, anyhow::Error> {
            self.fetch().await.map(Arc::new)
        }
        async fn get_torrents_fresh(&self) -> Result<Arc<Vec<models::Torrent>>, anyhow::Error> {
            self.fetch().await.map(Arc::new)
        }
        async fn get_torrent_detail(&self, _id: i64) -> Result<models::Torrent, anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn get_torrent_sites(
            &self,
        ) -> Result<HashMap<i64, Vec<String>>, anyhow::Error> {
            Ok(HashMap::new())
        }
        async fn add_torrent_by_file(
            &self,
            _data: Vec<u8>,
            _download_dir: String,
            _paused: bool,
            _labels: Vec<String>,
            _priority: Option<i64>,
            _files_wanted: Vec<i64>,
            _files_unwanted: Vec<i64>,
            _opts: Option<&AddTorrentOptions>,
        ) -> Result<i64, anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn add_torrent_by_url(
            &self,
            _link: String,
            _download_dir: String,
            _paused: bool,
            _labels: Vec<String>,
            _priority: Option<i64>,
            _opts: Option<&AddTorrentOptions>,
        ) -> Result<i64, anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn start_torrents(&self, _ids: Vec<i64>) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn start_torrents_now(&self, _ids: Vec<i64>) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn stop_torrents(&self, _ids: Vec<i64>) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn verify_torrents(&self, _ids: Vec<i64>) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn reannounce_torrents(&self, _ids: Vec<i64>) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn remove_torrents(
            &self,
            _ids: Vec<i64>,
            _delete_data: bool,
        ) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn set_torrent(
            &self,
            _ids: Vec<i64>,
            _patch: TorrentPatch,
        ) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn set_torrent_flags(
            &self,
            _ids: Vec<i64>,
            _flags: TorrentFlagPatch,
        ) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn set_torrent_location(
            &self,
            _id: i64,
            _location: String,
            _move: bool,
        ) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn queue_move(
            &self,
            _ids: Vec<i64>,
            _direction: String,
        ) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn rename_file(
            &self,
            _id: i64,
            _path: String,
            _name: String,
        ) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn replace_tracker(
            &self,
            _from: String,
            _to: String,
            _append_mode: bool,
        ) -> Result<(i64, Vec<String>), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn get_session(&self) -> Result<models::Session, anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn set_session(&self, _patch: SessionPatch) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn settings_schema(&self) -> Vec<crate::driver::SettingsSection> {
            Vec::new()
        }
        async fn get_session_stats(&self) -> Result<models::SessionStats, anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn test_port(&self) -> Result<bool, anyhow::Error> {
            Ok(false)
        }
        async fn update_blocklist(&self) -> Result<i64, anyhow::Error> {
            Ok(0)
        }
        async fn get_free_space(
            &self,
            _path: String,
        ) -> Result<(i64, i64), anyhow::Error> {
            Ok((0, 0))
        }
        async fn get_session_groups(
            &self,
        ) -> Result<Vec<models::BandwidthGroup>, anyhow::Error> {
            Ok(Vec::new())
        }
        async fn set_session_group(
            &self,
            _name: String,
            _fields: Map<String, Value>,
        ) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
        async fn system_command(&self, _action: String) -> Result<(), anyhow::Error> {
            bail!("mock 不支持")
        }
    }

    fn mock_target(idx: i32) -> Target {
        Target {
            server_id: format!("s{idx}"),
            index: idx,
            kind: Kind::normalize("transmission"),
            name: format!("服务器{idx}"),
            url: "http://127.0.0.1:1/transmission/rpc".into(),
            user: String::new(),
            pass: String::new(),
            enabled: true,
        }
    }

    fn new_for_test(
        members: HashMap<i32, Arc<Member>>,
        agg_index: Vec<i32>,
    ) -> Manager {
        let client = members
            .values()
            .next()
            .map(|m| m.backend.clone())
            .unwrap_or_else(|| {
                Arc::new(MockBackend::new(MockOutcome::Err("none".into())))
                    as Arc<dyn Backend>
            });
        let cred = Credentials {
            kind: Kind::normalize("transmission"),
            url: "http://127.0.0.1:1/transmission/rpc".into(),
            user: String::new(),
            pass: String::new(),
        };
        Manager {
            inner: Arc::new(RwLock::new(ManagerInner {
                client,
                cred,
                members,
                agg_index,
                last_err: HashMap::new(),
                last_seen: HashMap::new(),
                agg_list: None,
                agg_at: None,
                single_tag_cache: None,
                agg_flight: None,
                target_version: 0,
            })),
        }
    }

    #[tokio::test]
    async fn aggregate_flight_leader_serves_waiters_without_refetch() {
        // RPC-001：flight leader 在独立任务中执行（detached），为所有等待者服务；
        // 等待者不重复打后端，两个成员各由 leader 拉取一次，共 2 次调用。
        // RPC-002：共享结果对等待者只读可见；错误以 clone() 非破坏性读取，不 take() 消费。
        let mock = Arc::new(MockBackend::new(MockOutcome::OkList(vec![models::Torrent {
            id: 1,
            name: "t".into(),
            ..Default::default()
        }])));
        let members = HashMap::from([
            (0i32, Arc::new(Member { target: mock_target(0), backend: mock.clone() })),
            (1i32, Arc::new(Member { target: mock_target(1), backend: mock.clone() })),
        ]);
        let mgr = new_for_test(members, vec![0, 1]);

        let before = mock.calls.load(Ordering::Relaxed);
        let mut tasks = Vec::new();
        for _ in 0..3 {
            let m = mgr.clone();
            tasks.push(tokio::spawn(async move { m.get_torrents_fresh().await }));
        }
        let mut names = Vec::new();
        for t in tasks {
            let got = t.await.unwrap();
            assert!(got.is_ok(), "等待者应共享 leader 结果");
            names.extend(got.unwrap().iter().map(|t| t.name.clone()));
        }
        assert_eq!(names.len(), 6, "三个等待者都应拿到两个聚合成员的结果");
        let after = mock.calls.load(Ordering::Relaxed);
        assert_eq!(after - before, 2, "等待者不应重复请求后端");
    }
}
