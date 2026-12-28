//! v3 增补计算口径：稀缺度、时魔估算、种子年龄、释放安全判据、淘汰排序。
//! 迁移自 Go `internal/pt/v3.go`。
//!
//! 本模块产出全部是**建议**：不删、不暂停、不上报。

use crate::models::{tracker, Torrent};
use crate::state::{
    bonus_a_model_of, bonus_curve_of, bonus_engine_of, BONUS_AMODEL_LOG, BONUS_AMODEL_CLASSIC,
    BONUS_CURVE_LOG, BONUS_ENGINE_MANUAL, BONUS_ENGINE_NEXUSPHP, BONUS_ENGINE_NONE,
};
use crate::pt::types::{DeltaQuality, ReleaseReason, Status, Swarm};
use regex::Regex;
use std::collections::HashMap;

/// 稀缺阈值默认值（ptool 经验值 10，<10 视为亟需保种）。
pub const DEFAULT_SCARCE_SEEDERS: i32 = 10;

/// 实测时魔引擎标识（与公式档/抄录档并列，用于概览卡片与站点分布）。
pub const ENGINE_MEASURED: &str = "measured";

// 机读口径键。
pub const METHOD_NONE: &str = "none";
pub const METHOD_NPHP: &str = "nexusphp";
pub const METHOD_SITE: &str = "site";
pub const METHOD_STALE: &str = "stale";

pub const AGE_CREATED: &str = "created";
pub const AGE_CLIENT: &str = "client";

fn f0(v: &Option<f64>) -> f64 {
    v.unwrap_or(0.0)
}

// ---------------------------------------------------------------------------
// 稀缺 / 年龄
// ---------------------------------------------------------------------------

/// 按做种人数分档。seeders <= 0 视为「未知」。
pub fn swarm_of(seeders: i32, threshold: i32) -> Swarm {
    if seeders <= 0 {
        return Swarm::Unknown;
    }
    let threshold = if threshold <= 0 { DEFAULT_SCARCE_SEEDERS } else { threshold };
    if seeders < threshold {
        Swarm::Scarce
    } else if seeders < threshold * 5 {
        Swarm::Normal
    } else {
        Swarm::Abundant
    }
}

/// 稀缺度 0-100：做种人数越少越高。未知一律给 100。
pub fn scarcity_of(seeders: i32) -> i32 {
    if seeders <= 0 {
        return 100;
    }
    let mut v = 100.0 / (1.0 + seeders as f64 / 3.0);
    if v < 0.0 {
        v = 0.0;
    }
    if v > 100.0 {
        v = 100.0;
    }
    (v + 0.5) as i32
}

/// 返回种子年龄（天）与来源。取 dateCreated 与 addedDate 中较早者；
/// 两者都拿不到时退到已做种时长。
pub fn age_of(t: &Torrent, now: i64) -> (f64, String) {
    let start: i64;
    let source: String;
    if t.date_created > 0 && t.added_date > 0 {
        if t.added_date < t.date_created {
            start = t.added_date;
            source = AGE_CLIENT.to_string();
        } else {
            start = t.date_created;
            source = AGE_CREATED.to_string();
        }
    } else if t.date_created > 0 {
        start = t.date_created;
        source = AGE_CREATED.to_string();
    } else if t.added_date > 0 {
        start = t.added_date;
        source = AGE_CLIENT.to_string();
    } else {
        return (t.seconds_seeding as f64 / 86400.0, AGE_CLIENT.to_string());
    }
    let mut days = (now - start) as f64 / 86400.0;
    if days < 0.0 {
        days = 0.0;
    }
    (days, source)
}

// ---------------------------------------------------------------------------
// 时魔公式
// ---------------------------------------------------------------------------

