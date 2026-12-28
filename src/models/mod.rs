//! 种子 / 会话 / 能力自述等共享数据契约。
//!
//! 迁移自 Go `internal/models`：JSON 字段名与 Go struct tag 完全对齐；
//! Go `omitempty` 指针 / 切片用 `Option` + `skip_serializing_if` 表达。

pub mod tracker;
pub mod tracker_health;

use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---------------------------------------------------------------------------
// 错误码（前端按它出当前语言的提示，码表在 frontend/src/utils/errors.ts）
// ---------------------------------------------------------------------------

/// 令牌缺失或错误
pub const ERR_CODE_UNAUTHORIZED: &str = "unauthorized";
/// 跨站写请求被拒
pub const ERR_CODE_CROSS_SITE_BLOCKED: &str = "cross_site_blocked";
/// 下载器连不上 / 切换失败
pub const ERR_CODE_SERVER_UNREACHABLE: &str = "server_unreachable";
/// 当前下载器不支持该能力
pub const ERR_CODE_UNSUPPORTED: &str = "unsupported";
/// 提交的参数不被下载器接受
pub const ERR_CODE_INVALID_ARGUMENT: &str = "invalid_argument";
/// 种子路径不在白名单或不可读
pub const ERR_CODE_PATH_NOT_ALLOWED: &str = "path_not_allowed";
/// 按路径读取的种子超过体积上限
pub const ERR_CODE_TORRENT_TOO_LARGE: &str = "torrent_too_large";

// ---------------------------------------------------------------------------
// 设置项控件类型（与 driver.Field* 常量对应）
// ---------------------------------------------------------------------------

/// 开关
pub const SETTING_BOOL: &str = "bool";
/// 整数
pub const SETTING_INT: &str = "int";
/// 小数
pub const SETTING_FLOAT: &str = "float";
/// 单行文本
pub const SETTING_STRING: &str = "string";
/// 枚举下拉
pub const SETTING_SELECT: &str = "select";
/// 多行文本（换行分隔的列表）
pub const SETTING_TEXT: &str = "text";
/// 时刻（HH:MM）
pub const SETTING_TIME: &str = "time";
/// 宿主文件系统路径（目录 / 文件）
pub const SETTING_PATH: &str = "path";

// ---------------------------------------------------------------------------
// 分节语义图标名（跨驱动通用词汇表）
// ---------------------------------------------------------------------------

/// 常规行为 / 启动
pub const SETTING_ICON_BEHAVIOR: &str = "behavior";
/// 下载行为与保存路径
pub const SETTING_ICON_DOWNLOAD: &str = "download";
/// 做种 / 分享率与做种时长
pub const SETTING_ICON_SEEDING: &str = "seeding";
/// 连接 / 端口 / 代理
pub const SETTING_ICON_CONNECT: &str = "connect";
/// 速率限制
pub const SETTING_ICON_SPEED: &str = "speed";
/// BitTorrent 协议细节
pub const SETTING_ICON_BITTORRENT: &str = "bittorrent";
/// RSS / 订阅
pub const SETTING_ICON_RSS: &str = "rss";
/// 远程访问 / WebUI
pub const SETTING_ICON_WEBUI: &str = "webui";
/// 高级
pub const SETTING_ICON_ADVANCED: &str = "advanced";
/// 网络（Transmission 的 network 节）
pub const SETTING_ICON_NETWORK: &str = "network";
/// 队列
pub const SETTING_ICON_QUEUE: &str = "queue";
/// 连接数 / Peer
pub const SETTING_ICON_PEERS: &str = "peers";
/// 脚本钩子
pub const SETTING_ICON_SCRIPTS: &str = "scripts";
/// 存储 / 缓存
pub const SETTING_ICON_STORAGE: &str = "storage";
/// 其他杂项（兜底节）
pub const SETTING_ICON_OTHER: &str = "other";

