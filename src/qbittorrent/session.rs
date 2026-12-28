//! 会话配置与统计：偏好 / 传输信息读写、累计流量缓存、空间查询、系统命令。

use std::time::{Duration, Instant};

use anyhow::anyhow;
use serde_json::{Map, Value};

use super::qbprefs::{apply_qb_preferences, read_qb_preferences, PrefFlavor};
use super::types::{AppPreferences, MainData, TorrentInfo, TransferInfo};
use super::Client;
use crate::driver::ErrUnsupported;
use crate::models::{self, SessionStats, SessionStatsDetails};

// ---------------------------------------------------------------------------
// 连通性
// ---------------------------------------------------------------------------

/// 探测远端是否在线；成功后清空端点缺失记忆。
pub(crate) async fn ping(client: &Client) -> anyhow::Result<String> {
    let raw = client.get_text("app/version").await?;
    let version = raw.trim().trim_start_matches('v').to_string();
    if version.is_empty() {
        return Err(anyhow!("qBittorrent 未返回版本信息"));
    }
    client.note_server_major(&version);
    client.clear_missing();
    Ok(version)
}

// ---------------------------------------------------------------------------
// 会话读取
// ---------------------------------------------------------------------------

/// 获取会话配置（偏好 + 传输信息）。
pub(crate) async fn get_session(client: &Client) -> anyhow::Result<models::Session> {
    // 原始偏好表既供通用字段映射，又按自述清单原样交给设置面板。
    let raw_prefs: Map<String, Value> = client.get_json("app/preferences", &[]).await?;
    let prefs: AppPreferences =
        serde_json::from_value(Value::Object(raw_prefs.clone()))
            .map_err(|e| anyhow!("解析偏好失败: {e}"))?;
    let info: TransferInfo = client.get_json("transfer/info", &[]).await?;

    let version = client
        .get_text("app/version")
        .await
        .unwrap_or_default()
        .trim()
        .trim_start_matches('v')
        .to_string();
    if !version.is_empty() {
        client.note_server_major(&version);
    }

    let flavor = client.pref_flavor().await;
    let start_paused = if flavor == PrefFlavor::V4 {
        prefs.start_paused_enabled
    } else {
        prefs.add_stopped_enabled
    };

    let mut sess = models::Session {
        version,
        download_dir: prefs.save_path,
        incomplete_dir: prefs.temp_path,
        incomplete_dir_enabled: prefs.temp_path_enabled,
        speed_limit_down: prefs.dl_limit / 1024,
        speed_limit_down_on: prefs.dl_limit > 0,
        speed_limit_up: prefs.up_limit / 1024,
        speed_limit_up_on: prefs.up_limit > 0,
        alt_speed_down: prefs.alt_dl_limit / 1024,
        alt_speed_up: prefs.alt_up_limit / 1024,
        // qBittorrent 没有「备用限速开关」的读取端点，用调度开关近似。
        alt_speed_enabled: false,
        alt_speed_time_enabled: prefs.scheduler_enabled,
        alt_speed_time_begin: prefs.schedule_from_hour * 60 + prefs.schedule_from_min,
        alt_speed_time_end: prefs.schedule_to_hour * 60 + prefs.schedule_to_min,
        alt_speed_time_day: prefs.scheduler_days,
        peer_port: prefs.listen_port,
        peer_port_random_on_start: prefs.random_port,
        pex_enabled: prefs.pex,
        dht_enabled: prefs.dht,
        lpd_enabled: prefs.lsd,
        utp_enabled: true, // qBittorrent 默认启用 uTP，偏好里无独立开关
        encryption: map_encryption(prefs.encryption),
        seed_ratio_limit: prefs.max_ratio,
        start_added: !start_paused,
        download_queue_size: prefs.max_active_downloads,
        download_queue_enabled: prefs.queueing_enabled,
        seed_queue_size: prefs.max_active_uploads,
        seed_queue_enabled: prefs.queueing_enabled,
        port_forwarding_enabled: prefs.upnp,
        cache_size_mb: prefs.disk_cache,
        idle_seeding_limit_enabled: prefs.max_inactive_seeding_time_enabled,
        idle_seeding_limit: prefs.max_inactive_seeding_time,
        default_trackers: split_trackers(&prefs.add_trackers),
        ..Default::default()
    };

    let qb = read_qb_preferences(&raw_prefs, flavor);
    sess.prefs = Some(qb.clone());
    sess.qb = Some(qb);

    // 传输限速：优先用 transfer/info 的实时值（备用限速生效时它会变）。
    if info.dl_rate_limit > 0 {
        sess.speed_limit_down = info.dl_rate_limit / 1024;
        sess.speed_limit_down_on = true;
    }
    if info.up_rate_limit > 0 {
        sess.speed_limit_up = info.up_rate_limit / 1024;
        sess.speed_limit_up_on = true;
    }
    Ok(sess)
}

