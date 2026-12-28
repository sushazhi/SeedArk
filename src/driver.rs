//! 下载器后端抽象。迁移自 Go `internal/driver`。
//!
//! 每个下载器（Transmission、qBittorrent……）各自实现 [`Backend`]，业务层只面向接口。
//! 约定：
//! - 单位统一：单种限速、全局限速一律 KB/s，各驱动自行换算成自己的单位；
//! - 种子 ID 统一为 i64：Transmission 原生数字 ID，qBittorrent 由驱动内部做 hash↔ID 映射；
//! - 能力自述：接口覆盖全部功能，不支持的能力返回 [`ErrUnsupported`] 并在
//!   [`models::Capabilities`] 中声明，界面据此隐藏入口而不是报错。

use std::collections::HashMap;
use std::sync::LazyLock;

use async_trait::async_trait;
use serde_json::{Map, Value};

use crate::models;

// ---------------------------------------------------------------------------
// 下载器类型
// ---------------------------------------------------------------------------

/// 下载器类型
#[derive(Debug, Clone, PartialEq, Eq, Default, Hash)]
pub struct Kind(String);

pub static KIND_TRANSMISSION: LazyLock<Kind> = LazyLock::new(|| Kind("transmission".to_string()));
pub static KIND_QBITTORRENT: LazyLock<Kind> = LazyLock::new(|| Kind("qbittorrent".to_string()));

impl Kind {
    pub const TRANSMISSION: &'static str = "transmission";
    pub const QBITTORRENT: &'static str = "qbittorrent";

    pub fn new(s: &str) -> Self {
        Kind(s.to_string())
    }