/// 规范化标签：去空白项、去重（保持首次出现顺序）。
///
/// 与 Go `NormalizeLabels` 行为一致：空入参 / 全空白返回 `None`（Go 为 nil）。
pub fn normalize_labels(labels: &[String]) -> Option<Vec<String>> {
    if labels.is_empty() {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<String> = Vec::with_capacity(labels.len());
    for l in labels {
        let s = l.trim().to_string();
        if s.is_empty() {
            continue;
        }
        if seen.insert(s.clone()) {
            out.push(s);
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

// ---------------------------------------------------------------------------
// 统一响应格式
// ---------------------------------------------------------------------------

/// 统一响应格式
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiResponse {
    #[serde(rename = "code")]
    pub code: i32,
    #[serde(rename = "message")]
    pub message: String,
    #[serde(rename = "data", skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(rename = "errorCode", skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

impl ApiResponse {
    /// 构造成功响应：code=0, message="success"
    pub fn ok<T: Serialize>(data: T) -> ApiResponse {
        let value = serde_json::to_value(data).unwrap_or(Value::Null);
        ApiResponse {
            code: 0,
            message: "success".to_string(),
            data: Some(value),
            error_code: None,
        }
    }

    /// 构造失败响应：code=1, message=msg
    pub fn error(msg: impl Into<String>) -> ApiResponse {
        ApiResponse {
            code: 1,
            message: msg.into(),
            data: None,
            error_code: None,
        }
    }

    /// 构造带错误码的失败响应：code=1, message=msg, errorCode=code
    pub fn error_with_code(code: impl Into<String>, msg: impl Into<String>) -> ApiResponse {
        ApiResponse {
            code: 1,
            message: msg.into(),
            data: None,
            error_code: Some(code.into()),
        }
    }
}

/// 直接序列化的响应信封包装（API 热路径使用）。
///
/// 输出与 [`ApiResponse`] 完全同形（`code` / `message` / `data` / 可选 `errorCode`，
/// 字段顺序与跳过规则一致），但不先把载荷转成 `serde_json::Value` 中间树：
/// 载荷随信封一次性交给序列化器，避免大列表（数千条种子 / 台账）产生额外的
/// `Value` 分配与二次遍历。仅持有载荷的不可变借用，不拷贝数据。
#[derive(Debug, Clone, Copy, Serialize)]
pub struct ApiResponseBody<'a, T: Serialize> {
    #[serde(rename = "code")]
    pub code: i32,
    #[serde(rename = "message")]
    pub message: &'a str,
    #[serde(rename = "data", skip_serializing_if = "Option::is_none")]
    pub data: Option<&'a T>,
    #[serde(rename = "errorCode", skip_serializing_if = "Option::is_none")]
    pub error_code: Option<&'a str>,
}

// ---------------------------------------------------------------------------
// 种子数据（与前端 TS 类型对齐）
// ---------------------------------------------------------------------------

fn ser_string_vec_null<S>(v: &Vec<String>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    if v.is_empty() {
        serializer.serialize_none()
    } else {
        serializer.serialize_some(v)
    }
}

fn de_string_vec_null<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let opt = Option::<Vec<String>>::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

fn opt_vec_is_empty(v: &Option<Vec<String>>) -> bool {
    v.as_ref().map(|x| x.is_empty()).unwrap_or(true)
}

fn opt_bool_is_none_or_false(v: &Option<bool>) -> bool {
    !v.unwrap_or(false)
}

/// 种子数据（与前端 TS 类型对齐）
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Torrent {
    #[serde(rename = "id")]
    pub id: i64,
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "hashString")]
    pub hash_string: String,
    #[serde(rename = "creator")]
    pub creator: String,
    #[serde(rename = "totalSize")]
    pub total_size: i64,
    #[serde(rename = "sizeWhenDone")]
    pub size_when_done: i64,
    #[serde(rename = "percentDone")]
    pub percent_done: f64,
    #[serde(rename = "status")]
    pub status: i64,
    #[serde(rename = "rateDownload")]
    pub rate_download: i64,
    #[serde(rename = "rateUpload")]
    pub rate_upload: i64,
    #[serde(rename = "eta")]
    pub eta: i64,
    #[serde(rename = "uploadedEver")]
    pub uploaded_ever: i64,
    #[serde(rename = "downloadedEver")]
    pub downloaded_ever: i64,
    #[serde(rename = "uploadRatio")]
    pub upload_ratio: f64,
    #[serde(rename = "secondsSeeding")]
    pub seconds_seeding: i64,
    #[serde(rename = "error")]
    pub error: i64,
    #[serde(rename = "errorString")]
    pub error_string: String,
    #[serde(
        rename = "labels",
        default,
        serialize_with = "ser_string_vec_null",
        deserialize_with = "de_string_vec_null"
    )]
    pub labels: Vec<String>,
    #[serde(rename = "queuePosition")]
    pub queue_position: i64,
    #[serde(rename = "peersConnected")]
    pub peers_connected: i64,
    #[serde(rename = "peersSendingToUs")]
    pub peers_sending_to_us: i64,
    #[serde(rename = "peersGettingFromUs")]
    pub peers_getting_from_us: i64,
    #[serde(rename = "downloadDir")]
    pub download_dir: String,
    #[serde(rename = "addedDate")]
    pub added_date: i64,
    /// 种子文件的创建（发布）时间，0 = 上游没提供
    #[serde(rename = "dateCreated")]
    pub date_created: i64,
    /// 内容在磁盘上的完整路径
    #[serde(rename = "contentPath", skip_serializing_if = "Option::is_none")]
    pub content_path: Option<String>,
    #[serde(rename = "doneDate")]
    pub done_date: i64,
    #[serde(rename = "activityDate")]
    pub activity_date: i64,
    #[serde(rename = "isFinished")]
    pub is_finished: bool,
    #[serde(rename = "isStalled")]
    pub is_stalled: bool,
    #[serde(rename = "isPrivate")]
    pub is_private: bool,
    #[serde(rename = "magnetLink")]
    pub magnet_link: String,
    #[serde(rename = "fileCount")]
    pub file_count: i64,
    #[serde(rename = "haveValid")]
    pub have_valid: i64,
    #[serde(rename = "haveUnchecked")]
    pub have_unchecked: i64,
    #[serde(rename = "leftUntilDone")]
    pub left_until_done: i64,
    #[serde(rename = "comment")]
    pub comment: String,
    #[serde(rename = "peerLimit")]
    pub peer_limit: i64,
    #[serde(rename = "seedIdleLimit")]
    pub seed_idle_limit: i64,
    #[serde(rename = "seedIdleMode")]
    pub seed_idle_mode: i64,
    #[serde(rename = "seedRatioLimit")]
    pub seed_ratio_limit: f64,
    #[serde(rename = "seedRatioMode")]
    pub seed_ratio_mode: i64,
    #[serde(rename = "bandwidthPriority")]
    pub bandwidth_priority: i64,
    #[serde(rename = "downloadLimited")]
    pub download_limited: bool,
    #[serde(rename = "downloadLimit")]
    pub download_limit: i64,
    #[serde(rename = "uploadLimited")]
    pub upload_limited: bool,
    #[serde(rename = "uploadLimit")]
    pub upload_limit: i64,
    #[serde(rename = "honorsSessionLimits")]
    pub honors_session_limits: bool,

    /// 带宽组（Transmission 4.x）
    #[serde(rename = "groups", skip_serializing_if = "opt_vec_is_empty")]
    pub groups: Option<Vec<String>>,

    /// 连接目标的不可逆身份摘要，仅供后端策略持久化归属（不序列化）
    #[serde(skip_serializing, skip_deserializing)]
    pub server_key: String,
    /// 「服务器列表」里的下标；0 是合法索引，故用指针 / Option
    #[serde(rename = "serverIndex", skip_serializing_if = "Option::is_none")]
    pub server_index: Option<i64>,
    #[serde(rename = "serverName", skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    #[serde(rename = "kind", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,

    #[serde(rename = "trackerStats", skip_serializing_if = "Option::is_none")]
    pub tracker_stats: Option<Vec<TrackerStat>>,

    // ---- 以下为详情字段，列表接口不返回 ----
    #[serde(rename = "files", skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<FileInfo>>,
    #[serde(rename = "fileStats", skip_serializing_if = "Option::is_none")]
    pub file_stats: Option<Vec<FileStat>>,
    #[serde(rename = "trackers", skip_serializing_if = "Option::is_none")]
    pub trackers: Option<Vec<Tracker>>,
    #[serde(rename = "peers", skip_serializing_if = "Option::is_none")]
    pub peers: Option<Vec<Peer>>,
    #[serde(rename = "sequentialDownload", skip_serializing_if = "opt_bool_is_none_or_false")]
    pub sequential_download: Option<bool>,

    /// 块位图（详情接口返回，base64 编码）
    #[serde(rename = "pieces", skip_serializing_if = "Option::is_none")]
    pub pieces: Option<String>,
    #[serde(rename = "pieceCount", skip_serializing_if = "Option::is_none")]
    pub piece_count: Option<i64>,
    #[serde(rename = "pieceSize", skip_serializing_if = "Option::is_none")]
    pub piece_size: Option<i64>,
}

