//! qBittorrent 偏好字段自述：键名、类型、枚举取值对齐 qBittorrent 5.x 的
//! `app/preferences`（GET）与 `app/setPreferences`（POST），分节对齐官方 WebUI Options。
//!
//! 界面只做「按类型渲染 + 按原生键读写」，不硬编码任何一条键。

use std::collections::HashMap;
use std::sync::LazyLock;

use anyhow::anyhow;
use parking_lot::Mutex;
use serde_json::{Map, Value};

use super::Client;
use crate::driver::{
    FIELD_BOOL, FIELD_FLOAT, FIELD_INT, FIELD_PATH, FIELD_SELECT, FIELD_STRING, FIELD_TEXT,
    FIELD_TIME, SETTING_ICON_ADVANCED, SETTING_ICON_BEHAVIOR, SETTING_ICON_BITTORRENT,
    SETTING_ICON_CONNECT, SETTING_ICON_DOWNLOAD, SETTING_ICON_RSS, SETTING_ICON_SPEED,
    SETTING_ICON_WEBUI,
};
use crate::driver::{SettingsField, SettingsOption, SettingsSection};

// ---------------------------------------------------------------------------
// 枚举取值常量
// ---------------------------------------------------------------------------

const PROTO_BOTH: i64 = 0;
const PROTO_TCP: i64 = 1;
const PROTO_UTP: i64 = 2;

const ENC_ALLOW: i64 = 0;
const ENC_REQUIRE: i64 = 1;
const ENC_DISABLE: i64 = 2;

const RATIO_STOP: i64 = 0;
const RATIO_REMOVE: i64 = 1;
const RATIO_SUPER: i64 = 2;
const RATIO_WIPE: i64 = 3;

const AUTO_DELETE_NEVER: i64 = 0;
const AUTO_DELETE_IF_ADDED: i64 = 1;
const AUTO_DELETE_ALWAYS: i64 = 2;

const DYNDNS_DYNDNS: i64 = 0;
const DYNDNS_NO_IP: i64 = 1;

const DISK_IO_DEFAULT: i64 = 0;
const DISK_IO_MMAP: i64 = 1;
const DISK_IO_POSIX: i64 = 2;
const DISK_IO_SIMPLE: i64 = 3;

const IO_OS_CACHE_OFF: i64 = 0;
const IO_OS_CACHE_ON: i64 = 1;
const IO_WRITE_THROUGH: i64 = 2;

const MIXED_PREFER_TCP: i64 = 0;
const MIXED_PEER_PROP: i64 = 1;

const SLOTS_FIXED: i64 = 0;
const SLOTS_RATE: i64 = 1;

const CHOKE_ROUND_ROBIN: i64 = 0;
const CHOKE_FASTEST: i64 = 1;
const CHOKE_ANTI_LEECH: i64 = 2;

// ---------------------------------------------------------------------------
// 构造助手
// ---------------------------------------------------------------------------

fn opt_int(v: i64, zh: &str, en: &str) -> SettingsOption {
    SettingsOption {
        value: v.to_string(),
        label: zh.to_string(),
        label_en: en.to_string(),
    }
}

fn opt_str(v: &str, zh: &str, en: &str) -> SettingsOption {
    SettingsOption {
        value: v.to_string(),
        label: zh.to_string(),
        label_en: en.to_string(),
    }
}

fn bool_opt(v: bool, zh: &str, en: &str) -> SettingsOption {
    SettingsOption {
        value: v.to_string(),
        label: zh.to_string(),
        label_en: en.to_string(),
    }
}

fn fb(key: &str, zh: &str, en: &str) -> SettingsField {
    SettingsField {
        key: key.to_string(),
        r#type: FIELD_BOOL.to_string(),
        label: zh.to_string(),
        label_en: en.to_string(),
        ..Default::default()
    }
}

fn fi(key: &str, zh: &str, en: &str, unit: &str) -> SettingsField {
    SettingsField {
        key: key.to_string(),
        r#type: FIELD_INT.to_string(),
        label: zh.to_string(),
        label_en: en.to_string(),
        unit: (!unit.is_empty()).then(|| unit.to_string()),
        ..Default::default()
    }
}

fn ff(key: &str, zh: &str, en: &str, unit: &str) -> SettingsField {
    SettingsField {
        key: key.to_string(),
        r#type: FIELD_FLOAT.to_string(),
        label: zh.to_string(),
        label_en: en.to_string(),
        unit: (!unit.is_empty()).then(|| unit.to_string()),
        ..Default::default()
    }
}

fn fs(key: &str, zh: &str, en: &str) -> SettingsField {
    SettingsField {
        key: key.to_string(),
        r#type: FIELD_STRING.to_string(),
        label: zh.to_string(),
        label_en: en.to_string(),
        ..Default::default()
    }
}

fn fpath(key: &str, zh: &str, en: &str) -> SettingsField {
    SettingsField {
        key: key.to_string(),
        r#type: FIELD_PATH.to_string(),
        label: zh.to_string(),
        label_en: en.to_string(),
        ..Default::default()
    }
}

fn ft(key: &str, zh: &str, en: &str) -> SettingsField {
    SettingsField {
        key: key.to_string(),
        r#type: FIELD_TEXT.to_string(),
        label: zh.to_string(),
        label_en: en.to_string(),
        ..Default::default()
    }
}

fn ftime(key: &str, zh: &str, en: &str) -> SettingsField {
    SettingsField {
        key: key.to_string(),
        r#type: FIELD_TIME.to_string(),
        label: zh.to_string(),
        label_en: en.to_string(),
        ..Default::default()
    }
}

fn fenum(key: &str, zh: &str, en: &str, opts: Vec<SettingsOption>) -> SettingsField {
    SettingsField {
        key: key.to_string(),
        r#type: FIELD_SELECT.to_string(),
        label: zh.to_string(),
        label_en: en.to_string(),
        options: Some(opts),
        value_type: Some(FIELD_INT.to_string()),
        ..Default::default()
    }
}

fn fenum_str(key: &str, zh: &str, en: &str, opts: Vec<SettingsOption>) -> SettingsField {
    SettingsField {
        key: key.to_string(),
        r#type: FIELD_SELECT.to_string(),
        label: zh.to_string(),
        label_en: en.to_string(),
        options: Some(opts),
        value_type: Some(FIELD_STRING.to_string()),
        ..Default::default()
    }
}

fn fenum_bool(key: &str, zh: &str, en: &str, opts: Vec<SettingsOption>) -> SettingsField {
    SettingsField {
        key: key.to_string(),
        r#type: FIELD_SELECT.to_string(),
        label: zh.to_string(),
        label_en: en.to_string(),
        options: Some(opts),
        value_type: Some(FIELD_BOOL.to_string()),
        ..Default::default()
    }
}

fn rng(mut f: SettingsField, min: i64, max: i64) -> SettingsField {
    f.min = Some(min);
    f.max = Some(max);
    f
}

fn scale(mut f: SettingsField, s: i64) -> SettingsField {
    f.scale = Some(s);
    f
}

fn hint(mut f: SettingsField, zh: &str, en: &str) -> SettingsField {
    f.hint = Some(zh.to_string());
    f.hint_en = Some(en.to_string());
    f
}

fn secret(mut f: SettingsField) -> SettingsField {
    f.secret = Some(true);
    f
}

fn write_only(mut f: SettingsField) -> SettingsField {
    f.write_only = Some(true);
    f
}

fn read_only(mut f: SettingsField) -> SettingsField {
    f.read_only = Some(true);
    f
}

fn danger(mut f: SettingsField) -> SettingsField {
    f.danger = Some(true);
    f
}

// ---------------------------------------------------------------------------
// 版本形态
// ---------------------------------------------------------------------------

