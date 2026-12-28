//! 淘汰建议排序与磁盘余量。迁移自 Go `internal/pt/eviction.go`。
//!
//! 只产出建议，不删任何种子。排序口径：**站内相对时魔**升序 → 稀缺度降序 →
//! 体积降序 → 做种人数降序。跨站不比绝对值。

use crate::models::Torrent;
use crate::pt::types::{Swarm, TorrentRef};
use std::collections::HashMap;

/// 淘汰排序：站内相对时魔升序 → 稀缺度降序 → 体积降序 → 做种人数降序。
pub fn sort_for_eviction(rows: &mut [TorrentRef]) {
    let (order, _) = eviction_order(rows);
    rows.sort_by(|a, b| {
        let ea = order.get(&a.hash).copied().unwrap_or(1.0);
        let eb = order.get(&b.hash).copied().unwrap_or(1.0);
        if ea != eb {
            return ea.partial_cmp(&eb).unwrap_or(std::cmp::Ordering::Equal);
        }
        if a.scarcity != b.scarcity {
            return b.scarcity.cmp(&a.scarcity);
        }
        if a.size != b.size {
            return b.size.cmp(&a.size);
        }
        b.seeders.cmp(&a.seeders)
    });
}

/// 算每颗种子在**本站候选集**里的相对位置。
///
/// `order[hash]`：0 = 本站最该先放，1 = 本站最后才放，0.5 = 本站内无法区分。
/// `known[hash]`：位置能不能拿去跟用户说。
pub fn eviction_order(rows: &[TorrentRef]) -> (HashMap<String, f64>, HashMap<String, bool>) {
    let mut by_site: HashMap<String, Vec<f64>> = HashMap::new();
    for r in rows {
        if r.hash.is_empty() {
            continue;
        }
        by_site.entry(r.site.clone()).or_default().push(r.bonus_per_gb);
    }
    let mut order: HashMap<String, f64> = HashMap::new();
    let mut known: HashMap<String, bool> = HashMap::new();
    for (site, vals) in &by_site {
        let mut sorted = vals.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let n = sorted.len();
        let informative = n > 1 && sorted[0] != sorted[n - 1];
        for r in rows {
            if r.hash.is_empty() || &r.site != site {
                continue;
            }
            if !informative {
                order.insert(r.hash.clone(), 0.5);
                known.insert(r.hash.clone(), false);
                continue;
            }
            order.insert(r.hash.clone(), rank_of(&sorted, r.bonus_per_gb) as f64 / (n - 1) as f64);
            known.insert(r.hash.clone(), true);
        }
    }
    (order, known)
}

/// 在已升序的切片里取第一个相等元素的下标：并列同分给同一个位置。
pub fn rank_of(sorted: &[f64], v: f64) -> i32 {
    for (i, x) in sorted.iter().enumerate() {
        if *x == v {
            return i as i32;
        }
    }
    sorted.len() as i32
}

/// 给一行淘汰建议一句人话解释。
pub fn eviction_reason(r: &TorrentRef, pos: Option<f64>) -> String {
    let mut why = "义务已满足".to_string();
    match r.swarm {
        Swarm::Abundant => why += &format!(" · 做种 {} 人（充足）", r.seeders),
        Swarm::Normal => why += &format!(" · 做种 {} 人", r.seeders),
        _ => {}
    }
    if let Some(pos) = pos {
        if pos <= 0.001 {
            why += " · 本站里时魔最不划算";
        } else if pos >= 0.999 {
            why += " · 本站里时魔最划算（排在候选末尾）";
        } else {
            why += &format!(" · 本站相对时魔 {}%", (pos * 100.0 + 0.5) as i32);
        }
    }
    if r.efficiency > 0.0 && r.efficiency < 1.0 {
        why += " · 近窗口效率低";
    }
    why
}

/// 台账行要带保存路径：磁盘统计与「按盘空间清理」都按它聚合。
pub fn save_path_of(t: &Torrent) -> String {
    t.download_dir.clone()
}