/// 带宽组（Transmission 4.x group-get / group-set）
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BandwidthGroup {
    #[serde(rename = "name")]
    pub name: String,
    /// KB/s，0 = 不限
    #[serde(rename = "downKB")]
    pub down_kb: i64,
    /// KB/s，0 = 不限
    #[serde(rename = "upKB")]
    pub up_kb: i64,
    #[serde(rename = "downEnabled")]
    pub down_enabled: bool,
    #[serde(rename = "upEnabled")]
    pub up_enabled: bool,
    #[serde(rename = "honorsSessionLimits")]
    pub honors_session_limits: bool,
}

/// 远端（Transmission 视角）→ 本地（宿主视角）路径映射
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PathMapping {
    #[serde(rename = "from")]
    pub from: String,
    #[serde(rename = "to")]
    pub to: String,
}

/// 文件信息
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FileInfo {
    #[serde(rename = "bytesCompleted")]
    pub bytes_completed: i64,
    #[serde(rename = "length")]
    pub length: i64,
    #[serde(rename = "name")]
    pub name: String,
}

/// 文件统计（是否选择下载、优先级）
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FileStat {
    #[serde(rename = "bytesCompleted")]
    pub bytes_completed: i64,
    #[serde(rename = "wanted")]
    pub wanted: bool,
    #[serde(rename = "priority")]
    pub priority: i64,
}

