//! qbmock 内部数据模型。字段语义对齐 Go 原版 `internal/qbmock`。

use serde::Serialize;
use std::collections::HashMap;

/// 模拟的对端（字段名与 torrents/peers 的 wire 键一致）。
#[derive(Debug, Clone, Serialize)]
pub struct Peer {
    pub ip: String,
    pub port: i64,
    pub client: String,
    pub connection: String,
    pub country: String,
    #[serde(rename = "country_code")]
    pub country_code: String,
    pub flags: String,
    #[serde(rename = "flags_desc")]
    pub flags_desc: String,
    pub progress: f64,
    #[serde(rename = "dl_speed")]
    pub dl_speed: i64,
    #[serde(rename = "up_speed")]
    pub up_speed: i64,
    pub downloaded: i64,
    pub uploaded: i64,
    pub relevance: f64,
}

/// 模拟种子文件条目。
#[derive(Debug, Clone)]
pub struct FileEntry {
    pub index: i64,
    pub name: String,
    pub size: i64,
    pub progress: f64,
    pub priority: i64,
    pub piece_start: i64,
    pub piece_end: i64,
    pub availability: f64,
}

/// 模拟 tracker。
#[derive(Debug, Clone)]
pub struct Tracker {
    pub url: String,
    pub status: i64, // 2 正常 / 5 报错（WebAPI 2.13+）
    pub tier: i64,
    pub num_peers: i64,
    pub num_seeds: i64,
    pub num_leechers: i64,
    pub num_downloaded: i64,
    pub msg: String,
}

/// 模拟的种子。速率字段单位 bytes/s，时间字段为 unix 秒；
/// -1/-2 等哨兵值（限速、分享率上限）按官方约定。
#[derive(Debug, Clone)]
pub struct Torrent {
    pub hash: String,
    pub infohash_v1: String,
    pub name: String,
    pub state: String, // downloading / uploading / stalledDL / queuedDL / metaDL / error / stoppedUP ...
    pub size: i64,
    pub progress: f64,
    pub dl_speed: i64,
    pub ul_speed: i64,
    pub eta: i64, // 秒；qBittorrent 用 8640000 表示未知
    pub num_seeds: i64,
    pub num_leechs: i64,
    pub num_complete: i64, // 全群做种者；私有站点为 -1（未知）
    pub num_incomplete: i64,
    pub ratio: f64,
    pub category: String,
    pub tags: Vec<String>,
    pub save_path: String,
    pub content_path: String,
    pub downloaded: i64,
    pub uploaded: i64,
    pub downloaded_session: i64,
    pub uploaded_session: i64,
    pub added_on: i64,
    pub completion_on: i64,
    pub last_activity: i64,
    pub time_active: i64,
    pub seeding_time: i64,
    pub priority: i64, // 队列位置，1 起
    pub seq_dl: bool,
    pub force_start: bool,
    pub private: bool,
    pub auto_tmm: bool,
    pub has_metadata: bool,
    pub availability: f64,
    pub reannounce: i64,
    pub comment: String,
    pub created_by: String,
    pub creation_date: i64,
    pub magnet_uri: String,
    pub dl_limit: i64, // bytes/s，-1 = 全局
    pub ul_limit: i64,
    pub ratio_limit: f64, // max_ratio，-2 = 全局 / -1 = 不限
    pub seeding_time_limit: i64,
    pub inactive_seeding_time_limit: i64,
    pub share_limit_action: String, // Default / Stop / Remove / RemoveWithContent / EnableSuperSeeding
    pub share_limits_mode: String,  // Default / MatchAny / MatchAll（5.3+）
    pub files: Vec<FileEntry>,
    pub trackers: Vec<Tracker>,
    pub peers: HashMap<String, Peer>,
    pub pieces: Vec<i32>, // 0 未下载 / 1 下载中 / 2 已下载

    // ---- 模拟内部字段 ----
    pub base_down: i64,  // 目标下载速率（B/s），tick 时围绕其抖动
    pub base_up: i64,    // 目标上传速率（B/s）
    pub piece_done: i32, // 已校验通过的块数
    pub check_progress: f64, // 校验进度 0~1（真实 qB 此时把 progress 报成校验进度）
    pub true_progress: f64,  // 校验期间的真实进度，校验结束后还原
    pub prev_state: String, // checking 结束后恢复
    pub meta_age: i64,  // metaDL 已等待秒数
}

/// 正在等待种子文件下载完成的 HTTP 添加项。
#[derive(Debug, Clone)]
pub struct PendingHttpAdd {
    pub torrent: Torrent,
    pub polls_left: i32, // 还需经过几次 torrents/info 刷新才进入列表
}