/// 远端 qBittorrent 偏好键的版本形态。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum PrefFlavor {
    /// 4.x：start_paused_enabled；5.3 改名前的键。
    V4,
    /// 5.0 - 5.2：add_stopped_enabled；5.3 改名前的键。
    V5Legacy,
    /// 5.3+（WebAPI 2.16+）：新备份/SMTP/分享限制等键。
    V53,
}

impl Client {
    /// 判定远端偏好键形态；探测失败回退旧版（保守写旧键）。
    pub(crate) async fn pref_flavor(&self) -> PrefFlavor {
        if let Ok(true) = self.webapi_at_least(2, 16).await {
            return PrefFlavor::V53;
        }
        if let Ok(true) = self.server_major_at_least(5).await {
            return PrefFlavor::V5Legacy;
        }
        PrefFlavor::V4
    }
}

// ---------------------------------------------------------------------------
// 自述表
// ---------------------------------------------------------------------------

fn base_schema() -> Vec<SettingsSection> {
    vec![
        SettingsSection {
            key: "behavior".to_string(),
            label: "行为".to_string(),
            label_en: "Behavior".to_string(),
            icon: Some(SETTING_ICON_BEHAVIOR.to_string()),
            fields: vec![
                fb("confirm_torrent_deletion", "删除种子时提示确认", "Confirm when deleting torrents"),
                fb("confirm_torrent_recheck", "重新校验种子时提示确认", "Confirm torrent recheck"),
                fb("recheck_completed_torrents", "下载完成后自动重新校验", "Recheck torrents on completion"),
                fb("performance_warning", "记录性能告警", "Log performance warnings"),
                fb("status_bar_external_ip", "状态栏显示外部 IP", "Show external IP in status bar"),
                fb("file_log_enabled", "启用日志文件", "Enable log file"),
                fs("file_log_path", "日志文件路径", "Log file path"),
                rng(fi("file_log_max_size", "当大于指定大小时备份日志文件", "Backup the log file after", "KiB"), 1, 1_024_000),
                fb("file_log_backup_enabled", "启用日志文件备份", "Backup the log file"),
                fb("file_log_delete_old", "删除早于指定时间的备份日志文件", "Delete backup logs older than"),
                rng(fi("file_log_age", "备份日志保留时长", "Backup log retention", ""), 1, 365),
                fenum("file_log_age_type", "保留时长单位", "Retention unit", vec![
                    opt_int(0, "天", "days"),
                    opt_int(1, "月", "months"),
                    opt_int(2, "年", "years"),
                ]),
            ],
        },
        SettingsSection {
            key: "downloads".to_string(),
            label: "下载".to_string(),
            label_en: "Downloads".to_string(),
            icon: Some(SETTING_ICON_DOWNLOAD.to_string()),
            fields: vec![
                fenum_str("torrent_content_layout", "种子内容布局", "Torrent content layout", vec![
                    opt_str("Original", "原始（种子内结构）", "Original"),
                    opt_str("Subfolder", "创建子文件夹", "Create subfolder"),
                    opt_str("NoSubfolder", "不创建子文件夹", "Don't create subfolder"),
                ]),
                fenum_str("torrent_stop_condition", "种子停止条件", "Torrent stop condition", vec![
                    opt_str("None", "不停止", "None"),
                    opt_str("MetadataReceived", "已收到元数据", "Metadata received"),
                    opt_str("FilesChecked", "文件校验完成", "Files checked"),
                ]),
                fb("add_to_top_of_queue", "新种子加入队列顶部", "Add to top of queue"),
                fb("add_stopped_enabled", "添加后不自动开始下载", "Do not start the download automatically"),
                fb("merge_trackers", "合并 Tracker 到已有种子", "Merge trackers to existing torrent"),
                fenum("auto_delete_mode", "添加完成后删除 .torrent 文件", "Delete .torrent files afterwards", vec![
                    opt_int(AUTO_DELETE_NEVER, "从不", "Never"),
                    opt_int(AUTO_DELETE_IF_ADDED, "成功添加后", "If added"),
                    opt_int(AUTO_DELETE_ALWAYS, "总是", "Always"),
                ]),
                fb("preallocate_all", "为所有文件预分配磁盘空间", "Pre-allocate disk space for all files"),
                fb("incomplete_files_ext", "为不完整的文件添加扩展名 .!qB", "Append .!qB extension to incomplete files"),
                fb("use_unwanted_folder", "将未选中的文件保留在 \".unwanted\" 文件夹中", "Keep unselected files in \".unwanted\" folder"),
                fenum_bool("auto_tmm_enabled", "默认种子管理模式", "Default Torrent Management Mode", vec![
                    bool_opt(false, "手动", "Manual"),
                    bool_opt(true, "自动", "Automatic"),
                ]),
                fenum_bool("torrent_changed_tmm_enabled", "种子分类变化时", "When Torrent Category changed", vec![
                    bool_opt(true, "重新定位种子", "Relocate torrent"),
                    bool_opt(false, "切换种子到手动模式", "Switch torrent to Manual Mode"),
                ]),
                fenum_bool("save_path_changed_tmm_enabled", "默认保存路径变化时", "When Default Save Path changed", vec![
                    bool_opt(true, "重新定位受影响的种子", "Relocate affected torrents"),
                    bool_opt(false, "切换受影响的种子到手动模式", "Switch affected torrents to Manual Mode"),
                ]),
                fenum_bool("category_changed_tmm_enabled", "分类保存路径变化时", "When Category Save Path changed", vec![
                    bool_opt(true, "重新定位受影响的种子", "Relocate affected torrents"),
                    bool_opt(false, "切换受影响的种子到手动模式", "Switch affected torrents to Manual Mode"),
                ]),
                hint(fb("use_category_paths_in_manual_mode", "手动模式下使用分类路径", "Use Category paths in Manual Mode"),
                    "相对保存路径按对应分类路径解析，而非默认路径", "Resolve relative Save Path against the category path instead of the default one"),
                fpath("save_path", "默认保存路径", "Default Save Path"),
                fb("temp_path_enabled", "保存未完成的种子到", "Keep incomplete torrents in"),
                fpath("temp_path", "未完成文件目录", "Incomplete files path"),
                hint(fpath("export_dir", "复制 .torrent 文件到", "Copy .torrent files to"),
                    "留空表示不导出", "Leave empty to disable"),
                hint(fpath("export_dir_fin", "复制已完成下载的 .torrent 文件到", "Copy .torrent files for finished downloads to"),
                    "留空表示不导出", "Leave empty to disable"),
                fb("excluded_file_names_enabled", "排除的文件名", "Excluded file names"),
                hint(ft("excluded_file_names", "排除的文件名（每行一个）", "Excluded file names (one per line)"),
                    "支持通配符，如 *.exe", "Wildcards are supported, e.g. *.exe"),
                fb("mail_notification_enabled", "下载完成时发送电子邮件通知", "Email notification upon download completion"),
                fs("mail_notification_sender", "发件人", "From"),
                fs("mail_notification_email", "收件人", "To"),
                fs("mail_notification_smtp", "SMTP 服务器", "SMTP server"),
                fb("mail_notification_ssl_enabled", "此服务器需要安全连接（SSL）", "This server requires a secure connection (SSL)"),
                fb("mail_notification_auth_enabled", "认证", "Authentication"),
                fs("mail_notification_username", "用户名", "Username"),
                secret(fs("mail_notification_password", "密码", "Password")),
                fb("autorun_on_torrent_added_enabled", "添加种子时运行", "Run on torrent added"),
                fs("autorun_on_torrent_added_program", "添加时运行的程序", "Program to run on torrent added"),
                fb("autorun_enabled", "种子完成时运行", "Run on torrent finished"),
                fs("autorun_program", "完成时运行的程序", "Program to run on torrent finished"),
            ],
        },
        SettingsSection {
            key: "connection".to_string(),
            label: "连接".to_string(),
            label_en: "Connection".to_string(),
            icon: Some(SETTING_ICON_CONNECT.to_string()),
            fields: vec![
                fenum("bittorrent_protocol", "Peer 连接协议", "Peer connection protocol", vec![
                    opt_int(PROTO_BOTH, "TCP 和 µTP", "TCP and µTP"),
                    opt_int(PROTO_TCP, "仅 TCP", "TCP only"),
                    opt_int(PROTO_UTP, "仅 µTP", "µTP only"),
                ]),
                hint(rng(fi("listen_port", "传入连接使用的端口", "Port used for incoming connections", ""), 0, 65535),
                    "设为 0 由系统自动选择未占用端口", "Set to 0 to let your system pick an unused port"),
                fb("upnp", "使用路由器的 UPnP / NAT-PMP 端口转发", "Use UPnP / NAT-PMP port forwarding from my router"),
                hint(rng(fi("max_connec", "全局最大连接数", "Global maximum number of connections", ""), 0, 100_000),
                    "0 表示不限制", "0 means unlimited"),
                rng(fi("max_connec_per_torrent", "单种最大连接数", "Maximum number of connections per torrent", ""), 0, 100_000),
                hint(rng(fi("max_uploads", "全局最大上传窗口数", "Global maximum number of upload slots", ""), 0, 100_000),
                    "0 表示不限制", "0 means unlimited"),
                rng(fi("max_uploads_per_torrent", "单种最大上传窗口数", "Maximum number of upload slots per torrent", ""), 0, 100_000),
                fb("i2p_enabled", "启用 I2P", "Enable I2P"),
                fs("i2p_address", "I2P 主机", "I2P host"),
                rng(fi("i2p_port", "I2P 端口", "I2P port", ""), 0, 65535),
                hint(fb("i2p_mixed_mode", "混合模式", "Mixed mode"),
                    "启用后 I2P 种子也会从其他来源获取 Peer 并连接普通 IP，不再提供匿名保护",
                    "I2P torrents may also get peers from other sources than the tracker and connect to regular IPs, providing no anonymization"),
                rng(fi("i2p_inbound_quantity", "I2P 入站隧道数", "I2P inbound quantity", ""), 1, 16),
                rng(fi("i2p_outbound_quantity", "I2P 出站隧道数", "I2P outbound quantity", ""), 1, 16),
                rng(fi("i2p_inbound_length", "I2P 入站隧道长度", "I2P inbound length", ""), 0, 7),
                rng(fi("i2p_outbound_length", "I2P 出站隧道长度", "I2P outbound length", ""), 0, 7),
                fenum_str("proxy_type", "代理类型", "Proxy type", vec![
                    opt_str("None", "不使用", "(None)"),
                    opt_str("SOCKS4", "SOCKS4", "SOCKS4"),
                    opt_str("SOCKS5", "SOCKS5", "SOCKS5"),
                    opt_str("HTTP", "HTTP", "HTTP"),
                ]),
                fs("proxy_ip", "代理主机", "Proxy host"),
                rng(fi("proxy_port", "代理端口", "Proxy port", ""), 0, 65535),
                fb("proxy_auth_enabled", "代理需要认证", "Proxy requires authentication"),
                fs("proxy_username", "代理用户名", "Proxy username"),
                secret(fs("proxy_password", "代理密码", "Proxy password")),
                fb("proxy_hostname_lookup", "经代理解析主机名", "Perform hostname lookup via proxy"),
                fb("proxy_bittorrent", "使用代理处理 BitTorrent 流量", "Use proxy for BitTorrent purposes"),
                hint(fb("proxy_peer_connections", "使用代理建立 Peer 连接", "Use proxy for peer connections"),
                    "uTP 连接无法经代理，会直接建立", "uTP connections ignore the proxy and are made directly"),
                fb("proxy_rss", "使用代理获取 RSS", "Use proxy for RSS purposes"),
                fb("proxy_misc", "使用代理获取其他内容", "Use proxy for general purposes"),
                fb("ip_filter_enabled", "启用 IP 过滤", "Enable IP filtering"),
                hint(fs("ip_filter_path", "IP 过滤规则文件", "Filter path"),
                    "qBittorrent 服务端本地路径", "Path on the qBittorrent host"),
                fb("ip_filter_trackers", "匹配 Tracker", "Apply to trackers"),
                ft("banned_IPs", "手动屏蔽 IP 地址（每行一个）", "Manually banned IP addresses (one per line)"),
            ],
        },
        SettingsSection {
            key: "speed".to_string(),
            label: "速度".to_string(),
            label_en: "Speed".to_string(),
            icon: Some(SETTING_ICON_SPEED.to_string()),
            fields: vec![
                hint(scale(fi("dl_limit", "全局下载限速", "Global download rate limit", "KiB/s"), 1024),
                    "0 表示不限制", "0 means unlimited"),
                hint(scale(fi("up_limit", "全局上传限速", "Global upload rate limit", "KiB/s"), 1024),
                    "0 表示不限制", "0 means unlimited"),
                hint(scale(fi("alt_dl_limit", "备用下载限速", "Alternative download rate limit", "KiB/s"), 1024),
                    "0 表示不限制", "0 means unlimited"),
                hint(scale(fi("alt_up_limit", "备用上传限速", "Alternative upload rate limit", "KiB/s"), 1024),
                    "0 表示不限制", "0 means unlimited"),
                fb("scheduler_enabled", "按计划启用备用限速", "Schedule the use of alternative rate limits"),
                ftime("schedule_from", "计划开始时刻", "Schedule from"),
                ftime("schedule_to", "计划结束时刻", "Schedule to"),
                fenum("scheduler_days", "计划生效日", "When", vec![
                    opt_int(0, "每天", "Every day"),
                    opt_int(1, "工作日", "Weekdays"),
                    opt_int(2, "周末", "Weekends"),
                    opt_int(3, "周一", "Monday"),
                    opt_int(4, "周二", "Tuesday"),
                    opt_int(5, "周三", "Wednesday"),
                    opt_int(6, "周四", "Thursday"),
                    opt_int(7, "周五", "Friday"),
                    opt_int(8, "周六", "Saturday"),
                    opt_int(9, "周日", "Sunday"),
                ]),
                fb("limit_utp_rate", "对 µTP 协议应用限速", "Apply rate limit to µTP protocol"),
                fb("limit_tcp_overhead", "限速计入传输开销", "Apply rate limit to transport overhead"),
                fb("limit_lan_peers", "局域网 Peer 也计入限速", "Apply rate limit to peers on LAN"),
            ],
        },
        SettingsSection {
            key: "bittorrent".to_string(),
            label: "BitTorrent".to_string(),
            label_en: "BitTorrent".to_string(),
            icon: Some(SETTING_ICON_BITTORRENT.to_string()),
            fields: vec![
                fb("dht", "启用 DHT (去中心化网络) 以找到更多用户", "Enable DHT (decentralized network) to find more peers"),
                fb("pex", "启用用户交换 (PeX) 以找到更多用户", "Enable Peer Exchange (PeX) to find more peers"),
                fb("lsd", "启用本地用户发现以找到更多用户", "Enable Local Peer Discovery to find more peers"),
                fenum("encryption", "加密模式", "Encryption mode", vec![
                    opt_int(ENC_ALLOW, "允许加密", "Allow encryption"),
                    opt_int(ENC_REQUIRE, "强制加密", "Require encryption"),
                    opt_int(ENC_DISABLE, "禁用加密", "Disable encryption"),
                ]),
                fb("anonymous_mode", "启用匿名模式", "Enable anonymous mode"),
                rng(fi("max_active_checking_torrents", "最大活跃检查种子数", "Max active checking torrents", ""), -1, 10_000),
                fb("queueing_enabled", "种子排队", "Torrent Queueing"),
                hint(rng(fi("max_active_downloads", "最大同时下载数", "Maximum active downloads", ""), -1, 10_000),
                    "-1 表示不限制", "-1 means unlimited"),
                hint(rng(fi("max_active_uploads", "最大同时做种数", "Maximum active uploads", ""), -1, 10_000),
                    "-1 表示不限制", "-1 means unlimited"),
                hint(rng(fi("max_active_torrents", "最大同时活动种子数", "Maximum active torrents", ""), -1, 10_000),
                    "-1 表示不限制", "-1 means unlimited"),
                fb("dont_count_slow_torrents", "慢速种子不计入限制内", "Do not count slow torrents in these limits"),
                scale(fi("slow_torrent_dl_rate_threshold", "下载速率阈值", "Download rate threshold", "KiB/s"), 1024),
                scale(fi("slow_torrent_ul_rate_threshold", "上传速率阈值", "Upload rate threshold", "KiB/s"), 1024),
                rng(fi("slow_torrent_inactive_timer", "种子非活动计时器", "Torrent inactivity timer", "seconds"), 0, 1 << 20),
                fb("max_ratio_enabled", "当分享率达到", "When ratio reaches"),
                hint(ff("max_ratio", "分享率上限", "Share ratio limit", ""),
                    "-1 表示不限制", "-1 means unlimited"),
                fb("max_seeding_time_enabled", "达到总做种时间时", "When total seeding time reaches"),
                hint(rng(fi("max_seeding_time", "做种时长上限", "Seeding time limit", "minutes"), -1, 1 << 20),
                    "-1 表示不限制", "-1 means unlimited"),
                fb("max_inactive_seeding_time_enabled", "达到不活跃做种时间时", "When inactive seeding time reaches"),
                hint(rng(fi("max_inactive_seeding_time", "闲置做种时长上限", "Inactive seeding time limit", "minutes"), -1, 1 << 20),
                    "-1 表示不限制", "-1 means unlimited"),
                hint(fenum("max_ratio_act", "达到上述任一上限时", "When any of the above limits are reached", vec![
                    opt_int(RATIO_STOP, "停止种子", "Stop torrent"),
                    opt_int(RATIO_REMOVE, "删除种子", "Remove torrent"),
                    opt_int(RATIO_WIPE, "删除种子及所属文件", "Remove torrent and its files"),
                    opt_int(RATIO_SUPER, "为种子启用超级做种", "Enable super seeding for torrent"),
                ]),
                    "分享率 / 做种时长 / 闲置做种时长任一触顶后执行所选动作",
                    "Runs the selected action once the share ratio, seeding time or inactive seeding time limit is hit"),
                fb("add_trackers_enabled", "自动为下载添加以下 Tracker", "Automatically append these trackers to new downloads"),
                ft("add_trackers", "Tracker 列表（每行一个）", "Tracker list (one per line)"),
                fb("add_trackers_from_url_enabled", "自动为下载添加订阅地址中的 Tracker", "Automatically append trackers from URL to new downloads"),
                fs("add_trackers_url", "订阅地址", "URL"),
                read_only(ft("add_trackers_url_list", "获取到的 Tracker", "Fetched trackers")),
            ],
        },
        SettingsSection {
            key: "rss".to_string(),
            label: "RSS".to_string(),
            label_en: "RSS".to_string(),
            icon: Some(SETTING_ICON_RSS.to_string()),
            fields: vec![
                fb("rss_processing_enabled", "启用 RSS 抓取", "Enable fetching RSS feeds"),
                rng(fi("rss_refresh_interval", "订阅刷新间隔", "Feeds refresh interval", "min"), 1, 1 << 20),
                rng(fi("rss_fetch_delay", "相同主机请求延迟", "Same host request delay", "sec"), 0, 1 << 20),
                rng(fi("rss_max_articles_per_feed", "每个订阅最多保留文章数", "Maximum number of articles per feed", ""), 0, 1 << 20),
                fb("rss_auto_downloading_enabled", "启用 RSS 种子自动下载", "Enable auto downloading of RSS torrents"),
                fb("rss_download_repack_proper_episodes", "下载 REPACK / PROPER 剧集", "Download REPACK/PROPER episodes"),
                ft("rss_smart_episode_filters", "过滤规则（每行一条）", "Filters (one per line)"),
            ],
        },
        SettingsSection {
            key: "webui".to_string(),
            label: "WebUI".to_string(),
            label_en: "WebUI".to_string(),
            icon: Some(SETTING_ICON_WEBUI.to_string()),
            fields: vec![
                danger(fs("web_ui_address", "监听地址", "IP address")),
                danger(rng(fi("web_ui_port", "监听端口", "Port", ""), 1, 65535)),
                fb("web_ui_upnp", "使用路由器的 UPnP / NAT-PMP 转发端口", "Use UPnP / NAT-PMP to forward the port from my router"),
                danger(fb("use_https", "启用 HTTPS", "Use HTTPS instead of HTTP")),
                danger(fs("web_ui_https_cert_path", "证书", "Certificate")),
                danger(fs("web_ui_https_key_path", "私钥", "Key")),
                danger(fs("web_ui_username", "用户名", "Username")),
                danger(write_only(secret(fs("web_ui_password", "密码", "Password")))),
                read_only(fs("web_ui_api_key", "API 密钥（本应用中即连接时填写的密码）", "API key (in this app: the password entered when connecting)")),
                danger(fb("bypass_local_auth", "本机客户端免认证", "Bypass authentication for clients on localhost")),
                fb("bypass_auth_subnet_whitelist_enabled", "白名单网段的客户端免认证", "Bypass authentication for clients in whitelisted IP subnets"),
                hint(ft("bypass_auth_subnet_whitelist", "免认证网段（每行一个）", "Whitelisted IP subnets (one per line)"),
                    "示例：172.17.32.0/24, fdff:ffff:c8::/40", "Example: 172.17.32.0/24, fdff:ffff:c8::/40"),
                hint(rng(fi("web_ui_max_auth_fail_count", "连续失败多少次后封禁客户端", "Ban client after consecutive failures", ""), 0, 10_000),
                    "0 表示不封禁", "0 disables banning"),
                rng(fi("web_ui_ban_duration", "封禁时长", "Ban for", "sec"), 1, 1 << 24),
                rng(fi("web_ui_session_timeout", "会话超时", "Session timeout", "sec"), 0, 1 << 24),
                fb("alternative_webui_enabled", "使用备选 WebUI", "Use alternative WebUI"),
                fs("alternative_webui_path", "文件路径", "Files location"),
                fb("web_ui_clickjacking_protection_enabled", "启用点击劫持保护", "Enable clickjacking protection"),
                fb("web_ui_csrf_protection_enabled", "启用跨站请求伪造（CSRF）保护", "Enable Cross-Site Request Forgery (CSRF) protection"),
                fb("web_ui_secure_cookie_enabled", "启用 cookie 安全标志（需要 HTTPS 或本地连接）", "Enable cookie Secure flag (requires HTTPS or localhost connection)"),
                fb("web_ui_host_header_validation_enabled", "启用 Host 头校验", "Enable Host header validation"),
                hint(ft("web_ui_domain_list", "服务器域名（每行一个）", "Server domains (one per line)"),
                    "用 ';' 分隔多个条目，可使用通配符 '*'", "Use ';' to split multiple entries. Can use wildcard '*'"),
                fb("web_ui_use_custom_http_headers_enabled", "添加自定义 HTTP 头", "Add custom HTTP headers"),
                hint(ft("web_ui_custom_http_headers", "自定义 HTTP 头", "Custom HTTP headers"),
                    "每行一个「Header: value」", "Header: value pairs, one per line"),
                fb("web_ui_reverse_proxy_enabled", "启用反向代理支持", "Enable reverse proxy support"),
                hint(fs("web_ui_reverse_proxies_list", "受信任的代理列表", "Trusted proxies list"),
                    "填写反向代理 IP（或子网，如 0.0.0.0/24）以采用 X-Forwarded-For 中的客户端地址；用 ';' 分隔多个条目",
                    "Reverse proxy IPs (or subnets, e.g. 0.0.0.0/24) whose X-Forwarded-For client address is trusted; use ';' to split multiple entries"),
                fb("dyndns_enabled", "更新我的动态域名", "Update my dynamic domain name"),
                fenum("dyndns_service", "动态 DNS 服务商", "Service", vec![
                    opt_int(DYNDNS_DYNDNS, "DynDNS", "DynDNS"),
                    opt_int(DYNDNS_NO_IP, "NO-IP", "NO-IP"),
                ]),
                fs("dyndns_domain", "域名", "Domain name"),
                fs("dyndns_username", "用户名", "Username"),
                secret(fs("dyndns_password", "密码", "Password")),
            ],
        },
        SettingsSection {
            key: "advanced".to_string(),
            label: "高级".to_string(),
            label_en: "Advanced".to_string(),
            icon: Some(SETTING_ICON_ADVANCED.to_string()),
            fields: vec![
                hint(fenum_str("resume_data_storage_type", "续传数据存储类型", "Resume data storage type", vec![
                    opt_str("Legacy", "Fastresume 文件", "Fastresume files"),
                    opt_str("SQLite", "SQLite 数据库（实验性）", "SQLite database (experimental)"),
                ]),
                    "修改后需要重启 qBittorrent", "Requires a qBittorrent restart"),
                fenum_str("torrent_content_remove_option", "删除种子内容的方式", "Torrent content removing mode", vec![
                    opt_str("Delete", "永久删除文件", "Delete files permanently"),
                    opt_str("MoveToTrash", "移入回收站（如可用）", "Move files to trash (if possible)"),
                ]),
                rng(fi("memory_working_set_limit", "物理内存（RAM）占用上限", "Physical memory (RAM) usage limit", "MiB"), 0, 1 << 20),
                fs("current_network_interface", "网络接口", "Network interface"),
                read_only(fs("current_interface_name", "当前接口名称", "Interface name")),
                hint(fs("current_interface_address", "可选：绑定的 IP 地址", "Optional IP address to bind to"),
                    "留空表示自动", "Leave empty for any"),
                rng(fi("save_resume_data_interval", "保存续传数据间隔", "Save resume data interval", "min"), 1, 1 << 20),
                rng(fi("save_statistics_interval", "保存统计信息间隔", "Save statistics interval", "min"), 1, 1 << 20),
                hint(rng(fi("torrent_file_size_limit", ".torrent 文件大小上限", ".torrent file size limit", "MiB"), 0, 1 << 20),
                    "超过则拒绝添加", "Reject larger torrents"),
                hint(fs("app_instance_name", "自定义应用实例名称", "Customize application instance name"),
                    "会追加到窗口标题，便于区分多个实例", "Appended to the window title to distinguish instances"),
                rng(fi("refresh_interval", "界面刷新间隔", "Refresh interval", "ms"), 100, 60_000),
                fb("resolve_peer_host_names", "解析 Peer 主机名", "Resolve peer host names"),
                fb("resolve_peer_countries", "解析 Peer 国家/地区", "Resolve peer countries"),
                fb("reannounce_when_address_changed", "IP 或端口变化时向所有 Tracker 重新汇报", "Reannounce to all trackers when IP or port changed"),
                fb("enable_embedded_tracker", "启用内置 Tracker", "Enable embedded tracker"),
                rng(fi("embedded_tracker_port", "内置 Tracker 端口", "Embedded tracker port", ""), 1, 65535),
                fb("embedded_tracker_port_forwarding", "为内置 Tracker 启用端口转发", "Enable port forwarding for embedded tracker"),
                fb("mark_of_the_web", "为下载的文件启用 Mark-of-the-Web（MOTW）（需要 macOS 或 Windows）", "Enable Mark-of-the-Web (MOTW) for downloaded files (require macOS or Windows)"),
                fb("ignore_ssl_errors", "忽略 SSL 错误", "Ignore SSL errors"),
                hint(fs("python_executable_path", "Python 可执行文件路径（可能需要重启）", "Python executable path (may require restart)"),
                    "留空则自动探测", "Auto detect if empty"),
                rng(fi("bdecode_depth_limit", "bdecode 嵌套深度上限", "Bdecode depth limit", ""), 0, 1 << 20),
                rng(fi("bdecode_token_limit", "bdecode 令牌数量上限", "Bdecode token limit", ""), 0, 1 << 30),
                rng(fi("async_io_threads", "异步 IO 线程数", "Asynchronous I/O threads", ""), 0, 1024),
                rng(fi("hashing_threads", "散列线程数", "Hashing threads", ""), 0, 1024),
                rng(fi("file_pool_size", "文件句柄池大小", "File pool size", ""), 1, 1 << 20),
                rng(fi("checking_memory_use", "校验时内存占用上限", "Outstanding memory when checking torrents", "MiB"), 0, 1 << 20),
                rng(fi("disk_cache", "磁盘缓存", "Disk cache", "MiB"), -1, 1 << 20),
                rng(fi("disk_cache_ttl", "磁盘缓存过期间隔", "Disk cache expiry interval", "sec"), 0, 1 << 24),
                rng(fi("disk_queue_size", "磁盘队列大小", "Disk queue size", "KiB"), 0, 1 << 24),
                fenum("disk_io_type", "磁盘 IO 类型（需要重启）", "Disk IO type (requires restart)", vec![
                    opt_int(DISK_IO_DEFAULT, "默认", "Default"),
                    opt_int(DISK_IO_MMAP, "内存映射文件", "Memory mapped files"),
                    opt_int(DISK_IO_POSIX, "遵循 POSIX", "POSIX-compliant"),
                    opt_int(DISK_IO_SIMPLE, "简单预读/预写", "Simple pread/pwrite"),
                ]),
                fenum("disk_io_read_mode", "磁盘 IO 读取模式", "Disk IO read mode", vec![
                    opt_int(IO_OS_CACHE_OFF, "禁用操作系统缓存", "Disable OS cache"),
                    opt_int(IO_OS_CACHE_ON, "启用操作系统缓存", "Enable OS cache"),
                ]),
                fenum("disk_io_write_mode", "磁盘 IO 写入模式", "Disk IO write mode", vec![
                    opt_int(IO_OS_CACHE_OFF, "禁用操作系统缓存", "Disable OS cache"),
                    opt_int(IO_OS_CACHE_ON, "启用操作系统缓存", "Enable OS cache"),
                    opt_int(IO_WRITE_THROUGH, "连续写入", "Write-through"),
                ]),
                fb("enable_coalesce_read_write", "合并读写", "Coalesce reads & writes"),
                fb("enable_piece_extent_affinity", "启用相连分块下载模式", "Use piece extent affinity"),
                fb("enable_upload_suggestions", "发送分块上传建议", "Send upload piece suggestions"),
                rng(fi("send_buffer_watermark", "发送缓冲区上限", "Send buffer watermark", "KiB"), 0, 1 << 20),
                rng(fi("send_buffer_low_watermark", "发送缓冲区下限", "Send buffer low watermark", "KiB"), 0, 1 << 20),
                rng(fi("send_buffer_watermark_factor", "发送缓冲区增长系数", "Send buffer watermark factor", "%"), 50, 500),
                rng(fi("connection_speed", "每秒传出连接数", "Outgoing connections per second", ""), 0, 1 << 10),
                hint(rng(fi("socket_send_buffer_size", "Socket 发送缓冲区大小", "Socket send buffer size", "KiB"), 0, 1 << 20),
                    "0 表示使用系统默认值", "0 uses the system default"),
                hint(rng(fi("socket_receive_buffer_size", "Socket 接收缓冲区大小", "Socket receive buffer size", "KiB"), 0, 1 << 20),
                    "0 表示使用系统默认值", "0 uses the system default"),
                rng(fi("socket_backlog_size", "Socket 积压队列大小", "Socket backlog size", ""), 1, 1 << 20),
                hint(rng(fi("outgoing_ports_min", "出站端口（下限）", "Outgoing ports (Min)", ""), 0, 65535),
                    "0 表示禁用", "0 disables it"),
                hint(rng(fi("outgoing_ports_max", "出站端口（上限）", "Outgoing ports (Max)", ""), 0, 65535),
                    "0 表示禁用", "0 disables it"),
                hint(rng(fi("upnp_lease_duration", "UPnP 租约时长", "UPnP lease duration", "sec"), 0, 1 << 24),
                    "0 表示永久租约", "0 means a permanent lease"),
                hint(rng(fi("peer_tos", "Peer 连接使用的差分服务代码点（DSCP）", "Differentiated Services Code Point (DSCP) for connections to peers", ""), -1, 63),
                    "用于 QoS 流量分类", "Used for QoS classification"),
                fenum("utp_tcp_mixed_mode", "µTP-TCP 混合模式策略", "µTP-TCP mixed mode algorithm", vec![
                    opt_int(MIXED_PREFER_TCP, "优先使用 TCP", "Prefer TCP"),
                    opt_int(MIXED_PEER_PROP, "按 Peer 比重（抑制 TCP）", "Peer proportional (throttles TCP)"),
                ]),
                rng(fi("hostname_cache_ttl", "内部主机名解析缓存过期时间", "Internal hostname resolver cache expiry interval", "sec"), 0, 1 << 24),
                fb("idn_support_enabled", "支持国际化域名（IDN）", "Support internationalized domain name (IDN)"),
                fb("enable_multi_connections_from_same_ip", "允许来自同一 IP 地址的多条连接", "Allow multiple connections from the same IP address"),
                fb("validate_https_tracker_certificate", "校验 HTTPS Tracker 证书", "Validate HTTPS tracker certificate"),
                hint(fb("ssrf_mitigation", "服务器端请求伪造（SSRF）缓解", "Server-side request forgery (SSRF) mitigation"),
                    "缓解服务器端请求伪造攻击", "Mitigates server-side request forgery attacks"),
                fb("block_peers_on_privileged_ports", "禁止连接特权端口上的 Peer", "Disallow connection to peers on privileged ports"),
                fenum("upload_slots_behavior", "上传窗口策略", "Upload slots behavior", vec![
                    opt_int(SLOTS_FIXED, "固定窗口数", "Fixed slots"),
                    opt_int(SLOTS_RATE, "基于上传速度", "Upload rate based"),
                ]),
                fenum("upload_choking_algorithm", "上传连接策略", "Upload choking algorithm", vec![
                    opt_int(CHOKE_ROUND_ROBIN, "轮流上传", "Round-robin"),
                    opt_int(CHOKE_FASTEST, "最快上传", "Fastest upload"),
                    opt_int(CHOKE_ANTI_LEECH, "反吸血", "Anti-leech"),
                ]),
                fb("announce_to_all_trackers", "始终向同级的所有 Tracker 汇报", "Always announce to all trackers in a tier"),
                fb("announce_to_all_tiers", "始终向所有层级汇报", "Always announce to all tiers"),
                hint(fs("announce_ip", "汇报给 Tracker 的 IP 地址（需要重启）", "IP address reported to trackers (requires restart)"),
                    "留空表示自动", "Leave empty for automatic"),
                hint(rng(fi("announce_port", "汇报给 Tracker 的端口（需要重启）", "Port reported to trackers (requires restart)", ""), 0, 65535),
                    "0 表示使用监听端口", "0 means the listening port"),
                rng(fi("max_concurrent_http_announces", "并发 HTTP 汇报数上限", "Max concurrent HTTP announces", ""), 1, 1 << 20),
                hint(rng(fi("stop_tracker_timeout", "停止时等待 Tracker 响应的超时", "Stop tracker timeout", "sec"), 0, 1 << 20),
                    "0 表示禁用", "0 disables it"),
                rng(fi("peer_turnover", "Peer 轮换断开百分比", "Peer turnover disconnect percentage", "%"), 0, 100),
                rng(fi("peer_turnover_cutoff", "Peer 轮换阈值百分比", "Peer turnover threshold percentage", "%"), 0, 100),
                rng(fi("peer_turnover_interval", "Peer 轮换间隔", "Peer turnover disconnect interval", "sec"), 0, 3600),
                rng(fi("request_queue_size", "单个 Peer 的最大未完成请求", "Maximum outstanding requests to a single peer", ""), 1, 1 << 20),
                hint(ft("dht_bootstrap_nodes", "DHT Bootstrap 节点", "DHT bootstrap nodes"), "留空则恢复默认", "Resets to default if empty"),
            ],
        },
    ]
}