/// Tracker 基础信息
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tracker {
    #[serde(rename = "announce")]
    pub announce: String,
    #[serde(rename = "id")]
    pub id: i64,
    #[serde(rename = "scrape")]
    pub scrape: String,
    #[serde(rename = "sitename")]
    pub site_name: String,
    #[serde(rename = "tier")]
    pub tier: i64,
}

/// Tracker 状态
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrackerStat {
    #[serde(rename = "id")]
    pub id: i64,
    #[serde(rename = "host")]
    pub host: String,
    #[serde(rename = "announce")]
    pub announce: String,
    #[serde(rename = "announceState")]
    pub announce_state: i64,
    #[serde(rename = "tier")]
    pub tier: i64,
    #[serde(rename = "isBackup")]
    pub is_backup: bool,
    #[serde(rename = "lastAnnounceResult")]
    pub last_announce_result: String,
    #[serde(rename = "lastAnnounceSucceeded")]
    pub last_announce_succeeded: bool,
    #[serde(rename = "lastAnnounceTimedOut")]
    pub last_announce_timed_out: bool,
    #[serde(rename = "lastAnnounceTime")]
    pub last_announce_time: i64,
    /// `lastAnnounceTime` 是否为驱动用种子活动/添加时间兜底的估算值（qBittorrent
    /// 不返回 tracker 时间戳）。为估算值时不能作为故障起点计时。
    #[serde(
        rename = "lastAnnounceTimeEstimated",
        skip_serializing_if = "opt_bool_is_none_or_false"
    )]
    pub last_announce_time_estimated: Option<bool>,
    #[serde(rename = "lastAnnouncePeerCount")]
    pub last_announce_peer_count: i64,
    #[serde(rename = "nextAnnounceTime")]
    pub next_announce_time: i64,
    #[serde(rename = "scrapeState")]
    pub scrape_state: i64,
    #[serde(rename = "lastScrapeResult")]
    pub last_scrape_result: String,
    #[serde(rename = "lastScrapeSucceeded")]
    pub last_scrape_succeeded: bool,
    #[serde(rename = "lastScrapeTime")]
    pub last_scrape_time: i64,
    #[serde(rename = "nextScrapeTime")]
    pub next_scrape_time: i64,
    #[serde(rename = "seederCount")]
    pub seeder_count: i64,
    #[serde(rename = "leecherCount")]
    pub leecher_count: i64,
    #[serde(rename = "downloadCount")]
    pub download_count: i64,
}

