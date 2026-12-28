//! PT 中心数据服务。迁移自 Go `internal/pt`。
//!
//! 读下载器全量种子，结合站点规则做估算；采样、档案、快照与考核落在本地数据目录。
//! 本面板按设计不登录站点、不自动删种、不上报站点；所有建议只用于展示。

pub mod activity;
pub mod bonus;
pub mod eviction;
pub mod farm;
pub mod identity;
pub mod matrix;
pub mod measured;
pub mod mpsource;
pub mod registry;
pub mod rules;
pub mod snap;
pub mod store;
pub mod types;

use chrono::Datelike;
use crate::models::Torrent;
use crate::rpc::Manager;
use crate::state::{
    bonus_a_model_of, bonus_engine_of, match_site_profile, resolve_site_name,
    SiteProfile, Store, BONUS_ENGINE_MANUAL, BONUS_ENGINE_NEXUSPHP,
};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::pt::measured::{MeasuredIndex, SiteBonusValue};
use crate::pt::mpsource::{MPSourceConfig, MPSourceStatus, MPSyncResult};
use crate::pt::registry::SiteRegistry;
use crate::pt::rules::{CalcCtx, build_ref, sample_site};
use crate::pt::activity::{ActivityHeat, LoneResult};
use crate::pt::types::*;

const SITE_CACHE_TTL_SECONDS: i64 = 60;

/// 派生快照 memo 短 TTL（秒）：与种子列表 Arc 身份绑定，窗口内跨端点复用。
const REF_MEMO_TTL_SECONDS: i64 = 5;

/// 一次派生结果：跨端点复用，不可变；需要排序/裁剪的端点在副本上做。
struct RefMemo {
    torrents: Arc<Vec<Torrent>>,
    refs: Vec<TorrentRef>,
    profiles: Vec<SiteProfile>,
    cc: CalcCtx,
    cached_at: i64,
}

/// memo 是否命中：同一 `Arc` 身份（后端列表未刷新）且未过 TTL。
fn ref_memo_hit(cached: &RefMemo, torrents: &Arc<Vec<Torrent>>, now: i64) -> bool {
    Arc::ptr_eq(&cached.torrents, torrents) && now - cached.cached_at < REF_MEMO_TTL_SECONDS
}

/// MP 同步 CAS 复位守卫：退出作用域时把 `mp_syncing` 置回 false。
struct MpSyncGuard<'a> {
    flag: &'a AtomicBool,
}

impl<'a> Drop for MpSyncGuard<'a> {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

/// 对齐 Go `recordMPSyncError` 的 300 字节截断（按字节，避免跨字符边界 panic）。
fn clip_300(s: &str) -> String {
    let b = s.as_bytes();
    if b.len() <= 300 {
        s.to_string()
    } else {
        String::from_utf8_lossy(&b[..300]).into_owned()
    }
}

/// MP 同步失败：对齐 Go `syncMP` 的 `(MPSyncResult, error)` 双返回。
/// 失败时仍携带已累计的同步结果（计数与 `message` 明细），供 API 层按 Go 口径透出。
#[derive(Debug, Clone)]
pub struct MPSyncError {
    /// 原始错误信息（对应 Go `err.Error()`）。
    pub message: String,
    /// 失败前已累计的同步结果（对应 Go 返回的 `result`）。
    pub result: MPSyncResult,
}

/// 对齐 Go `ptSyncSource`：错误信息外再拼上 `result.Message` 明细；明细为空时不加空括号。
pub fn format_sync_error_msg(err: &str, result: &MPSyncResult) -> String {
    if result.message.is_empty() {
        err.to_string()
    } else {
        format!("{err}（{}）", result.message)
    }
}

/// PT 业务错误，按 HTTP 状态码口径分类（对齐 Go `errBadSnapshot` / `snapshotSaveError` /
/// `notFoundError`）。
#[derive(Debug, thiserror::Error)]
pub enum PtError {
    /// 参数不合法（400）：对应 Go `errBadSnapshot`。
    #[error("{0}")]
    BadRequest(String),
    /// 写盘失败（500）：对应 Go `snapshotSaveError`。
    #[error("保存快照失败: {0}")]
    Save(String),
    /// 资源不存在（404）：对应 Go `notFoundError`。
    #[error("{0}")]
    NotFound(String),
    /// 下载器/上游失败（502）：其余外部错误。
    #[error("{0}")]
    Upstream(String),
}

impl PtError {
    /// 是否为「资源不存在」（对齐 Go `pt.IsNotFound`）。
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::NotFound(_))
    }
}

/// PT 中心数据服务。
pub struct Service {
    manager: Arc<Manager>,
    store: Arc<Store>,
    local: Arc<store::Store>,
    snaps: Arc<snap::SnapStore>,

    sample_sem: tokio::sync::Mutex<()>,
    site_cache: Mutex<(HashMap<i64, Vec<String>>, i64)>,
    /// 派生结果 memo：与种子列表 Arc 身份绑定，短 TTL 内跨端点复用；写路径统一清槽。
    ref_memo: Mutex<Option<Arc<RefMemo>>>,
    /// MP 同步防重入 CAS：对齐 Go `mpSyncing atomic.Bool`。
    mp_syncing: AtomicBool,
    /// MP 同步串行锁：对齐 Go `mpSyncMu sync.Mutex`。
    mp_sync_mu: tokio::sync::Mutex<()>,
}

impl Service {
    /// 创建 PT 服务。dataDir 下的 `pt/` 子目录存放采样、契约、档案与快照。
    pub fn new(manager: Arc<Manager>, store: Arc<Store>, data_dir: &str) -> Result<Arc<Service>, String> {
        let local = Arc::new(store::Store::new(data_dir)?);
        let snaps = Arc::new(snap::SnapStore::new(data_dir));
        Ok(Arc::new(Self {
            manager,
            store,
            local,
            snaps,
            sample_sem: tokio::sync::Mutex::new(()),
            site_cache: Mutex::new((HashMap::new(), 0)),
            ref_memo: Mutex::new(None),
            mp_syncing: AtomicBool::new(false),
            mp_sync_mu: tokio::sync::Mutex::new(()),
        }))
    }

    // ------------------------------------------------------------------
    // 后台采样
    // ------------------------------------------------------------------

