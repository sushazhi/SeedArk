//! Go `internal/speedpolicy` 的等价 Rust 迁移。
//!
//! 组内总限速引擎：把规则设定的组总上限摊到组内运行种子上。用户单独限速过、
//! 或跟随全局限速的种子视为「手动固定」：引擎不覆盖它，仅把其当前占用从组
//! 预算中扣除；引擎自己写入的限速持久化在状态里，重启后仍能区分「引擎设定」
//! 与「用户手动设定」并在需要时安全释放。

use anyhow::{anyhow, Result as AnyResult};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{oneshot, Semaphore};

use crate::driver::{Kind, TorrentPatch};
use crate::models;
use crate::rpc::{decode_id, Manager};
use crate::state::{
    SpeedApplied, SpeedPolicyRule, State, Store, SPEED_DIRECTION_DOWN, SPEED_DIRECTION_UP,
};

/// 引擎节奏：组内限速要求比做种策略更快收敛，种子开始/完成、用户调整规则后
/// 都能在 10s 内重新分配。
const TICK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);
/// 站点名映射（一次全量 RPC）的本地缓存时长。
const SITES_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(60);
/// 组内单种至少分到的余量（KB/s）。剩余不足均分时给 1KB/s 保活，
/// 避免分配 0 把仍在跑的任务完全掐死。
const MIN_SHARE_KB: i64 = 1;

const DIRS: [&str; 2] = [SPEED_DIRECTION_DOWN, SPEED_DIRECTION_UP];

/// 排队中的执行被取消（对应 Go `context.Canceled`）。
#[derive(Debug, thiserror::Error)]
#[error("context canceled")]
pub struct ErrCanceled;

/// 站点名映射缓存。
#[derive(Default)]
struct SiteCache {
    map: Option<(HashMap<i64, Vec<String>>, Instant)>,
}

/// 一轮限速计算的统计，供「立即执行」接口回显。
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Result {
    /// 引擎开关且存在启用规则
    #[serde(rename = "enabled")]
    pub enabled: bool,
    /// 引擎需要接管的种子数（含已一致无需下发的）
    #[serde(rename = "matched")]
    pub matched: i32,
    /// 实际新下发 / 变更限速的种子数
    #[serde(rename = "applied")]
    pub applied: i32,
    /// 释放了引擎先前限速的种子数
    #[serde(rename = "released")]
    pub released: i32,
    /// 下发失败的种子数
    #[serde(rename = "failed")]
    pub failed: i32,
    /// 接管表未能写入磁盘（重启后可能重复下发或漏释放）
    #[serde(rename = "persistFailed")]
    pub persist_failed: bool,
}

/// 组内总限速引擎。
pub struct Service {
    manager: Arc<Manager>,
    store: Arc<Store>,
    /// 串行化一轮计算；等待者可响应取消。
    tick_sem: Arc<Semaphore>,
    site: Mutex<SiteCache>,
}

impl Service {
    /// 创建组内总限速引擎。
    pub fn new(manager: Arc<Manager>, store: Arc<Store>) -> Self {
        Self {
            manager,
            store,
            tick_sem: Arc::new(Semaphore::new(1)),
            site: Mutex::new(SiteCache::default()),
        }
    }

    /// 后台循环。`cancel` 触发后退出。
    pub async fn run(&self, mut cancel: oneshot::Receiver<()>) {
        if !self.manager.capabilities().honors_session_limits {
            tracing::info!("组内总限速引擎已启动（当前下载器不支持「遵循全局限速」，引擎暂不生效）");
        } else {
            tracing::info!("组内总限速引擎已启动");
        }
        let mut ticker = tokio::time::interval(TICK_INTERVAL);
        loop {
            tokio::select! {
                _ = &mut cancel => return,
                _ = ticker.tick() => {}
            }
            if let Err(err) = self.tick_with(Some(&mut cancel)).await {
                tracing::warn!(err = %err, "组内总限速：本轮执行失败");
            }
        }
    }

    /// 执行一轮组内限速计算与下发（接口手动触发；无服务级取消信号）。
    pub async fn tick(&self) -> AnyResult<Result> {
        self.tick_with(None).await
    }

