//! 只读诊断类工具（迁移自 Go `internal/mcpserver/diagnostics.go`）。
//!
//! AI 客户端能读种子、能改设置，但读不到「为什么读不到」——下载器连不上、某台
//! 聚合服务器挂了、站点规则没配、数据源同步失败、磁盘要满了。这两个工具把这些
//! 元问题聚合出来；全部只读、不泄露凭据。

use std::sync::atomic::Ordering;
use std::sync::Arc;

use chrono::Utc;
use serde::Serialize;
use serde_json::Value;

use crate::models;

use super::Server;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TrackerHealthOut {
    host: String,
    label: String,
    torrents: i32,
    announced: i32,
    failing: i32,
    rejected: i32,
    torrent_level: i32,
    state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    since: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<String>,
}

/// 按 host 聚合宣告健康度（纯函数，便于单测）。
///
/// 聚合口径与后台告警通知共用 `models::tracker_health::aggregate_tracker_health`，
/// 避免两处口径漂移；这里只做 MCP 输出形态映射（含 failing 合并种子级失败）。
fn aggregate_tracker_health(
    torrents: &[crate::models::Torrent],
    now: i64,
) -> Vec<TrackerHealthOut> {
    let src = crate::models::tracker_health::aggregate_tracker_health(torrents, now);
    src.into_iter()
        .map(|h| {
            let since = if h.since <= 0 || h.since > now {
                None
            } else {
                Some(h.since)
            };
            let result = if h.result.is_empty() {
                None
            } else {
                Some(clip_text(&h.result, 120))
            };
            TrackerHealthOut {
                label: h.host.clone(),
                host: h.host,
                torrents: h.torrents as i32,
                announced: h.announced as i32,
                // MCP 口径：failing 合并 tracker 级与种子级失败；种子级另单列 torrentLevel。
                failing: (h.failing + h.torrent_level) as i32,
                rejected: h.rejected as i32,
                torrent_level: h.torrent_level as i32,
                state: h.state,
                since,
                result,
            }
        })
        .collect()
}

fn clip_text(s: &str, n: usize) -> String {
    let s = s.trim();
    let r: Vec<char> = s.chars().collect();
    if r.len() <= n {
        s.to_string()
    } else {
        format!("{}…", r[..n].iter().collect::<String>())
    }
}

// ---------------------------------------------------------------------------
// 诊断汇总
// ---------------------------------------------------------------------------