/// Peer 信息
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Peer {
    #[serde(rename = "address")]
    pub address: String,
    #[serde(rename = "clientName")]
    pub client_name: String,
    #[serde(rename = "flagStr")]
    pub flag_str: String,
    #[serde(rename = "progress")]
    pub progress: f64,
    #[serde(rename = "rateToClient")]
    pub rate_to_client: i64,
    #[serde(rename = "rateToPeer")]
    pub rate_to_peer: i64,
    #[serde(rename = "isDownloadingFrom")]
    pub is_downloading_from: bool,
    #[serde(rename = "isUploadingTo")]
    pub is_uploading_to: bool,
    #[serde(rename = "isEncrypted")]
    pub is_encrypted: bool,
    #[serde(rename = "isIncoming")]
    pub is_incoming: bool,
    #[serde(rename = "isUTP")]
    pub is_utp: bool,
    #[serde(rename = "port")]
    pub port: i64,
}

/// 会话信息
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    #[serde(rename = "version")]
    pub version: String,
    /// 当前下载器类型（transmission / qbittorrent），由 API 层填充
    #[serde(rename = "type")]
    pub r#type: String,
    /// 该下载器的能力自述，前端据此隐藏不支持的入口
    #[serde(rename = "caps", skip_serializing_if = "Option::is_none")]
    pub caps: Option<Box<Capabilities>>,
    /// 设置界面字段自述；为空时回退到下方通用会话字段
    #[serde(rename = "schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<Vec<SettingsSection>>,
    #[serde(rename = "rpcVersion")]
    pub rpc_version: i64,
    #[serde(rename = "downloadDir")]
    pub download_dir: String,
    #[serde(rename = "speedLimitDown")]
    pub speed_limit_down: i64,
    #[serde(rename = "speedLimitDownOn")]
    pub speed_limit_down_on: bool,
    #[serde(rename = "speedLimitUp")]
    pub speed_limit_up: i64,
    #[serde(rename = "speedLimitUpOn")]
    pub speed_limit_up_on: bool,
    #[serde(rename = "altSpeedDown")]
    pub alt_speed_down: i64,
    #[serde(rename = "altSpeedUp")]
    pub alt_speed_up: i64,
    #[serde(rename = "altSpeedEnabled")]
    pub alt_speed_enabled: bool,
    #[serde(rename = "peerLimitGlobal")]
    pub peer_limit_global: i64,
    #[serde(rename = "peerPort")]
    pub peer_port: i64,
    #[serde(rename = "peerPortRandomOnStart")]
    pub peer_port_random_on_start: bool,
    #[serde(rename = "pexEnabled")]
    pub pex_enabled: bool,
    #[serde(rename = "dhtEnabled")]
    pub dht_enabled: bool,
    #[serde(rename = "lpdEnabled")]
    pub lpd_enabled: bool,
    #[serde(rename = "utpEnabled")]
    pub utp_enabled: bool,
    #[serde(rename = "encryption")]
    pub encryption: String,
    #[serde(rename = "seedRatioLimit")]
    pub seed_ratio_limit: f64,
    #[serde(rename = "startAdded")]
    pub start_added: bool,
    #[serde(rename = "incompleteDir")]
    pub incomplete_dir: String,
    #[serde(rename = "downloadQueueSize")]
    pub download_queue_size: i64,
    #[serde(rename = "downloadQueueEnabled")]
    pub download_queue_enabled: bool,
    #[serde(rename = "seedQueueSize")]
    pub seed_queue_size: i64,
    #[serde(rename = "seedQueueEnabled")]
    pub seed_queue_enabled: bool,
    #[serde(rename = "queueStalledEnabled")]
    pub queue_stalled_enabled: bool,
    #[serde(rename = "queueStalledMinutes")]
    pub queue_stalled_minutes: i64,
    #[serde(rename = "blocklistEnabled")]
    pub blocklist_enabled: bool,
    #[serde(rename = "blocklistUrl")]
    pub blocklist_url: String,
    #[serde(rename = "blocklistSize")]
    pub blocklist_size: i64,
    #[serde(rename = "portForwardingEnabled")]
    pub port_forwarding_enabled: bool,
    #[serde(rename = "incompleteDirEnabled")]
    pub incomplete_dir_enabled: bool,
    #[serde(rename = "cacheSizeMB")]
    pub cache_size_mb: i64,
    #[serde(rename = "altSpeedTimeEnabled")]
    pub alt_speed_time_enabled: bool,
    #[serde(rename = "altSpeedTimeBegin")]
    pub alt_speed_time_begin: i64,
    #[serde(rename = "altSpeedTimeEnd")]
    pub alt_speed_time_end: i64,
    #[serde(rename = "altSpeedTimeDay")]
    pub alt_speed_time_day: i64,
    #[serde(rename = "scriptTorrentAddedEnabled")]
    pub script_torrent_added_enabled: bool,
    #[serde(rename = "scriptTorrentAddedFilename")]
    pub script_torrent_added_filename: String,
    #[serde(rename = "scriptTorrentDoneEnabled")]
    pub script_torrent_done_enabled: bool,
    #[serde(rename = "scriptTorrentDoneFilename")]
    pub script_torrent_done_filename: String,
    #[serde(rename = "scriptTorrentDoneSeedingEnabled")]
    pub script_torrent_done_seeding_enabled: bool,
    #[serde(rename = "scriptTorrentDoneSeedingFilename")]
    pub script_torrent_done_seeding_filename: String,
    #[serde(rename = "defaultTrackers")]
    pub default_trackers: Vec<String>,
    #[serde(rename = "renamePartialFiles")]
    pub rename_partial_files: bool,
    #[serde(rename = "trashOriginalTorrentFiles")]
    pub trash_original_torrent_files: bool,
    #[serde(rename = "idleSeedingLimitEnabled")]
    pub idle_seeding_limit_enabled: bool,
    #[serde(rename = "idleSeedingLimit")]
    pub idle_seeding_limit: i64,
    /// 原生偏好键值对（Schema 里字段的取值来源）
    #[serde(rename = "prefs", skip_serializing_if = "Option::is_none")]
    pub prefs: Option<serde_json::Map<String, Value>>,
    /// 与 Prefs 同义的旧字段，不序列化（兼容保留）
    #[serde(skip_serializing, skip_deserializing)]
    pub qb: Option<serde_json::Map<String, Value>>,
}