/// 返回指定版本形态的设置自述表：以旧版基线为模板，按需替换 / 追加字段。
pub(crate) fn qb_schema_for(flavor: PrefFlavor) -> Vec<SettingsSection> {
    let mut out = Vec::new();
    for mut sec in base_schema() {
        let mut fields: Vec<SettingsField> = Vec::with_capacity(sec.fields.len() + 6);
        for mut f in sec.fields {
            if flavor == PrefFlavor::V4 && f.key == "add_stopped_enabled" {
                f.key = "start_paused_enabled".to_string();
                fields.push(f);
                continue;
            }
            if flavor != PrefFlavor::V53 {
                fields.push(f);
                continue;
            }
            match f.key.as_str() {
                "export_dir" => {
                    fields.push(fb("torrent_files_backup_enabled", "保存备份 .torrent 文件", "Store backup .torrent files"));
                    fields.push(fpath("torrent_files_backup_dir", "备份保存目录", "Store backup in"));
                }
                "export_dir_fin" => {
                    fields.push(fb("torrent_files_finished_backup_dir_enabled", "种子完成后移动备份到", "When torrent finished move backup to"));
                    fields.push(fpath("torrent_files_finished_backup_dir", "已完成种子备份目录", "Finished torrent backup directory"));
                    fields.push(fb("remove_torrent_file_backup", "删除种子时移除备份", "Remove backup when removing torrent"));
                }
                "mail_notification_ssl_enabled" => {
                    fields.push(fenum_str("mail_notification_encryption_type", "SMTP 加密方式", "SMTP encryption", vec![
                        opt_str("None", "无", "None"),
                        opt_str("STARTTLS", "STARTTLS", "STARTTLS"),
                        opt_str("SMTPS", "SMTPS", "SMTPS"),
                    ]));
                }
                _ => fields.push(f),
            }
        }
        if flavor == PrefFlavor::V53 {
            match sec.key.as_str() {
                "behavior" => {
                    fields = insert_after_key(&fields, "confirm_torrent_recheck", vec![
                        fb("confirm_remove_all_tags", "移除所有标签时提示确认", "Confirm removal of all tags"),
                        fb("confirm_remove_tracker_from_all_torrents", "从所有种子移除 Tracker 时提示确认", "Confirm removal of tracker from all torrents"),
                        fb("store_search_jobs", "保存搜索标签页", "Save search tabs"),
                        fb("store_search_job_results", "同时保存搜索结果", "Also save search results"),
                    ]);
                }
                "connection" => {
                    fields = insert_after_key(&fields, "i2p_mixed_mode", vec![
                        fb("i2p_pex_enabled", "I2P 种子启用 Peer 交换（PeX）", "Enable I2P PEX"),
                    ]);
                    fields = insert_after_key(&fields, "i2p_outbound_length", vec![
                        rng(fi("i2p_inbound_length_variance", "I2P 入站隧道长度波动", "I2P inbound length variance", ""), -7, 7),
                        rng(fi("i2p_outbound_length_variance", "I2P 出站隧道长度波动", "I2P outbound length variance", ""), -7, 7),
                    ]);
                }
                "bittorrent" => {
                    fields = insert_after_key(&fields, "max_ratio_act", vec![
                        fenum_str("share_limits_mode", "做种上限匹配方式", "Share limits mode", vec![
                            opt_str("MatchAny", "满足任一上限", "Any of the above"),
                            opt_str("MatchAll", "满足全部上限", "All the above"),
                        ]),
                    ]);
                }
                "webui" => {
                    fields = insert_after_key(&fields, "web_ui_session_timeout", vec![
                        hint(rng(fi("web_ui_sessions_count_limit", "WebUI 会话数量上限", "Sessions count limit", ""), 0, 1 << 20),
                            "0 表示不限制", "0 means unlimited"),
                    ]);
                }
                "advanced" => {
                    fields = insert_after_key(&fields, "enable_multi_connections_from_same_ip", vec![
                        fb("enable_multi_connections_from_same_peer_id", "允许同一 Peer ID 建立多条连接", "Allow multiple connections from the same Peer ID"),
                        fb("seeding_outgoing_connections", "做种时允许发起传出连接", "Allow outgoing connections when seeding"),
                    ]);
                    fields = insert_after_key(&fields, "request_queue_size", vec![
                        rng(fi("max_outstanding_block_requests", "单个 Peer 的最大未完成块请求数", "Maximum outstanding block requests from a peer", ""), 1, 1 << 20),
                    ]);
                    fields = insert_after_key(&fields, "python_executable_path", vec![
                        fb("start_paused", "启动时暂停 BitTorrent 会话", "Start BitTorrent session in paused state"),
                        hint(rng(fi("shutdown_timeout", "会话关闭等待超时", "BitTorrent session shutdown timeout", "sec"), -1, 1 << 20),
                            "-1 表示不限制", "-1 means unlimited"),
                    ]);
                    fields = insert_after_key(&fields, "dht_bootstrap_nodes", vec![
                        fs("webtorrent_stun_server", "WebTorrent NAT 穿透的 STUN 服务器", "STUN server for WebTorrent NAT traversal"),
                    ]);
                }
                _ => {}
            }
        }
        sec.fields = fields;
        out.push(sec);
    }
    out
}