    /// 规范化类型字符串，空值与未知值回落到 Transmission
    /// （既有部署的连接配置里没有类型字段，必须保持原有行为）
    pub fn normalize(s: &str) -> Kind {
        match s {
            Self::TRANSMISSION => KIND_TRANSMISSION.clone(),
            Self::QBITTORRENT => KIND_QBITTORRENT.clone(),
            _ => KIND_TRANSMISSION.clone(),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// 类型显示名（日志与界面回显用）
    pub fn label(&self) -> &str {
        match self.0.as_str() {
            Self::QBITTORRENT => "qBittorrent",
            _ => "Transmission",
        }
    }
}

impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for Kind {
    fn from(s: &str) -> Self {
        Kind(s.to_string())
    }
}

// ---------------------------------------------------------------------------
// 错误
// ---------------------------------------------------------------------------

/// 该下载器不支持此能力。调用方（API 层）应据此返回 400/501 并附说明，而不是当成上游故障。
#[derive(Debug, thiserror::Error, Clone, Copy, PartialEq, Eq)]
#[error("当前下载器不支持该能力")]
pub struct ErrUnsupported;

/// 提交的参数不合法（按键值校验失败）。这是用户输入问题，API 层应回 400 并原样带上原因。
#[derive(Debug, thiserror::Error, Clone, Copy, PartialEq, Eq)]
#[error("参数不合法")]
pub struct ErrInvalid;

// ---------------------------------------------------------------------------
// 类型别名（自述载体定义在 models，避免 models 反向依赖 driver）
// ---------------------------------------------------------------------------

pub use models::{Capabilities, SettingsField, SettingsOption, SettingsSection};

/// 字段控件类型（取值与 models.Setting* 一致）
pub const FIELD_BOOL: &str = models::SETTING_BOOL;
pub const FIELD_INT: &str = models::SETTING_INT;
pub const FIELD_FLOAT: &str = models::SETTING_FLOAT;
pub const FIELD_STRING: &str = models::SETTING_STRING;
pub const FIELD_SELECT: &str = models::SETTING_SELECT;
pub const FIELD_TEXT: &str = models::SETTING_TEXT;
pub const FIELD_TIME: &str = models::SETTING_TIME;
pub const FIELD_PATH: &str = models::SETTING_PATH;

/// 分节语义图标名（取值与 models.SettingIcon* 一致）
pub const SETTING_ICON_BEHAVIOR: &str = models::SETTING_ICON_BEHAVIOR;
pub const SETTING_ICON_DOWNLOAD: &str = models::SETTING_ICON_DOWNLOAD;
pub const SETTING_ICON_SEEDING: &str = models::SETTING_ICON_SEEDING;
pub const SETTING_ICON_CONNECT: &str = models::SETTING_ICON_CONNECT;
pub const SETTING_ICON_SPEED: &str = models::SETTING_ICON_SPEED;
pub const SETTING_ICON_BITTORRENT: &str = models::SETTING_ICON_BITTORRENT;
pub const SETTING_ICON_RSS: &str = models::SETTING_ICON_RSS;
pub const SETTING_ICON_WEBUI: &str = models::SETTING_ICON_WEBUI;
pub const SETTING_ICON_ADVANCED: &str = models::SETTING_ICON_ADVANCED;
pub const SETTING_ICON_NETWORK: &str = models::SETTING_ICON_NETWORK;
pub const SETTING_ICON_QUEUE: &str = models::SETTING_ICON_QUEUE;
pub const SETTING_ICON_PEERS: &str = models::SETTING_ICON_PEERS;
pub const SETTING_ICON_SCRIPTS: &str = models::SETTING_ICON_SCRIPTS;
pub const SETTING_ICON_STORAGE: &str = models::SETTING_ICON_STORAGE;
pub const SETTING_ICON_OTHER: &str = models::SETTING_ICON_OTHER;

// ---------------------------------------------------------------------------
// 修改请求补丁
// ---------------------------------------------------------------------------

/// 种子属性修改请求。字段为 `Option` 以区分「未提交」与「显式置零」，
/// 与 Transmission RPC 的 torrent-set 语义一致；限速单位 KB/s。
#[derive(Debug, Clone, Default)]
pub struct TorrentPatch {
    pub labels: Vec<String>,
    pub tracker_list: Vec<String>,
    pub bandwidth_priority: Option<i64>,
    pub download_limited: Option<bool>,
    /// KB/s
    pub download_limit: Option<i64>,
    pub upload_limited: Option<bool>,
    /// KB/s
    pub upload_limit: Option<i64>,
    pub honors_session_limits: Option<bool>,
    pub peer_limit: Option<i64>,
    pub seed_ratio_limit: Option<f64>,
    /// 0 跟随全局 / 1 单种覆盖 / 2 不限
    pub seed_ratio_mode: Option<i64>,
    pub queue_position: Option<i64>,
    pub files_wanted: Vec<i64>,
    pub files_unwanted: Vec<i64>,
    pub priority_high: Vec<i64>,
    pub priority_low: Vec<i64>,
    pub priority_normal: Vec<i64>,
    pub seed_idle_mode: Option<i64>,
    /// 分钟
    pub seed_idle_limit_min: Option<i64>,
}

/// 语义通用、但 Transmission RPC 库未封装的开关。
///
/// Groups 在 Transmission 里是带宽组（每个种子仅归属单个组，取首个/空数组清空）；
/// qBittorrent 映射为分类（单值，取第一个，空数组表示清空分类）。
#[derive(Debug, Clone, Default)]
pub struct TorrentFlagPatch {
    pub sequential_download: Option<bool>,
    pub groups: Vec<String>,
}

impl TorrentFlagPatch {
    /// 是否没有任何改动（避免无意义的上游请求）
    pub fn empty(&self) -> bool {
        self.sequential_download.is_none() && self.groups.is_empty()
    }
}

/// 添加种子时的可选参数（目前仅 qBittorrent 支持）。
/// 只有 [`models::Capabilities`] 中声明了对应 Add* 能力的驱动才消费这些字段。
#[derive(Debug, Clone, Default)]
pub struct AddTorrentOptions {
    /// 顺序下载
    pub sequential_download: bool,
    /// 首尾块优先下载
    pub first_last_piece_prio: bool,
    /// 添加时跳过哈希校验（做种模式）
    pub skip_hash_check: bool,
    /// 内容布局：空=客户端默认；Original / NoSubfolder / Subfolder
    pub content_layout: String,
    /// 单种下载限速（KiB/s，0=不限）
    pub download_limit: i64,
    /// 单种上传限速（KiB/s，0=不限）
    pub upload_limit: i64,
    /// 分类（需为下载器已有分类）
    pub category: String,
    /// 添加时重命名种子
    pub rename: String,
    /// 自动种子管理（开启后保存路径由下载器管理）
    pub auto_tmm: bool,
    /// 未完成下载目录（非空即启用 useDownloadPath）
    pub download_path: String,
    /// 停止条件：空=客户端默认；None / MetadataReceived / FilesChecked
    pub stop_condition: String,
    /// 添加到等待队列顶部
    pub add_to_top_of_queue: bool,
    /// 添加强制启动状态（qB 5.1+）
    pub forced: bool,
    /// 分享率上限：None=跟随客户端默认；-1 禁用；-2 跟随全局
    pub ratio_limit: Option<f64>,
    /// 做种时间上限（分钟）：None=默认；-1 禁用；-2 跟随全局
    pub seeding_time_limit: Option<i64>,
    /// 闲置做种时间上限（分钟）：None=默认；-1 禁用；-2 跟随全局
    pub inactive_seeding_time_limit: Option<i64>,
}

/// 会话配置修改请求（字段语义与 [`models::Session`] 对齐）。
#[derive(Debug, Clone, Default)]
pub struct SessionPatch {
    pub download_dir: Option<String>,
    /// KB/s
    pub speed_limit_down: Option<i64>,
    pub speed_limit_down_on: Option<bool>,
    /// KB/s
    pub speed_limit_up: Option<i64>,
    pub speed_limit_up_on: Option<bool>,
    /// KB/s
    pub alt_speed_down: Option<i64>,
    /// KB/s
    pub alt_speed_up: Option<i64>,
    pub alt_speed_enabled: Option<bool>,
    pub start_added: Option<bool>,
    pub peer_limit_global: Option<i64>,
    pub peer_limit_per_torrent: Option<i64>,
    pub pex_enabled: Option<bool>,
    pub dht_enabled: Option<bool>,
    pub lpd_enabled: Option<bool>,
    pub utp_enabled: Option<bool>,
    /// required / preferred / tolerated
    pub encryption: Option<String>,
    pub seed_ratio_limit: Option<f64>,
    pub seed_ratio_limited: Option<bool>,
    pub download_queue_enabled: Option<bool>,
    pub download_queue_size: Option<i64>,
    pub seed_queue_enabled: Option<bool>,
    pub seed_queue_size: Option<i64>,
    pub queue_stalled_enabled: Option<bool>,
    pub queue_stalled_minutes: Option<i64>,
    pub blocklist_enabled: Option<bool>,
    pub blocklist_url: Option<String>,
    pub port_forwarding_enabled: Option<bool>,
    pub incomplete_dir: Option<String>,
    pub incomplete_dir_enabled: Option<bool>,
    pub cache_size_mb: Option<i64>,
    pub alt_speed_time_enabled: Option<bool>,
    /// 自 0 点起的分钟数
    pub alt_speed_time_begin: Option<i64>,
    pub alt_speed_time_end: Option<i64>,
    pub alt_speed_time_day: Option<i64>,
    pub script_torrent_added_enabled: Option<bool>,
    pub script_torrent_added_filename: Option<String>,
    pub script_torrent_done_enabled: Option<bool>,
    pub script_torrent_done_filename: Option<String>,
    pub script_torrent_done_seeding_enabled: Option<bool>,
    pub script_torrent_done_seeding_filename: Option<String>,
    pub default_trackers: Vec<String>,
    pub rename_partial_files: Option<bool>,
    pub trash_original_torrent_files: Option<bool>,
    pub idle_seeding_limit_enabled: Option<bool>,
    pub idle_seeding_limit: Option<i64>,
    pub peer_port: Option<i64>,
    pub peer_port_random_on_start: Option<bool>,
    /// qB 下载器专属偏好补丁（键名与取值对齐 qBittorrent app/preferences）。
    /// 与上面的字段是两条互不干扰的通道：Transmission 驱动忽略 QB，
    /// qBittorrent 驱动忽略上面 Transmission 专属的项。
    pub qb: Option<Map<String, Value>>,
}

// ---------------------------------------------------------------------------
// Backend 抽象
// ---------------------------------------------------------------------------

/// 下载器后端。所有方法以种子 ID（i64）寻址，
/// 空 ids 切片在 Transmission 语义下表示「全部种子」。
#[async_trait]
pub trait Backend: Send + Sync {
    /// 下载器类型
    fn kind(&self) -> Kind;

    /// 能力自述
    fn capabilities(&self) -> models::Capabilities;

    /// 连通性检测，返回版本信息
    async fn ping(&self) -> Result<String, anyhow::Error>;

    // ---- 种子 ----

    async fn get_torrents(&self) -> Result<std::sync::Arc<Vec<models::Torrent>>, anyhow::Error>;

    /// 忽略读缓存强制拉取（写操作后的刷新必须走这里）
    async fn get_torrents_fresh(
        &self,
    ) -> Result<std::sync::Arc<Vec<models::Torrent>>, anyhow::Error>;

    async fn get_torrent_detail(&self, id: i64) -> Result<models::Torrent, anyhow::Error>;

    /// 每个种子关联的 Tracker 站点（站点维度过滤 / 做种策略）
    async fn get_torrent_sites(
        &self,
    ) -> Result<HashMap<i64, Vec<String>>, anyhow::Error>;

    /// 以 .torrent 文件内容添加，返回种子 ID。
    /// opts 为可选的下载器专属添加参数，不支持的驱动忽略。
    async fn add_torrent_by_file(
        &self,
        data: Vec<u8>,
        download_dir: String,
        paused: bool,
        labels: Vec<String>,
        priority: Option<i64>,
        files_wanted: Vec<i64>,
        files_unwanted: Vec<i64>,
        opts: Option<&AddTorrentOptions>,
    ) -> Result<i64, anyhow::Error>;

    /// 以 http(s) 链接或磁力链接添加，返回种子 ID。
    /// 下载器已接受链接但种子尚未出现在列表时，返回 ID 0 与 nil 错误，
    /// 表示已提交、稍后刷新列表可见，调用方不得当作失败重试。
    async fn add_torrent_by_url(
        &self,
        link: String,
        download_dir: String,
        paused: bool,
        labels: Vec<String>,
        priority: Option<i64>,
        opts: Option<&AddTorrentOptions>,
    ) -> Result<i64, anyhow::Error>;

    async fn start_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error>;

    /// 强制开始（忽略队列限制）
    async fn start_torrents_now(&self, ids: Vec<i64>) -> Result<(), anyhow::Error>;

    async fn stop_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error>;

    async fn verify_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error>;

    async fn reannounce_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error>;

    async fn remove_torrents(
        &self,
        ids: Vec<i64>,
        delete_data: bool,
    ) -> Result<(), anyhow::Error>;

    async fn set_torrent(
        &self,
        ids: Vec<i64>,
        patch: TorrentPatch,
    ) -> Result<(), anyhow::Error>;

    async fn set_torrent_flags(
        &self,
        ids: Vec<i64>,
        flags: TorrentFlagPatch,
    ) -> Result<(), anyhow::Error>;

    /// 迁移存储位置（move=false 时仅改指向）
    async fn set_torrent_location(
        &self,
        id: i64,
        location: String,
        r#move: bool,
    ) -> Result<(), anyhow::Error>;

    /// 队列排序：top / up / down / bottom
    async fn queue_move(
        &self,
        ids: Vec<i64>,
        direction: String,
    ) -> Result<(), anyhow::Error>;

    /// 重命名种子内文件 / 目录（path 为种子内相对路径）
    async fn rename_file(
        &self,
        id: i64,
        path: String,
        name: String,
    ) -> Result<(), anyhow::Error>;

    /// 批量替换 / 追加 Tracker，返回受影响数量与种子名
    async fn replace_tracker(
        &self,
        from: String,
        to: String,
        append_mode: bool,
    ) -> Result<(i64, Vec<String>), anyhow::Error>;

    // ---- 会话 ----

    async fn get_session(&self) -> Result<models::Session, anyhow::Error>;

    async fn set_session(&self, patch: SessionPatch) -> Result<(), anyhow::Error>;

    /// 设置界面字段自述；未提供自述的驱动返回空清单，界面回退到通用会话表单。
    async fn settings_schema(&self) -> Vec<SettingsSection>;

    async fn get_session_stats(&self) -> Result<models::SessionStats, anyhow::Error>;

    async fn test_port(&self) -> Result<bool, anyhow::Error>;

    async fn update_blocklist(&self) -> Result<i64, anyhow::Error>;

    /// 返回 (freeSpace, totalSize)
    async fn get_free_space(&self, path: String) -> Result<(i64, i64), anyhow::Error>;

    async fn get_session_groups(
        &self,
    ) -> Result<Vec<models::BandwidthGroup>, anyhow::Error>;

    async fn set_session_group(
        &self,
        name: String,
        fields: Map<String, Value>,
    ) -> Result<(), anyhow::Error>;

    async fn system_command(&self, action: String) -> Result<(), anyhow::Error>;

    /// 可选：Transmission 原始 RPC 透传（绕过库未封装的字段/方法）。
    /// 非 Transmission 驱动默认返回 [`ErrUnsupported`]，与 Go 的类型断言语义一致。
    async fn raw_call(
        &self,
        _method: &str,
        _args: Map<String, Value>,
    ) -> Result<Map<String, Value>, anyhow::Error> {
        Err(ErrUnsupported.into())
    }
}
