//! 同内容分组判定。迁移自 Go `internal/pt/matrix.go`。
//!
//! 判定依据是 contentPath：
//! - 所有副本路径相同 → shared（辅种共用一份数据），可省 0；
//! - 同一台下载器内出现多条不同路径 → duplicate，可省 = 该机「除最大那份外」的体积；
//! - 其余（跨机路径不一致 / 路径缺失）→ unknown，不下结论，也不给可省数字。

use crate::pt::rules::normalize_name;
use crate::pt::types::{ContentCopy, ContentGroup, Matrix, MatrixVerdict};
use std::collections::HashMap;

/// 从台账行构建同内容分组。只做「名称归一化 + 路径判定」，不碰下载器。
pub fn matrix_of(refs: &[crate::pt::types::TorrentRef]) -> Matrix {
    let mut groups: HashMap<String, ContentGroup> = HashMap::new();
    let mut path_by_key: HashMap<String, HashMap<i64, String>> = HashMap::new();

    for r in refs {
        let key = normalize_name(&r.name);
        if key.is_empty() {
            continue;
        }
        let g = groups.entry(key.clone()).or_insert_with(|| ContentGroup {
            key: key.clone(),
            name: r.name.clone(),
            copies: Vec::new(),
            sites: Vec::new(),
            ..Default::default()
        });
        if r.size > g.size {
            g.size = r.size;
            g.name = r.name.clone();
        }
        g.copies.push(ContentCopy {
            id: r.id,
            site: r.site.clone(),
            server_name: r.server_name.clone(),
            kind: r.kind.clone(),
            status: r.status.clone(),
            size: r.size,
            uploaded: r.uploaded_30,
            labels: r.labels.clone(),
        });
        path_by_key
            .entry(key.clone())
            .or_default()
            .insert(r.id, r.content_path.clone().unwrap_or_default());
    }

    let mut m = Matrix {
        groups: Vec::new(),
        summary: Default::default(),
    };
    for (key, mut g) in groups {
        if g.copies.len() < 2 {
            continue;
        }
        finish_group(&mut g, path_by_key.get(&key).cloned().unwrap_or_default());
        m.groups.push(g);
    }

    // 排序：真能省的排前面（按可省体积降序），其余按体积降序。
    m.groups.sort_by(|a, b| match b.reclaimable_bytes.cmp(&a.reclaimable_bytes) {
        std::cmp::Ordering::Equal => b.total_bytes.cmp(&a.total_bytes),
        other => other,
    });
    if m.groups.len() > 50 {
        m.groups.truncate(50);
    }
    for g in &m.groups {
        m.summary.reclaimable_bytes += g.reclaimable_bytes;
        if g.verdict == MatrixVerdict::Shared {
            m.summary.shared_groups += 1;
        }
    }
    m.summary.groups = m.groups.len() as i32;
    m
}

/// 补全一组的汇总字段与「省不省盘」结论。
fn finish_group(g: &mut ContentGroup, path_by_id: HashMap<i64, String>) {
    let mut sites: HashMap<String, bool> = HashMap::new();
    let mut server_copies: HashMap<String, i32> = HashMap::new();
    let mut server_path_bytes: HashMap<String, HashMap<String, i64>> = HashMap::new();
    let mut all_paths: HashMap<String, bool> = HashMap::new();
    let mut missing_path = false;

    for c in &g.copies {
        g.total_bytes += c.size;
        if !c.site.is_empty() {
            sites.insert(c.site.clone(), true);
        }
        let server = format!("{}|{}", c.server_name.clone().unwrap_or_default(), c.kind.clone().unwrap_or_default());
        *server_copies.entry(server.clone()).or_default() += 1;
        let p = path_by_id.get(&c.id).cloned().unwrap_or_default();
        if p.is_empty() {
            missing_path = true;
            continue;
        }
        all_paths.insert(p.clone(), true);
        server_path_bytes.entry(server).or_default().entry(p).and_modify(|b| *b += c.size).or_insert(c.size);
    }

    let mut site_list: Vec<String> = sites.into_keys().collect();
    site_list.sort();
    g.sites = site_list;
    g.multi_server = server_copies.len() > 1;
    g.same_downloader = server_copies.values().any(|&n| n > 1);

    let mut reclaimable: i64 = 0;
    let mut saw_multi_path = false;
    for paths in server_path_bytes.values() {
        if paths.len() < 2 {
            continue;
        }
        saw_multi_path = true;
        let mut total: i64 = 0;
        let mut max_bytes: i64 = 0;
        for &b in paths.values() {
            total += b;
            if b > max_bytes {
                max_bytes = b;
            }
        }
        if total > max_bytes {
            reclaimable += total - max_bytes;
        }
    }

    if saw_multi_path {
        g.verdict = MatrixVerdict::Duplicate;
        g.reclaimable_bytes = reclaimable;
    } else if !missing_path && all_paths.len() == 1 {
        g.verdict = MatrixVerdict::Shared;
    } else {
        g.verdict = MatrixVerdict::Unknown;
    }
    g.copies.sort_by(|a, b| b.size.cmp(&a.size));
}
