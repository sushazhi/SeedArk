//! 活跃热力图与「有文件没做种」扫描。迁移自 Go `internal/pt/activity.go`。
//! 只用本地读数，不访问任何站点；只读，不删除。

use crate::models::Torrent;
use std::collections::HashSet;

/// 热力图一格：颗数与体积。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HeatCell {
    #[serde(rename = "count", default)]
    pub count: i32,
    #[serde(rename = "bytes", default)]
    pub bytes: i64,
}

/// 7×24 活跃热力图。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ActivityHeat {
    /// Cells[day][hour]：day 0=周一 … 6=周日，hour 0-23。
    #[serde(rename = "cells", default)]
    pub cells: Vec<Vec<HeatCell>>,
    /// 最活跃的小时（0-23），-1 表示没有数据。
    #[serde(rename = "peakHour", default)]
    pub peak_hour: i32,
    /// 完全没有活动的小时（升序）。
    #[serde(rename = "deadHours", default)]
    pub dead_hours: Vec<i32>,
    #[serde(rename = "note", default)]
    pub note: String,
}

/// 「有文件但没在做种」的一条。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LoneItem {
    #[serde(rename = "path")]
    pub path: String,
    #[serde(rename = "size")]
    pub size: i64,
    /// dir / file
    #[serde(rename = "kind")]
    pub kind: String,
    #[serde(rename = "modifiedAt", default)]
    pub modified_at: i64,
    /// 为什么判定它「没做种」：没有对应种子的路径。
    #[serde(rename = "guess", default)]
    pub guess: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LoneResult {
    #[serde(rename = "roots", default)]
    pub roots: Vec<String>,
    #[serde(rename = "items", default)]
    pub items: Vec<LoneItem>,
    #[serde(rename = "scanned", default)]
    pub scanned: i32,
    #[serde(rename = "note", default)]
    pub note: String,
}

/// 扫描上限：只做「列出顶层目录、与做种路径比对」这么浅的一层。
const LONE_MAX_ITEMS: i32 = 200;

/// 生成活跃热力图（近 14 天内有活动的种子参与统计）。
pub fn activity_heat(torrents: &[Torrent], now: i64) -> ActivityHeat {
    let mut cells: Vec<Vec<HeatCell>> = (0..7).map(|_| (0..24).map(|_| HeatCell::default()).collect()).collect();
    let mut hours: Vec<i64> = vec![0; 24];
    let cutoff = now - 14 * 86400;
    let mut total = 0;
    for t in torrents {
        if t.activity_date <= 0 || t.activity_date < cutoff {
            continue;
        }
        let at = crate::pt::farm::local_dt(t.activity_date);
        use chrono::Datelike;
        use chrono::Timelike;
        let weekday_mon = at.weekday().num_days_from_monday() as usize;
        let day = weekday_mon;
        let hour = at.hour() as usize;
        cells[day][hour].count += 1;
        cells[day][hour].bytes += t.total_size;
        hours[hour] += t.total_size;
        total += 1;
    }
    let mut out = ActivityHeat {
        cells,
        peak_hour: -1,
        dead_hours: Vec::new(),
        note: String::new(),
    };
    if total == 0 {
        out.note = "近 14 天没有活动记录，热力图暂不可用".to_string();
        return out;
    }
    let mut peak: i64 = 0;
    for (h, v) in hours.iter().enumerate() {
        if *v > peak {
            peak = *v;
            out.peak_hour = h as i32;
        }
        if *v == 0 {
            out.dead_hours.push(h as i32);
        }
    }
    out.note = "按上次活动时间聚合（近 14 天）；只统计本地读数，不代表站点侧流量".to_string();
    out
}