// ---------------------------------------------------------------------------
// 会话写入
// ---------------------------------------------------------------------------

/// 更新会话配置（只下发本次提交的字段，其余偏好不动）。
pub(crate) async fn set_session(
    client: &Client,
    patch: crate::driver::SessionPatch,
) -> anyhow::Result<()> {
    let mut prefs: Map<String, Value> = Map::new();
    let flavor = if patch.start_added.is_some() || patch.qb.as_ref().is_some_and(|q| !q.is_empty()) {
        client.pref_flavor().await
    } else {
        PrefFlavor::V5Legacy
    };

    let mut put = |k: &str, v: Value| {
        prefs.insert(k.to_string(), v);
    };

    if let Some(v) = &patch.download_dir {
        put("save_path", Value::String(v.clone()));
    }
    if let Some(v) = &patch.incomplete_dir {
        put("temp_path", Value::String(v.clone()));
    }
    if let Some(v) = patch.incomplete_dir_enabled {
        put("temp_path_enabled", Value::Bool(v));
    }
    if let Some(v) = patch.speed_limit_down {
        put("dl_limit", Value::from(v * 1024));
    }
    if let Some(v) = patch.speed_limit_up {
        put("up_limit", Value::from(v * 1024));
    }
    if let Some(v) = patch.alt_speed_down {
        put("alt_dl_limit", Value::from(v * 1024));
    }
    if let Some(v) = patch.alt_speed_up {
        put("alt_up_limit", Value::from(v * 1024));
    }
    if let Some(v) = patch.alt_speed_time_enabled {
        put("scheduler_enabled", Value::Bool(v));
    }
    if let Some(v) = patch.alt_speed_time_begin {
        put("schedule_from_hour", Value::from(v / 60));
        put("schedule_from_min", Value::from(v % 60));
    }
    if let Some(v) = patch.alt_speed_time_end {
        put("schedule_to_hour", Value::from(v / 60));
        put("schedule_to_min", Value::from(v % 60));
    }
    if let Some(v) = patch.alt_speed_time_day {
        put("scheduler_days", Value::from(v));
    }
    if let Some(v) = patch.dht_enabled {
        put("dht", Value::Bool(v));
    }
    if let Some(v) = patch.pex_enabled {
        put("pex", Value::Bool(v));
    }
    if let Some(v) = patch.lpd_enabled {
        put("lsd", Value::Bool(v));
    }
    if let Some(v) = &patch.encryption {
        put("encryption", Value::from(unmap_encryption(v)));
    }
    if let Some(v) = patch.peer_port {
        put("listen_port", Value::from(v));
    }
    if let Some(v) = patch.peer_port_random_on_start {
        put("random_port", Value::Bool(v));
    }
    if let Some(v) = patch.port_forwarding_enabled {
        put("upnp", Value::Bool(v));
    }
    if let Some(v) = patch.cache_size_mb {
        put("disk_cache", Value::from(v));
    }
    if let Some(v) = patch.download_queue_size {
        put("max_active_downloads", Value::from(v));
    }
    if let Some(v) = patch.seed_queue_size {
        put("max_active_uploads", Value::from(v));
    }
    // qBittorrent 只有一个队列总开关，下载/做种两路共用。
    if patch.download_queue_enabled.is_some() || patch.seed_queue_enabled.is_some() {
        let enabled = patch.download_queue_enabled.unwrap_or(false)
            || patch.seed_queue_enabled.unwrap_or(false);
        put("queueing_enabled", Value::Bool(enabled));
    }
    if let Some(v) = patch.seed_ratio_limit {
        put("max_ratio", Value::from(v));
        put("max_ratio_enabled", Value::Bool(true));
    }
    if let Some(v) = patch.seed_ratio_limited {
        put("max_ratio_enabled", Value::Bool(v));
    }
    if let Some(v) = patch.idle_seeding_limit {
        put("max_inactive_seeding_time", Value::from(v));
    }
    if let Some(v) = patch.idle_seeding_limit_enabled {
        put("max_inactive_seeding_time_enabled", Value::Bool(v));
    }
    if let Some(v) = patch.start_added {
        let key = if flavor == PrefFlavor::V4 {
            "start_paused_enabled"
        } else {
            "add_stopped_enabled"
        };
        put(key, Value::Bool(!v));
    }
    if !patch.default_trackers.is_empty() {
        put("add_trackers", Value::String(patch.default_trackers.join("\n")));
        put("add_trackers_enabled", Value::Bool(true));
    }

    // QB 通道：设置面板直投的原生偏好键，逐个按键值校验后并入。
    if let Some(qb) = &patch.qb {
        let qb_prefs = apply_qb_preferences(qb, flavor)?;
        for (k, v) in qb_prefs {
            prefs.insert(k, v);
        }
    }

    if prefs.is_empty() {
        return Ok(());
    }
    let raw = serde_json::to_string(&prefs)?;
    client
        .post_form("app/setPreferences", &[("json".to_string(), raw)])
        .await
}