    /// 执行一轮组内限速计算与下发；排队等待可响应服务退出（对齐 Go `acquireTick(ctx)`）。
    async fn tick_with(&self, cancel: Option<&mut oneshot::Receiver<()>>) -> AnyResult<Result> {
        let _permit = match cancel {
            Some(rx) => tokio::select! {
                p = self.tick_sem.clone().acquire_owned() => {
                    p.map_err(|_| anyhow!("限速引擎执行槽已关闭"))?
                }
                _ = &mut *rx => return Err(ErrCanceled.into()),
            },
            None => self
                .tick_sem
                .clone()
                .acquire_owned()
                .await
                .map_err(|_| anyhow!("限速引擎执行槽已关闭"))?,
        };
        let st = self.store.get();
        let mut res = Result::default();

        // 当前下载器不具备「遵循全局限速」语义（qBittorrent 的单种限速是绝对值）：
        // 引擎的接管判定 is_fixed() 依赖该标记区分「用户手动限速」与「引擎写入」，
        // 缺了它会把用户手动设的限速误判为可接管并覆盖掉，因此直接不启用。
        // 这里仍走 release_all，把此前（如切换下载器前）写入的限速还原干净。
        if !self.manager.capabilities().honors_session_limits {
            if !self.release_all(&st).await {
                res.persist_failed = true;
            }
            return Ok(res);
        }

        let rules = enabled_rules(&st.speed_policy_rules);
        res.enabled = st.speed_policy_guard.enforce && !rules.is_empty();
        if !res.enabled {
            // 引擎关闭或没有任何启用规则：把此前引擎写入的限速全部还原，不再接管。
            if !self.release_all(&st).await {
                res.persist_failed = true;
            }
            return Ok(res);
        }

        let torrents = match self.manager.get_torrents().await {
            Ok(t) => t,
            Err(err) => {
                tracing::warn!(err = %err, "组内限速：获取种子列表失败");
                return Err(err);
            }
        };

        // 活动服务器的 ID 在聚合视图中不编码；切换活动服务器后，同一颗种子的
        // 展示 ID 会变化。先按「服务器索引 + 本地 ID」迁移接管记录，避免误删记录
        // 导致旧服务器上残留引擎限速。
        let applied = reconcile_applied_identity(st.speed_policy_applied.clone(), torrents.as_slice());

        // 上面的门卫只看活动下载器，聚合列表里可能混着不支持该语义的成员：
        // qBittorrent 没有 honorsSessionLimits，接管会把用户手动设的单种限速当成
        // 引擎写的并覆盖掉，还原时又只能清成 0（不限速）而不是恢复原值，因此逐台剔掉。
        let torrents = filter_honors_capable(torrents.as_slice());
        let site_names = self.sites(&rules).await;

        // 目标：torrent id -> 方向 -> 引擎本轮应设置的限速（KB/s，>0）。
        let mut desired: HashMap<i64, HashMap<String, i64>> = HashMap::new();
        for dir in DIRS {
            let per_dir = Self::plan_dir(dir, &rules, &torrents, site_names.as_ref(), &st);
            for (id, cap) in per_dir {
                desired.entry(id).or_default().insert(dir.to_string(), cap);
            }
        }
        self.sync(&torrents, &desired, &applied, &mut res).await;
        Ok(res)
    }