/// 从站点规则取时魔公式常数。缺一个就不算。
pub fn bonus_params_of(p: &crate::state::SiteProfile) -> bool {
    if f0(&p.bonus_n0) <= 0.0 || f0(&p.bonus_b0) <= 0.0 || f0(&p.bonus_l) <= 0.0 {
        return false;
    }
    if bonus_a_model_of(p) == BONUS_AMODEL_CLASSIC && f0(&p.bonus_t0_weeks) <= 0.0 {
        return false;
    }
    if f0(&p.bonus_per_seeding) <= 0.0 && f0(&p.bonus_max_seeding) <= 0.0 {
        return false;
    }
    true
}

/// 单颗的 A_t（不含 perseeding 乘子）。
pub fn a_value_of(t: &Torrent, p: &crate::state::SiteProfile, age_days: f64, seeders: i32) -> f64 {
    let size_gb = t.total_size as f64 / (1 << 30) as f64;
    if size_gb <= 0.0 {
        return 0.0;
    }
    if bonus_a_model_of(p) == BONUS_AMODEL_LOG {
        let log_age = log_age_of(t.seconds_seeding as f64 / 86400.0);
        let n0 = f0(&p.bonus_n0);
        return log_age * size_gb * stepped_rarity_of(seeders, n0);
    }
    let t0 = f0(&p.bonus_t0_weeks);
    let n0 = f0(&p.bonus_n0);
    growth_of(age_days, t0) * size_gb * rarity_of(seeders as f64, n0)
}

/// 捐赠者「N 倍时魔」乘子；未录入（<=0）按 1 处理。
pub fn donor_times_of(p: &crate::state::SiteProfile) -> f64 {
    let v = f0(&p.bonus_donor_times);
    if v > 0.0 {
        v
    } else {
        1.0
    }
}

/// 编译「官种匹配正则」（大小写不敏感）。返回 None 表示不区分官种；bad=true 表示录错了。
pub fn compile_official_pattern(pat: &str) -> (Option<Regex>, bool) {
    let pat = pat.trim();
    if pat.is_empty() {
        return (None, false);
    }
    match Regex::new(&format!("(?i){pat}")) {
        Ok(re) => (Some(re), false),
        Err(_) => (None, true),
    }
}

/// 这颗种子是否计入「每种加成」的颗数。
pub fn counted_for_per_seeding(t: &Torrent, p: &crate::state::SiteProfile, re: Option<&Regex>) -> bool {
    if let Some(re) = re {
        if !re.is_match(&t.name) {
            return false;
        }
    }
    let min_gb = f0(&p.bonus_official_min_gb);
    if min_gb > 0.0 && (t.total_size as f64) < min_gb * (1 << 30) as f64 {
        return false;
    }
    true
}

/// 曲线项（不含每种加成、加成% 与捐赠倍数）。
pub fn curve_term(p: &crate::state::SiteProfile, sum_a: f64) -> f64 {
    let b0 = f0(&p.bonus_b0);
    let l = f0(&p.bonus_l);
    if l <= 0.0 || b0 <= 0.0 {
        return 0.0;
    }
    let mut sum_a = sum_a;
    if sum_a < 0.0 {
        sum_a = 0.0;
    }
    if bonus_curve_of(p) == BONUS_CURVE_LOG {
        b0 * (1.0 + sum_a / l).ln()
    } else {
        b0 * (2.0 / std::f64::consts::PI) * (sum_a / l).atan()
    }
}

/// 由 ΣA 与计入数量项的颗数复刻站点侧总时魔 B。
pub fn bonus_total_from(p: &crate::state::SiteProfile, sum_a: f64, count: i32) -> f64 {
    let mut count_f = count as f64;
    let max_seeding = f0(&p.bonus_max_seeding);
    if max_seeding > 0.0 && count_f > max_seeding {
        count_f = max_seeding;
    }
    let b = curve_term(p, sum_a) + f0(&p.bonus_per_seeding) * count_f;
    b * extra_of(p) * donor_times_of(p)
}

/// 站点页加成百分比（加法叠加）。
pub fn extra_of(p: &crate::state::SiteProfile) -> f64 {
    let v = f0(&p.bonus_extra_pct);
    if v > 0.0 {
        1.0 + v / 100.0
    } else {
        1.0
    }
}