fn insert_after_key(
    fields: &[SettingsField],
    after: &str,
    extra: Vec<SettingsField>,
) -> Vec<SettingsField> {
    for (i, f) in fields.iter().enumerate() {
        if f.key != after {
            continue;
        }
        let mut out = Vec::with_capacity(fields.len() + extra.len());
        out.extend_from_slice(&fields[..i + 1]);
        out.extend(extra);
        out.extend_from_slice(&fields[i + 1..]);
        return out;
    }
    let mut out = fields.to_vec();
    out.extend(extra);
    out
}

// ---------------------------------------------------------------------------
// 索引与缓存
// ---------------------------------------------------------------------------

static PREF_INDEX_CACHE: LazyLock<Mutex<HashMap<PrefFlavor, HashMap<String, SettingsField>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Key → 字段描述（读取过滤 / 写入白名单都以此为准）。
fn pref_index(flavor: PrefFlavor) -> HashMap<String, SettingsField> {
    if let Some(idx) = PREF_INDEX_CACHE.lock().get(&flavor) {
        return idx.clone();
    }
    let mut idx = HashMap::new();
    for sec in qb_schema_for(flavor) {
        for f in sec.fields {
            idx.insert(f.key.clone(), f);
        }
    }
    // 虚拟时刻字段：原生键是 4 个「时 / 分」整数，这里按一个控件提交。
    idx.insert(
        "schedule_from".to_string(),
        SettingsField {
            key: "schedule_from".to_string(),
            r#type: FIELD_TIME.to_string(),
            label: String::new(),
            label_en: String::new(),
            value_type: Some(FIELD_INT.to_string()),
            ..Default::default()
        },
    );
    idx.insert(
        "schedule_to".to_string(),
        SettingsField {
            key: "schedule_to".to_string(),
            r#type: FIELD_TIME.to_string(),
            label: String::new(),
            label_en: String::new(),
            value_type: Some(FIELD_INT.to_string()),
            ..Default::default()
        },
    );
    PREF_INDEX_CACHE.lock().insert(flavor, idx.clone());
    idx
}