    /// 后台循环：每 60s 采样一次上传高水位。
    pub async fn run(self: Arc<Self>, stop: &tokio::sync::Notify) {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            tokio::select! {
                _ = stop.notified() => {
                    self.local.flush();
                    return;
                }
                _ = tick.tick() => {
                    if let Err(e) = self.sample().await {
                        tracing::warn!(err = %e, "保种台：采样失败");
                    }
                }
            }
        }
    }

    /// 采一次快照，返回本次采到的种子数。
    pub async fn sample(&self) -> Result<i32, String> {
        let _guard = self.sample_sem.lock().await;
        let torrents = self.manager.get_torrents().await.map_err(|e| e.to_string())?;
        let mut ups: HashMap<String, i64> = HashMap::new();
        let mut downs: HashMap<String, i64> = HashMap::new();
        let mut sites: HashMap<String, String> = HashMap::new();
        let profiles = self.store.lock_read().site_profiles.clone();
        for t in torrents.as_slice() {
            let key = identity::torrent_sample_key(t);
            if key.is_empty() {
                continue;
            }
            ups.insert(key.clone(), t.uploaded_ever);
            downs.insert(key.clone(), t.downloaded_ever);
            let site = sample_site(t, &profiles);
            if !site.is_empty() {
                sites.insert(key, site);
            }
        }
        let now = chrono::Utc::now().timestamp();
        self.local.record_sample(now, &ups, &downs);
        self.local.record_sites(&sites);
        self.invalidate_refs();
        Ok(ups.len() as i32)
    }

    // ------------------------------------------------------------------
    // 计算上下文
    // ------------------------------------------------------------------

    fn pt_settings(&self) -> crate::state::PTSettings {
        let mut s = self.store.lock_read().pt_settings.clone();
        if s.scarce_seeders <= 0 {
            s.scarce_seeders = bonus::DEFAULT_SCARCE_SEEDERS;
        }
        s
    }

    /// 站点名映射（60s TTL 缓存）；RPC 失败返回空（退回 tracker 主机名）。
    async fn site_map(&self) -> HashMap<i64, Vec<String>> {
        {
            let guard = self.site_cache.lock();
            let (map, at) = &*guard;
            if !map.is_empty() && chrono::Utc::now().timestamp() - at < SITE_CACHE_TTL_SECONDS {
                return map.clone();
            }
        }
        match self.manager.get_torrent_sites().await {
            Ok(m) => {
                let mut guard = self.site_cache.lock();
                guard.0 = m.clone();
                guard.1 = chrono::Utc::now().timestamp();
                m
            }
            Err(e) => {
                tracing::warn!(err = %e, "保种台：获取站点名失败，本轮按 tracker 主机名归属");
                HashMap::new()
            }
        }
    }

    /// 组装一次快照的公共计算上下文。
    async fn calc(&self, now: i64, torrents: &[Torrent]) -> CalcCtx {
        let (last_inc, seen) = self.local.last_increase_days(now);
        // 同一日期串在 5000 条里重复出现，只解析一次，台账行直接查时间戳。
        let last_inc_at: HashMap<String, i64> = last_inc
            .values()
            .filter_map(|day| rules::day_timestamp(day).map(|at| (day.clone(), at)))
            .collect();
        let mut host_healthy: HashMap<String, bool> = HashMap::new();
        for t in torrents {
            if let Some(stats) = &t.tracker_stats {
                for ts in stats {
                    if !ts.last_announce_succeeded {
                        continue;
                    }
                    let h = rules::clean_host(&ts.host);
                    if !h.is_empty() {
                        host_healthy.insert(h, true);
                    } else if let Some(h) = rules::host_from_announce(&ts.announce).into() {
                        host_healthy.insert(h, true);
                    }
                }
            }
        }
        CalcCtx {
            now,
            contracts: self.local.contract_all(),
            last_inc,
            last_inc_at,
            seen,
            coverage: self.local.coverage(now),
            host_healthy,
            today: self.local.today_delta(now),
            bonus: HashMap::new(),
            site_names: self.site_map().await,
            scarce_seeders: self.pt_settings().scarce_seeders,
        }
    }

    /// 清空派生快照 memo：任何写路径（本地记录/快照/档案/契约/MP 写入/设置变更）后调用。
    pub(crate) fn invalidate_refs(&self) {
        *self.ref_memo.lock() = None;
    }

    /// 取一次派生结果：memo 命中（同 Arc 身份 + TTL 内）直接复用，否则重建并写回 memo。
    /// 返回值是不可变快照；需要排序/裁剪的端点在副本上处理，不得回写 memo。
    async fn refs(&self) -> Result<Arc<RefMemo>, String> {
        let torrents = self.manager.get_torrents().await.map_err(|e| e.to_string())?;
        let now = chrono::Utc::now().timestamp();
        {
            let guard = self.ref_memo.lock();
            if let Some(m) = &*guard {
                if ref_memo_hit(m, &torrents, now) {
                    return Ok(m.clone());
                }
            }
        }
        let profiles = self.store.lock_read().site_profiles.clone();
        let mut cc = self.calc(now, torrents.as_slice()).await;
        let baseline = self.local.baseline30_map(now);

        // 一次遍历完成站点归属解析：时魔汇总与台账行两段复用同一结果，
        // 匹配器在请求内按主机缓存规则命中，避免重复线性扫描。
        let resolved = resolve_all(&profiles, &cc, torrents.as_slice());
        cc.bonus = bonus_ctx_by_site(torrents.as_slice(), &profiles, &resolved, now);
        let refs: Vec<TorrentRef> = torrents
            .iter()
            .zip(resolved.iter())
            .map(|(t, r)| build_ref(t, &cc, &baseline, r))
            .collect();
        let memo = Arc::new(RefMemo {
            torrents,
            refs,
            profiles,
            cc,
            cached_at: now,
        });
        *self.ref_memo.lock() = Some(memo.clone());
        Ok(memo)
    }

    fn profile_for(&self, site: &str, profiles: &[SiteProfile]) -> SiteProfile {
        for p in profiles {
            if p.enabled && p.name == site {
                return p.clone();
            }
        }
        let (p, ok) = match_site_profile(profiles, site);
        if ok { p } else { SiteProfile::default() }
    }

    /// 单站「实际每小时」时魔：nexusphp=本地复刻 B(ΣA,颗数)，manual=抄录值；ok=false 配了却算不出/没配。
    fn bonus_actual_of(&self, p: &SiteProfile, cc: &CalcCtx) -> (f64, f64, String, bool) {
        let engine = bonus_engine_of(p);
        match engine.as_str() {
            BONUS_ENGINE_NEXUSPHP => {
                let Some(bc) = cc.bonus.get(&p.name) else { return (0.0, 0.0, engine, false) };
                if !bc.has_params {
                    return (0.0, 0.0, engine, false);
                }
                let per_hour = bonus::bonus_total_from(p, bc.sum_a_for_b(), bc.per_count);
                let (cap, _, _) = bonus::bonus_cap(p);
                (per_hour, cap, engine, true)
            }
            BONUS_ENGINE_MANUAL => {
                let manual = p.bonus_manual_per_hour.unwrap_or(0.0);
                if manual <= 0.0 {
                    (0.0, 0.0, engine, false)
                } else {
                    (manual, 0.0, engine, true)
                }
            }
            _ => (0.0, 0.0, engine, false),
        }
    }

    /// 单站时魔展示值：规则口径优先，算不出退回数据源实测。
    fn bonus_for_site(
        &self,
        p: &SiteProfile,
        cc: &CalcCtx,
        idx: &MeasuredIndex,
        site: &str,
    ) -> SiteBonusValue {
        if !p.name.is_empty() {
            let (ph, cap, engine, ok) = self.bonus_actual_of(p, cc);
            if ok {
                return SiteBonusValue { per_hour: ph, cap_per_hour: cap, engine, ok: true, ..Default::default() };
            }
            if engine == crate::state::BONUS_ENGINE_NONE {
                return SiteBonusValue::default();
            }
        }
        let (m, has) = idx.lookup(&[site, &p.name]);
        if !has {
            return SiteBonusValue::default();
        }
        let mut v = SiteBonusValue { reason: m.reason.clone(), hours: m.hours, points: m.points, by_source: m.by_source, ..Default::default() };
        if m.reason.is_empty() {
            v.per_hour = m.per_hour;
            v.engine = bonus::ENGINE_MEASURED.to_string();
            v.ok = true;
        }
        v
    }

    // ------------------------------------------------------------------
    // 概览 / 台账 / 日历 / 矩阵 / 站点
    // ------------------------------------------------------------------

    /// 概览。
    pub async fn overview(&self) -> Result<Overview, String> {
        let memo = self.refs().await?;
        let refs = memo.refs.as_slice();
        let profiles = memo.profiles.as_slice();
        let cc = &memo.cc;
        let now = cc.now;
        let mut o = Overview {
            generated_at: now,
            coverage: cc.coverage.clone(),
            ..Default::default()
        };

        let mut budget_by_name: HashMap<String, i64> = HashMap::new();
        let mut trackers_by_name: HashMap<String, Vec<String>> = HashMap::new();
        for p in profiles {
            if p.enabled {
                if let Some(tr) = &p.trackers {
                    trackers_by_name.insert(p.name.clone(), tr.clone());
                }
                if p.budget_gb > 0.0 {
                    budget_by_name.insert(p.name.clone(), (p.budget_gb * (1 << 30) as f64) as i64);
                }
            }
        }

        let mut eff_sum: f64 = 0.0;
        let mut eff_n: i32 = 0;
        let mut by_site: HashMap<String, SiteStat> = HashMap::new();
        let mut bonus_by_site: HashMap<String, (f64, String)> = HashMap::new();
        let mut ratio_size: HashMap<String, f64> = HashMap::new();
        let mut upcoming: HashMap<String, UpcomingDay> = HashMap::new();
        let mut site_qual: HashMap<String, Vec<DeltaQuality>> = HashMap::new();
        let mut all_qual: Vec<DeltaQuality> = Vec::new();

        for r in refs {
            o.torrent_count += 1;
            o.total_size += r.size;
            o.uploaded_30 += r.uploaded_30;
            if r.window_days > o.window_days {
                o.window_days = r.window_days;
            }
            match r.swarm {
                Swarm::Scarce => {
                    o.scarcity.scarce_count += 1;
                    o.scarcity.scarce_bytes += r.size;
                }
                Swarm::Unknown => o.scarcity.unknown_count += 1,
                _ => {}
            }
            let p = self.profile_for(&r.site, profiles);
            if !p.name.is_empty() {
                bonus_by_site.entry(p.name.clone()).or_insert_with(|| {
                    let (cap, _, cok) = bonus::bonus_cap(&p);
                    if cok { (cap, bonus_engine_of(&p)) } else { (0.0, String::new()) }
                });
            }
            if r.status == Status::Seeding {
                o.seed_count += 1;
            }
            if r.hr_risk {
                o.hr_risk_count += 1;
            }
            if r.idle_days >= rules::IDLE_THRESHOLD_DAYS {
                o.idle_count += 1;
                o.idle_bytes += r.size;
            }
            if r.invalid_seed {
                o.invalid_count += 1;
                o.invalid_bytes += r.size;
            }
            if r.has_contract {
                o.contract_count += 1;
                if r.contract_breach {
                    o.contract_breach += 1;
                } else if r.contract_days_left <= 7 {
                    o.contract_due_count += 1;
                    o.contract_due_bytes += r.size;
                }
            }
            if r.release_at > 0 {
                if r.release_at <= now {
                    o.ready_count += 1;
                    o.ready_bytes += r.size;
                } else {
                    let key = farm::day_key(r.release_at);
                    match upcoming.get_mut(&key) {
                        Some(d) => { d.count += 1; d.bytes += r.size; }
                        None => { upcoming.insert(key.clone(), UpcomingDay { date: key, count: 1, bytes: r.size }); }
                    }
                }
            }
            if r.size > 0 {
                eff_sum += r.efficiency;
                eff_n += 1;
            }
            let site = if r.site.is_empty() { "未识别".to_string() } else { r.site.clone() };
            let st = by_site.entry(site.clone()).or_insert_with(|| SiteStat {
                site: site.clone(),
                budget_bytes: budget_by_name.get(&site).copied().unwrap_or(0),
                trackers: trackers_by_name.get(&site).cloned(),
                ..Default::default()
            });
            st.count += 1;
            st.size += r.size;
            st.uploaded_30 += r.uploaded_30;
            st.uploaded_today += r.uploaded_today;
            ratio_size.entry(site.clone()).and_modify(|v| *v += r.ratio * r.size as f64).or_insert(r.ratio * r.size as f64);
            site_qual.entry(site.clone()).or_default().push(r.today_quality.clone());
            all_qual.push(r.today_quality.clone());
        }
        if eff_n > 0 {
            o.avg_efficiency = farm::round1(eff_sum / eff_n as f64);
        }

        // 时魔上限：取各站最高的一条。
        let mut per_hour: f64 = 0.0;
        let mut best_site = String::new();
        let mut engine = String::new();
        let mut config_count: i32 = 0;
        for (site, (b, eng)) in &bonus_by_site {
            config_count += 1;
            if *b > per_hour {
                per_hour = *b;
                best_site = site.clone();
                engine = eng.clone();
            }
        }
        o.bonus_cap.per_hour = per_hour;
        o.bonus_cap.configured = config_count > 0;
        o.bonus_cap.best_site = if best_site.is_empty() { None } else { Some(best_site) };
        o.bonus_cap.engine = if engine.is_empty() { None } else { Some(engine) };
        o.bonus_cap.config_count = config_count;

        // 数据源实测索引。
        let measured = measured::measured_bonus_by_site_from_history(
            &self.snaps.all(),
            &self.snaps.latest(),
            profiles,
        );
        let idx = MeasuredIndex::new(measured);

        let mut carded: HashMap<String, bool> = HashMap::new();
        for p in profiles {
            if !p.enabled { continue; }
            let mut sc = BonusSiteCard {
                site: p.name.clone(),
                verified: p.rule_checked_at.unwrap_or(0) > 0,
                a_model: bonus_a_model_of(p).to_string(),
                ..Default::default()
            };
            if let Some(bc) = cc.bonus.get(&p.name) {
                sc.count = bc.count;
                sc.local_sum_a = bc.sum_a;
                sc.a_scale = bc.scale;
            }
            let v = self.bonus_for_site(p, cc, &idx, &p.name);
            if !v.ok { continue; }
            sc.engine = v.engine.clone();
            sc.per_hour = v.per_hour;
            sc.cap_per_hour = v.cap_per_hour;
            sc.excluded = bonus::bonus_card_excluded(p, &v.engine);
            if v.engine == bonus::ENGINE_MEASURED {
                sc.measured_hours = v.hours;
                sc.measured_by_source = v.by_source;
                sc.verified = true;
            }
            let obs = p.bonus_a_sum_observed.unwrap_or(0.0);
            if obs > 0.0 {
                sc.observed_a = obs;
            }
            carded.insert(p.name.clone(), true);
            o.bonus_cap.sites.push(sc);
        }

        for st in by_site.values_mut() {
            if st.size > 0 {
                st.ratio = farm::round2(ratio_size[&st.site] / st.size as f64);
            }
            let p = self.profile_for(&st.site, profiles);
            let v = self.bonus_for_site(&p, cc, &idx, &st.site);
            if v.ok {
                st.bonus_set = true;
                st.bonus_per_hour = v.per_hour;
                st.bonus_cap_per_hour = v.cap_per_hour;
                st.bonus_engine = v.engine.clone();
                st.bonus_a_model = bonus_a_model_of(&p).to_string();
                if let Some(bc) = cc.bonus.get(&p.name) {
                    st.bonus_a_scale = bc.scale;
                }
                if v.engine == bonus::ENGINE_MEASURED {
                    st.bonus_measured_hours = v.hours;
                    st.bonus_measured_by_source = v.by_source;
                }
            } else if !v.reason.is_empty() {
                st.bonus_pending_reason = v.reason;
                st.bonus_measured_points = v.points;
                st.bonus_measured_hours = v.hours;
            }
            if st.budget_bytes > 0 && st.size > st.budget_bytes {
                st.over_budget = true;
                o.over_budget_count += 1;
                o.over_budget_bytes += st.size - st.budget_bytes;
            }
            st.today_quality = rules::merge_today_quality(site_qual.get(&st.site).cloned().unwrap_or_default().as_slice());
            o.sites.push(st.clone());
        }
        o.sites.sort_by(|a, b| b.size.cmp(&a.size));

        let mut measured_only: Vec<BonusSiteCard> = Vec::new();
        for st in &o.sites {
            if !st.bonus_set || st.bonus_engine != bonus::ENGINE_MEASURED || carded.contains_key(&st.site) {
                continue;
            }
            let p = self.profile_for(&st.site, profiles);
            if !p.name.is_empty() { continue; }
            measured_only.push(BonusSiteCard {
                site: st.site.clone(),
                engine: bonus::ENGINE_MEASURED.to_string(),
                per_hour: st.bonus_per_hour,
                measured_hours: st.bonus_measured_hours,
                verified: true,
                ..Default::default()
            });
        }
        measured_only.sort_by(|a, b| a.site.cmp(&b.site));
        o.bonus_cap.sites.append(&mut measured_only);

        let mut total: f64 = 0.0;
        let mut counted: i32 = 0;
        let mut excluded: i32 = 0;
        let mut measured_count: i32 = 0;
        for c in &o.bonus_cap.sites {
            if c.engine == bonus::ENGINE_MEASURED {
                measured_count += 1;
            }
            if c.excluded {
                excluded += 1;
                continue;
            }
            total += c.per_hour;
            counted += 1;
        }
        o.bonus_cap.total_per_hour = total;
        o.bonus_cap.total_count = counted;
        o.bonus_cap.excluded_count = excluded;
        o.bonus_cap.measured_count = measured_count;
        if measured_count > 0 {
            o.bonus_cap.configured = true;
        }

        let cutoff = farm::day_key(now + 14 * 86400);
        for (k, v) in upcoming {
            if k <= cutoff {
                o.upcoming.push(v);
            }
        }
        o.upcoming.sort_by(|a, b| a.date.cmp(&b.date));

        let (vc, vb) = self.local.vault_stats();
        o.vault_count = vc;
        o.vault_bytes = vb;
        let m = matrix::matrix_of(refs);
        o.group_count = m.summary.groups;
        o.reclaimable_bytes = m.summary.reclaimable_bytes;
        o.shared_groups = m.summary.shared_groups;

        o.warnings = overview_warnings(&o);
        let cfg = self.store.get().movie_pilot;
        if cfg.enabled && cfg.last_sync_at > 0 && self.mp_source_status().snapshot_count == 0 {
            let mut msg = "MoviePilot 数据源同步过，但还没有写入任何站点快照".to_string();
            if !cfg.last_message.is_empty() {
                msg += &format!("（{}）", cfg.last_message);
            }
            msg += "；去「保种台 → 站点数据 → 数据源」看原因与手动同步";
            o.warnings.push(msg);
        }
        if cfg.enabled && cfg.last_data_at.unwrap_or(0) > 0 {
            let age = now - cfg.last_data_at.unwrap_or(0);
            if age >= mpsource::MP_STALE_HOURS * 3600 {
                let t = farm::local_dt(cfg.last_data_at.unwrap_or(0)).format("%m-%d %H:%M").to_string();
                o.warnings.push(format!(
                    "MoviePilot 侧的站点数据已 {}没有变化（最近采集 {t}）；实测时魔要等读数真的增长，去 MP 的站点页刷新后再同步",
                    mpsource::mp_age_text(age)
                ));
            }
        }
        o.disk = self.disk_stat(refs).await;
        o.uploaded_today = cc.today.total;
        o.today_quality = rules::merge_today_quality(&all_qual);
        o.today_note = today_note(&cc.today, &o.today_quality);
        Ok(o)
    }

    /// 资产台账。
    pub async fn ledger(&self) -> Result<Ledger, String> {
        let memo = self.refs().await?;
        // 排序只在副本上做，不回写 memo。
        let mut refs = memo.refs.clone();
        refs.sort_by(|a, b| b.score.cmp(&a.score).then(b.size.cmp(&a.size)));
        let mut l = Ledger { rows: Vec::new(), sites: Vec::new(), ..Default::default() };
        let mut eff_sum: f64 = 0.0;
        let mut eff_n: i32 = 0;
        let mut by_site: HashMap<String, SiteSize> = HashMap::new();
        for r in &refs {
            l.totals.count += 1;
            l.totals.size += r.size;
            l.totals.uploaded_30 += r.uploaded_30;
            if r.window_days > l.totals.window_days {
                l.totals.window_days = r.window_days;
            }
            if r.window_days > 0 && r.uploaded_30 <= 0 {
                l.totals.zero_upload += 1;
            }
            if r.idle_days >= rules::IDLE_THRESHOLD_DAYS {
                l.totals.idle_count += 1;
            }
            if r.invalid_seed {
                l.totals.invalid_count += 1;
            }
            if r.contract_breach {
                l.totals.contract_breach += 1;
            }
            if r.size > 0 {
                eff_sum += r.efficiency;
                eff_n += 1;
            }
            let site = if r.site.is_empty() { "未识别".to_string() } else { r.site.clone() };
            let ss = by_site.entry(site.clone()).or_insert(SiteSize { site, ..Default::default() });
            ss.count += 1;
            ss.size += r.size;
        }
        if eff_n > 0 {
            l.totals.avg_efficiency = farm::round1(eff_sum / eff_n as f64);
        }
        for ss in by_site.into_values() {
            l.sites.push(ss);
        }
        l.sites.sort_by(|a, b| b.size.cmp(&a.size));
        // 汇总只读过 refs，整表所有权直接搬进台账，避免再克隆 5000 行。
        l.rows = refs;
        Ok(l)
    }

    /// 释放日历。month 格式 YYYY-MM；空串用当前月。
    pub async fn calendar(&self, month: &str) -> Result<Calendar, String> {
        let memo = self.refs().await?;
        let refs = memo.refs.as_slice();
        let cc = &memo.cc;
        let now = cc.now;
        let month = if month.trim().is_empty() {
            farm::local_dt(now).format("%Y-%m").to_string()
        } else {
            month.trim().to_string()
        };
        // 与 Go time.ParseInLocation("2006-01", month, loc) 对齐：只接受 YYYY-MM。
        let parts: Vec<&str> = month.split('-').collect();
        if parts.len() != 2 || parts[0].len() != 4 || parts[1].len() != 2 {
            return Err(format!("月份格式应为 YYYY-MM: {month}"));
        }
        let month_start_naive = chrono::NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d")
            .map_err(|_| format!("月份格式应为 YYYY-MM: {month}"))?
            .and_hms_opt(0, 0, 0).unwrap();
        let month_start_ts = chrono::TimeZone::from_local_datetime(&chrono::Local, &month_start_naive)
            .single().ok_or_else(|| format!("月份格式应为 YYYY-MM: {month}"))?.timestamp();
        let next_month_naive = if month_start_naive.date().month() == 12 {
            chrono::NaiveDate::from_ymd_opt(month_start_naive.year() + 1, 1, 1)
        } else {
            chrono::NaiveDate::from_ymd_opt(month_start_naive.year(), month_start_naive.month() + 1, 1)
        }.unwrap().and_hms_opt(0, 0, 0).unwrap();
        let month_end_ts = chrono::TimeZone::from_local_datetime(&chrono::Local, &next_month_naive)
            .single().map(|dt| dt.timestamp()).unwrap_or(month_start_ts + 31 * 86400);
        let today = farm::day_key(now);
        let week_end = farm::day_key(now + 7 * 86400);

        let mut cal = Calendar { month, days: Vec::new(), ..Default::default() };
        let mut by_day: HashMap<String, CalendarDay> = HashMap::new();
        for r in refs {
            if r.release_at <= 0 {
                cal.unknown.count += 1;
                cal.unknown.bytes += r.size;
                continue;
            }
            if r.release_at < month_start_ts || r.release_at >= month_end_ts {
                continue;
            }
            let key = farm::local_dt(r.release_at).format("%Y-%m-%d").to_string();
            let d = by_day.entry(key.clone()).or_insert(CalendarDay {
                date: key.clone(),
                ready: key <= today,
                torrents: Vec::new(),
                ..Default::default()
            });
            d.count += 1;
            d.bytes += r.size;
            if r.hr_risk {
                d.hr_risk += 1;
                cal.summary.hr_count += 1;
            }
            d.torrents.push(CalendarTorrent {
                id: r.id, name: r.name.clone(), site: r.site.clone(), size: r.size,
                seed_days: r.seed_days, hr_risk: r.hr_risk, release_at: r.release_at, reason: r.reason.clone(),
            });
            if key == today {
                cal.summary.today_bytes += r.size;
            }
            if key > today && key <= week_end {
                cal.summary.week_bytes += r.size;
            }
            cal.summary.month_bytes += r.size;
        }
        for d in by_day.values_mut() {
            d.torrents.sort_by(|a, b| b.size.cmp(&a.size));
        }
        for r in refs {
            if !r.has_contract || r.contract_until <= 0 {
                continue;
            }
            if r.contract_breach {
                cal.summary.contract_breach += 1;
            }
            if r.contract_until < month_start_ts || r.contract_until >= month_end_ts {
                continue;
            }
            let key = farm::local_dt(r.contract_until).format("%Y-%m-%d").to_string();
            let d = by_day.entry(key.clone()).or_insert(CalendarDay {
                date: key.clone(), ready: key <= today, torrents: Vec::new(), ..Default::default()
            });
            d.contract_due += 1;
            cal.summary.contract_due += 1;
        }
        cal.days = by_day.into_values().collect();
        cal.days.sort_by(|a, b| a.date.cmp(&b.date));
        if cal.summary.today_bytes == 0 {
            for r in refs {
                if r.release_at > 0 && r.release_at <= now {
                    cal.summary.today_bytes += r.size;
                }
            }
        }
        Ok(cal)
    }

    /// 同内容矩阵。
    pub async fn matrix(&self) -> Result<Matrix, String> {
        let memo = self.refs().await?;
        Ok(matrix::matrix_of(memo.refs.as_slice()))
    }

    /// 当前快照里检测到的站点分布。
    pub async fn detected_sites(&self) -> Result<Vec<DetectedSite>, String> {
        let memo = self.refs().await?;
        let refs = memo.refs.as_slice();
        let mut counts: HashMap<String, i32> = HashMap::new();
        for r in refs {
            if r.site.is_empty() { continue; }
            *counts.entry(r.site.clone()).or_default() += 1;
        }
        let mut out: Vec<DetectedSite> = counts.into_iter().map(|(site, count)| DetectedSite { site, count }).collect();
        out.sort_by(|a, b| b.count.cmp(&a.count));
        Ok(out)
    }

    /// 站点注册表（tracker ↔ 站点）。
    pub async fn site_registry(&self) -> Result<SiteRegistry, String> {
        let memo = self.refs().await?;
        let cc = &memo.cc;
        Ok(registry::registry_of(memo.torrents.as_slice(), memo.profiles.as_slice(), cc, cc.now))
    }

    // ------------------------------------------------------------------
    // 保种契约
    // ------------------------------------------------------------------

    pub fn set_contract(&self, req: ContractRequest) -> Result<Contract, String> {
        let hash = req.hash.trim().to_lowercase();
        if hash.is_empty() {
            return Err("缺少种子 hash".to_string());
        }
        let now = chrono::Utc::now().timestamp();
        let mut until = req.until;
        if req.days > 0 {
            until = now + req.days as i64 * 86400;
        }
        if until <= 0 {
            return Err("请给出保种天数或到期时间".to_string());
        }
        let c = Contract {
            hash, until,
            note: req.note.trim().to_string(),
            created_at: now,
        };
        self.local.contract_put(c.clone())?;
        self.invalidate_refs();
        Ok(c)
    }

    pub fn remove_contract(&self, hash: &str) -> Result<(bool, String), String> {
        let key = hash.trim().to_lowercase();
        let (ok, r) = self.local.contract_delete(&key);
        r.map_err(|e| e.to_string())?;
        self.invalidate_refs();
        Ok((ok, String::new()))
    }

    pub fn contracts(&self) -> HashMap<String, Contract> {
        self.local.contract_all()
    }

    pub fn coverage(&self) -> SampleCoverage {
        self.local.coverage(chrono::Utc::now().timestamp())
    }

    // ------------------------------------------------------------------
    // 档案库（Archive 接口：做种策略归档）
    // ------------------------------------------------------------------

    /// 种子被删除前留档（手动删种）。失败只返回错误，由调用方决定是否阻断。
    pub async fn capture(&self, id: i64) -> Result<(), String> {
        let t = self.manager.get_torrent_detail(id).await.map_err(|e| e.to_string())?;
        let hash = t.hash_string.clone();
        let entry_id = if hash.is_empty() { id.to_string() } else { hash.clone() };
        let site = rules::site_of(&t);
        let mut rec = store::VaultRecord {
            entry: VaultEntry {
                id: entry_id,
                hash,
                name: t.name.clone(),
                site,
                size: t.total_size,
                deleted_at: chrono::Utc::now().timestamp(),
                seed_days: t.seconds_seeding as f64 / 86400.0,
                ratio: t.upload_ratio,
                uploaded_ever: t.uploaded_ever,
                labels: rules::non_nil_labels(&t.labels),
                server_name: t.server_name.clone(),
                kind: t.kind.clone(),
                save_path: t.download_dir.clone(),
                has_torrent: false,
                can_revive: true,
                reason: "manual".to_string(),
                ..Default::default()
            },
            magnet: magnet_of(&t),
            torrent_path: String::new(),
            files: Vec::new(),
        };
        if let Some(files) = &t.files {
            rec.files = files.iter().map(|f| VaultFile { name: f.name.clone(), size: f.length }).collect();
        }
        self.local.vault_put(rec)?;
        self.invalidate_refs();
        Ok(())
    }

    /// 删种前留档并记录删除原因（做种策略自动删种用）。
    pub async fn capture_reason(&self, id: i64, reason: &str, note: &str) -> Result<(), String> {
        self.capture(id).await?;
        if reason.is_empty() {
            return Ok(());
        }
        let t = self.manager.get_torrent_detail(id).await.map_err(|e| e.to_string())?;
        if t.hash_string.is_empty() {
            return Ok(());
        }
        self.local.vault_set_reason(&t.hash_string, reason, note)?;
        self.invalidate_refs();
        Ok(())
    }

    pub fn vault_list(&self, q: &str) -> VaultList {
        let mut recs = self.local.vault_all();
        store::sort_records_newest(&mut recs);
        let query = q.trim().to_lowercase();
        let mut out = VaultList { entries: Vec::new(), ..Default::default() };
        for r in recs {
            if !query.is_empty() {
                let hay = format!("{} {} {}", r.entry.name, r.entry.hash, r.entry.site).to_lowercase();
                if !hay.contains(&query) {
                    continue;
                }
            }
            out.bytes += r.entry.size;
            out.entries.push(r.entry);
            out.total += 1;
        }
        out
    }

    pub fn vault_detail(&self, id: &str) -> (VaultEntry, Vec<VaultFile>, bool) {
        match self.local.vault_find(id) {
            Some(r) => (r.entry, r.files, true),
            None => (VaultEntry::default(), Vec::new(), false),
        }
    }

    pub fn vault_remove(&self, id: &str) -> bool {
        let ok = self.local.vault_remove(id);
        if ok {
            self.invalidate_refs();
        }
        ok
    }

    pub fn vault_torrent_bytes(&self, id: &str) -> (Vec<u8>, bool) {
        let Some(r) = self.local.vault_find(id) else { return (Vec::new(), false) };
        if r.torrent_path.is_empty() {
            return (Vec::new(), false);
        }
        match std::fs::read(&r.torrent_path) {
            Ok(data) => (data, true),
            Err(_) => (Vec::new(), false),
        }
    }

    /// 复活档案：优先原始 .torrent，否则用留档磁力重新添加。
    /// 档案不存在归为 `NotFound`（接口层转 404）；下载器/上游失败仍走 502。
    pub async fn revive(&self, id: &str) -> Result<(i64, String), PtError> {
        let Some(r) = self.local.vault_find(id) else {
            return Err(PtError::NotFound("档案不存在".to_string()));
        };
        // .torrent 文件读取是阻塞磁盘 IO，移出 tokio worker；读不到则回退磁力。
        let file_data = if r.torrent_path.is_empty() {
            None
        } else {
            let path = r.torrent_path.clone();
            tokio::task::spawn_blocking(move || std::fs::read(&path).ok())
                .await
                .map_err(|e| PtError::Upstream(format!("读取种子文件任务失败: {e}")))?
        };
        if let Some(data) = file_data {
            if !data.is_empty() {
                let new_id = self.manager.add_torrent_by_file(
                    data, r.entry.save_path.clone(), false, r.entry.labels.clone(),
                    None, Vec::new(), Vec::new(), None,
                ).await.map_err(|e| PtError::Upstream(e.to_string()))?;
                return Ok((new_id, "torrent".to_string()));
            }
        }
        if r.magnet.trim().is_empty() {
            return Err(PtError::Upstream("该档案没有可用的磁力或种子文件".to_string()));
        }
        let new_id = self.manager.add_torrent_by_url(
            r.magnet.clone(), r.entry.save_path.clone(), false, r.entry.labels.clone(), None, None,
        ).await.map_err(|e| PtError::Upstream(e.to_string()))?;
        Ok((new_id, "magnet".to_string()))
    }

    // ------------------------------------------------------------------
    // 磁盘余量 / 淘汰建议
    // ------------------------------------------------------------------

    /// 磁盘余量：取种子最集中的那个保存目录。
    pub async fn disk_stat(&self, refs: &[TorrentRef]) -> DiskStat {
        let settings = self.pt_settings();
        let mut out = DiskStat { target_free_gb: settings.release_target_free_gb, ..Default::default() };
        let mut by_path: HashMap<String, i64> = HashMap::new();
        for r in refs {
            if r.save_path.is_empty() { continue; }
            by_path.entry(r.save_path.clone()).and_modify(|v| *v += r.size).or_insert(r.size);
        }
        let mut path = String::new();
        let mut biggest: i64 = 0;
        for (p, sz) in by_path {
            if sz > biggest {
                path = p;
                biggest = sz;
            }
        }
        if path.is_empty() {
            return out;
        }
        let (free, total) = match self.manager.get_free_space(path.clone()).await {
            Ok(v) => v,
            Err(_) => return out,
        };
        if free < 0 {
            return out;
        }
        out.path = path;
        out.free_bytes = free;
        out.total_bytes = total;
        if total > 0 {
            out.used_percent = (total - free) as f64 / total as f64 * 100.0;
        }
        if settings.release_target_free_gb > 0.0 {
            out.low_space = (free as f64) < settings.release_target_free_gb * (1 << 30) as f64;
        }
        out
    }

    /// 淘汰建议：磁盘紧张时先放哪几颗。只产出建议，不删任何种子。
    pub async fn eviction(&self, free_gb: f64, limit: i32) -> Result<Eviction, String> {
        let memo = self.refs().await?;
        let refs = memo.refs.as_slice();
        let mut target = free_gb;
        if target <= 0.0 {
            target = self.pt_settings().release_target_free_gb;
        }
        let disk = self.disk_stat(refs).await;
        let mut trig = EvictionTrigger { free_bytes: disk.free_bytes, target_free_gb: target, ..Default::default() };
        if target > 0.0 {
            trig.need_bytes = (target * (1 << 30) as f64) as i64 - disk.free_bytes;
            trig.low = trig.need_bytes > 0;
        }
        let mut cands: Vec<TorrentRef> = refs.iter().filter(|r| r.safe_to_release).cloned().collect();
        eviction::sort_for_eviction(&mut cands);
        let (eff, eff_known) = eviction::eviction_order(&cands);
        let mut limit = limit;
        if limit <= 0 { limit = 50; }
        if cands.len() > limit as usize {
            cands.truncate(limit as usize);
        }
        let mut out = Eviction {
            trigger: trig,
            candidates: Vec::new(),
            note: "按 站内相对时魔 ↓ → 稀缺度 ↑ → 体积 ↓ 排序（跨站不比绝对值）；仅建议，本面板不会删除任何种子".to_string(),
            ..Default::default()
        };
        let mut cum: i64 = 0;
        for r in cands {
            cum += r.size;
            out.total_bytes = cum;
            let pos = if let Some(v) = eff.get(&r.hash) {
                if eff_known.get(&r.hash).copied().unwrap_or(false) { Some(*v) } else { None }
            } else { None };
            let reason = eviction::eviction_reason(&r, pos);
            out.candidates.push(EvictionCandidate {
                hash: r.hash.clone(), name: r.name.clone(), site: r.site.clone(), size: r.size,
                seeders: r.seeders, scarcity: r.scarcity, bonus_per_gb: r.bonus_per_gb,
                bonus_eff: pos, efficiency: r.efficiency, safe_to_release: r.safe_to_release,
                reason, cumulative_bytes: cum,
            });
        }
        Ok(out)
    }

    /// 活动热力图。
    pub async fn activity(&self) -> Result<ActivityHeat, String> {
        let torrents = self.manager.get_torrents().await.map_err(|e| e.to_string())?;
        Ok(activity::activity_heat(torrents.as_slice(), chrono::Utc::now().timestamp()))
    }

    /// 孤立种子：下载目录里有内容但不在做种。
    pub async fn lone(&self) -> Result<LoneResult, String> {
        let torrents = self.manager.get_torrents().await.map_err(|e| e.to_string())?;
        // 目录递归遍历是阻塞磁盘 IO，移出 tokio worker，避免大目录卡住事件循环。
        Ok(tokio::task::spawn_blocking(move || activity::lone_result(torrents.as_slice()))
            .await
            .map_err(|e| format!("孤立种子扫描任务失败: {e}"))?)
    }

    // ------------------------------------------------------------------
    // 快照 / 考核
    // ------------------------------------------------------------------

    pub async fn add_snapshot(&self, mut snap: SiteSnapshot) -> Result<SiteSnapshot, String> {
        snap.id = String::new();
        snap.site = snap.site.trim().to_string();
        if snap.uploaded > 0 { snap.has_uploaded = true; }
        mpsource::validate_snapshot_full(&snap, chrono::Utc::now().timestamp())?;
        let saved = self.snaps.add(snap).map_err(|e| format!("保存快照失败: {e}"))?;
        self.invalidate_refs();
        Ok(saved)
    }

    pub async fn update_snapshot(&self, id: &str, mut upd: SnapshotUpdate) -> Result<SiteSnapshot, PtError> {
        let id = id.trim();
        if id.is_empty() {
            return Err(PtError::BadRequest("快照 id 必填".to_string()));
        }
        if let Some(site) = &upd.site {
            let site = site.trim().to_string();
            if site.is_empty() {
                return Err(PtError::BadRequest("site 必填".to_string()));
            }
            upd.site = Some(site);
        }
        let (saved, ok, err) = self.snaps.update(id, &upd);
        if let Err(e) = err {
            return Err(e);
        }
        if !ok {
            return Err(PtError::NotFound("快照不存在".to_string()));
        }
        self.invalidate_refs();
        Ok(saved)
    }

    pub async fn delete_snapshot(&self, id: &str) -> Result<(bool, String), String> {
        let (ok, err) = self.snaps.delete_one(id.trim());
        err.map_err(|e| format!("保存快照失败: {e}"))?;
        self.invalidate_refs();
        Ok((ok, String::new()))
    }

    pub async fn import_snapshots(&self, mut items: Vec<SiteSnapshot>) -> Result<usize, String> {
        if items.is_empty() { return Err("导入文件没有快照".to_string()); }
        if items.len() > snap::MAX_SNAPSHOTS_PER_SITE as usize * 20 {
            return Err("单次最多导入 8000 条快照".to_string());
        }
        for (i, it) in items.iter_mut().enumerate() {
            it.id = String::new();
            it.site = it.site.trim().to_string();
            if it.uploaded > 0 { it.has_uploaded = true; }
            if let Err(e) = mpsource::validate_snapshot_full(it, chrono::Utc::now().timestamp()) {
                return Err(format!("第 {} 条：{e}", i + 1));
            }
        }
        let n = self.snaps.add_many(items).map_err(|e| format!("保存快照失败: {e}"))?;
        self.invalidate_refs();
        Ok(n)
    }

    /// 快照列表 + 本地 vs 站点偏差。
    pub async fn snapshots(&self) -> Result<SnapshotsResponse, String> {
        let mut out = SnapshotsResponse { items: self.snaps.all(), diff: Vec::new() };
        let raw_latest = self.snaps.latest();
        if raw_latest.is_empty() {
            return Ok(out);
        }
        let memo = match self.refs().await {
            Ok(m) => m,
            Err(_) => return Ok(out),
        };
        let refs = memo.refs.as_slice();
        let profiles = memo.profiles.as_slice();
        let cc = &memo.cc;
        let canon = |raw: &str| resolve_site_name(profiles, raw);
        for it in out.items.iter_mut() {
            it.site_name = canon(&it.site);
        }
        let mut latest: HashMap<String, SiteSnapshot> = HashMap::new();
        let mut sites_of: HashMap<String, Vec<String>> = HashMap::new();
        for (_site, snap) in &raw_latest {
            let key = canon(&snap.site);
            if key.is_empty() { continue; }
            match latest.get(&key) {
                Some(cur) if snap.at <= cur.at => {}
                _ => { latest.insert(key.clone(), snap.clone()); }
            }
            if !sites_of.get(&key).map(|v| v.contains(&snap.site)).unwrap_or(false) {
                sites_of.entry(key.clone()).or_default().push(snap.site.clone());
            }
        }
        let mut local_up: HashMap<String, i64> = HashMap::new();
        for r in refs {
            local_up.entry(canon(&r.site)).and_modify(|v| *v += r.uploaded_ever).or_insert(r.uploaded_ever);
        }
        // 复用 memo 内已解析归属与时魔集合量，不再二次 resolve_all / bonus_ctx_by_site；
        // measured 复用本轮已取的 items/latest，避免第二次 snaps.all()/latest()。
        let bonus_by_site = &cc.bonus;
        let measured = measured::measured_bonus_by_site_from_history(&out.items, &raw_latest, profiles);
        for (site, snap) in latest {
            let mut d = SnapshotDiff {
                site: site.clone(),
                sites: sites_of.get(&site).cloned().unwrap_or_default(),
                days_since: (cc.now - snap.at) as f64 / 86400.0,
                ..Default::default()
            };
            if snap.uploaded > 0 {
                if let Some(&lv) = local_up.get(&site) {
                    if lv > 0 {
                        d.local_vs_site_ratio = lv as f64 / snap.uploaded as f64;
                    }
                }
            }
            if let Some(bc) = bonus_by_site.get(&site) {
                if bc.has_params && bc.count > 0 {
                    let p = self.profile_for(&site, profiles);
                    if bonus_engine_of(&p) == BONUS_ENGINE_NEXUSPHP {
                        d.bonus_sum_a = bc.sum_a;
                        d.bonus_a_scale = bc.scale;
                        d.bonus_per_hour_formula = bonus::bonus_total_from(&p, bc.sum_a_for_b(), bc.per_count);
                        d.bonus_a_sum_observed = p.bonus_a_sum_observed.unwrap_or(0.0);
                    }
                }
            }
            if let Some(m) = measured.get(&site) {
                d.bonus_measured_hours = m.hours;
                d.bonus_measured_by_source = m.by_source;
                if m.reason.is_empty() {
                    d.bonus_per_hour_measured = m.per_hour;
                    d.bonus_measured_ok = true;
                }
            }
            out.diff.push(d);
        }
        out.diff.sort_by(|a, b| a.site.cmp(&b.site));
        Ok(out)
    }

    pub async fn delete_snapshots(&self, site: &str) -> Result<(bool, String), String> {
        let profiles = self.store.get().site_profiles;
        let target = resolve_site_name(&profiles, site);
        if target.trim().is_empty() {
            return Ok((false, String::new()));
        }
        let (n, err) = self.snaps.delete_where(|it| resolve_site_name(&profiles, &it.site) == target);
        err.map_err(|e| format!("保存快照失败: {e}"))?;
        if n > 0 {
            self.invalidate_refs();
        }
        Ok((n > 0, String::new()))
    }

    /// 考核列表与进度。
    pub async fn exams(&self) -> Result<ExamResponse, String> {
        let mut out = ExamResponse { items: Vec::new(), alerts: Vec::new() };
        let exams = self.snaps.exams();
        let memo = match self.refs().await {
            Ok(m) => m,
            Err(_) => return Ok(out),
        };
        let refs = memo.refs.as_slice();
        let profiles = memo.profiles.as_slice();
        let cc = &memo.cc;
        let canon = |raw: &str| resolve_site_name(profiles, raw);
        let mut upload_gb: HashMap<String, f64> = HashMap::new();
        let mut seed_size_gb: HashMap<String, f64> = HashMap::new();
        let mut download_gb: HashMap<String, f64> = HashMap::new();
        let mut hr_risk: HashMap<String, i32> = HashMap::new();
        for r in refs {
            let site = canon(&r.site);
            upload_gb.entry(site.clone()).and_modify(|v| *v += r.uploaded_ever as f64 / (1 << 30) as f64).or_insert(r.uploaded_ever as f64 / (1 << 30) as f64);
            download_gb.entry(site.clone()).and_modify(|v| *v += r.downloaded_ever as f64 / (1 << 30) as f64).or_insert(r.downloaded_ever as f64 / (1 << 30) as f64);
            if r.status == Status::Seeding && r.seed_days > 0.0 {
                seed_size_gb.entry(site.clone()).and_modify(|v| *v += r.size as f64 / (1 << 30) as f64).or_insert(r.size as f64 / (1 << 30) as f64);
            }
            if r.hr_risk {
                *hr_risk.entry(site).or_default() += 1;
            }
        }
        for e in exams {
            let key = canon(&e.site);
            let mut p = ExamProgress { met: Vec::new(), missing: Vec::new(), ..Default::default() };
            p.local_upload_gb = upload_gb.get(&key).copied().unwrap_or(0.0);
            p.local_seeding_size_gb = seed_size_gb.get(&key).copied().unwrap_or(0.0);
            if download_gb.get(&key).copied().unwrap_or(0.0) > 0.0 {
                p.local_ratio = upload_gb.get(&key).copied().unwrap_or(0.0) / download_gb[&key];
            }
            if e.deadline > 0 {
                p.days_left = (e.deadline - cc.now) as f64 / 86400.0;
            }
            if e.min_ratio > 0.0 {
                if p.local_ratio >= e.min_ratio { p.met.push("分享率".to_string()); } else { p.missing.push("分享率".to_string()); }
            }
            if e.min_upload_gb > 0.0 {
                if p.local_upload_gb >= e.min_upload_gb { p.met.push("上传量".to_string()); } else { p.missing.push("上传量".to_string()); }
            }
            if e.min_seeding_size_gb > 0.0 {
                if p.local_seeding_size_gb >= e.min_seeding_size_gb { p.met.push("做种体积".to_string()); } else { p.missing.push("做种体积".to_string()); }
            }
            out.items.push(ExamItem {
                site: e.site.clone(), name: e.name.clone(), deadline: e.deadline,
                min_ratio: e.min_ratio, min_upload_gb: e.min_upload_gb,
                min_seeding_size_gb: e.min_seeding_size_gb, min_seed_days: e.min_seed_days,
                site_name: key, progress: p, lower_bound: true,
                note: "本地累计为站点统计的下界（促销会放大、站点只计有效 peer）".to_string(),
            });
        }
        let latest = canonical_latest(self.snaps.latest(), profiles);
        out.alerts = build_exam_alerts(&out.items, &latest, &hr_risk);
        Ok(out)
    }

    pub async fn save_exam(&self, e: Exam) -> Result<Exam, String> {
        let mut e = e;
        e.site = e.site.trim().to_string();
        if e.site.is_empty() { return Err("site 必填".to_string()); }
        if e.site.len() > 80 || e.name.len() > 120 { return Err("站点名或考核名称过长".to_string()); }
        if e.min_ratio < 0.0 || e.min_upload_gb < 0.0 || e.min_seeding_size_gb < 0.0 || e.min_seed_days < 0.0 {
            return Err("考核阈值不能为负数".to_string());
        }
        let (saved, err) = self.snaps.put_exam(e);
        err.map_err(|e| e.to_string())?;
        self.invalidate_refs();
        Ok(saved)
    }

    pub async fn delete_exam(&self, site: &str) -> Result<(bool, String), String> {
        let (ok, err) = self.snaps.delete_exam(site);
        err.map_err(|e| format!("保存快照失败: {e}"))?;
        self.invalidate_refs();
        Ok((ok, String::new()))
    }

    // ------------------------------------------------------------------
    // MoviePilot 数据源
    // ------------------------------------------------------------------

    pub fn mp_source_status(&self) -> MPSourceStatus {
        let cfg = self.store.get().movie_pilot;
        let mut status = MPSourceStatus {
            enabled: cfg.enabled,
            base_url: cfg.base_url.clone(),
            token_set: !cfg.token.trim().is_empty(),
            interval_minutes: mpsource::mp_interval(cfg.interval_minutes),
            last_sync_at: cfg.last_sync_at,
            last_error: cfg.last_error.clone(),
            last_count: cfg.last_count,
            last_message: cfg.last_message.clone(),
            last_data_at: cfg.last_data_at.unwrap_or(0),
            unchanged_syncs: cfg.unchanged_syncs.unwrap_or(0),
            ..Default::default()
        };
        if let Some(data_at) = cfg.last_data_at {
            if data_at > 0 {
                let age = (chrono::Utc::now().timestamp() - data_at) as f64 / 3600.0;
                if age > 0.0 {
                    status.data_age_hours = age;
                    status.stale = age >= mpsource::MP_STALE_HOURS as f64;
                }
            }
        }
        let mut sites: std::collections::HashSet<String> = std::collections::HashSet::new();
        for it in self.snaps.all() {
            if it.source == snap::SNAPSHOT_SOURCE_AUTO {
                status.snapshot_count += 1;
                sites.insert(it.site);
            }
        }
        status.site_count = sites.len() as i32;
        status
    }

    pub fn save_mp_source(&self, in_cfg: MPSourceConfig) -> Result<MPSourceStatus, String> {
        // 先在内存副本上做参数校验（地址归一化 / 启用校验），避免落盘后才回滚。
        let mut probe = self.store.get();
        mpsource::apply_mp_source_config(&mut probe, &in_cfg)?;
        self.store
            .update(|st| {
                let _ = mpsource::apply_mp_source_config(st, &in_cfg);
            })
            .map_err(|e| format!("保存数据源配置失败: {e}"))?;
        self.invalidate_refs();
        Ok(self.mp_source_status())
    }

    /// 自动同步（后台循环用）：未启用直接跳过。
    pub async fn sync_mp_source(&self) -> Result<MPSyncResult, MPSyncError> {
        let cfg = self.store.get().movie_pilot;
        if !cfg.enabled {
            return Err(MPSyncError {
                message: "数据源未启用".to_string(),
                result: MPSyncResult::default(),
            });
        }
        self.sync_mp(&cfg).await
    }

    /// 手动同步：不受「启用自动同步」开关限制。
    pub async fn sync_mp_source_now(&self) -> Result<MPSyncResult, MPSyncError> {
        let cfg = self.store.get().movie_pilot;
        self.sync_mp(&cfg).await
    }

    /// 后台循环：每分钟检查是否到点。
    pub async fn run_mp_source(self: Arc<Self>, stop: &tokio::sync::Notify) {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            tokio::select! {
                _ = stop.notified() => return,
                _ = tick.tick() => {
                    let cfg = self.store.get().movie_pilot;
                    if !cfg.enabled || cfg.base_url.trim().is_empty() { continue; }
                    let due = cfg.last_sync_at + mpsource::mp_interval(cfg.interval_minutes) as i64 * 60;
                    if chrono::Utc::now().timestamp() < due { continue; }
                    if let Err(e) = self.sync_mp_source().await {
                        tracing::warn!(err = %e.message, "MoviePilot 数据源同步失败");
                    }
                }
            }
        }
    }

    async fn sync_mp(&self, cfg: &crate::state::MoviePilotSource) -> Result<MPSyncResult, MPSyncError> {
        if cfg.base_url.trim().is_empty() {
            return Err(MPSyncError {
                message: "尚未配置 MoviePilot 地址".to_string(),
                result: MPSyncResult::default(),
            });
        }
        if cfg.token.trim().is_empty() {
            return Err(MPSyncError {
                message: "尚未配置 MoviePilot 接入令牌".to_string(),
                result: MPSyncResult::default(),
            });
        }
        // 防重入：对齐 Go `mpSyncing.CompareAndSwap(false, true)`，未抢到直接返回“进行中”（err=nil）。
        if self
            .mp_syncing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(MPSyncResult {
                message: "已有一次同步在进行中".to_string(),
                ..Default::default()
            });
        }
        let _guard = MpSyncGuard { flag: &self.mp_syncing };
        // 串行化：对齐 Go `mpSyncMu.Lock()`，覆盖整个同步过程（含在途网络请求）。
        let _mu = self.mp_sync_mu.lock().await;

        let now = chrono::Utc::now().timestamp();
        let mut result = MPSyncResult { at: now, sites: Vec::new(), ..Default::default() };
        let (items, source) = match mpsource::fetch_mp_site_stats(&cfg.base_url, &cfg.token).await {
            Ok(v) => v,
            Err(e) => {
                self.record_mp_sync_error(&e);
                return Err(MPSyncError { message: e, result });
            }
        };
        // 对齐 Go：拉取成功但 0 个站点同样按失败记录原因。
        if items.is_empty() {
            let e = "MoviePilot 返回了 0 个站点；请确认其站点已配置完成且令牌有权限";
            self.record_mp_sync_error(e);
            return Err(MPSyncError {
                message: e.to_string(),
                result,
            });
        }
        let profiles = self.store.get().site_profiles;
        let prev_cfg = self.store.get().movie_pilot;
        let mut latest = self.snaps.latest();
        let mut last_err: Option<String> = None;
        let mut unusable: i32 = 0;
        let mut deduped: i32 = 0;
        let mut newest_data_at: i64 = 0;
        for raw in &items {
            let (snap, ok) = mpsource::mp_snapshot_from(raw, &profiles, now);
            if !ok {
                unusable += 1;
                result.skipped += 1;
                continue;
            }
            if snap.source_at > newest_data_at {
                newest_data_at = snap.source_at;
            }
            if mpsource::skip_mp_duplicate(&latest, &snap, now) {
                deduped += 1;
                result.skipped += 1;
                continue;
            }
            match self.snaps.add(snap.clone()) {
                Ok(written) => {
                    result.written += 1;
                    result.sites.push(written.site.clone());
                    latest.insert(written.site.clone(), written);
                }
                Err(e) => {
                    last_err = Some(e);
                    result.skipped += 1;
                }
            }
        }
        // 快照已批量写入（含部分失败），派生结果失效；成功/部分失败两条返回路径都覆盖。
        self.invalidate_refs();
        if let Some(e) = last_err {
            // 落盘原始失败原因（对齐 Go recordMPSyncError(lastErr)），返回信息再带前缀；
            // 已累计的 result 一并带出，供 API 层按 Go 口径透出明细。
            self.record_mp_sync_error(&e);
            return Err(MPSyncError {
                message: format!("部分快照写入失败: {e}"),
                result,
            });
        }
        let streak = if result.written == 0 && deduped > 0 && unusable == 0 {
            prev_cfg.unchanged_syncs.unwrap_or(0) + 1
        } else {
            0
        };
        let data_at = if newest_data_at > 0 { newest_data_at } else { prev_cfg.last_data_at.unwrap_or(0) };
        result.message = mpsource::mp_sync_message(&source, items.len() as i32, result.written, deduped, unusable);
        let hint = mpsource::mp_stale_hint(result.written, deduped, data_at, streak, now);
        if !hint.is_empty() {
            result.message += &format!("；{hint}");
        }
        if let Err(e) = self.store.update(|st| {
            st.movie_pilot.last_sync_at = now;
            st.movie_pilot.last_error = String::new();
            st.movie_pilot.last_count = result.written;
            st.movie_pilot.last_message = result.message.clone();
            st.movie_pilot.last_data_at = Some(data_at);
            st.movie_pilot.unchanged_syncs = Some(streak);
        }) {
            // 对齐 Go：状态落盘失败仅告警，不把成功同步降级为错误。
            tracing::warn!(err = %e, "MoviePilot 同步状态落盘失败");
        }
        Ok(result)
    }

    /// 对齐 Go `recordMPSyncError`：把失败原因截断到 300 字符落盘到 `movie_pilot.last_error`。
    fn record_mp_sync_error(&self, err: &str) {
        let msg = clip_300(err);
        if let Err(e) = self.store.update(|st| st.movie_pilot.last_error = msg) {
            tracing::warn!(err = %e, "MoviePilot 失败原因落盘失败");
        }
        self.invalidate_refs();
    }

    // ------------------------------------------------------------------
    // 农场流量日聚合（委托 farm 模块）
    // ------------------------------------------------------------------

    /// 站点刷流看板，窗口收敛到 [7,30]。
    pub async fn farm_traffic(&self, days: i32) -> Result<farm::FarmReport, String> {
        self.farm_traffic_range(days, "", "").await
    }

    /// 站点刷流看板，支持自定义闭区间日期（YYYY-MM-DD）。
    pub async fn farm_traffic_range(&self, days: i32, from: &str, to: &str) -> Result<farm::FarmReport, String> {
        let memo = self.refs().await?;
        let refs = memo.refs.as_slice();
        let profiles = memo.profiles.as_slice();
        let cc = &memo.cc;
        let now = cc.now;
        let mut days = days;
        let mut custom_from: Option<i64> = None;
        let mut custom_to: Option<i64> = None;
        let from = from.trim();
        let to = to.trim();
        if !from.is_empty() || !to.is_empty() {
            if from.is_empty() || to.is_empty() {
                return Err("自定义区间必须同时提供 from 和 to".to_string());
            }
            let start = chrono::NaiveDate::parse_from_str(from, "%Y-%m-%d")
                .map_err(|_| "from 日期格式应为 YYYY-MM-DD".to_string())?
                .and_hms_opt(0, 0, 0)
                .and_then(|d| chrono::TimeZone::from_local_datetime(&chrono::Local, &d).single())
                .map(|dt| dt.timestamp())
                .ok_or_else(|| "from 日期无效".to_string())?;
            let end = chrono::NaiveDate::parse_from_str(to, "%Y-%m-%d")
                .map_err(|_| "to 日期格式应为 YYYY-MM-DD".to_string())?
                .and_hms_opt(0, 0, 0)
                .and_then(|d| chrono::TimeZone::from_local_datetime(&chrono::Local, &d).single())
                .map(|dt| dt.timestamp())
                .ok_or_else(|| "to 日期无效".to_string())?;
            let today0 = chrono::Local::now().date_naive().and_hms_opt(0, 0, 0)
                .and_then(|d| chrono::TimeZone::from_local_datetime(&chrono::Local, &d).single())
                .map(|dt| dt.timestamp())
                .unwrap_or_else(|| chrono::Utc::now().timestamp());
            if end > today0 { return Err("to 不能晚于今天".to_string()); }
            if start > end { return Err("from 不能晚于 to".to_string()); }
            let d = (end - start) / 86400 + 1;
            if d < 1 || d > farm::FARM_MAX_DAYS as i64 {
                return Err("自定义区间需在 1-30 天之间".to_string());
            }
            days = d as i32;
            custom_from = Some(start);
            custom_to = Some(end);
        }
        Ok(farm_report_range(
            refs, profiles, cc, now, days, custom_from, custom_to,
            &self.local, &self.snaps,
        ))
    }
}