/// 「删掉这一颗，站点总时魔少多少」的精确差值。
pub fn bonus_loss_of(
    p: &crate::state::SiteProfile,
    sum_a: f64,
    per_count: i32,
    a: f64,
    counted: bool,
) -> f64 {
    let d = curve_term(p, sum_a) - curve_term(p, sum_a - a);
    let per = if counted {
        let max_seeding = f0(&p.bonus_max_seeding);
        if max_seeding <= 0.0 || per_count as f64 <= max_seeding {
            f0(&p.bonus_per_seeding)
        } else {
            0.0
        }
    } else {
        0.0
    };
    (d + per) * extra_of(p) * donor_times_of(p)
}

/// log 形态的校准系数 = 页面 A ÷ 本地 ΣA。只在 log 形态且抄了页面 A 时给值。
pub fn calibration_scale(p: &crate::state::SiteProfile, sum_a: f64) -> f64 {
    let observed = f0(&p.bonus_a_sum_observed);
    if observed <= 0.0 || sum_a <= 0.0 {
        return 0.0;
    }
    if bonus_a_model_of(p) != BONUS_AMODEL_LOG {
        return 0.0;
    }
    observed / sum_a
}

// ---------------------------------------------------------------------------
// 本站集合量上下文
// ---------------------------------------------------------------------------

/// 一颗种子算时魔所需的**本站集合量**，由 buildRefs 先按站预计算好再逐行传入。
#[derive(Debug, Clone, Default)]
pub struct BonusCtx {
    /// nexusphp 档：本站正在做种集合的 ΣA 与颗数。
    pub sum_a: f64,
    pub count: i32,
    /// 其中计入数量项的颗数。
    pub per_count: i32,
    /// 官种正则（None = 不区分官种）；official_bad 表示录了但编译不过。
    pub official_re: Option<Regex>,
    pub official_bad: bool,
    /// nexusphp 档：该站公式参数是否齐全。
    pub has_params: bool,
    /// log 形态校准系数（1 附近；0 = 没有校准）。
    pub scale: f64,
    /// manual 档：本站正在做种的总体积（字节，0 = 拿不到）。
    pub site_seed_bytes: i64,
}

impl BonusCtx {
    /// 复刻 B（或算边际损失）时用的 ΣA：log 形态校准过就整体乘系数。
    pub fn sum_a_for_b(&self) -> f64 {
        if self.scale > 0.0 {
            self.sum_a * self.scale
        } else {
            self.sum_a
        }
    }

    /// 单颗 A 的同一把比例尺。
    pub fn a_for_b(&self, a: f64) -> f64 {
        if self.scale > 0.0 {
            a * self.scale
        } else {
            a
        }
    }
}

// ---------------------------------------------------------------------------
// 单颗时魔分派
// ---------------------------------------------------------------------------

