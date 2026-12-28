//! 站点对照表（tracker 主机 ↔ 站点）。迁移自 Go `internal/pt/siteregistry.go`。
//!
//! 只读部分从现有种子列表推；唯一的写操作是绑定，它只改站点规则，不动任何种子。

use crate::models::Torrent;
use crate::pt::rules::display_site;
use crate::state::{match_site_profile, normalize_site_host, SiteProfile, Store};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const SITE_TRACKER_RULE: &str = "rule";
pub const SITE_TRACKER_OBSERVED: &str = "observed";
pub const SITE_TRACKER_BOTH: &str = "both";

/// 一条 tracker 归属。Count 是当前观察到的种子数。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SiteTracker {
    #[serde(rename = "host")]
    pub host: String,
    #[serde(rename = "count", default)]
    pub count: i32,
    /// rule=规则里显式登记；observed=只在种子列表里观察到；both=登记过且也观察到了。
    #[serde(rename = "source", default)]
    pub source: String,
}

/// 一个站点在对照表里的一行。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SiteRegistryRow {
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "profileId", skip_serializing_if = "String::is_empty")]
    pub profile_id: String,
    #[serde(rename = "match", skip_serializing_if = "String::is_empty")]
    pub r#match: String,
    /// 是否有站点规则认领这个站。
    #[serde(rename = "hasRule", default)]
    pub has_rule: bool,
    #[serde(rename = "trackers", default)]
    pub trackers: Vec<SiteTracker>,
    #[serde(rename = "count", default)]
    pub count: i32,
    #[serde(rename = "size", default)]
    pub size: i64,
}

/// GET /pt/sites/registry 响应。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SiteRegistry {
    #[serde(rename = "sites", default)]
    pub sites: Vec<SiteRegistryRow>,
    /// 没有规则认领的主机。
    #[serde(rename = "unassigned", default)]
    pub unassigned: Vec<SiteTracker>,
    #[serde(rename = "generatedAt", default)]
    pub generated_at: i64,
    #[serde(rename = "note", default)]
    pub note: String,
}

/// 一颗种子实际用到的全部 announce 主机（去重、归一化）。
pub fn announce_hosts(t: &Torrent) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut add = |raw: &str| {
        let h = normalize_site_host(raw);
        if h.is_empty() || !seen.insert(h.clone()) {
            return;
        }
        out.push(h);
    };
    if let Some(stats) = &t.tracker_stats {
        for ts in stats {
            add(&ts.host);
            add(&crate::pt::rules::host_from_announce(&ts.announce));
        }
    }
    if let Some(trackers) = &t.trackers {
        for tr in trackers {
            add(&crate::pt::rules::host_from_announce(&tr.announce));
        }
    }
    out
}

/// 纯计算部分：给定种子列表与站点规则，排出对照表。
pub fn registry_of(
    torrents: &[Torrent],
    profiles: &[SiteProfile],
    cc: &crate::pt::rules::CalcCtx,
    now: i64,
) -> SiteRegistry {
    let mut count_by_site: HashMap<String, i32> = HashMap::new();
    let mut size_by_site: HashMap<String, i64> = HashMap::new();
    let mut host_count: HashMap<String, i32> = HashMap::new();
    let mut host_site: HashMap<String, String> = HashMap::new();

    for t in torrents {
        let (site, _, _) = display_site(t, cc, profiles);
        let site = if site.is_empty() { "未识别".to_string() } else { site };
        *count_by_site.entry(site.clone()).or_default() += 1;
        *size_by_site.entry(site.clone()).or_default() += t.total_size;
        let primary = normalize_site_host(&site);
        for host in announce_hosts(t) {
            let (p, ok) = match_site_profile(profiles, &host);
            if ok && !p.name.trim().is_empty() {
                *host_count.entry(host.clone()).or_default() += 1;
                host_site.insert(host, p.name.clone());
                continue;
            }
            if host == primary {
                *host_count.entry(host.clone()).or_default() += 1;
                host_site.insert(host, site.clone());
            }
        }
    }

    let mut rows: HashMap<String, SiteRegistryRow> = HashMap::new();

    // ① 站点规则先落行：即使眼下没有种子，规则里登记的域名也要能看见并解绑。
    for p in profiles {
        if !p.enabled {
            continue;
        }
        let name = p.name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let r = rows.entry(name.clone()).or_insert_with(|| SiteRegistryRow {
            site: name.clone(),
            trackers: Vec::new(),
            ..Default::default()
        });
        r.profile_id = p.id.clone();
        r.r#match = p.r#match.clone();
        r.has_rule = true;
        if let Some(trackers) = &p.trackers {
            for tr in trackers {
                let h = normalize_site_host(tr);
                if h.is_empty() {
                    continue;
                }
                r.trackers.push(SiteTracker {
                    host: h,
                    count: 0,
                    source: SITE_TRACKER_RULE.to_string(),
                });
            }
        }
    }

    // ② 观察到的归属并进去。
    for (host, n) in &host_count {
        let site = host_site.get(host).cloned().unwrap_or_default();
        let r = rows.entry(site.clone()).or_insert_with(|| SiteRegistryRow {
            site: site.clone(),
            trackers: Vec::new(),
            ..Default::default()
        });
        if r.profile_id.is_empty() {
            let (p, ok) = match_site_profile(profiles, &site);
            if ok {
                r.profile_id = p.id.clone();
                r.r#match = p.r#match.clone();
                r.has_rule = true;
            }
        }
        let mut merged = false;
        for tr in r.trackers.iter_mut() {
            if tr.host != *host {
                continue;
            }
            tr.count += n;
            if tr.source == SITE_TRACKER_RULE {
                tr.source = SITE_TRACKER_BOTH.to_string();
            }
            merged = true;
            break;
        }
        if !merged {
            r.trackers.push(SiteTracker {
                host: host.clone(),
                count: *n,
                source: SITE_TRACKER_OBSERVED.to_string(),
            });
        }
    }

    // ③ 计数与体积：站点分布同一口径。
    for (site, r) in rows.iter_mut() {
        r.count = count_by_site.get(site).copied().unwrap_or(0);
        r.size = size_by_site.get(site).copied().unwrap_or(0);
    }

    let mut out = SiteRegistry {
        sites: Vec::new(),
        unassigned: Vec::new(),
        generated_at: now,
        note: "对照表按当前种子列表推断归属：有站点规则的站优先用规则名，没有规则的站显示 announce 主机名。绑定时只登记站点规则里的 Tracker 域名，不改任何种子，也不登录站点。".to_string(),
    };
    for r in rows.values_mut() {
        r.trackers.sort_by(|a, b| {
            let a_active = a.count > 0;
            let b_active = b.count > 0;
            if a_active != b_active {
                return b_active.cmp(&a_active);
            }
            if a.count != b.count {
                return b.count.cmp(&a.count);
            }
            a.host.cmp(&b.host)
        });
        if !r.has_rule {
            out.unassigned.append(&mut r.trackers.clone());
        }
        out.sites.push(r.clone());
    }
    out.sites.sort_by(|a, b| {
        if a.has_rule != b.has_rule {
            return b.has_rule.cmp(&a.has_rule);
        }
        if a.count != b.count {
            return b.count.cmp(&a.count);
        }
        a.site.cmp(&b.site)
    });
    out
}