// ---------------------------------------------------------------------------
// 纯函数 / 辅助
// ---------------------------------------------------------------------------

/// 批量解析每颗种子的站点归属：请求内按主机缓存规则命中，结果供时魔汇总与台账行复用。
fn resolve_all(
    profiles: &[SiteProfile],
    cc: &CalcCtx,
    torrents: &[Torrent],
) -> Vec<rules::Resolved> {
    let mut matcher = rules::SiteMatcher::new(profiles);
    torrents
        .iter()
        .map(|t| {
            let primary = rules::site_of(t);
            let (display, profile, has_profile) =
                rules::display_site_with(t, cc, &mut matcher, &primary);
            rules::Resolved { primary, display, profile, has_profile }
        })
        .collect()
}

/// 按展示名预计算每站的时魔集合量（nexusphp ΣA/颗数 + manual 做种体积）。
fn bonus_ctx_by_site(
    torrents: &[Torrent],
    profiles: &[SiteProfile],
    resolved: &[rules::Resolved],
    now: i64,
) -> HashMap<String, bonus::BonusCtx> {
    let mut out: HashMap<String, bonus::BonusCtx> = HashMap::new();
    let mut by_name: HashMap<String, SiteProfile> = HashMap::new();
    for p in profiles {
        if !p.enabled { continue; }
        let ok = bonus::bonus_params_of(p);
        let (re, bad) = bonus::compile_official_pattern(p.bonus_official_pattern.as_deref().unwrap_or(""));
        out.insert(p.name.clone(), bonus::BonusCtx { has_params: ok, official_re: re, official_bad: bad, ..Default::default() });
        by_name.insert(p.name.clone(), p.clone());
    }
    for (t, r) in torrents.iter().zip(resolved.iter()) {
        if t.total_size <= 0 || r.display.is_empty() { continue; }
        // 直接在表内可变引用上累加，不再逐条 clone BonusCtx（含编译好的正则）再插回。
        let Some(bc) = out.get_mut(&r.display) else { continue; };
        if bonus::status_of(t) == crate::pt::types::Status::Seeding {
            if bc.has_params {
                let (seeders, _) = bonus::swarm_counts(t);
                let (age_days, _) = bonus::age_of(t, now);
                bc.sum_a += bonus::a_value_of(t, &r.profile, age_days, seeders);
                bc.count += 1;
                if bonus::counted_for_per_seeding(t, &r.profile, bc.official_re.as_ref()) {
                    bc.per_count += 1;
                }
            }
            bc.site_seed_bytes += t.total_size;
        }
    }
    for (name, bc) in &mut out {
        if let Some(p) = by_name.get(name) {
            let k = bonus::calibration_scale(p, bc.sum_a);
            if k > 0.0 {
                bc.scale = k;
            }
        }
    }
    out
}