pub(crate) async fn get_tracker_health(server: Arc<Server>, _args: Value) -> Result<Value, String> {
    let torrents = server
        .manager
        .get_torrents()
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    let out = aggregate_tracker_health(torrents.as_slice(), Utc::now().timestamp());

    let problems: Vec<TrackerHealthOut> = out
        .iter()
        .filter(|h| h.state == "down" || h.state == "rejected")
        .cloned()
        .collect();
    let message = if problems.is_empty() {
        Some("没有整站不可达或被拒的 tracker".to_string())
    } else {
        None
    };
    let total = out.len();
    let payload = TrackerHealthPayload {
        hosts: out,
        problems,
        total,
        note: "口径：只统计「真在用」的 tracker（同种里从未宣告过的备用域不算，暂停/停止的种子不计入）；持续失败 ≥10 分钟才算 down；rejected=站点拒绝本客户端（白名单/封禁/UA），torrentLevel=种子级失败（未注册，通常意味着站点已删种）。本工具不持久化首次失败时间，since 基于最近一次宣告时间".to_string(),
        message,
    };
    serde_json::to_value(&payload).map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
struct TrackerHealthPayload {
    hosts: Vec<TrackerHealthOut>,
    problems: Vec<TrackerHealthOut>,
    total: usize,
    note: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

pub(crate) async fn get_diagnostics(server: Arc<Server>, _args: Value) -> Result<Value, String> {
    let Some(store) = &server.store else {
        return Err("状态存储不可用".to_string());
    };
    let st = store.get();
    let mut warnings: Vec<String> = Vec::new();

    let uptime = go_duration_string(server.started_at.elapsed().as_secs());
    let platform_id = server.plat_id.clone().unwrap_or_default();

    // 下载器：连接状态 + 版本 + 会话
    let downloader: DownloaderOut = match server.manager.get_session().await {
        Err(sess_err) => {
            let msg = super::errors::sanitize_manager_err(&sess_err);
            warnings.push(format!("读取下载器会话失败，面板大概率显示为未连接：{msg}"));
            DownloaderOut {
                connected: false,
                error: Some(msg),
                version: None,
                rpc_version: None,
                r#type: None,
                download_dir: None,
                speed_limit: None,
                torrents: None,
                active: None,
                paused: None,
                cumulative: None,
                free_space: None,
            }
        }
        Ok(sess) => {
            let mut dl = DownloaderOut {
                connected: true,
                error: None,
                version: Some(sess.version.clone()),
                rpc_version: Some(sess.rpc_version),
                r#type: Some(sess.r#type.clone()),
                download_dir: Some(sess.download_dir.clone()),
                speed_limit: Some(SpeedLimitOut {
                    download_on: sess.speed_limit_down_on,
                    download: sess.speed_limit_down,
                    upload_on: sess.speed_limit_up_on,
                    upload: sess.speed_limit_up,
                }),
                torrents: None,
                active: None,
                paused: None,
                cumulative: None,
                free_space: None,
            };
            if let Ok(stats) = server.manager.get_session_stats().await {
                dl.torrents = Some(stats.torrent_count);
                dl.active = Some(stats.active_torrent_count);
                dl.paused = Some(stats.paused_torrent_count);
                dl.cumulative = Some(stats.cumulative);
            }
            if !sess.download_dir.is_empty() {
                if let Ok((free, total)) = server
                    .manager
                    .get_free_space(sess.download_dir.clone())
                    .await
                {
                    dl.free_space = Some(FreeSpaceOut {
                        path: sess.download_dir.clone(),
                        free,
                        total,
                    });
                    // 低于 10GB 才提示：这是「添加种子前该看一眼」的阈值，不是硬性规则。
                    if free > 0 && free < 10 << 30 {
                        warnings.push(format!(
                            "下载目录剩余空间偏低（{:.1} GB）：{}",
                            free as f64 / (1 << 30) as f64,
                            sess.download_dir
                        ));
                    }
                }
            }
            dl
        }
    };

    // 聚合视图：哪几台在、哪几台出错
    let aggregate_enabled = server.manager.aggregate_enabled();
    let indexes = server.manager.aggregate_indexes();
    let errs = server.manager.aggregate_errors();
    let errors: Option<Vec<AggErrorOut>> = if errs.is_empty() {
        None
    } else {
        let mut flat: Vec<AggErrorOut> = errs
            .iter()
            .map(|(i, msg)| AggErrorOut {
                index: *i,
                error: super::errors::sanitize_manager_msg(msg),
            })
            .collect();
        flat.sort_by_key(|e| e.index);
        warnings.push(format!(
            "聚合视图中有 {} 台服务器连接异常，其种子数据不完整",
            errs.len()
        ));
        Some(flat)
    };
    let aggregate = AggregateOut {
        enabled: aggregate_enabled,
        servers: if aggregate_enabled { Some(indexes.len()) } else { None },
        errors,
    };

    // 本地配置规模：直接回答「是不是根本没配站点规则」
    let config = ConfigOut {
        servers: st.servers.len(),
        active_server: st.active_server,
        site_profiles: st.site_profiles.len(),
        seed_policy_rules: st.seed_policy_rules.len(),
        speed_policy_rules: st.speed_policy_rules.len(),
        auto_move_rules: st.auto_move_rules.len(),
    };
    if st.site_profiles.is_empty() {
        warnings.push("尚未配置 PT 站点规则：释放日历、H&R 风险与做种策略都无法定期".to_string());
    }

    // 数据源（MoviePilot）状态：同步失败必须能被问出来
    let mp = &st.movie_pilot;
    let data_source = DataSourceOut {
        enabled: mp.enabled,
        base_url: mp.base_url.clone(),
        token_set: !mp.token.trim().is_empty(),
        last_sync_at: mp.last_sync_at,
        last_error: mp.last_error.clone(),
    };
    if mp.enabled && !mp.last_error.is_empty() {
        warnings.push(format!(
            "MoviePilot 数据源上次同步失败：{}",
            clip_text(&mp.last_error, 160)
        ));
    }
    if mp.enabled && mp.last_sync_at == 0 {
        warnings.push("MoviePilot 数据源已启用但从未成功同步：检查地址与接入令牌".to_string());
    }

    // 保种台可用性与规模
    let pt: PtOut = match &server.pt_svc {
        Some(pt_svc) => {
            let status = pt_svc.mp_source_status();
            PtOut {
                available: true,
                auto_snapshots: Some(status.snapshot_count),
                auto_snapshot_sites: Some(status.site_count),
            }
        }
        None => {
            warnings.push("PT 数据目录不可写，保种台相关工具未注册（台账/日历/档案库不可用）".to_string());
            PtOut {
                available: false,
                auto_snapshots: None,
                auto_snapshot_sites: None,
            }
        }
    };

    // MCP 的写权限姿态：AI 客户端据此判断自己能不能执行写操作
    let mcp = McpOut {
        allow_delete: server.allow_delete.load(Ordering::Relaxed),
        allow_dangerous: server.allow_dangerous.load(Ordering::Relaxed),
    };

    let status = if warnings.is_empty() { "ok" } else { "degraded" };
    let envelope = DiagnosticsOut {
        version: Server::version(),
        uptime,
        platform: platform_id,
        downloader_kind: server.manager.kind().as_str().to_string(),
        downloader,
        aggregate,
        config,
        data_source,
        pt,
        mcp,
        warnings,
        status: status.to_string(),
    };
    serde_json::to_value(&envelope).map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
struct SpeedLimitOut {
    #[serde(rename = "downloadOn")]
    download_on: bool,
    download: i64,
    #[serde(rename = "uploadOn")]
    upload_on: bool,
    upload: i64,
}

#[derive(Debug, Serialize)]
struct FreeSpaceOut {
    path: String,
    free: i64,
    total: i64,
}

#[derive(Debug, Serialize)]
struct DownloaderOut {
    connected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(rename = "rpcVersion", skip_serializing_if = "Option::is_none")]
    rpc_version: Option<i64>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    r#type: Option<String>,
    #[serde(rename = "downloadDir", skip_serializing_if = "Option::is_none")]
    download_dir: Option<String>,
    #[serde(rename = "speedLimit", skip_serializing_if = "Option::is_none")]
    speed_limit: Option<SpeedLimitOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    torrents: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    active: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paused: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cumulative: Option<models::SessionStatsDetails>,
    #[serde(rename = "freeSpace", skip_serializing_if = "Option::is_none")]
    free_space: Option<FreeSpaceOut>,
}

#[derive(Debug, Serialize)]
struct AggErrorOut {
    index: i32,
    error: String,
}

#[derive(Debug, Serialize)]
struct AggregateOut {
    enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    servers: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    errors: Option<Vec<AggErrorOut>>,
}

#[derive(Debug, Serialize)]
struct ConfigOut {
    servers: usize,
    #[serde(rename = "activeServer")]
    active_server: i32,
    #[serde(rename = "siteProfiles")]
    site_profiles: usize,
    #[serde(rename = "seedPolicyRules")]
    seed_policy_rules: usize,
    #[serde(rename = "speedPolicyRules")]
    speed_policy_rules: usize,
    #[serde(rename = "autoMoveRules")]
    auto_move_rules: usize,
}

#[derive(Debug, Serialize)]
struct DataSourceOut {
    enabled: bool,
    #[serde(rename = "baseUrl")]
    base_url: String,
    #[serde(rename = "tokenSet")]
    token_set: bool,
    #[serde(rename = "lastSyncAt")]
    last_sync_at: i64,
    #[serde(rename = "lastError")]
    last_error: String,
}

#[derive(Debug, Serialize)]
struct PtOut {
    available: bool,
    #[serde(rename = "autoSnapshots", skip_serializing_if = "Option::is_none")]
    auto_snapshots: Option<i32>,
    #[serde(rename = "autoSnapshotSites", skip_serializing_if = "Option::is_none")]
    auto_snapshot_sites: Option<i32>,
}

#[derive(Debug, Serialize)]
struct McpOut {
    #[serde(rename = "allowDelete")]
    allow_delete: bool,
    #[serde(rename = "allowDangerous")]
    allow_dangerous: bool,
}

#[derive(Debug, Serialize)]
struct DiagnosticsOut {
    version: String,
    uptime: String,
    platform: String,
    #[serde(rename = "downloaderKind")]
    downloader_kind: String,
    downloader: DownloaderOut,
    aggregate: AggregateOut,
    config: ConfigOut,
    #[serde(rename = "dataSource")]
    data_source: DataSourceOut,
    pt: PtOut,
    mcp: McpOut,
    warnings: Vec<String>,
    status: String,
}

/// 复刻 Go `time.Duration.String()`（整秒精度），例如 `61s`、`1m1s`、`1h2m3s`。
fn go_duration_string(total_secs: u64) -> String {
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    if h > 0 {
        format!("{h}h{m}m{s}s")
    } else if m > 0 {
        format!("{m}m{s}s")
    } else {
        format!("{s}s")
    }
}

#[cfg(test)]
mod tests {
    use super::aggregate_tracker_health;
    use super::clip_text;
    use super::go_duration_string;
    use crate::models::{Torrent, TrackerStat};
    use crate::models::tracker;

    #[test]
    fn go_duration_format() {
        assert_eq!(go_duration_string(0), "0s");
        assert_eq!(go_duration_string(61), "1m1s");
        assert_eq!(go_duration_string(3600), "1h0m0s");
        assert_eq!(go_duration_string(3723), "1h2m3s");
    }

    fn announced_stat(host: &str, result: &str, last_announce_time: i64) -> TrackerStat {
        TrackerStat {
            host: host.to_string(),
            announce: format!("https://{host}/announce"),
            announce_state: 1,
            last_announce_result: result.to_string(),
            last_announce_succeeded: false,
            last_announce_time,
            ..Default::default()
        }
    }

    fn stat(host: &str, announce: &str, state: i64, ok: bool, result: &str, at: i64) -> TrackerStat {
        TrackerStat {
            host: host.to_string(),
            announce: announce.to_string(),
            announce_state: state,
            last_announce_succeeded: ok,
            last_announce_result: result.to_string(),
            last_announce_time: at,
            ..Default::default()
        }
    }

    fn torrent(status: i64, activity: i64, stats: Vec<TrackerStat>) -> Torrent {
        Torrent {
            status,
            activity_date: activity,
            tracker_stats: Some(stats),
            ..Default::default()
        }
    }

    #[test]
    fn torrent_level_failure_does_not_refresh_since() {
        let now = 1_000_000;
        let old = now - 20 * 60; // 20 分钟前宣告过
        let t = torrent(
            6,
            now,
            vec![announced_stat("tracker.example.com", "unregistered torrent", old)],
        );
        let out = aggregate_tracker_health(&[t], now);
        assert_eq!(out.len(), 1);
        let h = &out[0];
        // 种子级未注册不计入整站故障基准时间：state 保持 issues，since 仍为 now。
        assert_eq!(h.state, "issues");
        assert_eq!(h.since, Some(now));
        assert_eq!(h.torrent_level, 1);
    }

    #[test]
    fn tracker_level_old_failure_is_down() {
        let now = 1_000_000;
        let old = now - 20 * 60; // 超过 10 分钟阈值
        let t = torrent(
            6,
            now,
            vec![announced_stat("tracker.example.com", "connection refused", old)],
        );
        let out = aggregate_tracker_health(&[t], now);
        assert_eq!(out.len(), 1);
        let h = &out[0];
        assert_eq!(h.state, "down");
        assert_eq!(h.since, Some(old));
        assert_eq!(h.failing, 1);
    }

    #[test]
    fn skips_paused_torrents() {
        let now = 1_700_000_000;
        let paused = torrent(
            0,
            now - 3600,
            vec![stat(
                "paused.example",
                "https://paused.example/announce",
                4,
                false,
                "Timeout",
                now - 3600,
            )],
        );
        // 暂停种子残留的 tracker 失败不产生健康度记录。
        assert_eq!(aggregate_tracker_health(&[paused.clone()], now).len(), 0);

        let running = torrent(
            6,
            now,
            vec![stat(
                "t.example",
                "https://t.example/announce",
                4,
                false,
                "Timeout",
                now - 3600,
            )],
        );
        let out = aggregate_tracker_health(&[paused, running], now);
        assert_eq!(out.len(), 1);
        let h = &out[0];
        assert_eq!(h.state, "down");
        assert_eq!(h.torrents, 1);
        assert_eq!(h.announced, 1);
        assert_eq!(h.failing, 1);
    }

    #[test]
    fn aggregate_states() {
        let now = 1_700_000_000;

        // 1) 宣告全失败且持续 20 分钟 → down
        let down = torrent(
            6,
            now,
            vec![stat("t1.example", "http://t1.example/announce", 3, false, "Timeout", now - 20 * 60)],
        );
        let got = aggregate_tracker_health(&[down], now);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].state, "down");
        assert_eq!(got[0].host, "t1.example");

        // 2) 刚失败 1 分钟 → issues（不到 10 分钟不升级）
        let recent = torrent(6, now, vec![stat("t2.example", "", 3, false, "Timeout", now - 60)]);
        assert_eq!(aggregate_tracker_health(&[recent], now)[0].state, "issues");

        // 3) 全部被拒 → rejected（优先于 down）
        let rejected = torrent(
            6,
            now,
            vec![stat("t3.example", "", 3, false, "banned client", now - 7200)],
        );
        assert_eq!(aggregate_tracker_health(&[rejected], now)[0].state, "rejected");

        // 4) 未注册只算 torrentLevel，不进 down
        let unreg = torrent(
            6,
            now,
            vec![stat("t4.example", "", 3, false, "Unregistered torrent", now - 7200)],
        );
        let got = aggregate_tracker_health(&[unreg], now);
        assert_eq!(got[0].state, "issues");
        assert_eq!(got[0].torrent_level, 1);

        // 5) 同 host 多颗种子聚合、按影响面降序；同种内重复 host 只算一次。
        let multi = vec![
            torrent(
                6,
                now,
                vec![
                    stat("busy", "", 3, false, "Timeout", now - 3600),
                    stat("busy", "", 3, true, "", now - 10),
                ],
            ),
            torrent(6, now, vec![stat("busy", "", 3, false, "Timeout", now - 3600)]),
            torrent(6, now, vec![stat("quiet", "", 3, true, "", now - 10)]),
        ];
        let got = aggregate_tracker_health(&multi, now);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].host, "busy");
        assert_eq!(got[0].torrents, 2);
        // 一颗成功一颗失败：failing(1) != announced(2) → 不判 down，只判 issues。
        assert_eq!(got[0].state, "issues");
    }

    #[test]
    fn backup_tracker_excluded_when_announced() {
        // 兄弟已宣告 → 从未宣告的备用域不参与判定。
        let t = torrent(
            6,
            1000,
            vec![
                stat("main", "", 3, true, "", 900),
                stat("backup", "", 0, false, "Timeout", 0),
            ],
        );
        let used_cow = tracker::used_tracker_stats(&t);
        let used: Vec<&str> = used_cow
            .iter()
            .map(|s| s.host.as_str())
            .collect();
        assert_eq!(used, vec!["main"]);
    }

    #[test]
    fn tracker_host_fallback() {
        assert_eq!(
            tracker::tracker_host(&stat("cdn.example.org", "http://other.example/a", 3, true, "", 100)),
            "cdn.example.org"
        );
        assert_eq!(
            tracker::tracker_host(&TrackerStat {
                announce: "udp://tracker.example.net:6969/announce".to_string(),
                ..Default::default()
            }),
            "tracker.example.net"
        );
        assert_eq!(tracker::tracker_host(&TrackerStat::default()), "");
    }

    #[test]
    fn clip_text_trims_and_truncates() {
        assert_eq!(clip_text("  hello  ", 10), "hello");
        assert_eq!(clip_text("一二三四五六", 3), "一二三…");
    }
}