/// 把一个 announce 主机登记到某个站点名下。站点不存在时新建占位规则。
pub fn bind_tracker(st: &Store, site: &str, host: &str) -> Result<SiteProfile, String> {
    let name = site.trim().to_string();
    if name.is_empty() {
        return Err("站点名不能为空".to_string());
    }
    let h = normalize_site_host(host);
    if h.is_empty() {
        return Err("tracker 主机不能为空".to_string());
    }
    let mut saved = SiteProfile::default();
    st.update(|state| {
        let mut idx: i32 = -1;
        for (i, p) in state.site_profiles.iter().enumerate() {
            if p.name.trim().eq_ignore_ascii_case(&name) || p.id == name {
                idx = i as i32;
                break;
            }
        }
        if idx < 0 {
            let (hit, ok) = match_site_profile(&state.site_profiles, &name);
            if ok {
                for (i, p) in state.site_profiles.iter().enumerate() {
                    if p.id == hit.id {
                        idx = i as i32;
                        break;
                    }
                }
            }
        }
        if idx >= 0 {
            let p = &mut state.site_profiles[idx as usize];
            if !has_tracker(p, &h) {
                p.trackers.get_or_insert_with(Vec::new).push(h.clone());
            }
            saved = p.clone();
            return;
        }
        state.site_profiles.push(SiteProfile {
            id: format!("sp-{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)),
            name: name.clone(),
            r#match: name.to_lowercase(),
            trackers: Some(vec![h.clone()]),
            enabled: true,
            ..Default::default()
        });
        saved = state.site_profiles.last().cloned().unwrap_or_default();
    })
    .map_err(|e| e.to_string())?;
    Ok(saved)
}

/// 从站点规则里移除一个 tracker 主机。
pub fn unbind_tracker(st: &Store, site: &str, host: &str) -> Result<SiteProfile, String> {
    let h = normalize_site_host(host);
    if h.is_empty() {
        return Err("tracker 主机不能为空".to_string());
    }
    let mut saved = SiteProfile::default();
    let mut found = false;
    st.update(|state| {
        for p in state.site_profiles.iter_mut() {
            if !p.name.trim().eq_ignore_ascii_case(site.trim()) && p.id != site {
                continue;
            }
            let kept: Vec<String> = p
                .trackers
                .as_ref()
                .map(|ts| ts.iter().filter(|tr| normalize_site_host(tr) != h).cloned().collect())
                .unwrap_or_default();
            // Go 切片的 nil/空语义：过滤后没有剩余主机时写回 nil（序列化省略该字段）。
            p.trackers = if kept.is_empty() { None } else { Some(kept) };
            saved = p.clone();
            found = true;
            return;
        }
    })
    .map_err(|e| e.to_string())?;
    if !found {
        return Err("站点规则不存在".to_string());
    }
    Ok(saved)
}

/// 清单里是否已有这条主机（按归一化比较）。
fn has_tracker(p: &SiteProfile, host: &str) -> bool {
    p.trackers
        .as_ref()
        .map(|ts| ts.iter().any(|tr| normalize_site_host(tr) == host))
        .unwrap_or(false)
}
