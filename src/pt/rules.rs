//! 站点归属、状态、效率、契约与台账行快照。迁移自 Go `internal/pt/rules.go`。

use crate::models::Torrent;
use crate::pt::bonus::{
    age_of, bonus_of, counted_for_per_seeding, hr_countdown, obligation_met, release_safety,
    seed_base, status_of, swarm_counts, swarm_of,
};
use crate::pt::identity::torrent_sample_key;
use crate::pt::store::TodayDelta;
use crate::pt::types::{
    Contract, DeltaQuality, ReleaseReason, SampleCoverage, TorrentRef,
};
use crate::state::{match_site_profile, normalize_site_host, SiteProfile};
use std::collections::HashMap;
use url::Url;

const DAY_SECONDS: i64 = 86400;
/// 概览里判为「僵尸种子」的连续静默天数门槛。
pub const IDLE_THRESHOLD_DAYS: i32 = 7;

// ---------------------------------------------------------------------------
// 站点归属
// ---------------------------------------------------------------------------

/// 从种子的 Tracker 信息里取站点标识。
pub fn site_of(t: &Torrent) -> String {
    if let Some(stats) = &t.tracker_stats {
        for ts in stats {
            let h = clean_host(&ts.host);
            if !h.is_empty() {
                return h;
            }
            let h = host_from_announce(&ts.announce);
            if !h.is_empty() {
                return h;
            }
        }
    }
    if let Some(trackers) = &t.trackers {
        for tr in trackers {
            let h = host_from_announce(&tr.announce);
            if !h.is_empty() {
                return h;
            }
        }
    }
    String::new()
}

pub fn host_from_announce(announce: &str) -> String {
    let trimmed = announce.trim();
    // 对齐 Go `url.Parse`：解析失败或主机为空一律返回空；`Url::host_str()` 已剥离 userinfo，
    // scheme-less 的裸主机在 Rust 侧同样解析失败，不做字符串切分兜底。
    let u = match Url::parse(trimmed) {
        Ok(u) => u,
        Err(_) => return String::new(),
    };
    let Some(host) = u.host_str() else {
        return String::new();
    };
    clean_host(host)
}

pub fn clean_host(host: &str) -> String {
    let mut h = host.trim().to_lowercase();
    if let Some(i) = h.rfind(':') {
        if i > 0 {
            h = h[..i].to_string();
        }
    }
    h = h.strip_prefix("www.").unwrap_or(&h).to_string();
    h
}

/// 一次请求内复用的站点规则匹配器。
///
/// 同一主机在 5000 条种子里反复出现；按归一化主机缓存匹配结果，避免对重复站点
/// 逐条做全量规则线性扫描。缓存只在本次请求内有效，规则（`profiles`）在请求期间
/// 不变，结果确定性与直接调用 [`match_site_profile`] 一致。
pub struct SiteMatcher<'a> {
    profiles: &'a [SiteProfile],
    cache: HashMap<String, (SiteProfile, bool)>,
}

impl<'a> SiteMatcher<'a> {
    /// 用当前规则列表创建匹配器。
    pub fn new(profiles: &'a [SiteProfile]) -> Self {
        Self { profiles, cache: HashMap::new() }
    }

    /// 匹配站点（主机名 / 站点名均可），命中规则时返回规则副本与 ok=true。
    pub fn match_profile(&mut self, site: &str) -> (SiteProfile, bool) {
        let host = normalize_site_host(site);
        if host.is_empty() {
            return (SiteProfile::default(), false);
        }
        if let Some(v) = self.cache.get(&host) {
            return v.clone();
        }
        let v = match_site_profile(self.profiles, &host);
        self.cache.insert(host, v.clone());
        v
    }
}

