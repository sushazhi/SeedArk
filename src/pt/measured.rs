//! 实测时魔（快照差分）与「算不出来时怎么说」。迁移自 Go `internal/pt/bonus_measured.go`。

use crate::pt::types::SiteSnapshot;
use crate::state::{match_site_profile, resolve_site_name, SiteProfile};
use std::collections::HashMap;

pub const MEASURED_REASON_NO_BONUS: &str = "no-bonus";
pub const MEASURED_REASON_ONE_POINT: &str = "one-point";
pub const MEASURED_REASON_SHORT_WINDOW: &str = "short-window";
pub const MEASURED_REASON_BONUS_DROP: &str = "bonus-drop";

/// 差分最小跨度（小时）。
pub const MEASURED_MIN_HOURS: f64 = 1.0;
/// 登记时间轴上愿意平均的最长历史（小时）。
pub const MEASURED_LONG_HOURS: f64 = 72.0;

/// 单站实测时魔的结论。Reason 为空串才表示有值。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeasuredBonus {
    pub per_hour: f64,
    pub hours: f64,
    pub points: i32,
    pub reason: String,
    pub by_source: bool,
}

/// 从该站快照历史里取最近两条带魔力读数做差分。
pub fn measured_bonus_of_site(history: &[SiteSnapshot], site: &str) -> MeasuredBonus {
    let mut with_at: Vec<SiteSnapshot> = Vec::new();
    let mut with_source: Vec<SiteSnapshot> = Vec::new();
    for h in history {
        if h.site != site || h.bonus <= 0.0 {
            continue;
        }
        with_at.push(h.clone());
        if h.source_at > 0 {
            with_source.push(h.clone());
        }
    }
    let mut m = MeasuredBonus { points: with_at.len() as i32, ..Default::default() };
    if m.points == 0 {
        m.reason = MEASURED_REASON_NO_BONUS.to_string();
        return m;
    }
    if with_source.len() >= 2 {
        m.by_source = true;
        return measured_finish_in_place(m, with_source, |h: &SiteSnapshot| h.source_at);
    }
    if m.points == 1 {
        m.reason = MEASURED_REASON_ONE_POINT.to_string();
        return m;
    }
    measured_finish_in_place(m, with_at, |h: &SiteSnapshot| h.at)
}

fn measured_finish_in_place<F>(m: MeasuredBonus, mut list: Vec<SiteSnapshot>, key: F) -> MeasuredBonus
where
    F: Fn(&SiteSnapshot) -> i64,
{
    list.sort_by(|a, b| key(a).cmp(&key(b)));
    let mut uniq: Vec<SiteSnapshot> = Vec::new();
    for h in list {
        if let Some(last) = uniq.last() {
            if key(last) == key(&h) {
                *uniq.last_mut().unwrap() = h;
                continue;
            }
        }
        uniq.push(h);
    }
    measured_finish_unique(m, &uniq, &key)
}

fn measured_finish_unique<F>(m: MeasuredBonus, uniq: &[SiteSnapshot], key: &F) -> MeasuredBonus
where
    F: Fn(&SiteSnapshot) -> i64,
{
    let mut m = m;
    if uniq.len() < 2 {
        m.reason = MEASURED_REASON_ONE_POINT.to_string();
        return m;
    }
    let cur = &uniq[uniq.len() - 1];
    let prev = &uniq[uniq.len() - 2];
    if cur.bonus < prev.bonus {
        m.hours = gap_hours(cur, prev, key);
        m.reason = MEASURED_REASON_BONUS_DROP.to_string();
        return m;
    }
    let base = if m.by_source {
        let mut base = prev;
        for i in (0..uniq.len() - 1).rev() {
            if gap_hours(cur, &uniq[i], key) >= MEASURED_MIN_HOURS {
                base = &uniq[i];
                break;
            }
        }
        base
    } else {
        monotone_base(uniq, key)
    };
    m.hours = gap_hours(cur, base, key);
    if m.hours < MEASURED_MIN_HOURS {
        m.reason = MEASURED_REASON_SHORT_WINDOW.to_string();
        return m;
    }
    m.per_hour = (cur.bonus - base.bonus) / m.hours;
    m
}

fn gap_hours<F>(cur: &SiteSnapshot, prev: &SiteSnapshot, key: &F) -> f64
where
    F: Fn(&SiteSnapshot) -> i64,
{
    (key(cur) - key(prev)) as f64 / 3600.0
}

fn monotone_base<'a, F>(uniq: &'a [SiteSnapshot], key: &F) -> &'a SiteSnapshot
where
    F: Fn(&SiteSnapshot) -> i64,
{
    let cur = &uniq[uniq.len() - 1];
    let max_back = (MEASURED_LONG_HOURS * 3600.0) as i64;
    let mut base = &uniq[uniq.len() - 2];
    for i in (0..uniq.len() - 1).rev() {
        if uniq[i].bonus > uniq[i + 1].bonus {
            break;
        }
        if key(cur) - key(&uniq[i]) > max_back {
            break;
        }
        base = &uniq[i];
    }
    base
}

