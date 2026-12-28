//! 实例身份与按裸 hash 聚合的视图。迁移自 Go `internal/pt/identity.go`。

use crate::models::Torrent;
use std::collections::HashMap;

/// 采样使用的实例身份。
///
/// 同一 infohash 可能同时存在于多台下载器；只用 hash 当 key 会让后来采集到的
/// 实例覆盖前一个，计数与站点归属都会串账。ServerIndex 是聚合层为每个下载器
/// 分配的稳定序号，因此用 `s<idx>:<hash>` 区分实例。单下载器仍沿用裸 hash。
pub fn torrent_sample_key(t: &Torrent) -> String {
    let h = t.hash_string.trim().to_lowercase();
    if h.is_empty() {
        return String::new();
    }
    match t.server_index {
        Some(idx) => format!("s{idx}:{h}"),
        None => h,
    }
}

/// 从实例键还原展示/规则使用的 infohash。
pub fn sample_base_hash(key: &str) -> String {
    if let Some(i) = key.strip_prefix('s').and_then(|_| key.find(':')) {
        if i > 1 {
            return key[i + 1..].to_string();
        }
    }
    key.to_string()
}

/// 给采样 map 补一份按裸 hash 聚合的视图。多实例同 hash 时数值相加。
pub fn merge_today_by_hash(inp: &HashMap<String, i64>) -> HashMap<String, i64> {
    if inp.is_empty() {
        return HashMap::new();
    }
    let mut out: HashMap<String, i64> = HashMap::new();
    for (key, v) in inp {
        *out.entry(sample_base_hash(key)).or_default() += v;
    }
    out
}

pub fn merge_bool_by_hash(inp: &HashMap<String, bool>) -> HashMap<String, bool> {
    if inp.is_empty() {
        return HashMap::new();
    }
    let mut out: HashMap<String, bool> = HashMap::new();
    for (key, v) in inp {
        if !v {
            continue;
        }
        out.insert(sample_base_hash(key), true);
    }
    out
}
