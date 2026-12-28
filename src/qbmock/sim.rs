//! Step 周期推进模拟：速率抖动、进度增长、下载完成转做种、
//! 磁力元数据到达、校验进度推进、停滞/排队偶尔复活。对齐 Go 原版 `sim.go`。

use super::seed::{ETA_UNKNOWN, gen_peers, is_live_download, set_swarm};
use super::types::Torrent;
use super::util::*;
use super::Inner;
use serde_json::{Map, Value};

/// 磁力取元数据等待秒数。
const MAGNET_META_WAIT: i64 = 5;
/// 本地校验耗时秒数。
const CHECK_SECONDS: i64 = 12;

/// 推进一次模拟，由 ticker 周期调用。
/// 单元测试直接 `new` 出的实例不调用它，因此结果保持确定。
pub(crate) fn step(inner: &mut Inner, dt: chrono::Duration) {
    let sec = dt.num_seconds().max(1) as i64;
    let now = now_unix();
    let mut down_bytes: i64 = 0;
    let mut up_bytes: i64 = 0;

    let hashes: Vec<String> = inner.torrents.keys().cloned().collect();
    for hash in hashes {
        let state = inner
            .torrents
            .get(&hash)
            .map(|t| t.state.clone());
        let Some(state) = state else {
            continue;
        };
        match state.as_str() {
            "metaDL" => {
                let meta_age = {
                    let Some(t) = inner.torrents.get_mut(&hash) else {
                        continue;
                    };
                    t.meta_age += sec;
                    t.meta_age
                };
                if meta_age >= MAGNET_META_WAIT {
                    super::seed::build_magnet_metadata(inner, &hash);
                }
            }
            "checkingDL" | "checkingUP" => {
                let Some(t) = inner.torrents.get_mut(&hash) else {
                    continue;
                };
                step_check(&mut inner.rng, t, sec, now);
            }
            s if is_live_download(s) => {
                let Some(t) = inner.torrents.get_mut(&hash) else {
                    continue;
                };
                down_bytes += step_download(&mut inner.rng, &inner.prefs, t, sec, now);
            }
            "uploading" | "forcedUP" => {
                let Some(t) = inner.torrents.get_mut(&hash) else {
                    continue;
                };
                up_bytes += step_upload(&mut inner.rng, &inner.prefs, t, sec, now);
            }
            "stalledDL" | "queuedDL" | "stalledUP" | "queuedUP" => {
                let Some(t) = inner.torrents.get_mut(&hash) else {
                    continue;
                };
                step_idle_swarm(&mut inner.rng, t, sec, now);
            }
            _ => {
                let Some(t) = inner.torrents.get_mut(&hash) else {
                    continue;
                };
                // 停止 / 报错：qBittorrent 仍是 0 速率，ETA 未知。
                t.dl_speed = 0;
                t.ul_speed = 0;
                t.eta = ETA_UNKNOWN;
            }
        }
    }

    inner.session_dl += down_bytes;
    inner.session_ul += up_bytes;
    inner.alltime_dl += down_bytes;
    inner.alltime_ul += up_bytes;
    inner.total_session_time += sec;
}

/// 下载中：抖动速率、推进进度、完成后转做种。
fn step_download(
    rng: &mut Rng,
    prefs: &Map<String, Value>,
    t: &mut Torrent,
    sec: i64,
    now: i64,
) -> i64 {
    let rate = clamp_down(rng, prefs, t);
    t.dl_speed = rate;
    t.ul_speed = clamp_up(prefs, t, jitter(rng, t.base_up / 4));
    let added = rate * sec;
    if t.size > 0 {
        t.downloaded += added;
        if t.downloaded > t.size {
            t.downloaded = t.size;
        }
        t.progress = clamp01(t.downloaded as f64 / t.size as f64);
    }
    t.downloaded_session += added;
    t.time_active += sec;
    t.last_activity = now;
    refresh_pieces(t);
    let left = t.size - t.downloaded;
    if rate > 0 && left > 0 {
        t.eta = left / rate;
    } else {
        t.eta = ETA_UNKNOWN;
    }
    if t.availability >= 0.0 && t.availability < 1.0 {
        t.availability = clamp_float(t.availability + 0.02, 0.0, 1.0);
    }
    churn_swarm(rng, t, true);
    if t.progress >= 1.0 {
        complete_torrent(rng, prefs, t, now);
    }
    added
}

/// 做种中：只有上传速率，分享率与做种时长随之增长。
fn step_upload(
    rng: &mut Rng,
    prefs: &Map<String, Value>,
    t: &mut Torrent,
    sec: i64,
    now: i64,
) -> i64 {
    let rate = clamp_up(prefs, t, jitter(rng, t.base_up));
    t.ul_speed = rate;
    t.dl_speed = 0;
    t.uploaded += rate * sec;
    t.uploaded_session += rate * sec;
    t.seeding_time += sec;
    t.time_active += sec;
    t.last_activity = now;
    t.eta = ETA_UNKNOWN;
    if t.size > 0 {
        t.ratio = t.uploaded as f64 / t.size as f64;
    }
    churn_swarm(rng, t, false);
    rate * sec
}