/// 按引擎分派这颗种子的时魔与「时魔·GB」，返回人话口径与机读键。
pub fn bonus_of(
    t: &Torrent,
    p: &crate::state::SiteProfile,
    age_days: f64,
    seeders: i32,
    bc: &BonusCtx,
) -> (f64, f64, String, String) {
    let engine = bonus_engine_of(p);
    if engine == BONUS_ENGINE_NONE {
        return (0.0, 0.0, "该站未启用时魔口径（或该站本来没有时魔）".to_string(), METHOD_NONE.to_string());
    }
    if engine == BONUS_ENGINE_MANUAL {
        let manual = f0(&p.bonus_manual_per_hour);
        if manual <= 0.0 {
            return (0.0, 0.0, "未抄录站点时魔（在规则卡里填一次「你当前每小时能获取」）".to_string(), METHOD_NONE.to_string());
        }
        let per_hour = manual;
        if bc.site_seed_bytes <= 0 {
            return (0.0, 0.0, format!("已抄录站点时魔 {}/h，但拿不到本站做种体积，无法摊到每个种子", f3(per_hour)), METHOD_SITE.to_string());
        }
        let per_gb = per_hour / (bc.site_seed_bytes as f64 / (1 << 30) as f64);
        return (per_hour, per_gb, format!("录入 · 站点时魔（{}/h ÷ 本站在做种体积）", f3(per_hour)), METHOD_SITE.to_string());
    }

    // nexusphp：暂停/未完成的种子显示 0 并说明，不给「假如它在做种会值多少」的虚数。
    if status_of(t) != Status::Seeding {
        return (0.0, 0.0, "未在做种（暂停或未完成）：站点只给 seeder 计时魔".to_string(), METHOD_NONE.to_string());
    }
    if bonus_params_of(p) && bc.has_params {
        let a = bc.a_for_b(a_value_of(t, p, age_days, seeders));
        let counted = counted_for_per_seeding(t, p, bc.official_re.as_ref());
        let per_hour = bonus_loss_of(p, bc.sum_a_for_b(), bc.per_count, a, counted);
        let size_gb = t.total_size as f64 / (1 << 30) as f64;
        let per_gb = if size_gb > 0.0 { per_hour / size_gb } else { 0.0 };
        let mut curve = if bonus_curve_of(p) == BONUS_CURVE_LOG {
            "log 曲线".to_string()
        } else {
            "NPHP atan".to_string()
        };
        if bc.scale > 0.0 {
            curve += &format!("·对数周龄 A · 按页面 A 校准 ×{}", f3(bc.scale));
        } else if bonus_a_model_of(p) == BONUS_AMODEL_LOG {
            curve += "·对数周龄 A，f 按体积假设";
        }
        let method = format!(
            "估算 · 删掉这个种子损失 {}/h（口径：{}；精确差值，站点页可对账 A = {}{}）",
            f3(per_hour),
            curve,
            f3(bc.sum_a),
            per_count_note(p, bc)
        );
        return (per_hour, per_gb, method, METHOD_NPHP.to_string());
    }
    if f0(&p.bonus_per_seeding) > 0.0 {
        if !counted_for_per_seeding(t, p, bc.official_re.as_ref()) {
            return (0.0, 0.0, "估算 · 这个种子不在数量项口径内（该站只数官种/限体积），公式常数又不全，按 0 计".to_string(), METHOD_STALE.to_string());
        }
        let per_hour = f0(&p.bonus_per_seeding);
        let size_gb = t.total_size as f64 / (1 << 30) as f64;
        let per_gb = if size_gb > 0.0 { per_hour / size_gb } else { 0.0 };
        return (per_hour, per_gb, "估算 · 每种固定加成（公式常数不全，周龄/体积/稀有度未计入）".to_string(), METHOD_STALE.to_string());
    }
    (0.0, 0.0, "未配置公式常数（在规则卡里录一次该站魔力公式的参数）".to_string(), METHOD_NONE.to_string())
}

/// 数量项口径的说明后缀。
pub fn per_count_note(p: &crate::state::SiteProfile, bc: &BonusCtx) -> String {
    if bc.official_bad {
        return "；官种正则编译不过，数量项暂按全部做种算".to_string();
    }
    let min_gb = f0(&p.bonus_official_min_gb);
    match (bc.official_re.is_some(), min_gb > 0.0) {
        (true, true) => format!("；数量项口径 ≥{}GB 的官种，{} 种做种里计入 {} 种", f3(min_gb), itoa(bc.count), itoa(bc.per_count)),
        (true, false) => format!("；数量项只数官种，{} 种做种里计入 {} 种", itoa(bc.count), itoa(bc.per_count)),
        (false, true) => format!("；数量项口径 ≥{}GB，{} 种做种里计入 {} 种", f3(min_gb), itoa(bc.count), itoa(bc.per_count)),
        (false, false) => String::new(),
    }
}

// ---------------------------------------------------------------------------
// 周龄 / 稀有度曲线
// ---------------------------------------------------------------------------

/// 周龄乘子 (1 - 0.1^(周龄/T0))，T0<=0 时按 0 处理。
pub fn growth_of(age_days: f64, t0: f64) -> f64 {
    if t0 <= 0.0 {
        return 0.0;
    }
    let mut weeks = age_days / 7.0;
    if weeks < 0.0 {
        weeks = 0.0;
    }
    1.0 - 0.1_f64.powf(weeks / t0)
}