/// 站点名归一化后的最新快照。
fn canonical_latest(
    raw: HashMap<String, SiteSnapshot>,
    profiles: &[SiteProfile],
) -> HashMap<String, SiteSnapshot> {
    let mut out: HashMap<String, SiteSnapshot> = HashMap::new();
    for (_k, snap) in raw {
        let key = resolve_site_name(profiles, &snap.site);
        if key.is_empty() { continue; }
        match out.get(&key) {
            Some(cur) if snap.at <= cur.at => {}
            _ => { out.insert(key, snap); }
        }
    }
    out
}

fn build_exam_alerts(
    items: &[ExamItem],
    latest: &HashMap<String, SiteSnapshot>,
    hr_risk: &HashMap<String, i32>,
) -> Vec<ExamAlert> {
    let mut alerts: Vec<ExamAlert> = Vec::new();
    for item in items {
        let p = &item.progress;
        if p.missing.is_empty() || item.deadline <= 0 { continue; }
        let level: &str;
        let detail: String;
        if p.days_left <= 0.0 {
            level = "critical";
            detail = format!("考核已截止，仍有未达标项：{}", p.missing.join("、"));
        } else if p.days_left <= 7.0 {
            level = "critical";
            detail = format!("距离考核截止约 {} 天，仍有未达标项：{}", p.days_left.ceil() as i32, p.missing.join("、"));
        } else {
            level = "warning";
            detail = format!("距离考核截止约 {} 天，仍有未达标项：{}", p.days_left.ceil() as i32, p.missing.join("、"));
        }
        alerts.push(ExamAlert { level: level.to_string(), site: item.site.clone(), title: "考核进度提醒".to_string(), detail });
    }
    for (site, snap) in latest {
        if snap.hnr_unsatisfied > 0 {
            alerts.push(ExamAlert {
                level: "critical".to_string(), site: site.clone(), title: "站点 H&R 未满足".to_string(),
                detail: format!("最近快照记录 H&R 未满足 {} 条，请到站点确认并及时补种。", snap.hnr_unsatisfied),
            });
        } else if snap.hnr_pre_warning > 0 {
            alerts.push(ExamAlert {
                level: "warning".to_string(), site: site.clone(), title: "站点 H&R 预警告".to_string(),
                detail: format!("最近快照记录 H&R 预警 {} 条，建议检查即将到期的种子。", snap.hnr_pre_warning),
            });
        }
    }
    for (site, n) in hr_risk {
        alerts.push(ExamAlert {
            level: "warning".to_string(), site: site.clone(), title: "本地 H&R 风险".to_string(),
            detail: format!("按本地做种时长估算，有 {n} 颗种子尚未满足 H&R，到期前请保持做种。"),
        });
    }
    alerts
}