    /// 计算某方向的接管计划：命中规则、正在运行、可被引擎接管的种子各分到多少。
    /// 规则的某方向上限为 0 表示该方向不限制，引擎跳过；多条规则命中同一种子时
    /// 取更严的那份（min），保证每个组的总和都不超过各自上限。
    ///
    /// 规则有两种限额模式：默认（`per_torrent=false`）把组总上限扣除手动限速占用后
    /// 的余量均分给组内可接管种子；`per_torrent=true` 则给组内每颗可接管种子各自
    /// 设到上限值，彼此不共享、也不为手动限速种子扣减。
    fn plan_dir(
        dir: &str,
        rules: &[&SpeedPolicyRule],
        torrents: &[models::Torrent],
        site_names: Option<&HashMap<i64, Vec<String>>>,
        st: &State,
    ) -> HashMap<i64, i64> {
        let mut desired: HashMap<i64, i64> = HashMap::new();
        for rule in rules {
            let limit = if dir == SPEED_DIRECTION_UP {
                rule.up_limit
            } else {
                rule.down_limit
            };
            if limit <= 0 {
                continue; // 0 = 该方向不限制
            }
            // 按每种子限速：组内每颗可接管种子各自设到上限值，彼此不共享、
            // 也不为手动限速种子扣减；多条规则命中同一种子时仍取更严（min）。
            if rule.per_torrent {
                for t in torrents {
                    let sites = site_names
                        .and_then(|m| m.get(&t.id))
                        .map(|v| v.as_slice())
                        .unwrap_or(&[]);
                    if !active_for(t, dir) || !in_scope(t, rule, sites) {
                        continue;
                    }
                    if is_fixed(t, dir, st) {
                        continue; // 用户手动限速的种子保持原样
                    }
                    match desired.entry(t.id) {
                        std::collections::hash_map::Entry::Occupied(mut o) => {
                            if limit < *o.get() {
                                *o.get_mut() = limit;
                            }
                        }
                        std::collections::hash_map::Entry::Vacant(v) => {
                            v.insert(limit);
                        }
                    }
                }
                continue;
            }
            let mut autos: Vec<&models::Torrent> = Vec::new();
            let mut used: i64 = 0;
            for t in torrents {
                let sites = site_names
                    .and_then(|m| m.get(&t.id))
                    .map(|v| v.as_slice())
                    .unwrap_or(&[]);
                if !active_for(t, dir) || !in_scope(t, rule, sites) {
                    continue;
                }
                if is_fixed(t, dir, st) {
                    used += consume_kb(t, dir);
                    continue;
                }
                autos.push(t);
            }
            if autos.is_empty() {
                continue;
            }
            let budget = limit - used;
            if budget <= 0 {
                // 手动固定的种子已占满组预算：自动部分维持现状，
                // 不去动手动种子（那会破坏用户自己的设置）。
                continue;
            }
            let mut share = budget / autos.len() as i64;
            if share < MIN_SHARE_KB {
                share = MIN_SHARE_KB;
            }
            for t in autos {
                match desired.entry(t.id) {
                    std::collections::hash_map::Entry::Occupied(mut o) => {
                        if share < *o.get() {
                            *o.get_mut() = share;
                        }
                    }
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert(share);
                    }
                }
            }
        }
        desired
    }

    /// 对比本轮目标与「现状 + 引擎上轮记录」：下发变更、还原不再需要的限速，
    /// 并把最新的「引擎接管表」持久化（还原失败会保留记录，下轮重试）。
    async fn sync(
        &self,
        torrents: &[models::Torrent],
        desired: &HashMap<i64, HashMap<String, i64>>,
        applied: &HashMap<i64, SpeedApplied>,
        res: &mut Result,
    ) {
        // 拷贝上轮接管表作为本轮的起点。
        let mut new_applied: HashMap<i64, SpeedApplied> = applied.clone();

        // 同值下发合并成一次 torrent-set：dir + "\x00" + cap -> ids。
        let mut set_bucket: HashMap<String, Vec<i64>> = HashMap::new();
        // 还原按「方向 + honors 处理方式」合并：dir + "\x00" + (keep|true|false) -> ids。
        let mut rel_bucket: HashMap<String, Vec<i64>> = HashMap::new();

        for dir in DIRS {
            for t in torrents {
                let id = t.id;
                let dcap = desired
                    .get(&id)
                    .and_then(|m| m.get(dir))
                    .copied()
                    .unwrap_or(0);
                let cur_limited = limited_of(t, dir);
                let cur_limit = limit_of(t, dir);
                let prev = applied_cap_of(applied, id, dir);

                if dcap > 0 {
                    res.matched += 1;
                    // 需要下发：限速值不一致，或该种子仍在跟随全局限速
                    //（honors 为真时 Transmission 会忽略本种子的限速字段）。
                    if !cur_limited || cur_limit != dcap || t.honors_session_limits {
                        let key = format!("{dir}\u{0}{dcap}");
                        set_bucket.entry(key).or_default().push(id);
                        res.applied += 1;
                    }
                    let a = match new_applied.remove(&id) {
                        Some(a) => a,
                        None => {
                            // 首次接管：记下接管前的 honors 原值和稳定下载器归属。
                            let mut a = applied_identity(t, None);
                            a.honors = t.honors_session_limits;
                            a
                        }
                    };
                    let mut a = a;
                    // 兼容旧版本留下的接管记录：当前 ID 仍能匹配时补齐归属信息。
                    if a.server_index.is_none() && t.server_index.is_some() {
                        a = applied_identity(t, Some(a));
                    }
                    if dir == SPEED_DIRECTION_UP {
                        a.up = dcap;
                    } else {
                        a.down = dcap;
                    }
                    new_applied.insert(id, a);
                    continue;
                }

                // 本轮不再接管该方向。
                if prev <= 0 {
                    continue;
                }
                if cur_limited && cur_limit == prev {
                    // 仍是引擎写入的值：还原限速。另一方向仍在接管时，
                    // honors 必须保持 false，否则会把仍在生效的那一方向限速顶掉。
                    let other = other_dir(dir);
                    let other_cap = desired
                        .get(&id)
                        .and_then(|m| m.get(other))
                        .copied()
                        .unwrap_or(0);
                    let honors: &str = if other_cap <= 0 {
                        match new_applied.get(&id) {
                            Some(a) if a.honors => "true",
                            _ => "false",
                        }
                    } else {
                        "keep"
                    };
                    let key = format!("{dir}\u{0}{honors}");
                    rel_bucket.entry(key).or_default().push(id);
                    continue;
                }
                // 用户已改过 / 已关闭该限速：不要动它，仅从接管表中移除。
                clear_applied(&mut new_applied, id, dir);
            }
        }

        // 已知归属且所属下载器可见的孤立记录已由 reconcile_applied_identity 清理。
        // 不在当前聚合列表中的其他记录可能属于离线/禁用下载器，必须保留。

        // 下发限速：成功与否的接管记录都已写入 new_applied——失败时种子仍保持
        // 原样，下轮会按「引擎未接管」再次尝试下发。
        for (key, ids) in &set_bucket {
            let (dir, cap) = parse_cap_key(key);
            let payload = limit_payload(dir, cap);
            if let Err(err) = self.manager.set_torrent(ids.clone(), payload).await {
                res.failed += ids.len() as i32;
                tracing::warn!(dir = dir, cap = cap, ids = ids.len(), err = %err, "组内限速：下发限速失败");
                continue;
            }
        }

        // 还原限速（仅成功者从接管表移除）。
        let mut released: i32 = 0;
        for (key, ids) in &rel_bucket {
            let (dir, honors) = parse_rel_key(key);
            let payload = release_payload(dir, honors);
            if let Err(err) = self.manager.set_torrent(ids.clone(), payload).await {
                res.failed += ids.len() as i32;
                tracing::warn!(dir = dir, ids = ids.len(), err = %err, "组内限速：还原限速失败");
                continue;
            }
            released += ids.len() as i32;
            for id in ids {
                clear_applied(&mut new_applied, *id, dir);
            }
        }
        res.released = released;

        // 仅在有实质变化时落盘，避免每 10s 空写一次状态文件。
        let changed = !set_bucket.is_empty() || !rel_bucket.is_empty() || !applied_map_equal(&new_applied, applied);
        if changed {
            let persisted = self.store.persist_update(
                |st2| {
                    st2.speed_policy_applied = new_applied.clone();
                },
                "组内限速：接管记录未能写入状态文件，重启后可能重复下发或漏释放",
            );
            if !persisted {
                res.persist_failed = true;
            }
        }
        if res.applied + res.released > 0 {
            tracing::info!(
                matched = res.matched,
                applied = res.applied,
                released = res.released,
                failed = res.failed,
                "组内总限速执行完成"
            );
        }
    }

    /// 引擎关闭或无启用规则时，把引擎上轮写入的限速全部还原。
    /// 只释放能确认仍是引擎写入值的种子；释放失败的记录保留，下轮重试。
    /// 返回 false 表示接管表未能落盘，调用方据此标记本轮降级。
    async fn release_all(&self, st: &State) -> bool {
        if st.speed_policy_applied.is_empty() {
            return true;
        }
        let torrents = match self.manager.get_torrents().await {
            Ok(t) => t,
            Err(err) => {
                tracing::warn!(err = %err, "组内限速：关闭还原时获取种子列表失败，下轮重试");
                return true;
            }
        };
        let applied = reconcile_applied_identity(st.speed_policy_applied.clone(), torrents.as_slice());
        let by_id: HashMap<i64, &models::Torrent> = torrents
            .iter()
            .map(|t| (t.id, t))
            .collect();

        let mut rel_bucket: HashMap<String, Vec<i64>> = HashMap::new();
        let mut kept: HashMap<i64, SpeedApplied> = HashMap::new();
        for (id, a) in &applied {
            let Some(t) = by_id.get(id) else {
                // 记录可能属于暂时离线/禁用的下载器；保留到该下载器重新可见后再释放。
                kept.insert(*id, a.clone());
                continue;
            };
            for (dir, cap) in [
                (SPEED_DIRECTION_DOWN, a.down),
                (SPEED_DIRECTION_UP, a.up),
            ] {
                if cap <= 0 {
                    continue;
                }
                // 值已不是引擎写入的（用户改过 / 关掉）：不动种子，仅丢记录。
                if limited_of(t, dir) && limit_of(t, dir) == cap {
                    let key = format!("{dir}\u{0}{}", a.honors);
                    rel_bucket.entry(key).or_default().push(*id);
                }
            }
        }

        if rel_bucket.is_empty() {
            return self.store.persist_update(
                |st2| {
                    st2.speed_policy_applied = kept.clone();
                },
                "组内限速：接管记录未能写入状态文件，重启后可能重复下发或漏释放",
            );
        }

        // 还原失败的 id 保留接管记录，下轮重试。
        for (key, ids) in &rel_bucket {
            let (dir, honors) = parse_rel_key(key);
            if let Err(err) = self.manager.set_torrent(ids.clone(), release_payload(dir, honors)).await {
                tracing::warn!(dir = dir, err = %err, "组内限速：关闭还原失败，下轮重试");
                for id in ids {
                    kept.insert(*id, applied[id].clone());
                }
                continue;
            }
        }
        let persisted = self.store.persist_update(
            |st2| {
                st2.speed_policy_applied = kept.clone();
            },
            "组内限速：接管记录未能写入状态文件，重启后可能重复下发或漏释放",
        );
        if kept.is_empty() {
            tracing::info!("组内限速引擎已关闭，已还原全部下发限速");
        }
        persisted
    }

    /// 返回站点名映射（含 60s 缓存；无站点条件时不发起 RPC）。
    async fn sites(&self, rules: &[&SpeedPolicyRule]) -> Option<HashMap<i64, Vec<String>>> {
        let need = rules.iter().any(|r| !r.sites.is_empty());
        if !need {
            return None;
        }
        if let Some((ref m, at)) = self.site.lock().map {
            if at.elapsed() < SITES_CACHE_TTL {
                return Some(m.clone());
            }
        }
        match self.manager.get_torrent_sites().await {
            Ok(m) => {
                self.site.lock().map = Some((m.clone(), Instant::now()));
                Some(m)
            }
            Err(err) => {
                tracing::warn!(err = %err, "组内限速：获取站点名失败，本轮仅按 tracker 主机名匹配");
                None
            }
        }
    }
}

