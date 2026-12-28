#![allow(dead_code)]
//! qBittorrent Web API v2 响应 DTO（字段名与 Go 结构体 tag 完全对齐）。

use serde::Deserialize;
use serde_json::Value;

/// `/api/v2/torrents/info` 的单条记录。
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct TorrentInfo {
    #[serde(default, rename = "added_on")]
    pub added_on: i64,
    #[serde(default, rename = "amount_left")]
    pub amount_left: i64,
    #[serde(default, rename = "auto_tmm")]
    pub auto_tmm: bool,
    #[serde(default)]
    pub availability: f64,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub completed: i64,
    #[serde(default, rename = "completion_on")]
    pub completion_on: i64,
    #[serde(default, rename = "content_path")]
    pub content_path: String,
    #[serde(default, rename = "created_by")]
    pub created_by: String,
    #[serde(default, rename = "dl_limit")]
    pub dl_limit: i64,
    #[serde(default, rename = "dlspeed")]
    pub dl_speed: i64,
    #[serde(default, rename = "download_path")]
    pub download_path: String,
    #[serde(default)]
    pub downloaded: i64,
    #[serde(default, rename = "downloaded_session")]
    pub downloaded_session: i64,
    #[serde(default)]
    pub eta: i64,
    #[serde(default, rename = "f_l_piece_prio")]
    pub first_last_piece_prio: bool,
    #[serde(default, rename = "force_start")]
    pub force_start: bool,
    #[serde(default)]
    pub hash: String,
    #[serde(default, rename = "has_metadata")]
    pub has_metadata: bool,
    #[serde(default, rename = "inactive_seeding_time_limit")]
    pub inactive_seeding_time_limit: i64,
    #[serde(default, rename = "infohash_v1")]
    pub infohash_v1: String,
    #[serde(default, rename = "infohash_v2")]
    pub infohash_v2: String,
    #[serde(default, rename = "last_activity")]
    pub last_activity: i64,
    #[serde(default, rename = "magnet_uri")]
    pub magnet_uri: String,
    #[serde(default, rename = "max_inactive_seeding_time")]
    pub max_inactive_seeding_time: i64,
    #[serde(default, rename = "max_ratio")]
    pub max_ratio: f64,
    #[serde(default, rename = "max_seeding_time")]
    pub max_seeding_time: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "num_complete")]
    pub num_complete: i64,
    #[serde(default, rename = "num_incomplete")]
    pub num_incomplete: i64,
    #[serde(default, rename = "num_leechs")]
    pub num_leechs: i64,
    #[serde(default, rename = "num_seeds")]
    pub num_seeds: i64,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub ratio: f64,
    #[serde(default, rename = "ratio_limit")]
    pub ratio_limit: f64,
    #[serde(default)]
    pub reannounce: i64,
    #[serde(default, rename = "save_path")]
    pub save_path: String,
    #[serde(default, rename = "seeding_time")]
    pub seeding_time: i64,
    #[serde(default, rename = "seeding_time_limit")]
    pub seeding_time_limit: i64,
    #[serde(default, rename = "seen_complete")]
    pub seen_complete: i64,
    #[serde(default, rename = "seq_dl")]
    pub sequential_download: bool,
    #[serde(default, rename = "share_limit_action")]
    pub share_limit_action: String,
    #[serde(default, rename = "share_limits_mode")]
    pub share_limits_mode: String,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub state: String,
    #[serde(default, rename = "super_seeding")]
    pub super_seeding: bool,
    #[serde(default)]
    pub tags: String,
    #[serde(default, rename = "time_active")]
    pub time_active: i64,
    #[serde(default, rename = "total_size")]
    pub total_size: i64,
    #[serde(default)]
    pub tracker: String,
    #[serde(default, rename = "trackers_count")]
    pub trackers_count: i64,
    #[serde(default, rename = "up_limit")]
    pub up_limit: i64,
    #[serde(default)]
    pub uploaded: i64,
    #[serde(default, rename = "uploaded_session")]
    pub uploaded_session: i64,
    #[serde(default, rename = "upspeed")]
    pub up_speed: i64,
}