/// 概览级告警。
fn overview_warnings(o: &Overview) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if o.coverage.days < 29 {
        let from = &o.coverage.from;
        if from.is_empty() {
            out.push("还未开始采样，上传量暂无数据（采样满 1 天后开始统计）".to_string());
        } else if o.coverage.days == 0 {
            out.push(format!("采样不足 1 天（{from} 起），上传量暂无数据"));
        } else {
            out.push(format!("采样仅覆盖 {} 天（{from} 起），上传量最多统计这 {} 天", o.coverage.days, o.coverage.days));
        }
    }
    if o.invalid_count > 0 {
        out.push(format!("{} 个种子的站点已判为未注册（站点已删种），占 {}", o.invalid_count, human_bytes(o.invalid_bytes)));
    }
    if o.idle_count > 0 {
        out.push(format!("{} 个种子连续 {} 天以上没有上传增长，占 {}", o.idle_count, rules::IDLE_THRESHOLD_DAYS, human_bytes(o.idle_bytes)));
    }
    if o.contract_breach > 0 {
        out.push(format!("{} 个种子的保种契约已过期未解除", o.contract_breach));
    }
    if o.over_budget_count > 0 {
        out.push(format!("{} 个站点超出保种预算，合计超出 {}", o.over_budget_count, human_bytes(o.over_budget_bytes)));
    }
    out
}