/// 单颗种子的站点归属解析结果：一次解析，时魔汇总与台账行两段复用。
#[derive(Debug, Clone, Default)]
pub struct Resolved {
    /// 正在生效的 tracker 主机名（未归一化前的原始主机）。
    pub primary: String,
    /// 对外展示名（命中规则时为规则名）。
    pub display: String,
    /// 命中的站点规则；未命中时为默认值。
    pub profile: SiteProfile,
    /// 是否命中规则。
    pub has_profile: bool,
}

// ---------------------------------------------------------------------------
// 释放时间 / H&R
// ---------------------------------------------------------------------------

/// 计算最早可释放时间。两个字段都为 0 表示规则缺失 → 0/unknown。
pub fn release_at_for(t: &Torrent, p: &SiteProfile, has_profile: bool) -> (i64, ReleaseReason) {
    if !has_profile {
        return (0, ReleaseReason::Unknown);
    }
    let base = seed_base(t);
    if base <= 0 {
        return (0, ReleaseReason::Unknown);
    }
    let mut at: i64 = 0;
    let mut reason = ReleaseReason::Unknown;
    if p.min_seed_days > 0.0 {
        at = base + (p.min_seed_days * DAY_SECONDS as f64) as i64;
        reason = ReleaseReason::MinDays;
    }
    if p.hr_seed_hours > 0.0 {
        let hr = base + (p.hr_seed_hours * 3600.0) as i64;
        if hr > at {
            at = hr;
            reason = ReleaseReason::Hr;
        }
    }
    if at == 0 {
        return (0, ReleaseReason::Unknown);
    }
    (at, reason)
}

/// H&R 到期时间；未配置返回 0。
pub fn hr_deadline_for(t: &Torrent, p: &SiteProfile, has_profile: bool) -> i64 {
    if !has_profile || p.hr_seed_hours <= 0.0 {
        return 0;
    }
    let base = seed_base(t);
    if base <= 0 {
        return 0;
    }
    base + (p.hr_seed_hours * 3600.0) as i64
}

/// 是否仍有 H&R 风险：已配置时长要求，且实际做种时长尚未满足。
pub fn hr_risk_of(t: &Torrent, p: &SiteProfile, has_profile: bool) -> bool {
    if !has_profile || p.hr_seed_hours <= 0.0 {
        return false;
    }
    (t.seconds_seeding as f64) < p.hr_seed_hours * 3600.0
}

// ---------------------------------------------------------------------------
// 名称 / 效率 / 评分
// ---------------------------------------------------------------------------

