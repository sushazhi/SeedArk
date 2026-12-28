//! 保种台（PT Center）只读工具（迁移自 Go `internal/mcpserver/pt_tools.go`）。
//!
//! 设计边界：全部基于「下载器全量种子 + 本地采样账本」，不访问任何站点、不需要
//! 站点账号，也不修改任何种子。释放时间与效率一律是估算值，返回值必须带上
//! windowDays / coverage 这类口径字段，不能让模型把估算当事实。

use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;

use crate::driver::Kind;
use crate::pt::registry::SiteTracker;
use crate::pt::types::{
    CalendarDay, CalendarSummary, ContentCopy, ContentGroup, CountBytes, LedgerTotals,
    MatrixSummary, SiteSize, TorrentRef,
};

use super::Server;

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

/// 注册五个保种台只读工具到清单。
pub fn register_pt_tools(tools: &mut Vec<super::tools::ToolDesc>, _kind: &Kind) {
    tools.push(super::tools::ToolDesc {
        name: "pt_seed_ledger",
        description: "保种资产台账：逐个种子给出体积、分享率、近 30 天上传、上传效率（MB/GB·日）、保种分 0-100、连续无上传天数、站点是否已删种（无效做种）、保种契约剩余天数，并按站点汇总；支持按站点过滤。用于回答「哪些种子在真正上传」「哪个站最费盘」。上传量只报实测增量，windowDays 说明统计了几天，0 表示尚无数据",
        schema: super::tools::schema(
            &[
                ("only", super::tools::str_prop("过滤范围：可选值 idle 表示连续无上传、invalid 表示站点已删种、contract 表示已设保种契约；留空返回全部")),
                ("site", super::tools::str_prop("按站点名称不区分大小写筛选")),
                ("sort", super::tools::str_prop("排序字段：score（保种分，默认）、size（体积）、idle（连续无上传天数）、efficiency（上传效率）")),
                ("limit", super::tools::int_prop("返回的最大行数，默认 50，上限 500")),
            ],
            &[],
        ),
    });
    tools.push(super::tools::ToolDesc {
        name: "pt_release_calendar",
        description: "保种释放日历：按月给出每天可释放的种子数与体积、当日 H&R 风险数、当日到期的保种契约数，以及因缺少站点规则而无法定期的种子汇总。用于回答「下周能删哪些」「今天能腾多少」。全部为预计值，本工具不会删除任何种子",
        schema: super::tools::schema(
            &[("month", super::tools::str_prop("月份 YYYY-MM，留空为当月"))],
            &[],
        ),
    });
    tools.push(super::tools::ToolDesc {
        name: "pt_vault_search",
        description: "搜索种子档案库：删除种子时自动留档的名称/体积/分享率/做种天数/磁力/文件清单。用于找回误删的种子；留档不含 .torrent 文件时只能靠磁力重新添加",
        schema: super::tools::schema(
            &[
                ("query", super::tools::str_prop("按名称 / infohash / 站点搜索，留空返回全部")),
                ("limit", super::tools::int_prop("返回的最大条目数，默认 50，上限 200")),
            ],
            &[],
        ),
    });
    tools.push(super::tools::ToolDesc {
        name: "pt_content_matrix",
        description: "跨站/跨下载器同内容矩阵：按归一化名称把同一份内容的多份副本归为一组，给出总占用、冗余体积与「同一下载器内重复」告警。用于回答「这部片我在几个站有」。分组按名称近似匹配，版本不同（1080p 与 2160p）不会被合并，需人工确认",
        schema: super::tools::schema(
            &[("limit", super::tools::int_prop("返回的最大分组数，默认 20，上限 100"))],
            &[],
        ),
    });
    tools.push(super::tools::ToolDesc {
        name: "pt_site_registry",
        description: "站点对照表：每个站名下有哪些 announce 主机（source=rule/observed/both）、各有多少种子，以及观察到但没有任何站认领的主机（pending=true 只返回后者）。回答「m-team 和 tracker.m-team.cc 是不是同一个站」——按站点汇总前先用它对齐归属，否则同一台站会被算成两行。只读，不改站点规则",
        schema: super::tools::schema(
            &[("pending", super::tools::bool_prop("为 true 时只返回没有站点认领的主机（站点分布里以主机名成行的那些）"))],
            &[],
        ),
    });
}