fn today_note(t: &crate::pt::store::TodayDelta, q: &DeltaQuality) -> String {
    match q {
        DeltaQuality::Exact => {
            if t.by_sample {
                "按今日采样逐次累加（含当天加、当天删的种子；起点是今天第一次采样）".to_string()
            } else {
                format!("与 {} 逐个对比得到", t.prev_day)
            }
        }
        DeltaQuality::Partial => {
            if t.by_sample {
                format!("按今日采样累加，另有部分种子只能与 {} 对比，合计偏小", t.prev_day)
            } else {
                format!("相对 {}：部分种子当日新加或未被采到，合计偏小", t.prev_day)
            }
        }
        DeltaQuality::Rollback => "计数器读数回退（重置或更换下载器），本次不计算增量".to_string(),
        DeltaQuality::Unknown => {
            if !t.has_prev {
                format!("缺少 {} 的采样，且今天还没有累加到增量", t.prev_day)
            } else {
                "暂无可比基线，无法计算增量".to_string()
            }
        }
    }
}

fn human_bytes(bytes: i64) -> String {
    if bytes <= 0 { return "0 B".to_string(); }
    let units = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i > 0 && i < units.len() - 1 && v >= 1023.5 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 || v >= 100.0 {
        format!("{} {}", (v + 0.5) as i64, units[i])
    } else {
        format!("{v:.2} {}", units[i])
    }
}