/// `/api/v2/torrents/properties`。
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct TorrentProperties {
    #[serde(default, rename = "addition_date")]
    pub addition_date: i64,
    #[serde(default)]
    pub comment: String,
    #[serde(default, rename = "completion_date")]
    pub completion_date: i64,
    #[serde(default, rename = "created_by")]
    pub created_by: String,
    #[serde(default, rename = "creation_date")]
    pub creation_date: i64,
    #[serde(default, rename = "dl_limit")]
    pub dl_limit: i64,
    #[serde(default, rename = "dl_speed")]
    pub dl_speed: i64,
    #[serde(default, rename = "download_path")]
    pub download_path: String,
    #[serde(default, rename = "is_private")]
    pub is_private: bool,
    #[serde(default, rename = "last_seen")]
    pub last_seen: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "nb_connections")]
    pub nb_connections: i64,
    #[serde(default, rename = "nb_connections_limit")]
    pub nb_connections_limit: i64,
    #[serde(default)]
    pub peers: i64,
    #[serde(default, rename = "peers_total")]
    pub peers_total: i64,
    #[serde(default, rename = "piece_size")]
    pub piece_size: i64,
    #[serde(default, rename = "pieces_have")]
    pub pieces_have: i64,
    #[serde(default, rename = "pieces_num")]
    pub pieces_num: i64,
    #[serde(default)]
    pub reannounce: i64,
    #[serde(default, rename = "save_path")]
    pub save_path: String,
    #[serde(default, rename = "seeding_time")]
    pub seeding_time: i64,
    #[serde(default)]
    pub seeds: i64,
    #[serde(default, rename = "seeds_total")]
    pub seeds_total: i64,
    #[serde(default, rename = "share_ratio")]
    pub share_ratio: f64,
    #[serde(default, rename = "time_elapsed")]
    pub time_elapsed: i64,
    #[serde(default, rename = "total_downloaded")]
    pub total_downloaded: i64,
    #[serde(default, rename = "total_size")]
    pub total_size: i64,
    #[serde(default, rename = "total_uploaded")]
    pub total_uploaded: i64,
    #[serde(default, rename = "total_wasted")]
    pub total_wasted: i64,
    #[serde(default, rename = "up_limit")]
    pub up_limit: i64,
    #[serde(default, rename = "up_speed")]
    pub up_speed: i64,
}

/// `/api/v2/torrents/files` 的单条记录。
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct TorrentFile {
    #[serde(default)]
    pub availability: f64,
    #[serde(default)]
    pub index: i64,
    #[serde(default, rename = "is_seed")]
    pub is_seed: bool,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "piece_range")]
    pub piece_range: Vec<i64>,
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub size: i64,
}

/// `/api/v2/torrents/trackers` 的单条记录。
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct TorrentTracker {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub status: i64,
    #[serde(default)]
    pub tier: i64,
    #[serde(default, rename = "num_peers")]
    pub num_peers: i64,
    #[serde(default, rename = "num_seeds")]
    pub num_seeds: i64,
    #[serde(default, rename = "num_leeches")]
    pub num_leechers: i64,
    #[serde(default, rename = "num_downloaded")]
    pub num_downloaded: i64,
    #[serde(default)]
    pub msg: String,
}

/// `/api/v2/torrents/peers` 的单条记录。
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct TorrentPeer {
    #[serde(default)]
    pub ip: String,
    #[serde(default)]
    pub port: i64,
    #[serde(default)]
    pub client: String,
    #[serde(default)]
    pub connection: String,
    #[serde(default)]
    pub country: String,
    #[serde(default, rename = "country_code")]
    pub country_code: String,
    #[serde(default)]
    pub flags: String,
    #[serde(default, rename = "flags_desc")]
    pub flags_desc: String,
    #[serde(default)]
    pub progress: f64,
    #[serde(default, rename = "dl_speed")]
    pub dl_speed: i64,
    #[serde(default, rename = "up_speed")]
    pub up_speed: i64,
    #[serde(default)]
    pub downloaded: i64,
    #[serde(default)]
    pub uploaded: i64,
    #[serde(default)]
    pub relevance: f64,
}