/// 找出下载目录里「有内容但不在做种」的条目（只读，不删）。
pub fn lone_result(torrents: &[Torrent]) -> LoneResult {
    let mut seeding: HashSet<String> = HashSet::new();
    let mut roots: HashSet<String> = HashSet::new();
    for t in torrents {
        if t.download_dir.is_empty() {
            continue;
        }
        let raw_dir = t.download_dir.trim().to_string();
        if raw_dir.is_empty() {
            continue;
        }
        // Go 保留客户端上报的原始保存目录作为 roots；仅在哈希比对时做 filepath.Clean。
        seeding.insert(hash_of_path(&raw_dir));
        roots.insert(raw_dir.clone());
        if !t.name.is_empty() {
            seeding.insert(hash_of_path(&join_path(&raw_dir, &t.name)));
        }
    }
    let mut out = LoneResult {
        roots: roots.into_iter().collect(),
        items: Vec::new(),
        scanned: 0,
        note: String::new(),
    };
    out.roots.sort();
    out.roots = prune_nested_roots(&out.roots);

    for root in &out.roots {
        let entries = match std::fs::read_dir(root) {
            Ok(v) => v,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            if out.items.len() >= LONE_MAX_ITEMS as usize {
                break;
            }
            let full = join_path(root, &entry.file_name().to_string_lossy());
            if seeding.contains(&hash_of_path(&full)) {
                continue;
            }
            let Ok(info) = entry.metadata() else { continue };
            let mut size = info.len() as i64;
            let kind = if info.is_dir() {
                if let Ok(sz) = dir_size(&full, 4) {
                    size = sz;
                }
                "dir"
            } else {
                "file"
            };
            let modified_at = info.modified().map(|m| m.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)).unwrap_or(0);
            out.items.push(LoneItem {
                path: full,
                size,
                kind: kind.to_string(),
                modified_at,
                guess: "该路径不在任何做种任务的保存路径下".to_string(),
            });
            out.scanned += 1;
        }
    }
    out.items.sort_by(|a, b| b.size.cmp(&a.size));
    out.note = "只比对做种任务的保存路径与下载目录顶层子项；仅提示，不会删除任何内容".to_string();
    if out.roots.is_empty() {
        out.note = "没有可用的下载目录（种子未上报保存路径）".to_string();
    }
    out
}

/// 递归求目录大小，depth 限制层数。
fn dir_size(root: &str, depth: i32) -> Result<i64, std::io::Error> {
    if depth < 0 {
        return Ok(0);
    }
    let entries = std::fs::read_dir(root)?;
    let mut total: i64 = 0;
    for e in entries.flatten() {
        let Ok(info) = e.metadata() else { continue };
        if info.is_dir() {
            if let Ok(sz) = dir_size(&join_path(root, &e.file_name().to_string_lossy()), depth - 1) {
                total += sz;
            }
            continue;
        }
        total += info.len() as i64;
    }
    Ok(total)
}

/// 去掉多余分隔符与大小写差异（NAS 上常是大小写不敏感文件系统）。
pub fn hash_of_path(p: &str) -> String {
    clean_path(p).to_lowercase()
}

/// 去掉被其它根包含的路径，只留最外层。输入已排序，一遍线性扫描即可。
pub fn prune_nested_roots(sorted: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in sorted {
        let nested = out.iter().any(|keep| {
            let prefix = format!("{}{}", hash_of_path(keep), std::path::MAIN_SEPARATOR);
            hash_of_path(p).starts_with(&prefix)
        });
        if !nested {
            out.push(p.clone());
        }
    }
    out
}

/// 等价 Go `filepath.Clean`（Unix 语义）。
fn clean_path(p: &str) -> String {
    let p = p.trim();
    if p.is_empty() {
        return String::new();
    }
    let abs = p.starts_with('/');
    let mut stack: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if let Some(&last) = stack.last() {
                    if last != ".." {
                        stack.pop();
                        continue;
                    }
                }
                if !abs {
                    stack.push("..");
                }
            }
            other => stack.push(other),
        }
    }
    let joined = stack.join("/");
    if abs {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

fn join_path(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        clean_path(name)
    } else {
        clean_path(&format!("{dir}/{name}"))
    }
}

use serde::{Deserialize, Serialize};