// ---------------------------------------------------------------------------
// 统计 / 空间 / 其它能力
// ---------------------------------------------------------------------------

/// 会话统计：当前速率与会话量取 /transfer/info，累计量从 /sync/maindata 取并缓存 5 分钟。
pub(crate) async fn get_session_stats(client: &Client) -> anyhow::Result<models::SessionStats> {
    let info: TransferInfo = client.get_json("transfer/info", &[]).await?;
    let list: Vec<TorrentInfo> = client.get_json("torrents/info", &[]).await?;

    let mut active: i64 = 0;
    let mut paused: i64 = 0;
    for t in &list {
        if is_stopped_state(&t.state) {
            paused += 1;
            continue;
        }
        if t.progress < 1.0 || t.state.starts_with("download") || t.state == "metaDL" {
            active += 1;
        }
    }

    let (alltime_dl, alltime_ul) = alltime(client).await;
    Ok(SessionStats {
        active_torrent_count: active,
        paused_torrent_count: paused,
        torrent_count: i64::try_from(list.len()).unwrap_or(0),
        download_speed: info.dl_info_speed,
        upload_speed: info.up_info_speed,
        cumulative: SessionStatsDetails {
            downloaded_bytes: alltime_dl,
            uploaded_bytes: alltime_ul,
            files_added: 0,
            seconds_active: 0,
            session_count: 0,
        },
        current: SessionStatsDetails {
            downloaded_bytes: info.dl_info_data,
            uploaded_bytes: info.up_info_data,
            files_added: 0,
            seconds_active: 0,
            session_count: 0,
        },
    })
}

/// 累计上传/下载量（带 5 分钟缓存）。
async fn alltime(client: &Client) -> (i64, i64) {
    {
        let cache = client.alltime_mu.read();
        if let Some(at) = cache.at {
            if at.elapsed() < Duration::from_secs(5 * 60) {
                return (cache.dl, cache.ul);
            }
        }
    }
    let md: MainData = client
        .get_json("sync/maindata", &[("rid".to_string(), "0".to_string())])
        .await
        .unwrap_or_default();
    let dl = int64_from(md.server_state.get("alltime_dl"));
    let ul = int64_from(md.server_state.get("alltime_ul"));
    let mut cache = client.alltime_mu.write();
    cache.at = Some(Instant::now());
    cache.dl = dl;
    cache.ul = ul;
    (dl, ul)
}

/// 查询目录剩余空间（qBittorrent 只在 maindata 里给出全局值，无法按任意路径查询）。
pub(crate) async fn get_free_space(client: &Client, _path: &str) -> anyhow::Result<(i64, i64)> {
    let md: MainData = client
        .get_json("sync/maindata", &[("rid".to_string(), "0".to_string())])
        .await?;
    let free = int64_from(md.server_state.get("free_space_on_disk"));
    if free <= 0 {
        anyhow::bail!("qBittorrent 未提供剩余空间信息");
    }
    // 总容量 Web API 不提供，返回 0 表示未知。
    Ok((free, 0))
}