/// 为限速接管记录附加稳定的下载器归属。
fn applied_identity(t: &models::Torrent, existing: Option<SpeedApplied>) -> SpeedApplied {
    let mut a = existing.unwrap_or_default();
    a.server_key = if t.server_key.is_empty() {
        None
    } else {
        Some(t.server_key.clone())
    };
    // 对齐 Go `speedAppliedIdentity`：仅当当前种子带服务器索引时覆写；
    // 缺省保留旧记录归属，不能把已有 server_index 清空。
    if let Some(idx) = t.server_index {
        a.server_index = Some(idx as i32);
    }
    a.local_id = Some(local_torrent_id(t.id));
    a
}

/// 把持久化接管记录映射到当前聚合列表的 ID。
/// 稳定摘要不依赖服务器列表索引，因此活动切换、服务器重排后仍能找到原下载器。
/// 旧记录优先按原 ID 精确匹配；无法安全识别的记录保留，不猜测目标。
fn reconcile_applied_identity(
    applied: HashMap<i64, SpeedApplied>,
    torrents: &[models::Torrent],
) -> HashMap<i64, SpeedApplied> {
    if applied.is_empty() {
        return applied;
    }
    let mut current_by_key: HashMap<String, &models::Torrent> = HashMap::new();
    let mut current_by_index: HashMap<(i32, i64), &models::Torrent> = HashMap::new();
    let mut current_by_id: HashMap<i64, &models::Torrent> = HashMap::new();
    let mut seen_servers: HashSet<String> = HashSet::new();
    let mut seen_indexes: HashSet<i32> = HashSet::new();
    for t in torrents {
        current_by_id.insert(t.id, t);
        let local = local_torrent_id(t.id);
        if !t.server_key.is_empty() {
            seen_servers.insert(t.server_key.clone());
            current_by_key.insert(format!("{}\u{0}{local}", t.server_key), t);
        }
        if let Some(idx) = t.server_index {
            seen_indexes.insert(idx as i32);
            current_by_index.insert((idx as i32, local), t);
        }
    }

    let mut out: HashMap<i64, SpeedApplied> = HashMap::new();
    for (id, a) in applied {
        let local = a.local_id.unwrap_or(0);
        let current = match a.server_key.as_deref().filter(|k| !k.is_empty()) {
            Some(key) => current_by_key.get(&format!("{key}\u{0}{local}")).copied(),
            None => match a.server_index {
                Some(idx) => current_by_index.get(&(idx, local)).copied(),
                None => current_by_id.get(&id).copied(),
            },
        };
        if let Some(current) = current {
            out.insert(current.id, applied_identity(current, Some(a)));
            continue;
        }
        // 只有当所属下载器当前确实出现在聚合结果中，才能确认该本地种子已不存在。
        // 下载器离线、禁用或暂时不可见时必须保留记录，避免丢失后续释放限速所需的信息。
        let available = match a.server_key.as_deref().filter(|k| !k.is_empty()) {
            Some(key) => seen_servers.contains(key),
            None => match a.server_index {
                Some(idx) => seen_indexes.contains(&idx),
                None => false,
            },
        };
        if available {
            continue;
        }
        // 归属未知或所属下载器不可见：保留，绝不猜测到另一台同号种子。
        out.insert(id, a);
    }
    out
}