/// 下载完成：转做种态并补齐完成时间（面板按此判定 IsFinished）。
fn complete_torrent(
    rng: &mut Rng,
    prefs: &Map<String, Value>,
    t: &mut Torrent,
    now: i64,
) {
    t.progress = 1.0;
    t.downloaded = t.size;
    t.completion_on = now;
    t.state = "uploading".to_string();
    t.force_start = false;
    t.dl_speed = 0;
    t.ul_speed = clamp_up(prefs, t, jitter(rng, t.base_up));
    t.eta = ETA_UNKNOWN;
    refresh_pieces(t);
}

/// 校验中：真实 qBittorrent 把 progress 报成校验进度，
/// 校验结束后还原为真实完成度。
fn step_check(rng: &mut Rng, t: &mut Torrent, sec: i64, now: i64) {
    let _ = rng;
    t.check_progress += sec as f64 / CHECK_SECONDS as f64;
    t.progress = clamp01(t.check_progress);
    t.last_activity = now;
    t.time_active += sec;
    if t.check_progress < 1.0 {
        return;
    }
    t.check_progress = 0.0;
    t.progress = clamp01(t.true_progress);
    if t.progress >= 1.0 {
        t.state = "uploading".to_string();
    } else {
        t.state = "downloading".to_string();
    }
    refresh_pieces(t);
}

/// 停滞 / 排队：速率保持 0，偶尔有可用槽位或对端出现后恢复活动。
fn step_idle_swarm(rng: &mut Rng, t: &mut Torrent, _sec: i64, now: i64) {
    t.dl_speed = 0;
    t.ul_speed = 0;
    t.eta = ETA_UNKNOWN;
    if rng.f66() > 0.08 {
        return;
    }
    match t.state.as_str() {
        "stalledDL" | "queuedDL" => {
            t.state = "downloading".to_string();
            set_swarm(rng, t, 2, 8, 1, 6);
            t.peers = gen_peers(rng, t, now);
        }
        "stalledUP" | "queuedUP" => {
            t.state = "uploading".to_string();
            set_swarm(rng, t, 0, 0, 2, 8);
            t.peers = gen_peers(rng, t, now);
        }
        _ => {}
    }
}

/// 活动种子的对端数量小幅波动，让 Peers 页与连接数列不至于静止。
fn churn_swarm(rng: &mut Rng, t: &mut Torrent, downloading: bool) {
    if rng.f66() > 0.3 {
        return;
    }
    if downloading {
        set_swarm(rng, t, 1, 10, 0, 8);
    } else {
        set_swarm(rng, t, 0, 0, 1, 10);
    }
    if t.size > 0 {
        t.peers = gen_peers(rng, t, now_unix());
    }
}

/// 单种限速优先，其次全局限速（qBittorrent：0 表示不限制）。
fn clamp_down(rng: &mut Rng, prefs: &Map<String, Value>, t: &Torrent) -> i64 {
    clamp_rate(prefs, t.dl_limit, "dl_limit", jitter(rng, t.base_down))
}

fn clamp_up(prefs: &Map<String, Value>, t: &Torrent, v: i64) -> i64 {
    clamp_rate(prefs, t.ul_limit, "up_limit", v)
}

fn clamp_rate(prefs: &Map<String, Value>, limit: i64, global_key: &str, v: i64) -> i64 {
    let mut v = v;
    if limit > 0 && v > limit {
        v = limit;
    }
    let g = pref_int64(prefs, global_key);
    if g > 0 && v > g {
        v = g;
    }
    v
}

/// 全局速率（transfer/info 与 maindata 的 dl/up_info_speed）。
pub(crate) fn rate_sum_locked(inner: &Inner, down: bool) -> i64 {
    inner
        .torrents
        .values()
        .map(|t| if down { t.dl_speed } else { t.ul_speed })
        .sum()
}

/// 按当前进度重算块状态与各文件进度（不改名称、尺寸）。
pub(crate) fn refresh_pieces(t: &mut Torrent) {
    if t.pieces.is_empty() {
        return;
    }
    let mut done = (t.pieces.len() as f64 * clamp01(t.progress)) as usize;
    if done > t.pieces.len() {
        done = t.pieces.len();
    }
    for i in 0..t.pieces.len() {
        t.pieces[i] = if i < done {
            2
        } else if i == done && is_live_download(&t.state) {
            1
        } else {
            0
        };
    }
    t.piece_done = done as i32;
    for f in &mut t.files {
        let span = f.piece_end - f.piece_start + 1;
        if span <= 0 {
            f.progress = clamp01(t.progress);
            continue;
        }
        f.progress = clamp01((done as i64 - f.piece_start) as f64 / span as f64);
    }
}