/// 设置界面字段自述（qBittorrent 完整偏好清单，按远端版本选键名）。
pub(crate) fn settings_schema(client: &Client) -> Vec<SettingsSection> {
    let flavor = client.pref_flavor_cached();
    qb_schema_for(flavor)
}

impl Client {
    /// 仅依据已缓存的版本信息判定偏好形态；未知时保守回退 4.x。
    pub(crate) fn pref_flavor_cached(&self) -> PrefFlavor {
        let c = self.compat_mu.lock();
        if c.webapi_known && (c.webapi_major, c.webapi_minor) >= (2, 16) {
            return PrefFlavor::V53;
        }
        if c.server_major_known && c.server_major >= 5 {
            return PrefFlavor::V5Legacy;
        }
        PrefFlavor::V4
    }
}

// ---------------------------------------------------------------------------
// 读取 / 写入归一
// ---------------------------------------------------------------------------

/// 从原始偏好表取出自述覆盖的字段，取值规整成界面约定的类型与单位。
pub(crate) fn read_qb_preferences(
    raw: &Map<String, Value>,
    flavor: PrefFlavor,
) -> Map<String, Value> {
    let idx = pref_index(flavor);
    let mut out = Map::new();
    for (key, f) in &idx {
        if key.starts_with("schedule_") {
            continue; // 时刻字段来自 hour/min 四键，单独处理
        }
        if f.write_only == Some(true) {
            continue; // 只写字段永不回显
        }
        let Some(v) = raw.get(key) else { continue };
        let Some(val) = normalize_read(f, v) else { continue };
        out.insert(key.clone(), val);
    }
    for pair in [
        ("schedule_from", "schedule_from_hour", "schedule_from_min"),
        ("schedule_to", "schedule_to_hour", "schedule_to_min"),
    ] {
        let (key, h_key, m_key) = pair;
        let (Some(h), Some(m)) = (raw.get(h_key), raw.get(m_key)) else { continue };
        if let (Some(hh), Some(mm)) = (to_int64(h), to_int64(m)) {
            out.insert(key.to_string(), Value::String(format!("{hh:02}:{mm:02}")));
        }
    }
    out
}