/// 归一化名称用于同内容分组：去掉扩展名、分隔符，折叠空白。保留分辨率与编码。
pub fn normalize_name(name: &str) -> String {
    let mut s = name.trim().to_lowercase();
    for ext in [".mkv", ".mp4", ".ts", ".iso", ".m2ts", ".avi", ".torrent"] {
        s = s.strip_suffix(ext).unwrap_or(&s).to_string();
    }
    let replaced: String = s
        .chars()
        .map(|c| match c {
            '.' | '_' | '-' | '[' | ']' | '(' | ')' | '{' | '}' => ' ',
            other => other,
        })
        .collect();
    replaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 上传效率（MB/GB·日）。体积为 0 时返回 0。
pub fn efficiency_of(uploaded_bytes: i64, size_bytes: i64, days: f64) -> f64 {
    if uploaded_bytes <= 0 || size_bytes <= 0 || days <= 0.0 {
        return 0.0;
    }
    let size_gb = size_bytes as f64 / (1 << 30) as f64;
    let uploaded_mb = uploaded_bytes as f64 / (1 << 20) as f64;
    uploaded_mb / size_gb / days
}

/// 保种价值分 0-100：分享率与上传效率各占一半，各自饱和到目标值。
pub fn score_of(ratio: f64, eff: f64) -> i32 {
    let mut r = ratio / 3.0;
    r = r.clamp(0.0, 1.0);
    let mut e = eff / 60.0;
    e = e.clamp(0.0, 1.0);
    (50.0 * r + 50.0 * e + 0.5) as i32
}

// ---------------------------------------------------------------------------
// 无效做种护栏
// ---------------------------------------------------------------------------

const INVALID_ANNOUNCE_PATTERNS: [&str; 9] = [
    "torrent not registered",
    "not registered with this tracker",
    "unregistered torrent",
    "torrent not found",
    "unknown torrent",
    "torrent is not registered",
    "种子未注册",
    "未注册",
    "种子不存在",
];

/// 判断是否是「站点已删种」的无效做种，返回原因原文。
/// 护栏：只有当该站点下还有别的种子宣告成功时才敢判定。
pub fn invalid_seed_of(t: &Torrent, cc: &CalcCtx) -> (bool, String) {
    let primary = site_of(t);
    invalid_seed_of_with(t, cc, &primary)
}

/// [`invalid_seed_of`] 的主机复用版本：`primary` 为预先算好的生效主机。
pub fn invalid_seed_of_with(t: &Torrent, cc: &CalcCtx, primary: &str) -> (bool, String) {
    if !primary.is_empty() && !cc.host_healthy.get(primary).copied().unwrap_or(false) {
        return (false, String::new());
    }
    if let Some(stats) = &t.tracker_stats {
        for ts in stats {
            if ts.last_announce_succeeded || ts.last_announce_timed_out {
                continue;
            }
            let raw = ts.last_announce_result.trim();
            if raw.is_empty() {
                continue;
            }
            let low = raw.to_lowercase();
            for p in INVALID_ANNOUNCE_PATTERNS {
                if low.contains(p) {
                    return (true, raw.to_string());
                }
            }
        }
    }
    (false, String::new())
}

// ---------------------------------------------------------------------------
// 计算上下文
// ---------------------------------------------------------------------------

/// 一次快照内的公共计算上下文：契约表、采样活跃度、覆盖率。
pub struct CalcCtx {
    pub now: i64,
    pub contracts: HashMap<String, Contract>,
    pub last_inc: HashMap<String, String>,
    /// 日期串（`YYYY-MM-DD`）→ 本地零点时间戳；`last_inc` 内重复日期只解析一次。
    pub last_inc_at: HashMap<String, i64>,
    pub seen: HashMap<String, bool>,
    pub coverage: SampleCoverage,
    /// 站点下是否有至少一颗种子宣告成功（防误判护栏）。
    pub host_healthy: HashMap<String, bool>,
    /// 今日相对前一自然日的上传增量与可比性。
    pub today: TodayDelta,
    /// 按展示名预计算好的时魔集合量（ΣA/颗数/做种体积）。
    pub bonus: HashMap<String, crate::pt::bonus::BonusCtx>,
    /// 种子 ID → 站点名数组（取自 manager.GetTorrentSites）。
    pub site_names: HashMap<i64, Vec<String>>,
    /// 稀缺判据阈值（做种人数低于它视为稀缺）。
    pub scarce_seeders: i32,
}

/// 站点展示名。
///
/// 归属优先级：① 命中站点规则的那个 → ② 正在生效的 tracker → ③ 映射里的第一个。
pub fn display_site(
    t: &Torrent,
    cc: &CalcCtx,
    profiles: &[SiteProfile],
) -> (String, SiteProfile, bool) {
    let primary = site_of(t);
    let mut matcher = SiteMatcher::new(profiles);
    display_site_with(t, cc, &mut matcher, &primary)
}

/// [`display_site`] 的复用版本：`primary` 为预先算好的生效主机，`matcher` 承担请求内规则缓存。
pub fn display_site_with(
    t: &Torrent,
    cc: &CalcCtx,
    matcher: &mut SiteMatcher<'_>,
    primary: &str,
) -> (String, SiteProfile, bool) {
    if let Some(names) = cc.site_names.get(&t.id) {
        if !names.is_empty() {
            for n in names {
                let (p, ok) = matcher.match_profile(n);
                if ok {
                    return (p.name.clone(), p, true);
                }
            }
            if !primary.is_empty() {
                for n in names {
                    if n.trim().eq_ignore_ascii_case(primary) {
                        return (n.clone(), SiteProfile::default(), false);
                    }
                }
            }
            for n in names {
                if !n.trim().is_empty() {
                    return (n.clone(), SiteProfile::default(), false);
                }
            }
        }
    }
    let (p, ok) = matcher.match_profile(primary);
    if ok && !p.name.is_empty() {
        return (p.name.clone(), p, true);
    }
    (primary.to_string(), p, ok)
}

/// 采样时定下站点名，结果会落盘。
pub fn sample_site(t: &Torrent, profiles: &[SiteProfile]) -> String {
    let (site, _, _) = display_site(t, &CalcCtx::default(), profiles);
    site
}

impl Default for CalcCtx {
    fn default() -> Self {
        Self {
            now: 0,
            contracts: HashMap::new(),
            last_inc: HashMap::new(),
            last_inc_at: HashMap::new(),
            seen: HashMap::new(),
            coverage: SampleCoverage::default(),
            host_healthy: HashMap::new(),
            today: TodayDelta::default(),
            bonus: HashMap::new(),
            site_names: HashMap::new(),
            scarce_seeders: 10,
        }
    }
}

/// 单颗种子的今日增量可信度。
pub fn today_quality_of(hash: &str, cc: &CalcCtx) -> DeltaQuality {
    if hash.is_empty() {
        return DeltaQuality::Unknown;
    }
    if cc.today.hash_known.contains_key(hash) {
        return DeltaQuality::Exact;
    }
    if cc.today.hash_rollback.get(hash).copied().unwrap_or(false) {
        return DeltaQuality::Rollback;
    }
    DeltaQuality::Unknown
}

/// 把若干颗种子的可信度收敛成站点/总量级口径。
pub fn merge_today_quality(qs: &[DeltaQuality]) -> DeltaQuality {
    if qs.is_empty() {
        return DeltaQuality::Unknown;
    }
    let mut exact = 0;
    let mut unknown = 0;
    let mut rollback = 0;
    for q in qs {
        match q {
            DeltaQuality::Exact => exact += 1,
            DeltaQuality::Rollback => rollback += 1,
            _ => unknown += 1,
        }
    }
    if exact > 0 && unknown == 0 && rollback == 0 {
        DeltaQuality::Exact
    } else if exact > 0 {
        DeltaQuality::Partial
    } else if rollback > 0 {
        DeltaQuality::Rollback
    } else {
        DeltaQuality::Unknown
    }
}

/// 把 `YYYY-MM-DD` 日期串归位到宿主本地零点时间戳；解析失败返回 None。
pub fn day_timestamp(key: &str) -> Option<i64> {
    let day = chrono::NaiveDate::parse_from_str(key, "%Y-%m-%d").ok()?;
    chrono::TimeZone::from_local_datetime(
        &chrono::Local,
        &day.and_hms_opt(0, 0, 0)?,
    )
    .single()
    .map(|dt| dt.timestamp())
}

/// 连续无上传天数。没有采样记录时返回 0（不判断）。
pub fn idle_days_of(hash: &str, cc: &CalcCtx) -> i32 {
    if hash.is_empty() || !cc.seen.get(hash).copied().unwrap_or(false) {
        return 0;
    }
    let Some(day) = cc.last_inc.get(hash) else {
        return cc.coverage.days;
    };
    // 预解析表命中直接取；未填充（如单测手工构造上下文）再退回当场解析。
    let Some(at) = cc.last_inc_at.get(day).copied().or_else(|| day_timestamp(day)) else {
        return 0;
    };
    let n = ((cc.now - at) / DAY_SECONDS) as i32;
    n.max(0)
}

/// 取该 hash 的契约状态。
pub fn contract_of(hash: &str, cc: &CalcCtx) -> (i64, i32, bool, bool) {
    if hash.is_empty() {
        return (0, 0, false, false);
    }
    let Some(c) = cc.contracts.get(hash) else {
        return (0, 0, false, false);
    };
    if c.until <= 0 {
        return (0, 0, false, false);
    }
    let left = ((c.until - cc.now) / DAY_SECONDS) as i32;
    (c.until, left, cc.now > c.until, true)
}

// ---------------------------------------------------------------------------
// 台账行快照
// ---------------------------------------------------------------------------

/// 窗口内上传量与实际覆盖天数。只报实测，不折算、不外推。
///
/// `baseline` 为本次请求一次性批量取出的各实例键高水位基线（同 `baseline30` 口径），
/// 避免逐条加锁、逐日扫描采样表。
pub fn window_upload(
    t: &Torrent,
    now: i64,
    baseline: &HashMap<String, (i64, Option<i64>, bool)>,
) -> (i64, i32) {
    if t.hash_string.is_empty() {
        return (0, 0);
    }
    let key = torrent_sample_key(t);
    let (base, at, ok) = baseline.get(&key).copied().unwrap_or((0, None, false));
    if !ok || t.uploaded_ever < base {
        return (0, 0);
    }
    let Some(at) = at else { return (0, 0) };
    let mut days = ((now - at) / DAY_SECONDS) as i32;
    if days < 1 {
        return (0, 0);
    }
    if days > 30 {
        days = 30;
    }
    (t.uploaded_ever - base, days)
}

/// 把一颗种子 + 当前站点规则快照成台账行。
pub fn build_ref(
    t: &Torrent,
    cc: &CalcCtx,
    baseline: &HashMap<String, (i64, Option<i64>, bool)>,
    resolved: &Resolved,
) -> TorrentRef {
    let now = cc.now;
    let p = &resolved.profile;
    let has_profile = resolved.has_profile;
    let display = resolved.display.clone();
    let (up, days) = window_upload(t, now, baseline);
    let mut seed_days = t.seconds_seeding as f64 / 86400.0;
    if seed_days < 1.0 && t.done_date > 0 {
        seed_days = (now - t.done_date) as f64 / 86400.0;
    }
    if seed_days < 0.0 {
        seed_days = 0.0;
    }
    let eff = efficiency_of(up, t.total_size, days as f64);
    let (rel, reason) = release_at_for(t, p, has_profile);
    let (invalid, invalid_reason) = invalid_seed_of_with(t, cc, &resolved.primary);
    let (c_until, c_left, c_breach, has_c) = contract_of(&t.hash_string, cc);

    let (seeders, leechers) = swarm_counts(t);
    let swarm = swarm_of(seeders, cc.scarce_seeders);
    let (age_days, age_source) = age_of(t, now);
    let default_bc = crate::pt::bonus::BonusCtx::default();
    let bc = cc.bonus.get(&display).unwrap_or(&default_bc);
    let (bonus_hour, bonus_gb, bonus_method, bonus_key) =
        bonus_of(t, p, age_days, seeders, bc);

    let met = obligation_met(t, p, has_profile);
    let (mut safe, note) = release_safety(met, &swarm, seeders, has_profile);
    let mut note = note;
    if has_c && c_left > 0 {
        safe = false;
        note = format!("保种契约还剩 {} 天", c_left);
    }

    TorrentRef {
        id: t.id,
        name: t.name.clone(),
        hash: t.hash_string.clone(),
        site: display,
        server_name: t.server_name.clone(),
        kind: t.kind.clone(),
        size: t.total_size,
        seed_days,
        ratio: t.upload_ratio,
        uploaded_30: up,
        efficiency: eff,
        score: score_of(t.upload_ratio, eff),
        last_upload: t.activity_date,
        status: status_of(t),
        labels: non_nil_labels(&t.labels),
        hr_risk: hr_risk_of(t, p, has_profile),
        hr_deadline: hr_deadline_for(t, p, has_profile),
        release_at: rel,
        reason,
        window_days: days,
        seeders,
        leechers,
        scarcity: crate::pt::bonus::scarcity_of(seeders),
        swarm,
        safe_to_release: safe,
        release_note: note,
        age_days,
        age_source,
        bonus_per_hour: bonus_hour,
        bonus_per_gb: bonus_gb,
        bonus_method: bonus_method,
        bonus_method_key: bonus_key,
        save_path: t.download_dir.clone(),
        content_path: t.content_path.clone(),
        idle_days: idle_days_of(&t.hash_string, cc),
        uploaded_today: cc.today.hash_known.get(&t.hash_string).copied().unwrap_or(0),
        uploaded_ever: t.uploaded_ever,
        downloaded_ever: t.downloaded_ever,
        today_quality: today_quality_of(&t.hash_string, cc),
        invalid_seed: invalid,
        invalid_reason,
        contract_until: c_until,
        contract_days_left: c_left,
        contract_breach: c_breach,
        has_contract: has_c,
    }
}

pub fn non_nil_labels(l: &[String]) -> Vec<String> {
    l.to_vec()
}

// 避免未使用告警（hr_countdown / counted_for_per_seeding 供 service 与扩展使用）。
#[allow(dead_code)]
fn _hr(t: &Torrent, p: &SiteProfile, now: i64) -> (f64, bool) {
    hr_countdown(t, p, now)
}
#[allow(dead_code)]
fn _counted(t: &Torrent, p: &SiteProfile) -> bool {
    counted_for_per_seeding(t, p, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(now: i64, last_inc: HashMap<String, String>, seen: HashMap<String, bool>, days: i32) -> CalcCtx {
        CalcCtx {
            now,
            contracts: HashMap::new(),
            last_inc,
            last_inc_at: HashMap::new(),
            seen,
            coverage: SampleCoverage {
                days,
                ..Default::default()
            },
            host_healthy: HashMap::new(),
            today: Default::default(),
            bonus: HashMap::new(),
            site_names: HashMap::new(),
            scarce_seeders: 0,
        }
    }

    #[test]
    fn host_from_announce_strips_userinfo_port_and_www() {
        // userinfo 必须被剥离（对齐 Go url.URL.Host）。
        assert_eq!(
            host_from_announce("http://user:pass@host.example:8080/announce"),
            "host.example"
        );
        // www. 前缀剥离并转小写。
        assert_eq!(host_from_announce("https://WWW.Foo.Bar/announce?x=1"), "foo.bar");
        // scheme-less 裸主机：对齐 Go，解析不出主机 → 空串，不做字符串兜底。
        assert_eq!(host_from_announce("tracker.example.com:8080/announce"), "");
        // 空串 / 非法 scheme → 空。
        assert_eq!(host_from_announce(""), "");
        assert_eq!(host_from_announce("ftp://host.example/announce"), "host.example");
    }

    #[test]
    fn idle_days_of_uses_local_midnight() {
        let now = chrono::Utc::now().timestamp();
        let today = crate::pt::farm::day_key(now);

        // 今天有增长记录 → 静默 0 天（按本地零点归位，不按 UTC）。
        let mut last_inc = HashMap::new();
        last_inc.insert("h".to_string(), today.clone());
        let mut seen = HashMap::new();
        seen.insert("h".to_string(), true);
        let cc = ctx(now, last_inc, seen, 7);
        assert_eq!(idle_days_of("h", &cc), 0);

        // 未 seen 的 hash 不判断 → 0。
        let cc = ctx(now, HashMap::new(), HashMap::new(), 7);
        assert_eq!(idle_days_of("h", &cc), 0);

        // 无 last_inc 记录 → 回退 coverage.days。
        let mut seen = HashMap::new();
        seen.insert("h".to_string(), true);
        let cc = ctx(now, HashMap::new(), seen, 7);
        assert_eq!(idle_days_of("h", &cc), 7);
    }
}