/// `/api/v2/app/preferences` 面板会读写的字段（其余偏好原样保留）。
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct AppPreferences {
    #[serde(default, rename = "save_path")]
    pub save_path: String,
    #[serde(default, rename = "temp_path")]
    pub temp_path: String,
    #[serde(default, rename = "temp_path_enabled")]
    pub temp_path_enabled: bool,
    #[serde(default, rename = "dl_limit")]
    pub dl_limit: i64,
    #[serde(default, rename = "up_limit")]
    pub up_limit: i64,
    #[serde(default, rename = "alt_dl_limit")]
    pub alt_dl_limit: i64,
    #[serde(default, rename = "alt_up_limit")]
    pub alt_up_limit: i64,
    #[serde(default, rename = "scheduler_enabled")]
    pub scheduler_enabled: bool,
    #[serde(default, rename = "schedule_from_hour")]
    pub schedule_from_hour: i64,
    #[serde(default, rename = "schedule_from_min")]
    pub schedule_from_min: i64,
    #[serde(default, rename = "schedule_to_hour")]
    pub schedule_to_hour: i64,
    #[serde(default, rename = "schedule_to_min")]
    pub schedule_to_min: i64,
    #[serde(default, rename = "scheduler_days")]
    pub scheduler_days: i64,
    #[serde(default)]
    pub dht: bool,
    #[serde(default)]
    pub pex: bool,
    #[serde(default)]
    pub lsd: bool,
    #[serde(default)]
    pub encryption: i64,
    #[serde(default, rename = "listen_port")]
    pub listen_port: i64,
    #[serde(default, rename = "random_port")]
    pub random_port: bool,
    #[serde(default)]
    pub upnp: bool,
    #[serde(default, rename = "max_active_downloads")]
    pub max_active_downloads: i64,
    #[serde(default, rename = "max_active_uploads")]
    pub max_active_uploads: i64,
    #[serde(default, rename = "max_active_torrents")]
    pub max_active_torrents: i64,
    #[serde(default, rename = "queueing_enabled")]
    pub queueing_enabled: bool,
    #[serde(default, rename = "max_ratio")]
    pub max_ratio: f64,
    #[serde(default, rename = "max_ratio_enabled")]
    pub max_ratio_enabled: bool,
    #[serde(default, rename = "max_ratio_act")]
    pub max_ratio_act: i64,
    #[serde(default, rename = "max_inactive_seeding_time")]
    pub max_inactive_seeding_time: i64,
    #[serde(default, rename = "max_inactive_seeding_time_enabled")]
    pub max_inactive_seeding_time_enabled: bool,
    #[serde(default, rename = "max_seeding_time")]
    pub max_seeding_time: i64,
    #[serde(default, rename = "max_seeding_time_enabled")]
    pub max_seeding_time_enabled: bool,
    #[serde(default, rename = "disk_cache")]
    pub disk_cache: i64,
    #[serde(default, rename = "add_trackers_enabled")]
    pub add_trackers_enabled: bool,
    #[serde(default, rename = "add_trackers")]
    pub add_trackers: String,
    #[serde(default, rename = "add_stopped_enabled")]
    pub add_stopped_enabled: bool,
    #[serde(default, rename = "start_paused_enabled")]
    pub start_paused_enabled: bool,
    #[serde(default, rename = "preallocate_all")]
    pub preallocate_all: bool,
    #[serde(default, rename = "incomplete_files_ext")]
    pub incomplete_files_ext: bool,
    #[serde(default, rename = "proxy_type")]
    pub proxy_type: Value,
}

/// `/api/v2/transfer/info`。
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct TransferInfo {
    #[serde(default, rename = "dl_info_speed")]
    pub dl_info_speed: i64,
    #[serde(default, rename = "up_info_speed")]
    pub up_info_speed: i64,
    #[serde(default, rename = "dl_info_data")]
    pub dl_info_data: i64,
    #[serde(default, rename = "up_info_data")]
    pub up_info_data: i64,
    #[serde(default, rename = "dl_rate_limit")]
    pub dl_rate_limit: i64,
    #[serde(default, rename = "up_rate_limit")]
    pub up_rate_limit: i64,
    #[serde(default, rename = "dht_nodes")]
    pub dht_nodes: i64,
    #[serde(default, rename = "connection_status")]
    pub connection_status: String,
}

/// `/api/v2/sync/maindata`（只取 server_state，全量 torrents 不解析）。
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct MainData {
    #[serde(default, rename = "server_state")]
    pub server_state: std::collections::HashMap<String, Value>,
}

/// Web API 2.15（qBittorrent 5.2）的 torrents/add JSON 响应。
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct TorrentAddReport {
    #[serde(default, rename = "added_torrent_ids")]
    pub added_ids: Vec<String>,
    #[serde(default, rename = "success_count")]
    pub success_count: i64,
    #[serde(default, rename = "pending_count")]
    pub pending_count: i64,
    #[serde(default, rename = "failure_count")]
    pub failure_count: i64,
}