/// 还原列表 ID 对应的下载器本地 ID。
fn local_torrent_id(id: i64) -> i64 {
    decode_id(id).1
}

/// 清除接管表中某方向的值，两个方向都清空时删除整条记录。
fn clear_applied(m: &mut HashMap<i64, SpeedApplied>, id: i64, dir: &str) {
    let Some(mut a) = m.remove(&id) else {
        return;
    };
    if dir == SPEED_DIRECTION_UP {
        a.up = 0;
    } else {
        a.down = 0;
    }
    if a.down <= 0 && a.up <= 0 {
        return;
    }
    m.insert(id, a);
}

/// 接管表中某种子在某方向的下发值（0 表示未接管）。
fn applied_cap_of(m: &HashMap<i64, SpeedApplied>, id: i64, dir: &str) -> i64 {
    m.get(&id)
        .map(|a| {
            if dir == SPEED_DIRECTION_UP {
                a.up
            } else {
                a.down
            }
        })
        .unwrap_or(0)
}

/// 两份接管表是否逐字段一致（SpeedApplied 未派生 PartialEq，这里手工比较）。
fn applied_map_equal(
    a: &HashMap<i64, SpeedApplied>,
    b: &HashMap<i64, SpeedApplied>,
) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().all(|(id, x)| {
        b.get(id).map_or(false, |y| {
            x.down == y.down
                && x.up == y.up
                && x.honors == y.honors
                && x.server_index == y.server_index
                && x.server_key == y.server_key
                && x.local_id == y.local_id
        })
    })
}