/// qBittorrent 无端口检测接口，用连接状态近似：connected = 监听端口外网可达。
pub(crate) async fn test_port(client: &Client) -> anyhow::Result<bool> {
    let info: TransferInfo = client.get_json("transfer/info", &[]).await?;
    Ok(info.connection_status == "connected")
}

/// qBittorrent 无黑名单更新接口（IP 过滤依赖外部文件）。
pub(crate) async fn update_blocklist(_client: &Client) -> anyhow::Result<i64> {
    Err(ErrUnsupported.into())
}

/// qBittorrent 无带宽组。
pub(crate) async fn get_session_groups(
    _client: &Client,
) -> anyhow::Result<Vec<models::BandwidthGroup>> {
    Err(ErrUnsupported.into())
}

/// qBittorrent 无带宽组。
pub(crate) async fn set_session_group(
    _client: &Client,
    _name: &str,
    _fields: Map<String, Value>,
) -> anyhow::Result<()> {
    Err(ErrUnsupported.into())
}

/// 关闭 qBittorrent（reboot 无对应能力）。
pub(crate) async fn system_command(client: &Client, action: &str) -> anyhow::Result<()> {
    match action {
        "shutdown" => client.post_form("app/shutdown", &[]).await,
        "reboot" => anyhow::bail!("qBittorrent 不支持重启，仅支持关闭"),
        other => anyhow::bail!("不支持的系统命令: {other}"),
    }
}

// ---------------------------------------------------------------------------
// 工具
// ---------------------------------------------------------------------------

/// qBittorrent 加密策略（0 允许 / 1 强制 / 2 禁用）→ Transmission 语义。
/// qB 的「禁用加密(2)」与 tolerated（允许加密+明文）语义不同，没有对应档位：
/// 不归入 tolerated，而是取最接近的「允许加密」档 preferred，并在此标注差异。
fn map_encryption(v: i64) -> String {
    match v {
        1 => "required".to_string(),
        _ => "preferred".to_string(),
    }
}

/// Transmission 语义 → qBittorrent 数值。
/// tolerated 意为允许加密与明文，对应 qB 的 0（Prefer/允许加密）；
/// 2（禁用加密）与任何 Transmission 语义都不等价，写侧不产出 2。
fn unmap_encryption(v: &str) -> i64 {
    match v.to_lowercase().trim() {
        "required" => 1,
        _ => 0,
    }
}

fn split_trackers(raw: &str) -> Vec<String> {
    raw.split('\n')
        .map(|l| l.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

fn is_stopped_state(state: &str) -> bool {
    matches!(
        state,
        "pausedDL" | "pausedUP" | "stoppedDL" | "stoppedUP" | "error" | "missingFiles"
    )
}

fn int64_from(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::{map_encryption, unmap_encryption};

    #[test]
    fn encryption_mapping_roundtrip() {
        let read: [(i64, &str); 3] = [
            (0, "preferred"), // 允许加密 ≈ preferred
            (1, "required"),
            (2, "preferred"), // 禁用加密不归入 tolerated，退化为最接近的允许档
        ];
        for (qb, want) in read {
            assert_eq!(map_encryption(qb), want, "mapEncryption({qb})");
        }
        assert_ne!(map_encryption(2), "tolerated");

        let write: [(&str, i64); 4] = [("required", 1), ("tolerated", 0), ("preferred", 0), ("", 0)];
        for (tr, want) in write {
            assert_eq!(unmap_encryption(tr), want, "unmapEncryption({tr})");
        }
        // 写侧任何语义都不得产出 2（禁用加密）
        for tr in ["required", "preferred", "tolerated", ""] {
            assert_ne!(unmap_encryption(tr), 2, "unmapEncryption({tr})");
        }

        // 读回一致：写出去的值再读回来必须仍是同一 Transmission 语义档位
        for tr in ["required", "preferred", "tolerated"] {
            let back = map_encryption(unmap_encryption(tr));
            if tr == "tolerated" {
                // tolerated 无 qB 对应档，写 0 后读回为 preferred（已知差异）
                assert_eq!(back, "preferred");
            } else {
                assert_eq!(back, tr);
            }
        }
    }
}