/// 连接状态
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionStatus {
    #[serde(rename = "connected")]
    pub connected: bool,
    #[serde(rename = "version")]
    pub version: String,
    /// 当前下载器类型（transmission / qbittorrent）
    #[serde(rename = "type")]
    pub r#type: String,
    #[serde(rename = "caps", skip_serializing_if = "Option::is_none")]
    pub caps: Option<Box<Capabilities>>,
    #[serde(rename = "error", skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 是否开启了多服务器聚合视图
    #[serde(rename = "aggregate", skip_serializing_if = "Option::is_none")]
    pub aggregate: Option<bool>,
    /// 聚合成员最近一次拉取失败的原因（界面提示用）
    #[serde(rename = "aggregateErrors", skip_serializing_if = "Option::is_none")]
    pub aggregate_errors: Option<Vec<String>>,
}

/// 下载器能力自述。界面按能力显示入口，未支持的能力自动隐藏。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Capabilities {
    /// 带宽组（Transmission 4.x）
    #[serde(rename = "bandwidthGroups")]
    pub bandwidth_groups: bool,
    /// 黑名单（IP 过滤规则）
    #[serde(rename = "blocklist")]
    pub blocklist: bool,
    /// 目录剩余空间查询
    #[serde(rename = "freeSpace")]
    pub free_space: bool,
    /// 监听端口外网可达性检测
    #[serde(rename = "portTest")]
    pub port_test: bool,
    /// 顺序下载
    #[serde(rename = "sequentialDownload")]
    pub sequential_download: bool,
    /// 队列排序
    #[serde(rename = "queueMove")]
    pub queue_move: bool,
    /// 重命名种子内文件 / 目录
    #[serde(rename = "renameFile")]
    pub rename_file: bool,
    /// 系统命令（关闭下载器）
    #[serde(rename = "systemCommand")]
    pub system_command: bool,
    /// 备用限速定时调度
    #[serde(rename = "altSpeedSchedule")]
    pub alt_speed_schedule: bool,
    /// Tracker 批量替换
    #[serde(rename = "trackerReplace")]
    pub tracker_replace: bool,
    /// 块位图
    #[serde(rename = "pieceBitmap")]
    pub piece_bitmap: bool,
    /// 未完成目录
    #[serde(rename = "incompleteDir")]
    pub incomplete_dir: bool,
    /// 种子事件脚本钩子
    #[serde(rename = "scriptHooks")]
    pub script_hooks: bool,
    /// 全局分享率上限
    #[serde(rename = "globalSeedRatio")]
    pub global_seed_ratio: bool,
    /// 队列停滞判定（闲置多少分钟后暂停）
    #[serde(rename = "queueStalled")]
    pub queue_stalled: bool,
    /// 连接数上限（全局 / 单种）
    #[serde(rename = "peerLimit")]
    pub peer_limit: bool,
    /// 单种限速细节（带宽优先级、是否遵循全局限速）
    #[serde(rename = "perTorrentLimits")]
    pub per_torrent_limits: bool,
    /// 「遵循全局限速」标记（honorsSessionLimits）
    #[serde(rename = "honorsSessionLimits")]
    pub honors_session_limits: bool,
    /// 下载文件处理项（未完成文件重命名、回收源种子文件）
    #[serde(rename = "fileHandling")]
    pub file_handling: bool,
    /// uTP 传输协议开关
    #[serde(rename = "utpToggle")]
    pub utp_toggle: bool,
    /// 添加种子时的专属选项：顺序下载
    #[serde(rename = "addSequential")]
    pub add_sequential: bool,
    /// 首尾块优先
    #[serde(rename = "addFirstLastPiece")]
    pub add_first_last_piece: bool,
    /// 添加时跳过哈希校验
    #[serde(rename = "addSkipHashCheck")]
    pub add_skip_hash_check: bool,
    /// 内容布局（创建 / 不创建子文件夹）
    #[serde(rename = "addContentLayout")]
    pub add_content_layout: bool,
    /// 添加时的单种上传 / 下载限速
    #[serde(rename = "addSpeedLimit")]
    pub add_speed_limit: bool,
    /// 添加时的分类
    #[serde(rename = "addCategory")]
    pub add_category: bool,
    /// 添加时重命名种子
    #[serde(rename = "addRename")]
    pub add_rename: bool,
    /// 自动种子管理
    #[serde(rename = "addAutoTMM")]
    pub add_auto_tmm: bool,
    /// 未完成下载目录
    #[serde(rename = "addDownloadPath")]
    pub add_download_path: bool,
    /// 停止条件
    #[serde(rename = "addStopCondition")]
    pub add_stop_condition: bool,
    /// 添加到队列顶部
    #[serde(rename = "addQueueTop")]
    pub add_queue_top: bool,
    /// 强制启动状态
    #[serde(rename = "addForced")]
    pub add_forced: bool,
    /// 分享率 / 做种时间上限
    #[serde(rename = "addShareLimits")]
    pub add_share_limits: bool,
    /// 添加后立即校验（Transmission 专有；qB 用跳过哈希校验代替）
    #[serde(rename = "addVerifyAfterAdd")]
    pub add_verify_after_add: bool,
}