/// 优先用下载器给的磁力；没有就用 infohash + tracker 重建。
fn magnet_of(t: &Torrent) -> String {
    let m = t.magnet_link.trim();
    if !m.is_empty() { return m.to_string(); }
    if t.hash_string.is_empty() { return String::new(); }
    let mut b = format!("magnet:?xt=urn:btih:{}", t.hash_string.to_lowercase());
    if !t.name.is_empty() {
        b += &format!("&dn={}", url_query_escape(&t.name));
    }
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut add = |announce: &str| {
        let a = announce.trim();
        if a.is_empty() || !seen.insert(a.to_string()) { return; }
        b += &format!("&tr={}", url_query_escape(a));
    };
    if let Some(tr) = &t.trackers {
        for x in tr { add(&x.announce); }
    }
    if let Some(ts) = &t.tracker_stats {
        for x in ts { add(&x.announce); }
    }
    b
}

fn url_query_escape(s: &str) -> String {
    s.replace(' ', "%20").replace('&', "%26").replace('+', "%2B").replace('#', "%23").replace('?', "%3F")
}

/// 农场看板纯计算部分。
#[allow(clippy::too_many_arguments)]
fn farm_report_range(
    refs: &[TorrentRef],
    profiles: &[SiteProfile],
    cc: &CalcCtx,
    now: i64,
    days: i32,
    custom_from: Option<i64>,
    custom_to: Option<i64>,
    local: &store::Store,
    snaps: &snap::SnapStore,
) -> farm::FarmReport {
    let mut days = days;
    if days <= 0 { days = farm::FARM_MAX_DAYS; }
    if days < 1 { days = 1; }
    if custom_to.is_none() && days < farm::FARM_MIN_DAYS { days = farm::FARM_MIN_DAYS; }
    if days > farm::FARM_MAX_DAYS { days = farm::FARM_MAX_DAYS; }
    let end = custom_to.unwrap_or(now);
    let start = custom_from.unwrap_or_else(|| end - (days as i64 - 1) * 86400);

    let mut series: Vec<String> = Vec::with_capacity(days as usize);
    for i in 0..days as i64 {
        series.push(farm::day_key(start + i * 86400));
    }

    let mut site_of_hash: HashMap<String, String> = HashMap::new();
    let mut site_of_base: HashMap<String, String> = HashMap::new();
    let mut ambiguous_base: HashMap<String, bool> = HashMap::new();
    let mut note_site = |key: &str, site: &str| {
        let base = identity::sample_base_hash(key);
        match site_of_base.get(&base) {
            Some(prev) if prev != site => { ambiguous_base.insert(base, true); }
            None => { site_of_base.insert(base, site.to_string()); }
            _ => {}
        }
    };
    let mut hash_size: HashMap<String, i64> = HashMap::new();
    let mut hash_name: HashMap<String, String> = HashMap::new();
    let mut live_by_hash: HashMap<String, bool> = HashMap::new();
    let mut count_of: HashMap<String, i32> = HashMap::new();
    let mut size_of: HashMap<String, i64> = HashMap::new();
    let mut seen_site_hash: HashMap<String, bool> = HashMap::new();

    for r in refs {
        let base = identity::sample_base_hash(&r.hash);
        let site = if r.site.is_empty() { "未识别".to_string() } else { r.site.clone() };
        site_of_hash.insert(base.clone(), site.clone());
        note_site(&base, &site);
        hash_size.insert(base.clone(), r.size);
        hash_name.insert(base.clone(), r.name.clone());
        live_by_hash.insert(base.clone(), true);
        let sk = format!("{site}\u{0}{base}");
        if !seen_site_hash.contains_key(&sk) {
            seen_site_hash.insert(sk, true);
            *count_of.entry(site.clone()).or_default() += 1;
            *size_of.entry(site).or_default() += r.size;
        }
    }
    for (key, site) in local.hosts() {
        if site_of_hash.contains_key(&key) { continue; }
        let mut site = site;
        let (p, ok) = match_site_profile(profiles, &site);
        if ok && !p.name.is_empty() { site = p.name; }
        site_of_hash.insert(key.clone(), site.clone());
        note_site(&key, &site);
    }
    for rec in local.vault_all() {
        let hash = rec.entry.hash.trim().to_lowercase();
        if hash.is_empty() || live_by_hash.contains_key(&hash) { continue; }
        if site_of_hash.contains_key(&hash) { continue; }
        let site = if rec.entry.site.is_empty() { "未识别".to_string() } else { rec.entry.site.clone() };
        site_of_hash.insert(hash.clone(), site.clone());
        note_site(&hash, &site);
        if rec.entry.size > 0 { hash_size.insert(hash.clone(), rec.entry.size); }
        if !rec.entry.name.is_empty() { hash_name.insert(hash, rec.entry.name.clone()); }
    }

    let deltas = local.daily_deltas_until(now, end, days);
    let mut index: HashMap<String, usize> = HashMap::new();
    for (i, d) in series.iter().enumerate() { index.insert(d.clone(), i); }
    let mut global_known: HashMap<String, bool> = HashMap::new();
    let mut farms: HashMap<String, farm::SiteFarm> = HashMap::new();
    let make_farm = |site: &str| farm::SiteFarm {
        site: site.to_string(),
        top: Vec::new(),
        days: series.iter().map(|d| farm::FarmDay { date: d.clone(), ..Default::default() }).collect(),
        ..Default::default()
    };
    for site in count_of.keys() {
        farms.entry(site.clone()).or_insert_with(|| make_farm(site));
    }

    let mut per_hash: HashMap<String, farm::Contrib> = HashMap::new();
    let mut lost_up: i64 = 0;
    let mut lost_down: i64 = 0;
    for (hash, by_day) in &deltas {
        let site = match site_of_hash.get(hash) {
            Some(s) => s.clone(),
            None => {
                let base = identity::sample_base_hash(hash);
                if !ambiguous_base.get(&base).copied().unwrap_or(false) {
                    site_of_base.get(&base).cloned().unwrap_or_default()
                } else { String::new() }
            }
        };
        if site.is_empty() {
            for d in by_day.values() { lost_up += d.up; lost_down += d.down; }
            continue;
        }
        let f = farms.entry(site.clone()).or_insert_with(|| make_farm(&site));
        let mut c = farm::Contrib { up: 0, down: 0 };
        for (date, d) in by_day {
            let Some(&i) = index.get(date) else { continue };
            let day = &mut f.days[i];
            if !day.known { day.known = true; f.known_days += 1; }
            global_known.insert(date.clone(), true);
            day.up += d.up;
            if d.down_known && !day.down_known { day.down_known = true; f.down_days += 1; }
            day.down += d.down;
            f.uploaded += d.up;
            f.downloaded += d.down;
            c.up += d.up;
            c.down += d.down;
        }
        if c.up != 0 || c.down != 0 {
            per_hash.entry(hash.clone()).or_default().up += c.up;
            per_hash.entry(hash.clone()).or_default().down += c.down;
        }
    }

    let latest_snap = snaps.latest();
    let mut report = farm::FarmReport {
        days,
        from: series.first().cloned().unwrap_or_default(),
        to: series.last().cloned().unwrap_or_default(),
        series,
        sites: Vec::new(),
        coverage: cc.coverage.clone(),
        expected_days: days,
        sampled_days: global_known.len() as i32,
        coverage_ratio: farm::ratio_float(global_known.len() as i32, days),
        sample_gaps: Vec::new(),
        unattributed_uploaded: lost_up,
        unattributed_downloaded: lost_down,
        note: "只统计本地采样实测增量（不是站点统计）；站点数字来自手工快照，倍率按日粒度近似——免费种不计下载、2x 上传双倍，都会让站点侧高于本地。".to_string(),
        ..Default::default()
    };
    for date in &report.series {
        if !global_known.contains_key(date) { report.sample_gaps.push(date.clone()); }
    }
    if lost_up > 0 {
        report.note += " 另有一段增量查不到站点归属（这些种子在归属落盘上线之前就已删除），计入「未归属」而不猜站。";
    }

    let mut top_agg: HashMap<(String, String), farm::FarmTop> = HashMap::new();
    for (key, c) in per_hash {
        let base = identity::sample_base_hash(&key);
        let site = site_of_hash.get(&key).cloned().unwrap_or_default();
        if site.is_empty() { continue; }
        let k = (site.clone(), base.clone());
        let it = top_agg.entry(k).or_insert(farm::FarmTop {
            hash: base.clone(),
            name: hash_name.get(&base).cloned().unwrap_or_default(),
            size: hash_size.get(&base).copied().unwrap_or(0),
            deleted: !live_by_hash.contains_key(&base),
            ..Default::default()
        });
        it.uploaded += c.up;
        it.downloaded += c.down;
    }
    let mut top_by_site: HashMap<String, Vec<farm::FarmTop>> = HashMap::new();
    for ((site, _), mut it) in top_agg {
        if it.size > 0 { it.efficiency = farm::round2(it.uploaded as f64 / it.size as f64); }
        top_by_site.entry(site).or_default().push(it);
    }
    for list in top_by_site.values_mut() {
        list.sort_by(|a, b| b.uploaded.cmp(&a.uploaded).then(a.name.cmp(&b.name)));
        if list.len() > farm::FARM_TOP_N { list.truncate(farm::FARM_TOP_N); }
    }

    for (site, f) in farms {
        let mut f = f;
        f.count = count_of.get(&site).copied().unwrap_or(0);
        f.size = size_of.get(&site).copied().unwrap_or(0);
        if f.known_days > 0 { f.daily_upload = f.uploaded as f64 / f.known_days as f64; }
        f.coverage = farm::ratio_float(f.known_days, days);
        if let Some(t) = top_by_site.get(&site) { f.top = t.clone(); }
        if let Some(snap) = latest_snap.get(&site) {
            f.site_uploaded_set = farm::site_uploaded_present(snap);
            f.site_uploaded = snap.uploaded;
            f.site_downloaded = snap.downloaded;
            f.site_ratio = snap.ratio;
            f.site_at = snap.at;
        }
        let (promo, detail, note) = promo_of(&site, &deltas, &site_of_hash, &site_of_base, &ambiguous_base, &report.series, snaps);
        if note.is_empty() {
            f.promo = Some(promo);
            f.promo_days = detail.span_days;
            f.promo_detail = Some(detail);
        } else {
            f.promo_note = note;
        }
        report.totals.uploaded += f.uploaded;
        report.totals.downloaded += f.downloaded;
        report.totals.count += f.count;
        report.totals.size += f.size;
        report.sites.push(f);
    }
    report.totals.known_days = global_known.len() as i32;
    if report.totals.known_days > 0 {
        report.totals.daily_upload = report.totals.uploaded as f64 / report.totals.known_days as f64;
    }
    report.sites.sort_by(|a, b| b.uploaded.cmp(&a.uploaded).then(a.site.cmp(&b.site)));
    report
}