/// 该方向下「正在产生流量」的种子才参与限速接管：
/// 下载只看正在下载（4）；上传同时算正在下载与正在做种（4/6）。
fn active_for(t: &models::Torrent, dir: &str) -> bool {
    if dir == SPEED_DIRECTION_DOWN {
        t.status == 4
    } else {
        t.status == 4 || t.status == 6
    }
}

/// 种子是否落在规则站点 / 标签 / 名称范围内（口径与做种策略一致）。
fn in_scope(t: &models::Torrent, r: &SpeedPolicyRule, sites: &[String]) -> bool {
    if !r.name_match.is_empty()
        && !t.name.to_lowercase().contains(&r.name_match.to_lowercase())
    {
        return false;
    }
    if !r.labels.is_empty() && !matches_any(&r.labels, &t.labels) {
        return false;
    }
    if !r.sites.is_empty() && !matches_any(&r.sites, sites) {
        return false;
    }
    true
}

/// 该种子在某方向是否「不可接管」：自带限速，且不是引擎上一轮写入的值
/// （用户手动设置，或改过引擎写入的值）。这类种子的带宽占用会被扣除，
/// 但引擎绝不覆盖或释放它。
///
/// 跟随全局限速（honorsSessionLimits）不算固定——那恰恰是引擎要接管的常态：
/// Transmission 的种子默认跟随全局，此时本种子的限速字段会被忽略，引擎接管时
/// 会关掉该标记（并记下原值），释放时再还原。
fn is_fixed(t: &models::Torrent, dir: &str, st: &State) -> bool {
    if !limited_of(t, dir) {
        return false;
    }
    let applied = st.applied_cap(t.id, dir);
    applied <= 0 || applied != limit_of(t, dir)
}

/// 手动固定种子当前占用（KB/s）：按其实时速度计，但不超过它自设的限速。
fn consume_kb(t: &models::Torrent, dir: &str) -> i64 {
    let rate_bps = if dir == SPEED_DIRECTION_DOWN {
        t.rate_download
    } else {
        t.rate_upload
    };
    let rate_kb = (rate_bps + 1023) / 1024; // 向上取整
    if limited_of(t, dir) {
        let lim = limit_of(t, dir);
        if lim > 0 && lim < rate_kb {
            return lim;
        }
    }
    rate_kb
}

fn limited_of(t: &models::Torrent, dir: &str) -> bool {
    if dir == SPEED_DIRECTION_DOWN {
        t.download_limited
    } else {
        t.upload_limited
    }
}

fn limit_of(t: &models::Torrent, dir: &str) -> i64 {
    if dir == SPEED_DIRECTION_DOWN {
        t.download_limit
    } else {
        t.upload_limit
    }
}

fn other_dir(dir: &str) -> &str {
    if dir == SPEED_DIRECTION_UP {
        SPEED_DIRECTION_DOWN
    } else {
        SPEED_DIRECTION_UP
    }
}

/// 剔除所属下载器不支持「遵循全局限速」的种子。
/// 归属类型由聚合打标写在每颗种子上（Kind 为空即未打标：单服务器或纯 .env 部署，
/// 那种场景下 Tick 开头的活动下载器门卫已经处理过了）。
fn filter_honors_capable(list: &[models::Torrent]) -> Vec<models::Torrent> {
    list.iter()
        .filter(|t| t.kind.as_deref() != Some(Kind::QBITTORRENT))
        .cloned()
        .collect()
}

/// 下发单种限速。必须同时关掉 honorsSessionLimits：
/// 该标记为 true 时 Transmission 直接用全局限速，本种子的限速字段不生效。
fn limit_payload(dir: &str, cap: i64) -> TorrentPatch {
    let mut p = TorrentPatch {
        honors_session_limits: Some(false),
        ..Default::default()
    };
    if dir == SPEED_DIRECTION_DOWN {
        p.download_limited = Some(true);
        p.download_limit = Some(cap);
    } else {
        p.upload_limited = Some(true);
        p.upload_limit = Some(cap);
    }
    p
}

/// 还原限速：取消该方向的单种限速。
/// honors 为 None 表示另一方向仍在被引擎接管，不能把「跟随全局」还原回去；
/// 非 None 时按接管前记录的原值还原。
fn release_payload(dir: &str, honors: Option<bool>) -> TorrentPatch {
    let mut p = TorrentPatch {
        honors_session_limits: honors,
        ..Default::default()
    };
    if dir == SPEED_DIRECTION_DOWN {
        p.download_limited = Some(false);
    } else {
        p.upload_limited = Some(false);
    }
    p
}