/// 对数周龄乘子 0.25 + 0.32·ln(1+周龄)。
pub fn log_age_of(age_days: f64) -> f64 {
    let mut weeks = age_days / 7.0;
    if weeks < 0.0 {
        weeks = 0.0;
    }
    0.25 + 0.32 * (1.0 + weeks).ln()
}

/// 分档稀缺乘子（log 形态）。
pub fn stepped_rarity_of(seeders: i32, n0: f64) -> f64 {
    let n = seeders.max(1);
    let mut n0 = n0;
    if n0 <= 1.0 {
        n0 = 2.0;
    }
    let step = ((n - 1) as f64 / 5.0).ceil();
    0.12 + 2.88 * 10_f64.powf(-step / (n0 - 1.0))
}

/// 稀有度乘子（classic 形态）。
pub fn rarity_of(seeders: f64, n0: f64) -> f64 {
    let n = seeders.max(1.0);
    let mut n0 = n0;
    if n0 <= 1.0 {
        n0 = 2.0;
    }
    1.0 + std::f64::consts::SQRT_2 * 0.1_f64.powf((n - 1.0) / (n0 - 1.0))
}

/// 该站时魔每小时上限与它用的引擎。configured=false = 这个站没配口径。
pub fn bonus_cap(p: &crate::state::SiteProfile) -> (f64, String, bool) {
    match bonus_engine_of(p).as_str() {
        BONUS_ENGINE_NEXUSPHP => {
            if !bonus_params_of(p) {
                return (0.0, BONUS_ENGINE_NEXUSPHP.to_string(), false);
            }
            if bonus_curve_of(p) == BONUS_CURVE_LOG {
                return (0.0, BONUS_ENGINE_NEXUSPHP.to_string(), true);
            }
            let cap = (f0(&p.bonus_b0) + f0(&p.bonus_per_seeding) * f0(&p.bonus_max_seeding)) * extra_of(p) * donor_times_of(p);
            (cap, BONUS_ENGINE_NEXUSPHP.to_string(), true)
        }
        BONUS_ENGINE_MANUAL => {
            let manual = f0(&p.bonus_manual_per_hour);
            if manual <= 0.0 {
                return (0.0, BONUS_ENGINE_MANUAL.to_string(), false);
            }
            (manual, BONUS_ENGINE_MANUAL.to_string(), true)
        }
        _ => (0.0, BONUS_ENGINE_NONE.to_string(), false),
    }
}

// ---------------------------------------------------------------------------
// 释放安全 / 义务
// ---------------------------------------------------------------------------

/// 判断这颗种子「现在放掉安不安全」。
pub fn release_safety(
    obligation_met: bool,
    swarm: &Swarm,
    seeders: i32,
    has_rule: bool,
) -> (bool, String) {
    if !has_rule {
        return (false, "缺站点规则，无法判断义务".to_string());
    }
    if !obligation_met {
        return (false, "义务未满足".to_string());
    }
    match swarm {
        Swarm::Scarce => (false, format!("做种仅 {} 人，建议继续保", itoa(seeders))),
        Swarm::Unknown => (false, "无做种人数数据，保守按需保处理".to_string()),
        _ => (true, format!("义务已满足 · 做种 {} 人", itoa(seeders))),
    }
}

/// 取主 tracker 的做种/下载人数；取不到就是 0（未知）。
pub fn swarm_counts(t: &Torrent) -> (i32, i32) {
    if let Some(stats) = &t.tracker_stats {
        for ts in stats {
            if ts.seeder_count > 0 || ts.leecher_count > 0 {
                return (ts.seeder_count as i32, ts.leecher_count as i32);
            }
        }
    }
    (0, 0)
}