fn promo_of(
    site: &str,
    deltas: &farm::Deltas,
    site_of_hash: &HashMap<String, String>,
    site_of_base: &HashMap<String, String>,
    ambiguous_base: &HashMap<String, bool>,
    series: &[String],
    snaps: &snap::SnapStore,
) -> (f64, farm::FarmPromo, String) {
    let mut history = snaps.all();
    history.sort_by(|a, b| b.at.cmp(&a.at));
    let mut cur: Option<&SiteSnapshot> = None;
    let mut prev: Option<&SiteSnapshot> = None;
    for h in &history {
        if h.site != site || !farm::site_uploaded_present(h) { continue; }
        if cur.is_none() { cur = Some(h); continue; }
        prev = Some(h); break;
    }
    let Some(cur) = cur else { return (0.0, farm::FarmPromo::default(), "只有一条站点上传快照，至少登记两条才能算倍率".to_string()); };
    let Some(prev) = prev else { return (0.0, farm::FarmPromo::default(), "只有一条站点上传快照，至少登记两条才能算倍率".to_string()); };
    if cur.uploaded < prev.uploaded {
        return (0.0, farm::FarmPromo::default(), "站点上传读数下降（可能换号/清零），不计算倍率".to_string());
    }
    let span = (cur.at - prev.at) as f64 / 86400.0;
    if span < 0.5 {
        return (0.0, farm::FarmPromo::default(), "两条快照间隔不足半天，噪声太大，不计算倍率".to_string());
    }
    let from = farm::day_key(prev.at);
    let to = farm::day_key(cur.at);
    if series.is_empty() || from < series[0] || to > series[series.len() - 1] {
        return (0.0, farm::FarmPromo::default(), "快照区间超出当前看板日期范围，调整区间或补登快照后再算".to_string());
    }
    let mut local: i64 = 0;
    let mut local_days: HashMap<String, bool> = HashMap::new();
    for (key, by_day) in deltas {
        let owner = match site_of_hash.get(key) {
            Some(s) => s.clone(),
            None => {
                let base = identity::sample_base_hash(key);
                if !ambiguous_base.get(&base).copied().unwrap_or(false) {
                    site_of_base.get(&base).cloned().unwrap_or_default()
                } else { String::new() }
            }
        };
        if owner != site { continue; }
        for (date, d) in by_day {
            if *date > from && *date <= to {
                local += d.up;
                local_days.insert(date.clone(), true);
            }
        }
    }
    let detail = farm::FarmPromo {
        site_uploaded_from: prev.uploaded,
        site_uploaded_to: cur.uploaded,
        site_delta: cur.uploaded - prev.uploaded,
        local_delta: local,
        from_at: prev.at,
        to_at: cur.at,
        span_days: farm::round1(span),
        local_days: local_days.len() as i32,
    };
    if local <= 0 {
        return (0.0, detail, "这段时间本地没有采到该站的上传增量，算不出倍率".to_string());
    }
    (farm::round2(detail.site_delta as f64 / local as f64), detail, String::new())
}

#[async_trait::async_trait]
impl crate::seedpolicy::Archiver for Service {
    async fn capture_reason(
        &self,
        id: i64,
        reason: &str,
        note: &str,
    ) -> anyhow::Result<()> {
        self.capture_reason(id, reason, note)
            .await
            .map_err(|e| anyhow::anyhow!(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_300_truncates_by_byte_without_panic() {
        let short = "短串";
        assert_eq!(clip_300(short), short);
        // 200 个三字节字符 = 600 字节，截断到 300 字节以内。
        let long = "中".repeat(200);
        let clipped = clip_300(&long);
        assert!(clipped.len() <= 300);
        // 截断结果必须是合法 UTF-8（lossy 兜底）。
        String::from_utf8(clipped.as_bytes().to_vec()).unwrap();
    }

    #[test]
    fn format_sync_error_msg_appends_detail_only_when_nonempty() {
        // 明细为空：不加空括号（对齐 Go `if result.Message != ""`）。
        let empty = MPSyncResult::default();
        assert_eq!(format_sync_error_msg("连接失败", &empty), "连接失败");

        // 明细非空：错误信息外拼接「（明细）」。
        let mut with_msg = MPSyncResult::default();
        with_msg.message = "从 REST 读取 3 个站点，写入 1 条快照".into();
        assert_eq!(
            format_sync_error_msg("部分快照写入失败: 磁盘满", &with_msg),
            "部分快照写入失败: 磁盘满（从 REST 读取 3 个站点，写入 1 条快照）"
        );
    }

    #[test]
    fn ref_memo_hit_same_arc_within_ttl() {
        let torrents = Arc::new(Vec::<Torrent>::new());
        let memo = RefMemo {
            torrents: torrents.clone(),
            refs: Vec::new(),
            profiles: Vec::new(),
            cc: CalcCtx::default(),
            cached_at: 1_000,
        };
        assert!(ref_memo_hit(&memo, &torrents, 1_000 + REF_MEMO_TTL_SECONDS - 1));
    }

    #[test]
    fn ref_memo_miss_different_arc_identity() {
        let a = Arc::new(Vec::<Torrent>::new());
        let b = Arc::new(Vec::<Torrent>::new());
        let memo = RefMemo {
            torrents: a.clone(),
            refs: Vec::new(),
            profiles: Vec::new(),
            cc: CalcCtx::default(),
            cached_at: 1_000,
        };
        // 内容相同但 Arc 身份不同（后端列表已刷新）：不能复用。
        assert!(!ref_memo_hit(&memo, &b, 1_000 + 1));
        assert!(ref_memo_hit(&memo, &a, 1_000 + 1));
    }

    #[test]
    fn ref_memo_miss_when_ttl_expired() {
        let torrents = Arc::new(Vec::<Torrent>::new());
        let memo = RefMemo {
            torrents: torrents.clone(),
            refs: Vec::new(),
            profiles: Vec::new(),
            cc: CalcCtx::default(),
            cached_at: 1_000,
        };
        assert!(!ref_memo_hit(&memo, &torrents, 1_000 + REF_MEMO_TTL_SECONDS));
    }

    #[test]
    fn resolve_and_bonus_ctx_stable_on_empty_inputs() {
        let torrents: Vec<Torrent> = Vec::new();
        let profiles: Vec<SiteProfile> = Vec::new();
        let cc = CalcCtx::default();
        let resolved = resolve_all(&profiles, &cc, torrents.as_slice());
        assert!(resolved.is_empty());
        let bonus = bonus_ctx_by_site(torrents.as_slice(), &profiles, &resolved, cc.now);
        assert!(bonus.is_empty());
    }
}