/// 单字段读取归一：数值统一为 int64 / float64，枚举按 ValueType。
fn normalize_read(f: &SettingsField, v: &Value) -> Option<Value> {
    match f.r#type.as_str() {
        FIELD_BOOL => Some(Value::Bool(v.as_bool().unwrap_or(false))),
        FIELD_INT => {
            let n = to_int64(v)?;
            match f.scale {
                Some(s) if s > 0 => Some(Value::from(n / s)),
                _ => Some(Value::from(n)),
            }
        }
        FIELD_FLOAT => Some(Value::from(to_float64(v)?)),
        FIELD_SELECT => match f.value_type.as_deref() {
            Some(FIELD_INT) => {
                let n = to_int64(v)?;
                if has_option(f, &n.to_string()) {
                    Some(Value::from(n))
                } else {
                    first_option(f).map(|o| option_value(f, &o))
                }
            }
            Some(FIELD_BOOL) => {
                let b = match v.as_bool() {
                    Some(b) => b,
                    None => match v.as_str() {
                        Some(s) => s.parse::<bool>().ok()?,
                        None => return None,
                    },
                };
                if has_option(f, &b.to_string()) {
                    Some(Value::Bool(b))
                } else {
                    first_option(f).map(|o| option_value(f, &o))
                }
            }
            _ => {
                let s = v.as_str()?;
                if has_option(f, s) {
                    Some(Value::String(s.to_string()))
                } else {
                    first_option(f).map(|o| option_value(f, &o))
                }
            }
        },
        _ => Some(Value::String(v.as_str().unwrap_or_default().to_string())),
    }
}