/// 解析 dir + "\x00" + cap。
fn parse_cap_key(key: &str) -> (&str, i64) {
    match key.find('\x00') {
        Some(idx) => {
            let cap = key[idx + 1..].parse().unwrap_or(0);
            (&key[..idx], cap)
        }
        None => (key, 0),
    }
}

/// 解析 dir + "\x00" + (keep|true|false)。
fn parse_rel_key(key: &str) -> (&str, Option<bool>) {
    match key.find('\x00') {
        Some(idx) => {
            let rest = &key[idx + 1..];
            if rest == "keep" {
                (&key[..idx], None)
            } else {
                (&key[..idx], Some(rest == "true"))
            }
        }
        None => (key, None),
    }
}

/// 启用的规则（保留配置顺序）。
fn enabled_rules(all: &[SpeedPolicyRule]) -> Vec<&SpeedPolicyRule> {
    all.iter().filter(|r| r.enabled).collect()
}

/// 双向子串匹配：规则里写站点简称（如 m-team）也能命中完整 tracker 主机名。
fn matches_any(needles: &[String], haystack: &[String]) -> bool {
    for n in needles {
        let nn = n.trim().to_lowercase();
        if nn.is_empty() {
            continue;
        }
        for h in haystack {
            let hh = h.to_lowercase();
            if hh == nn || hh.contains(&nn) || nn.contains(&hh) {
                return true;
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// 测试（移植自 Go internal/speedpolicy/service_test.go）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::encode_id;

    fn torrent(id: i64, server_index: Option<i32>, server_key: &str) -> models::Torrent {
        models::Torrent {
            id,
            server_index: server_index.map(|i| i as i64),
            server_key: server_key.to_string(),
            ..Default::default()
        }
    }

    fn plan_rule(down: i64, up: i64, per_torrent: bool) -> SpeedPolicyRule {
        SpeedPolicyRule {
            id: "r1".into(),
            enabled: true,
            down_limit: down,
            up_limit: up,
            per_torrent,
            ..Default::default()
        }
    }

    fn active_torrent(id: i64, status: i64) -> models::Torrent {
        models::Torrent {
            id,
            status,
            ..Default::default()
        }
    }

    #[test]
    fn plan_dir_per_torrent_caps_each_torrent() {
        // 按种子限速：组内每颗可接管种子各自下发上限值 100 KB/s。
        let rule = plan_rule(100, 0, true);
        let torrents = vec![active_torrent(1, 4), active_torrent(2, 4)];
        let got = Service::plan_dir(
            SPEED_DIRECTION_DOWN,
            &[&rule],
            &torrents,
            None,
            &State::default(),
        );
        assert_eq!(got.len(), 2);
        assert_eq!(got.get(&1), Some(&100));
        assert_eq!(got.get(&2), Some(&100));
    }

    #[test]
    fn plan_dir_per_torrent_skips_manually_limited_torrents() {
        // 按种子限速不接管用户手动限速的种子。
        let rule = plan_rule(0, 200, true);
        let mut t2 = active_torrent(2, 6);
        t2.upload_limited = true;
        t2.upload_limit = 50;
        let torrents = vec![active_torrent(1, 6), t2];
        let got = Service::plan_dir(
            SPEED_DIRECTION_UP,
            &[&rule],
            &torrents,
            None,
            &State::default(),
        );
        assert_eq!(got.len(), 1);
        assert_eq!(got.get(&1), Some(&200));
        assert!(got.get(&2).is_none());
    }

    #[test]
    fn plan_dir_shared_cap_splits_across_torrents() {
        // 默认整组共享总上限：100 KB/s 均分给组内两颗种子，各 50。
        let rule = plan_rule(100, 0, false);
        let torrents = vec![active_torrent(1, 4), active_torrent(2, 4)];
        let got = Service::plan_dir(
            SPEED_DIRECTION_DOWN,
            &[&rule],
            &torrents,
            None,
            &State::default(),
        );
        assert_eq!(got.len(), 2);
        assert_eq!(got.get(&1), Some(&50));
        assert_eq!(got.get(&2), Some(&50));
    }

    #[tokio::test]
    async fn test_acquire_tick_honors_cancellation() {
        let sem = Arc::new(Semaphore::new(1));
        let _permit = sem.clone().acquire_owned().await.unwrap();
        let (_tx, mut rx) = oneshot::channel::<()>();
        _tx.send(()).unwrap();

        let res: AnyResult<bool> = tokio::select! {
            p = sem.clone().acquire_owned() => Ok(p.is_ok()),
            _ = &mut rx => Err(anyhow!("context canceled")),
        };
        assert!(res.is_err());
    }

    // 当前种子缺省 server_index 时，旧记录的归属索引必须保留，不能被清空。
    #[test]
    fn applied_identity_keeps_legacy_server_index() {
        let existing = SpeedApplied {
            down: 256,
            honors: true,
            server_index: Some(3),
            local_id: Some(7),
            server_key: None,
            ..Default::default()
        };
        let t = torrent(7, None, "");
        let got = applied_identity(&t, Some(existing));
        assert_eq!(got.server_index, Some(3));
        assert_eq!(got.local_id, Some(7));
        assert_eq!(got.down, 256);
    }

    #[test]
    fn test_reconcile_across_active_server_switch() {
        // 切换前：服务器 0 是活动下载器，ID 保持本地原始值。
        let before_id: i64 = 42;
        let mut applied: HashMap<i64, SpeedApplied> = HashMap::new();
        applied.insert(
            before_id,
            SpeedApplied {
                down: 512,
                honors: true,
                server_index: Some(0),
                local_id: Some(42),
                ..Default::default()
            },
        );

        // 切换后：服务器 0 变成非活动成员，ID 被编码；归属和本地 ID 不变。
        let after_id = encode_id(0, 42);
        let torrents = vec![torrent(after_id, Some(0), "")];
        let got = reconcile_applied_identity(applied, &torrents);
        assert_eq!(got.len(), 1);
        let record = got.get(&after_id).expect("接管记录未迁移到新 ID");
        assert_eq!(record.down, 512);
        assert_eq!(record.local_id, Some(42));
        assert_eq!(record.server_index, Some(0));
    }

    #[test]
    fn test_reconcile_does_not_guess_legacy_owner() {
        // 旧版本记录没有 serverIndex；当前列表中 ID 不匹配时，不能猜成另一台同号种子。
        let legacy: HashMap<i64, SpeedApplied> =
            HashMap::from([(7, SpeedApplied { down: 256, ..Default::default() })]);
        let other_server = 1;
        let torrents = vec![torrent(encode_id(other_server, 7), Some(other_server), "")];
        let got = reconcile_applied_identity(legacy, &torrents);
        assert!(got.contains_key(&7), "无法确认归属的旧记录不应被静默删除");
        assert!(!got.contains_key(&encode_id(other_server, 7)), "旧记录不应被错误关联到另一台服务器");
    }

    #[test]
    fn test_reconcile_survives_server_reordering() {
        let old_index = 2;
        let mut applied: HashMap<i64, SpeedApplied> = HashMap::new();
        applied.insert(
            encode_id(old_index, 99),
            SpeedApplied {
                down: 128,
                server_index: Some(old_index),
                server_key: Some("stable-downloader-key".to_string()),
                local_id: Some(99),
                ..Default::default()
            },
        );
        let new_index = 0;
        // 重排后这台服务器成为活动下载器，ID 回到本地值。
        let new_id: i64 = 99;
        let torrents = vec![torrent(new_id, Some(new_index), "stable-downloader-key")];
        let got = reconcile_applied_identity(applied, &torrents);
        let record = got.get(&new_id).expect("服务器重排后未按稳定摘要迁移记录");
        assert_eq!(record.down, 128);
        assert_eq!(record.server_index, Some(new_index));
    }

    #[test]
    fn test_reconcile_keeps_unavailable_downloader_record() {
        // 下载器暂时不可见时必须保留接管记录，等其恢复后才能安全释放引擎限速。
        let mut applied: HashMap<i64, SpeedApplied> = HashMap::new();
        applied.insert(
            encode_id(2, 99),
            SpeedApplied {
                down: 128,
                server_key: Some("offline-downloader-key".to_string()),
                local_id: Some(99),
                ..Default::default()
            },
        );
        // 聚合结果只有另一台在线下载器的种子。
        let other_index = 0;
        let torrents = vec![torrent(7, Some(other_index), "online-downloader-key")];
        let got = reconcile_applied_identity(applied, &torrents);
        let record = got
            .get(&encode_id(2, 99))
            .expect("离线下载器的接管记录应保留");
        assert_eq!(record.server_key.as_deref(), Some("offline-downloader-key"));
        assert_eq!(record.down, 128);
    }

    #[test]
    fn test_reconcile_prunes_deleted_torrent_on_visible_downloader() {
        // 下载器仍可见且本地种子已不存在时，旧记录可以安全清理。
        let mut applied: HashMap<i64, SpeedApplied> = HashMap::new();
        applied.insert(
            encode_id(2, 99),
            SpeedApplied {
                down: 128,
                server_key: Some("visible-downloader-key".to_string()),
                local_id: Some(99),
                ..Default::default()
            },
        );
        let other_index = 2;
        let torrents = vec![torrent(
            encode_id(other_index, 100),
            Some(other_index),
            "visible-downloader-key",
        )];
        let got = reconcile_applied_identity(applied, &torrents);
        assert!(!got.contains_key(&encode_id(2, 99)), "在线下载器中已不存在的种子记录应清理");
    }

    #[test]
    fn test_matches_any_bidirectional_substring() {
        let needles = vec!["m-team".to_string()];
        let haystack = vec!["tracker.m-team.cc".to_string()];
        assert!(matches_any(&needles, &haystack));
        let needles2 = vec!["  ".to_string()];
        assert!(!matches_any(&needles2, &haystack));
    }
}