/// 枚举项
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SettingsOption {
    #[serde(rename = "value")]
    pub value: String,
    #[serde(rename = "label")]
    pub label: String,
    #[serde(rename = "labelEn")]
    pub label_en: String,
}

/// 一个设置项。Key 为下载器的原生键名，前端原样读写。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SettingsField {
    #[serde(rename = "key")]
    pub key: String,
    #[serde(rename = "type")]
    pub r#type: String,
    #[serde(rename = "label")]
    pub label: String,
    #[serde(rename = "labelEn")]
    pub label_en: String,
    #[serde(rename = "hint", skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(rename = "hintEn", skip_serializing_if = "Option::is_none")]
    pub hint_en: Option<String>,
    /// 数值单位（MiB / KiB / 秒 / 分钟 / 个 …），前端展示用
    #[serde(rename = "unit", skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(rename = "min", skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    #[serde(rename = "max", skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
    /// 界面值与原生值的换算系数：界面值 = 原生值 ÷ Scale
    #[serde(rename = "scale", skip_serializing_if = "Option::is_none")]
    pub scale: Option<i64>,
    /// 仅 select 使用
    #[serde(rename = "options", skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<SettingsOption>>,
    /// 仅 select：枚举值的传输类型，"int" 表示上游 JSON 里是整数，缺省为字符串
    #[serde(rename = "valueType", skip_serializing_if = "Option::is_none")]
    pub value_type: Option<String>,
    /// 只读字段（上游只给出、不接受修改）
    #[serde(rename = "readOnly", skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
    /// 只写字段（密码等）：读取时不返回
    #[serde(rename = "writeOnly", skip_serializing_if = "Option::is_none")]
    pub write_only: Option<bool>,
    /// 敏感值：前端按密码控件渲染
    #[serde(rename = "secret", skip_serializing_if = "Option::is_none")]
    pub secret: Option<bool>,
    /// 修改后可能断开当前面板连接（如 WebUI 端口 / 账号密码）
    #[serde(rename = "danger", skip_serializing_if = "Option::is_none")]
    pub danger: Option<bool>,
}