fn first_option(f: &SettingsField) -> Option<SettingsOption> {
    f.options.as_ref().and_then(|o| o.first().cloned())
}

fn option_value(f: &SettingsField, o: &SettingsOption) -> Value {
    if f.value_type.as_deref() == Some(FIELD_INT) {
        if let Ok(n) = o.value.parse::<i64>() {
            return Value::from(n);
        }
    }
    Value::String(o.value.clone())
}

/// 校验并归一写入补丁，返回可直接投给 app/setPreferences 的原生键值表。
pub(crate) fn apply_qb_preferences(
    patch: &Map<String, Value>,
    flavor: PrefFlavor,
) -> anyhow::Result<Map<String, Value>> {
    let idx = pref_index(flavor);
    // 键名排序遍历：报错信息稳定，便于测试与排查。
    let keys: Vec<&String> = patch.keys().collect();
    let mut out: Map<String, Value> = Map::new();

    for key in keys {
        let val = &patch[key];
        let Some(f) = idx.get(key) else {
            return Err(anyhow::Error::new(crate::driver::ErrInvalid)
                .context(format!("未知设置项 {key}")));
        };
        if f.read_only == Some(true) {
            return Err(anyhow::Error::new(crate::driver::ErrInvalid)
                .context(format!("设置项 {key} 为只读")));
        }
        if f.r#type == FIELD_TIME {
            let s = val
                .as_str()
                .ok_or_else(|| anyhow::Error::new(crate::driver::ErrInvalid)
                    .context(format!("设置项 {key} 需要 HH:MM 格式")))?;
            let (hh, mm) = parse_clock(s).map_err(|e| {
                anyhow::Error::new(crate::driver::ErrInvalid).context(format!("设置项 {key} 的{e}"))
            })?;
            out.insert(format!("{key}_hour"), Value::from(hh));
            out.insert(format!("{key}_min"), Value::from(mm));
            continue;
        }
        let coerced = coerce(f, val).map_err(|e| {
            anyhow::Error::new(crate::driver::ErrInvalid).context(e.to_string())
        })?;
        out.insert(key.clone(), coerced);
    }

    // 上游把「值」与「启用开关」拆成两个键，setPreferences 里开关优先级更高；
    // 只提交值时补上启用位，否则用户的修改会被静默丢弃。
    for (value_key, enabled_key) in [
        ("max_ratio", "max_ratio_enabled"),
        ("max_seeding_time", "max_seeding_time_enabled"),
        ("max_inactive_seeding_time", "max_inactive_seeding_time_enabled"),
    ] {
        if out.contains_key(value_key) && !out.contains_key(enabled_key) {
            out.insert(enabled_key.to_string(), Value::Bool(true));
        }
    }
    Ok(out)
}