/// 先按站点分组历史，再逐站计算。
pub fn measured_bonus_of_grouped_site(history: &[SiteSnapshot]) -> MeasuredBonus {
    let mut m = MeasuredBonus { points: history.len() as i32, ..Default::default() };
    if m.points == 0 {
        m.reason = MEASURED_REASON_NO_BONUS.to_string();
        return m;
    }
    let source_count = history.iter().filter(|h| h.source_at > 0).count();
    if source_count >= 2 {
        m.by_source = true;
        let source: Vec<SiteSnapshot> = history.iter().filter(|h| h.source_at > 0).cloned().collect();
        return measured_finish_in_place(m, source, |h: &SiteSnapshot| h.source_at);
    }
    if m.points == 1 {
        m.reason = MEASURED_REASON_ONE_POINT.to_string();
        return m;
    }
    measured_finish_in_place(m, history.to_vec(), |h: &SiteSnapshot| h.at)
}

/// 按站点算出实测时魔，并把同一份结论挂到它的各种写法上。
pub fn measured_bonus_by_site_from_history(
    history: &[SiteSnapshot],
    latest: &HashMap<String, SiteSnapshot>,
    profiles: &[SiteProfile],
) -> HashMap<String, MeasuredBonus> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for snap in history {
        if snap.bonus > 0.0 && latest.contains_key(&snap.site) {
            *counts.entry(snap.site.clone()).or_default() += 1;
        }
    }
    let mut by_site: HashMap<String, Vec<SiteSnapshot>> = HashMap::new();
    for (site, count) in &counts {
        by_site.entry(site.clone()).or_default().reserve(*count);
    }
    for snap in history {
        if snap.bonus <= 0.0 {
            continue;
        }
        if let Some(group) = by_site.get_mut(&snap.site) {
            group.push(snap.clone());
        }
    }
    let mut out: HashMap<String, MeasuredBonus> = HashMap::new();
    for (site, snap) in latest {
        let m = measured_bonus_of_grouped_site(by_site.get(site).cloned().unwrap_or_default().as_slice());
        out.insert(site.clone(), m.clone());
        let canon = resolve_site_name(profiles, site);
        if !canon.is_empty() && canon != *site && !out.contains_key(&canon) {
            out.insert(canon, m.clone());
        }
        let domain = snap.domain.trim().to_string();
        if !domain.is_empty() && domain != *site {
            if !out.contains_key(&domain) {
                out.insert(domain.clone(), m.clone());
            }
            let canon = resolve_site_name(profiles, &domain);
            if !canon.is_empty() && canon != *site && !out.contains_key(&canon) {
                out.insert(canon, m.clone());
            }
        }
        let (p, ok) = match_site_profile(profiles, site);
        if ok && !p.name.trim().is_empty() && p.name != *site && !out.contains_key(&p.name) {
            out.insert(p.name, m);
        }
    }
    out
}

/// 实测值查表器：精确名 → 归一化名 → 唯一的归一化包含关系。
#[derive(Debug, Clone, Default)]
pub struct MeasuredIndex {
    exact: HashMap<String, MeasuredBonus>,
    by_key: HashMap<String, MeasuredBonus>,
    keys: Vec<String>,
}

impl MeasuredIndex {
    pub fn new(m: HashMap<String, MeasuredBonus>) -> Self {
        let mut exact: HashMap<String, MeasuredBonus> = HashMap::new();
        let mut by_key: HashMap<String, MeasuredBonus> = HashMap::new();
        let mut ambiguous: HashMap<String, bool> = HashMap::new();
        let mut keys: Vec<String> = Vec::new();
        for (k, v) in m {
            exact.insert(k.clone(), v.clone());
            let key = site_name_key(&k);
            if key.is_empty() {
                continue;
            }
            if let Some(prev) = by_key.get(&key) {
                if prev != &v {
                    ambiguous.insert(key, true);
                }
                continue;
            }
            by_key.insert(key.clone(), v);
            keys.push(key);
        }
        for key in ambiguous.keys() {
            by_key.remove(key);
        }
        keys.sort();
        Self { exact, by_key, keys }
    }

    pub fn lookup(&self, names: &[&str]) -> (MeasuredBonus, bool) {
        for n in names {
            if n.is_empty() {
                continue;
            }
            if let Some(v) = self.exact.get(*n) {
                return (v.clone(), true);
            }
        }
        for n in names {
            let key = site_name_key(n);
            if !key.is_empty() {
                if let Some(v) = self.by_key.get(&key) {
                    return (v.clone(), true);
                }
            }
        }
        for n in names {
            let key = site_name_key(n);
            if key.chars().count() < 4 {
                continue;
            }
            let mut hit: Option<&MeasuredBonus> = None;
            let mut matched = 0;
            for k in &self.keys {
                if k.chars().count() < 4 {
                    continue;
                }
                let Some(v) = self.by_key.get(k) else { continue };
                if k.contains(&key) || key.contains(k.as_str()) {
                    hit = Some(v);
                    matched += 1;
                    if matched > 1 {
                        break;
                    }
                }
            }
            if matched == 1 {
                return (hit.unwrap().clone(), true);
            }
        }
        (MeasuredBonus::default(), false)
    }
}

fn site_name_key(s: &str) -> String {
    s.trim().to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// 单站在概览里的时魔展示值。
#[derive(Debug, Clone, Default)]
pub struct SiteBonusValue {
    pub per_hour: f64,
    pub cap_per_hour: f64,
    /// none/nexusphp/manual/measured；ok=false 时只用于说明原因。
    pub engine: String,
    pub ok: bool,
    pub reason: String,
    pub hours: f64,
    pub points: i32,
    pub by_source: bool,
}