/// 设置分节（对齐 qBittorrent 官方 Options 的分节）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SettingsSection {
    #[serde(rename = "key")]
    pub key: String,
    #[serde(rename = "label")]
    pub label: String,
    #[serde(rename = "labelEn")]
    pub label_en: String,
    #[serde(rename = "icon", skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(rename = "fields")]
    pub fields: Vec<SettingsField>,
}

/// 会话统计（累计 / 当前）
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionStats {
    #[serde(rename = "activeTorrentCount")]
    pub active_torrent_count: i64,
    #[serde(rename = "downloadSpeed")]
    pub download_speed: i64,
    #[serde(rename = "pausedTorrentCount")]
    pub paused_torrent_count: i64,
    #[serde(rename = "torrentCount")]
    pub torrent_count: i64,
    #[serde(rename = "uploadSpeed")]
    pub upload_speed: i64,
    #[serde(rename = "cumulative")]
    pub cumulative: SessionStatsDetails,
    #[serde(rename = "current")]
    pub current: SessionStatsDetails,
}

/// 会话统计明细
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionStatsDetails {
    #[serde(rename = "downloadedBytes")]
    pub downloaded_bytes: i64,
    #[serde(rename = "filesAdded")]
    pub files_added: i64,
    #[serde(rename = "secondsActive")]
    pub seconds_active: i64,
    #[serde(rename = "sessionCount")]
    pub session_count: i64,
    #[serde(rename = "uploadedBytes")]
    pub uploaded_bytes: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_labels() {
        let cases: Vec<(Vec<String>, Option<Vec<String>>)> = vec![
            (
                vec!["docs".into(), "docs".into()],
                Some(vec!["docs".to_string()]),
            ),
            (
                vec!["b".into(), "a".into(), "b".into()],
                Some(vec!["b".to_string(), "a".to_string()]),
            ),
            (
                vec![" a ".into(), "".into(), "  ".into(), "a".into()],
                Some(vec!["a".to_string()]),
            ),
            (vec![], None),
            (vec![" ".into(), "".into()], None),
            (
                vec!["video".into(), "hd".into()],
                Some(vec!["video".to_string(), "hd".to_string()]),
            ),
        ];
        for (input, want) in cases {
            assert_eq!(normalize_labels(&input), want, "input {:?}", input);
        }
    }
}