/// 做种义务是否已满足。
pub fn obligation_met(t: &Torrent, p: &crate::state::SiteProfile, has_profile: bool) -> bool {
    if !has_profile || seed_base(t) <= 0 {
        return false;
    }
    let seeded_hours = t.seconds_seeding as f64 / 3600.0;
    let mut need_hours = p.min_seed_days * 24.0;
    let hr = p.hr_seed_hours;
    if hr > need_hours {
        need_hours = hr;
    }
    if need_hours <= 0.0 {
        return false;
    }
    if seeded_hours >= need_hours {
        return true;
    }
    let amnesty = f0(&p.hr_amnesty_ratio);
    if amnesty > 0.0 && t.total_size > 0 {
        if t.uploaded_ever as f64 / t.total_size as f64 >= amnesty {
            return true;
        }
    }
    false
}

/// H&R 的剩余观察窗小时数与是否已超窗未达标。
pub fn hr_countdown(t: &Torrent, p: &crate::state::SiteProfile, now: i64) -> (f64, bool) {
    let inspect = f0(&p.hr_inspect_hours);
    if inspect <= 0.0 || t.done_date <= 0 {
        return (0.0, false);
    }
    let full = t.done_date as f64 + inspect * 3600.0;
    let left = (full - now as f64) / 3600.0;
    (left, left < 0.0)
}

// ---------------------------------------------------------------------------
// 状态 / 基础工具
// ---------------------------------------------------------------------------

/// 做种要求的时间起点：下载完成时间；磁力/未完成时退化为添加时间。
pub fn seed_base(t: &Torrent) -> i64 {
    if t.done_date > 0 {
        t.done_date
    } else {
        t.added_date
    }
}

/// 粗粒度状态。
pub fn status_of(t: &Torrent) -> Status {
    if tracker::active_error(t) {
        return Status::Error;
    }
    if t.percent_done < 1.0 {
        if t.status == 0 {
            return Status::Paused;
        }
        return Status::Downloading;
    }
    if t.status == 0 {
        return Status::Paused;
    }
    if t.seconds_seeding > 0 || t.rate_upload > 0 {
        return Status::Seeding;
    }
    Status::Other
}

/// 整数转字符串（提示文案里用）。
pub fn itoa(v: i32) -> String {
    v.to_string()
}

/// 浮点写成给人看的短串：最多 3 位小数、去掉尾随零。
pub fn f3(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v:.3}")
    }
}

// 避免未使用告警（DeltaQuality 等在 rules/service 用到）。
#[allow(dead_code)]
fn _quality(_: &DeltaQuality) {}
#[allow(dead_code)]
fn _reason(_: &ReleaseReason) {}
#[allow(dead_code)]
fn _map(_: &HashMap<String, i32>) {}

/// 该站时魔值是否「只列明细、不进合计」：公式档 + log 形态 A 值，且没抄页面 A（未校准）。
pub fn bonus_card_excluded(p: &crate::state::SiteProfile, engine: &str) -> bool {
    engine == BONUS_ENGINE_NEXUSPHP
        && crate::state::bonus_a_model_of(p) == BONUS_AMODEL_LOG
        && p.bonus_a_sum_observed.unwrap_or(0.0) <= 0.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Torrent;

    fn torrent(status: i64, error: i64) -> Torrent {
        Torrent {
            status,
            error,
            ..Default::default()
        }
    }

    #[test]
    fn active_tracker_error_counts() {
        assert!(tracker::active_error(&torrent(6, 2)));
        assert!(tracker::active_error(&torrent(6, 1)));
    }

    #[test]
    fn paused_tracker_error_is_stale() {
        assert!(!tracker::active_error(&torrent(0, 2)));
        assert!(!tracker::active_error(&torrent(0, 1)));
    }

    #[test]
    fn paused_local_error_still_counts() {
        assert!(tracker::active_error(&torrent(0, 3)));
        assert!(tracker::active_error(&torrent(6, 3)));
    }

    #[test]
    fn zero_error_is_not_active() {
        assert!(!tracker::active_error(&torrent(0, 0)));
        assert!(!tracker::active_error(&torrent(6, 0)));
    }
}