/// 按字段类型校验并转换单个取值。
fn coerce(f: &SettingsField, v: &Value) -> anyhow::Result<Value> {
    match f.r#type.as_str() {
        FIELD_BOOL => match v.as_bool() {
            Some(b) => Ok(Value::Bool(b)),
            None => Err(anyhow::Error::new(crate::driver::ErrInvalid)
                .context(format!("设置项 {} 需要布尔值", f.key))),
        },
        FIELD_INT => {
            let n = to_int64(v).ok_or_else(|| {
                anyhow::Error::new(crate::driver::ErrInvalid)
                    .context(format!("设置项 {} 需要整数", f.key))
            })?;
            if let Some(min) = f.min {
                if n < min {
                    return Err(anyhow::Error::new(crate::driver::ErrInvalid)
                        .context(format!("设置项 {} 不能小于 {min}", f.key)));
                }
            }
            if let Some(max) = f.max {
                if n > max {
                    return Err(anyhow::Error::new(crate::driver::ErrInvalid)
                        .context(format!("设置项 {} 不能大于 {max}", f.key)));
                }
            }
            match f.scale {
                Some(s) if s > 0 => Ok(Value::from(n * s)),
                _ => Ok(Value::from(n)),
            }
        }
        FIELD_FLOAT => {
            let n = to_float64(v).ok_or_else(|| {
                anyhow::Error::new(crate::driver::ErrInvalid)
                    .context(format!("设置项 {} 需要数值", f.key))
            })?;
            Ok(Value::from(n))
        }
        FIELD_SELECT => match f.value_type.as_deref() {
            Some(FIELD_INT) => {
                let n = to_int64(v).ok_or_else(|| {
                    anyhow::Error::new(crate::driver::ErrInvalid)
                        .context(format!("设置项 {} 需要枚举序号", f.key))
                })?;
                if !has_option(f, &n.to_string()) {
                    return Err(anyhow::Error::new(crate::driver::ErrInvalid)
                        .context(format!("设置项 {} 的取值 {n} 不在可选范围内", f.key)));
                }
                Ok(Value::from(n))
            }
            Some(FIELD_BOOL) => {
                let b = match v.as_bool() {
                    Some(b) => b,
                    None => match v.as_str() {
                        Some(s) => s.parse::<bool>().map_err(|_| {
                            anyhow::Error::new(crate::driver::ErrInvalid)
                                .context(format!("设置项 {} 需要布尔值", f.key))
                        })?,
                        None => {
                            return Err(anyhow::Error::new(crate::driver::ErrInvalid)
                                .context(format!("设置项 {} 需要布尔值", f.key)))
                        }
                    },
                };
                if !has_option(f, &b.to_string()) {
                    return Err(anyhow::Error::new(crate::driver::ErrInvalid)
                        .context(format!("设置项 {} 的取值 {b} 不在可选范围内", f.key)));
                }
                Ok(Value::Bool(b))
            }
            _ => {
                let s = v.as_str().ok_or_else(|| {
                    anyhow::Error::new(crate::driver::ErrInvalid)
                        .context(format!("设置项 {} 的取值无效", f.key))
                })?;
                if !has_option(f, s) {
                    return Err(anyhow::Error::new(crate::driver::ErrInvalid)
                        .context(format!("设置项 {} 的取值无效", f.key)));
                }
                Ok(Value::String(s.to_string()))
            }
        },
        _ => {
            let s = v.as_str().ok_or_else(|| {
                anyhow::Error::new(crate::driver::ErrInvalid)
                    .context(format!("设置项 {} 需要文本", f.key))
            })?;
            Ok(Value::String(s.to_string()))
        }
    }
}

fn has_option(f: &SettingsField, value: &str) -> bool {
    f.options
        .as_ref()
        .map(|o| o.iter().any(|x| x.value == value))
        .unwrap_or(false)
}

fn parse_clock(s: &str) -> anyhow::Result<(i64, i64)> {
    let parts: Vec<&str> = s.trim().splitn(2, ':').collect();
    if parts.len() != 2 {
        anyhow::bail!("需要 HH:MM 格式，收到 {s:?}");
    }
    let hh: i64 = parts[0].trim().parse().map_err(|_| anyhow!("时刻 {s:?} 超范围"))?;
    let mm: i64 = parts[1].trim().parse().map_err(|_| anyhow!("时刻 {s:?} 超范围"))?;
    if hh < 0 || hh > 23 || mm < 0 || mm > 59 {
        anyhow::bail!("时刻 {s:?} 超范围");
    }
    Ok((hh, mm))
}

fn to_int64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().and_then(|f| {
            if f == (f as i64) as f64 {
                Some(f as i64)
            } else {
                None
            }
        })),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn to_float64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}