fn arg_str(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn arg_i64(args: &Value, key: &str) -> i64 {
    args.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn arg_bool(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

// ---------------------------------------------------------------------------
// pt_seed_ledger
// ---------------------------------------------------------------------------

pub(crate) async fn pt_seed_ledger(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let Some(pt_svc) = &server.pt_svc else {
        return Err("保种台服务不可用".to_string());
    };
    let ledger = pt_svc.ledger().await.map_err(|e| e.to_string())?;
    let mut rows = filter_ledger_rows(&ledger.rows, &arg_str(&args, "only"), &arg_str(&args, "site"))?;

    match arg_str(&args, "sort").to_lowercase().as_str() {
        "" | "score" => {}
        "size" => rows.sort_by(|a, b| b.size.cmp(&a.size)),
        "idle" => rows.sort_by(|a, b| b.idle_days.cmp(&a.idle_days)),
        "efficiency" => rows.sort_by(|a, b| b.efficiency.partial_cmp(&a.efficiency).unwrap_or(std::cmp::Ordering::Equal)),
        _ => return Err("sort 仅支持 score/size/idle/efficiency".to_string()),
    }

    let mut limit = arg_i64(&args, "limit");
    if limit <= 0 {
        limit = 50;
    }
    if limit > 500 {
        limit = 500;
    }
    let matched = rows.len();
    if rows.len() > limit as usize {
        rows.truncate(limit as usize);
    }

    let out: Vec<LedgerRow> = rows.iter().map(pt_row).collect();

    let cov = pt_svc.coverage();
    let today = match pt_svc.overview().await {
        Ok(ov) => LedgerTodayOut {
            note: "今日增量严格对比前一自然日；quality 不是 exact 时该数字不可当作完整增量".to_string(),
            uploaded_bytes: Some(ov.uploaded_today),
            quality: Some(ov.today_quality.as_str().to_string()),
            detail: Some(ov.today_note),
        },
        Err(e) => LedgerTodayOut {
            note: format!("今日增量不可用：{e}"),
            uploaded_bytes: None,
            quality: None,
            detail: None,
        },
    };

    let envelope = LedgerOut {
        totals: ledger.totals,
        sites: ledger.sites,
        today,
        coverage: CoverageOut {
            days: cov.days,
            from: cov.from,
            full: cov.full,
            last_sample: cov.last_sample,
            note: "上传量只统计实测增量：days 是统计了几天，0 表示采样不足一天、暂无数据".to_string(),
        },
        matched,
        returned: out.len(),
        summary_scope: "totals 与 sites 为全库统计；rows 已应用 only/site 筛选".to_string(),
        rows: out,
    };
    serde_json::to_value(&envelope).map_err(|e| e.to_string())
}

/// 台账单行（typed 出参，JSON key 与历史实现一一对应；可选字段按旧口径省略）。
#[derive(Debug, Serialize)]
struct LedgerRow {
    hash: String,
    name: String,
    site: String,
    #[serde(rename = "serverName")]
    server_name: String,
    #[serde(rename = "sizeBytes")]
    size_bytes: i64,
    status: &'static str,
    ratio: f64,
    #[serde(rename = "seedDays")]
    seed_days: f64,
    #[serde(rename = "uploaded30dBytes")]
    uploaded_30: i64,
    #[serde(rename = "uploadedWindowDays")]
    uploaded_window_days: i32,
    #[serde(rename = "efficiencyMbPerGbDay")]
    efficiency: f64,
    #[serde(rename = "keepScore")]
    keep_score: i32,
    #[serde(rename = "idleDays")]
    idle_days: i32,
    #[serde(rename = "hrRisk")]
    hr_risk: bool,
    #[serde(rename = "uploadedTodayBytes")]
    uploaded_today: i64,
    #[serde(rename = "todayQuality")]
    today_quality: &'static str,
    #[serde(rename = "invalidSeed")]
    invalid_seed: bool,
    #[serde(rename = "hasContract")]
    has_contract: bool,
    #[serde(rename = "contractBreach")]
    contract_breach: bool,
    #[serde(rename = "invalidReason", skip_serializing_if = "String::is_empty")]
    invalid_reason: String,
    #[serde(rename = "contractUntil", skip_serializing_if = "is_zero_i64")]
    contract_until: i64,
    #[serde(rename = "contractDaysLeft", skip_serializing_if = "is_zero_i32")]
    contract_days_left: i32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    labels: Vec<String>,
}

#[derive(Debug, Serialize)]
struct LedgerTodayOut {
    note: String,
    #[serde(rename = "uploadedBytes", skip_serializing_if = "Option::is_none")]
    uploaded_bytes: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quality: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

#[derive(Debug, Serialize)]
struct CoverageOut {
    days: i32,
    from: String,
    full: bool,
    #[serde(rename = "lastSample")]
    last_sample: i64,
    note: String,
}

#[derive(Debug, Serialize)]
struct LedgerOut {
    totals: LedgerTotals,
    sites: Vec<SiteSize>,
    today: LedgerTodayOut,
    coverage: CoverageOut,
    matched: usize,
    returned: usize,
    #[serde(rename = "summaryScope")]
    summary_scope: String,
    rows: Vec<LedgerRow>,
}

fn pt_row(r: &TorrentRef) -> LedgerRow {
    LedgerRow {
        hash: r.hash.clone(),
        name: r.name.clone(),
        site: r.site.clone(),
        server_name: r.server_name.clone().unwrap_or_default(),
        size_bytes: r.size,
        status: r.status.as_str(),
        ratio: r.ratio,
        seed_days: r.seed_days,
        uploaded_30: r.uploaded_30,
        uploaded_window_days: r.window_days,
        efficiency: r.efficiency,
        keep_score: r.score,
        idle_days: r.idle_days,
        hr_risk: r.hr_risk,
        uploaded_today: r.uploaded_today,
        today_quality: r.today_quality.as_str(),
        invalid_seed: r.invalid_seed,
        has_contract: r.has_contract,
        contract_breach: r.contract_breach,
        invalid_reason: r.invalid_reason.clone(),
        contract_until: r.contract_until,
        contract_days_left: r.contract_days_left,
        labels: r.labels.clone(),
    }
}

/// 按资产状态与站点筛选台账行；返回副本，避免修改服务层缓存。
pub(crate) fn filter_ledger_rows(
    rows: &[TorrentRef],
    only: &str,
    site: &str,
) -> Result<Vec<TorrentRef>, String> {
    let mut out: Vec<TorrentRef> = rows.to_vec();
    match only.to_lowercase().as_str() {
        "" => {}
        "idle" => out.retain(|r| r.idle_days >= 7),
        "invalid" => out.retain(|r| r.invalid_seed),
        "contract" => out.retain(|r| r.has_contract),
        _ => return Err("only 仅支持 idle/invalid/contract".to_string()),
    }
    let needle = site.to_lowercase();
    if !needle.is_empty() {
        out.retain(|r| r.site.to_lowercase().contains(&needle));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// pt_release_calendar
// ---------------------------------------------------------------------------

pub(crate) async fn pt_release_calendar(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let Some(pt_svc) = &server.pt_svc else {
        return Err("保种台服务不可用".to_string());
    };
    let cal = pt_svc
        .calendar(&arg_str(&args, "month"))
        .await
        .map_err(|e| e.to_string())?;

    let days: Vec<CalendarDayOut> = cal
        .days
        .iter()
        .map(|d: &CalendarDay| {
            let names: Vec<String> = d
                .torrents
                .iter()
                .take(20)
                .map(|t| t.name.clone())
                .collect();
            CalendarDayOut {
                date: d.date.clone(),
                count: d.count,
                bytes: d.bytes,
                ready: d.ready,
                hr_risk: d.hr_risk,
                contract_due: d.contract_due,
                sample_torrents: names,
            }
        })
        .collect();

    let envelope = CalendarOut {
        month: cal.month,
        summary: cal.summary,
        unknown: cal.unknown,
        days,
        note: "可释放时间由站点规则推算，仅为预计值；本工具不会删除任何种子".to_string(),
    };
    serde_json::to_value(&envelope).map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
struct CalendarDayOut {
    date: String,
    count: i32,
    bytes: i64,
    ready: bool,
    #[serde(rename = "hrRisk")]
    hr_risk: i32,
    #[serde(rename = "contractDue")]
    contract_due: i32,
    #[serde(rename = "sampleTorrents")]
    sample_torrents: Vec<String>,
}

#[derive(Debug, Serialize)]
struct CalendarOut {
    month: String,
    summary: CalendarSummary,
    unknown: CountBytes,
    days: Vec<CalendarDayOut>,
    note: String,
}

// ---------------------------------------------------------------------------
// pt_vault_search
// ---------------------------------------------------------------------------

pub(crate) async fn pt_vault_search(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let Some(pt_svc) = &server.pt_svc else {
        return Err("保种台服务不可用".to_string());
    };
    let v = pt_svc.vault_list(&arg_str(&args, "query"));
    let mut limit = arg_i64(&args, "limit");
    if limit <= 0 {
        limit = 50;
    }
    if limit > 200 {
        limit = 200;
    }
    let entries: Vec<_> = v.entries.iter().take(limit as usize).collect();
    let out: Vec<VaultEntryOut> = entries
        .iter()
        .map(|e| VaultEntryOut {
            id: e.id.clone(),
            hash: e.hash.clone(),
            name: e.name.clone(),
            site: e.site.clone(),
            size_bytes: e.size,
            deleted_at: e.deleted_at,
            seed_days: e.seed_days,
            ratio: e.ratio,
            uploaded_ever: e.uploaded_ever,
            labels: e.labels.clone(),
            save_path: e.save_path.clone(),
            has_torrent: e.has_torrent,
            can_revive: e.can_revive,
        })
        .collect();
    let envelope = VaultOut {
        total: v.total,
        bytes: v.bytes,
        returned: out.len(),
        entries: out,
        note: "档案只保留元数据与磁力；hasTorrent=false 时只能靠磁力重新添加（会重新下载）".to_string(),
    };
    serde_json::to_value(&envelope).map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
struct VaultEntryOut {
    id: String,
    hash: String,
    name: String,
    site: String,
    #[serde(rename = "sizeBytes")]
    size_bytes: i64,
    #[serde(rename = "deletedAt")]
    deleted_at: i64,
    #[serde(rename = "seedDays")]
    seed_days: f64,
    ratio: f64,
    #[serde(rename = "uploadedEverBytes")]
    uploaded_ever: i64,
    labels: Vec<String>,
    #[serde(rename = "savePath")]
    save_path: String,
    #[serde(rename = "hasTorrent")]
    has_torrent: bool,
    #[serde(rename = "canRevive")]
    can_revive: bool,
}

#[derive(Debug, Serialize)]
struct VaultOut {
    total: i32,
    bytes: i64,
    returned: usize,
    entries: Vec<VaultEntryOut>,
    note: String,
}

// ---------------------------------------------------------------------------
// pt_content_matrix
// ---------------------------------------------------------------------------

pub(crate) async fn pt_content_matrix(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let Some(pt_svc) = &server.pt_svc else {
        return Err("保种台服务不可用".to_string());
    };
    let matrix = pt_svc.matrix().await.map_err(|e| e.to_string())?;
    let mut limit = arg_i64(&args, "limit");
    if limit <= 0 {
        limit = 20;
    }
    if limit > 100 {
        limit = 100;
    }
    let groups: Vec<&ContentGroup> = matrix.groups.iter().take(limit as usize).collect();
    let out: Vec<GroupOut> = groups
        .iter()
        .map(|g| {
            let copies: Vec<CopyOut> = g
                .copies
                .iter()
                .map(|c: &ContentCopy| CopyOut {
                    id: c.id,
                    site: c.site.clone(),
                    server_name: c.server_name.clone().unwrap_or_default(),
                    kind: c.kind.clone().unwrap_or_default(),
                    status: c.status.as_str(),
                    size_bytes: c.size,
                    uploaded: c.uploaded,
                })
                .collect();
            GroupOut {
                key: g.key.clone(),
                name: g.name.clone(),
                size_bytes: g.size,
                total_bytes: g.total_bytes,
                reclaimable_bytes: g.reclaimable_bytes,
                verdict: g.verdict.as_str(),
                sites: g.sites.clone(),
                multi_server: g.multi_server,
                same_downloader: g.same_downloader,
                copies,
            }
        })
        .collect();
    let envelope = MatrixOut {
        summary: matrix.summary,
        returned: out.len(),
        groups: out,
        note: "分组按名称近似匹配；同名不同版本（1080p 与 2160p）不会被合并，需人工确认".to_string(),
    };
    serde_json::to_value(&envelope).map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
struct CopyOut {
    id: i64,
    site: String,
    #[serde(rename = "serverName")]
    server_name: String,
    kind: String,
    status: &'static str,
    #[serde(rename = "sizeBytes")]
    size_bytes: i64,
    #[serde(rename = "uploadedBytes")]
    uploaded: i64,
}

#[derive(Debug, Serialize)]
struct GroupOut {
    key: String,
    name: String,
    #[serde(rename = "sizeBytes")]
    size_bytes: i64,
    #[serde(rename = "totalBytes")]
    total_bytes: i64,
    #[serde(rename = "reclaimableBytes")]
    reclaimable_bytes: i64,
    verdict: &'static str,
    sites: Vec<String>,
    #[serde(rename = "multiServer")]
    multi_server: bool,
    #[serde(rename = "sameDownloader")]
    same_downloader: bool,
    copies: Vec<CopyOut>,
}

#[derive(Debug, Serialize)]
struct MatrixOut {
    summary: MatrixSummary,
    returned: usize,
    groups: Vec<GroupOut>,
    note: String,
}

// ---------------------------------------------------------------------------
// pt_site_registry
// ---------------------------------------------------------------------------

pub(crate) async fn pt_site_registry(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let Some(pt_svc) = &server.pt_svc else {
        return Err("保种台服务不可用".to_string());
    };
    let reg = pt_svc.site_registry().await.map_err(|e| e.to_string())?;
    let pending = arg_bool(&args, "pending");
    let rows: Vec<SiteRegistryRowOut> = reg
        .sites
        .iter()
        .filter(|r| !pending || !r.has_rule)
        .map(|r| {
            let trackers: Vec<TrackerOut> = r
                .trackers
                .iter()
                .map(|tr| TrackerOut {
                    host: tr.host.clone(),
                    count: tr.count,
                    source: tr.source.clone(),
                })
                .collect();
            SiteRegistryRowOut {
                site: r.site.clone(),
                has_rule: r.has_rule,
                r#match: r.r#match.clone(),
                torrent_count: r.count,
                size_bytes: r.size,
                trackers,
            }
        })
        .collect();
    let envelope = SiteRegistryOut {
        returned: rows.len(),
        sites: rows,
        unassigned: reg.unassigned,
        generated_at: reg.generated_at,
        note: reg.note,
    };
    serde_json::to_value(&envelope).map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
struct TrackerOut {
    host: String,
    count: i32,
    source: String,
}

#[derive(Debug, Serialize)]
struct SiteRegistryRowOut {
    site: String,
    #[serde(rename = "hasRule")]
    has_rule: bool,
    #[serde(rename = "match")]
    r#match: String,
    #[serde(rename = "torrentCount")]
    torrent_count: i32,
    #[serde(rename = "sizeBytes")]
    size_bytes: i64,
    trackers: Vec<TrackerOut>,
}

#[derive(Debug, Serialize)]
struct SiteRegistryOut {
    returned: usize,
    sites: Vec<SiteRegistryRowOut>,
    unassigned: Vec<SiteTracker>,
    #[serde(rename = "generatedAt")]
    generated_at: i64,
    note: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pt::types::TorrentRef;
    use serde_json::json;

    #[test]
    fn ledger_row_omits_empty_optional_fields() {
        let r = TorrentRef {
            hash: "h".into(),
            name: "n".into(),
            site: "s".into(),
            size: 100,
            ratio: 1.0,
            seed_days: 2.0,
            efficiency: 0.3,
            score: 80,
            idle_days: 3,
            uploaded_30: 5,
            window_days: 7,
            hr_risk: false,
            uploaded_today: 1,
            invalid_seed: false,
            has_contract: false,
            contract_breach: false,
            ..Default::default()
        };
        let v = serde_json::to_value(pt_row(&r)).unwrap();
        for k in ["invalidReason", "contractUntil", "contractDaysLeft", "labels"] {
            assert!(v.get(k).is_none(), "{k} 应按旧口径省略");
        }
        assert_eq!(v["serverName"], json!(""));
        assert_eq!(v["status"], json!("other"));

        let full = TorrentRef {
            invalid_reason: "deleted".into(),
            contract_until: 1234567,
            contract_days_left: 5,
            labels: vec!["a".into()],
            ..r
        };
        let fv = serde_json::to_value(pt_row(&full)).unwrap();
        assert_eq!(fv["invalidReason"], json!("deleted"));
        assert_eq!(fv["contractUntil"], 1234567);
        assert_eq!(fv["contractDaysLeft"], 5);
        assert_eq!(fv["labels"], json!(["a"]));
    }
}
