//! Go `internal/state` 的等价 Rust 迁移。
//!
//! 持久化状态（下载器连接、策略规则、站点规则、做种/限速引擎接管记录等）的
//! 加载、保存、迁移与兼容逻辑；状态文件 `sa-state.json` 的 JSON 字段名、
//! `omitempty` 语义与默认值与 Go 原版保持可互换。

use anyhow::{anyhow, Context, Result};
use chrono::Local;
use parking_lot::{RwLock, RwLockReadGuard};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

// ---------------------------------------------------------------------------
// 策略动作 / 限速方向常量
// ---------------------------------------------------------------------------

/// 做种策略动作：暂停
pub const POLICY_ACTION_PAUSE: &str = "pause";
/// 做种策略动作：删除种子
pub const POLICY_ACTION_DELETE: &str = "delete";
/// 做种策略动作：删除种子与数据
pub const POLICY_ACTION_DELETE_DATA: &str = "deleteData";

/// 组内总限速方向：下载
pub const SPEED_DIRECTION_DOWN: &str = "down";
/// 组内总限速方向：上传
pub const SPEED_DIRECTION_UP: &str = "up";

// ---------------------------------------------------------------------------
// 时魔引擎 / 曲线 / A 值形态常量
// ---------------------------------------------------------------------------

/// 不估算时魔
pub const BONUS_ENGINE_NONE: &str = "none";
/// 按 NexusPHP mybonus.php 闭式公式估单颗边际 A 值
pub const BONUS_ENGINE_NEXUSPHP: &str = "nexusphp";
/// 用户从站点魔力页抄录当前每小时获取值
pub const BONUS_ENGINE_MANUAL: &str = "manual";

/// 原版 NexusPHP 曲线 B = B0×(2/π)×atan(A/L)
pub const BONUS_CURVE_ATAN: &str = "atan";
/// 魔改站对数曲线 B = B0×ln(1+A/L)
pub const BONUS_CURVE_LOG: &str = "log";

/// 原版 NPHP A 值形态
pub const BONUS_AMODEL_CLASSIC: &str = "classic";
/// 对数周龄 + 分档稀缺形态
pub const BONUS_AMODEL_LOG: &str = "log";

// ---------------------------------------------------------------------------
// 类型定义
// ---------------------------------------------------------------------------

/// 一台下载器服务端的连接配置。
///
/// Type 空值按 Transmission 处理，既有部署的状态文件无需迁移即可继续工作。
/// Pass 在 qBittorrent 下既可以是密码，也可以是 5.2+ 的 API Key（qbt_ 前缀）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Server {
    #[serde(rename = "id")]
    pub id: String,
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "type")]
    pub r#type: String,
    #[serde(rename = "url")]
    pub url: String,
    #[serde(rename = "user")]
    pub user: String,
    #[serde(rename = "pass")]
    pub pass: String,
    #[serde(rename = "enabled")]
    pub enabled: bool,
    /// 该盘总容量（字节，界面按 GB 录入）。0/None 表示未知。
    #[serde(rename = "diskTotal", skip_serializing_if = "Option::is_none")]
    pub disk_total: Option<i64>,
}

/// 自动文件管理规则
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AutoMoveRule {
    #[serde(rename = "id")]
    pub id: String,
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "enabled")]
    pub enabled: bool,
    /// Tracker 站点（主机名）；None 对应 Go 的 nil 切片（JSON null）
    #[serde(rename = "sites", default)]
    pub sites: Option<Vec<String>>,
    /// 标签
    #[serde(rename = "labels", default)]
    pub labels: Option<Vec<String>>,
    /// 名称包含
    #[serde(rename = "nameMatch")]
    pub name_match: String,
    #[serde(rename = "targetDir")]
    pub target_dir: String,
}

/// 做种策略：按站点/标签/名称圈定范围，达到分享率等目标后执行动作。
/// MinRatio 等达标条件填 0 表示不参与判断，但至少需配置一个。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SeedPolicyRule {
    #[serde(rename = "id")]
    pub id: String,
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "enabled")]
    pub enabled: bool,
    #[serde(rename = "sites", default)]
    pub sites: Option<Vec<String>>,
    #[serde(rename = "labels", default)]
    pub labels: Option<Vec<String>>,
    #[serde(rename = "nameMatch")]
    pub name_match: String,
    #[serde(rename = "minRatio")]
    pub min_ratio: f64,
    #[serde(rename = "minSeedDays")]
    pub min_seed_days: f64,
    #[serde(rename = "minUploadGB")]
    pub min_upload_gb: f64,
    /// pause / delete / deleteData
    #[serde(rename = "action")]
    pub action: String,
    /// 开启后，本规则留 0 的阈值字段取所属站点的 SiteProfile 值。
    #[serde(rename = "inheritSite")]
    pub inherit_site: bool,
}

/// 做种策略全局安全保护，对所有规则生效
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SeedPolicyGuard {
    /// 需显式开启，策略才会真正动作；关闭时只写预览记录。
    #[serde(rename = "enforce")]
    pub enforce: bool,
    /// 全局最低做种时长（小时），0 表示不设下限
    #[serde(rename = "minSeedHours")]
    pub min_seed_hours: f64,
    #[serde(rename = "excludeSites", default)]
    pub exclude_sites: Option<Vec<String>>,
    #[serde(rename = "excludeLabels", default)]
    pub exclude_labels: Option<Vec<String>>,
}

/// 一条达标依据的结构化片段，由界面按语言渲染成文案
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SeedPolicyReasonPart {
    /// ratio / days / upload
    #[serde(rename = "kind")]
    pub kind: String,
    /// 实际值（分享率 / 做种天数 / 上传 GB）
    #[serde(rename = "actual")]
    pub actual: f64,
    /// 规则设定的目标值
    #[serde(rename = "target")]
    pub target: f64,
}

/// 策略执行记录，供界面回看引擎对哪些种子做了什么
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SeedPolicyLog {
    #[serde(rename = "time")]
    pub time: i64,
    #[serde(rename = "rule")]
    pub rule: String,
    #[serde(rename = "torrent")]
    pub torrent: String,
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "action")]
    pub action: String,
    #[serde(rename = "reason")]
    pub reason: Vec<SeedPolicyReasonPart>,
    #[serde(rename = "dryRun")]
    pub dry_run: bool,
}

/// 分组限速规则：命中站点/标签/名称的一组种子。
///
/// 默认（`per_torrent = false`）为整组共享总速度上限：引擎每轮把「上限减去组内
/// 手动限速种子实际占用」后的余量均分给组内运行中且未单独限速的种子；
/// `per_torrent = true` 时上限作用于组内每一个可接管的种子（各自封顶，不共享）。
/// 下载与上传可同时设置；填 0 表示该方向不限制（引擎不接管该方向）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SpeedPolicyRule {
    #[serde(rename = "id")]
    pub id: String,
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "enabled")]
    pub enabled: bool,
    /// KB/s，组内下载上限 / 单种下载上限；0 = 不限
    #[serde(rename = "downLimit")]
    pub down_limit: i64,
    /// KB/s，组内上传上限 / 单种上传上限；0 = 不限
    #[serde(rename = "upLimit")]
    pub up_limit: i64,
    /// true = 上限按每个种子生效；false = 整组共享总上限。
    /// 旧状态文件缺省该字段时反序列化为 false，兼容既有分组行为。
    #[serde(rename = "perTorrent", default)]
    pub per_torrent: bool,
    #[serde(rename = "sites")]
    pub sites: Vec<String>,
    #[serde(rename = "labels")]
    pub labels: Vec<String>,
    #[serde(rename = "nameMatch")]
    pub name_match: String,
}

/// 组内总限速引擎开关
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SpeedPolicyGuard {
    /// 关闭时引擎不触碰任何种子
    #[serde(rename = "enforce")]
    pub enforce: bool,
}

/// 引擎对某个种子的接管记录。
///
/// Honors 保存接管前该种子「跟随全局限速」的原值：下发单种限速前必须关掉它，
/// 释放时再按原值还原，否则会把原本跟随全局限速的种子改成完全不限速。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SpeedApplied {
    /// KB/s，0 表示该方向未接管
    #[serde(rename = "down")]
    pub down: i64,
    #[serde(rename = "up")]
    pub up: i64,
    /// 接管前 honorsSessionLimits 的值
    #[serde(rename = "honors")]
    pub honors: bool,
    /// 兼容旧记录
    #[serde(rename = "serverIndex", skip_serializing_if = "Option::is_none")]
    pub server_index: Option<i32>,
    /// 稳定归属摘要；服务器重排后仍可识别
    #[serde(rename = "serverKey", skip_serializing_if = "Option::is_none")]
    pub server_key: Option<String>,
    /// 下载器内的本地种子 ID
    #[serde(rename = "localId", skip_serializing_if = "Option::is_none")]
    pub local_id: Option<i64>,
}

/// PT 站点规则：保多久、分享率目标多少、H&R 要求多少小时等。
///
/// 代码里不内置任何站点阈值，一律由用户录入。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SiteProfile {
    #[serde(rename = "id")]
    pub id: String,
    /// 展示名
    #[serde(rename = "name")]
    pub name: String,
    /// Tracker 主机名/站点名的子串（大小写不敏感）
    #[serde(rename = "match")]
    pub r#match: String,
    /// 站点要求的最短做种天数，0 = 不设
    #[serde(rename = "minSeedDays")]
    pub min_seed_days: f64,
    /// 该站自己使用的 announce 主机清单，按域名后缀比较。
    #[serde(rename = "trackers", skip_serializing_if = "Option::is_none")]
    pub trackers: Option<Vec<String>>,
    /// 目标分享率，0 = 不设
    #[serde(rename = "minRatio")]
    pub min_ratio: f64,
    /// H&R 要求的最短做种小时数，0 = 无 H&R
    #[serde(rename = "hrSeedHours")]
    pub hr_seed_hours: f64,
    /// 该站保种体积预算（GB），0 = 不设
    #[serde(rename = "budgetGb")]
    pub budget_gb: f64,
    #[serde(rename = "enabled")]
    pub enabled: bool,

    // —— H&R 四参数 ——
    /// 分享率达标即豁免（分母是种子体积）
    #[serde(rename = "hrAmnestyRatio", skip_serializing_if = "Option::is_none")]
    pub hr_amnesty_ratio: Option<f64>,
    /// 观察窗：距下载完成超过这么多小时仍未达标，记一次未达标
    #[serde(rename = "hrInspectHours", skip_serializing_if = "Option::is_none")]
    pub hr_inspect_hours: Option<f64>,
    /// 累计未达标几次封号；只用于提示
    #[serde(rename = "hrBanCount", skip_serializing_if = "Option::is_none")]
    pub hr_ban_count: Option<i32>,

    // —— 删号线，0 = 未配置 ——
    #[serde(rename = "deleteUnpackedDays", skip_serializing_if = "Option::is_none")]
    pub delete_unpacked_days: Option<f64>,
    #[serde(rename = "deletePackedDays", skip_serializing_if = "Option::is_none")]
    pub delete_packed_days: Option<f64>,
    #[serde(rename = "deleteNoTransferDays", skip_serializing_if = "Option::is_none")]
    pub delete_no_transfer_days: Option<f64>,

    // —— 时魔公式常数 ——
    #[serde(rename = "bonusT0Weeks", skip_serializing_if = "Option::is_none")]
    pub bonus_t0_weeks: Option<f64>,
    #[serde(rename = "bonusN0", skip_serializing_if = "Option::is_none")]
    pub bonus_n0: Option<f64>,
    #[serde(rename = "bonusB0", skip_serializing_if = "Option::is_none")]
    pub bonus_b0: Option<f64>,
    #[serde(rename = "bonusL", skip_serializing_if = "Option::is_none")]
    pub bonus_l: Option<f64>,
    #[serde(rename = "bonusPerSeeding", skip_serializing_if = "Option::is_none")]
    pub bonus_per_seeding: Option<f64>,
    #[serde(rename = "bonusMaxSeeding", skip_serializing_if = "Option::is_none")]
    pub bonus_max_seeding: Option<f64>,

    /// 官种匹配正则（对种子名匹配，大小写不敏感）
    #[serde(rename = "bonusOfficialPattern", skip_serializing_if = "Option::is_none")]
    pub bonus_official_pattern: Option<String>,
    /// 计入数量项的最小体积（GB）；0 = 不限体积
    #[serde(rename = "bonusOfficialMinGb", skip_serializing_if = "Option::is_none")]
    pub bonus_official_min_gb: Option<f64>,

    /// 时魔怎么算：none / nexusphp / manual
    #[serde(rename = "bonusEngine", skip_serializing_if = "Option::is_none")]
    pub bonus_engine: Option<String>,
    /// atan / log
    #[serde(rename = "bonusCurve", skip_serializing_if = "Option::is_none")]
    pub bonus_curve: Option<String>,
    /// classic / log
    #[serde(rename = "bonusAModel", skip_serializing_if = "Option::is_none")]
    pub bonus_a_model: Option<String>,

    /// 手工抄录的「站点侧时魔」（点/小时）
    #[serde(rename = "bonusManualPerHour", skip_serializing_if = "Option::is_none")]
    pub bonus_manual_per_hour: Option<f64>,
    /// 抄录时刻（unix 秒）
    #[serde(rename = "bonusManualAt", skip_serializing_if = "Option::is_none")]
    pub bonus_manual_at: Option<i64>,

    /// 等级奖励 / 二级验证 / 持续在线等加成百分比之和
    #[serde(rename = "bonusExtraPct", skip_serializing_if = "Option::is_none")]
    pub bonus_extra_pct: Option<f64>,
    /// 捐赠者「N 倍时魔」；默认 0 = 不是捐赠者（按 1 倍算）
    #[serde(rename = "bonusDonorTimes", skip_serializing_if = "Option::is_none")]
    pub bonus_donor_times: Option<f64>,
    /// 从站点页面抄的 `(A = xx.x)` 实测值
    #[serde(rename = "bonusASumObserved", skip_serializing_if = "Option::is_none")]
    pub bonus_a_sum_observed: Option<f64>,

    /// 规则页 URL
    #[serde(rename = "ruleSource", skip_serializing_if = "Option::is_none")]
    pub rule_source: Option<String>,
    /// 最后核对时间（unix 秒）
    #[serde(rename = "ruleCheckedAt", skip_serializing_if = "Option::is_none")]
    pub rule_checked_at: Option<i64>,

    /// 等级阶梯。Alternatives 非空表示「任一满足即可」。
    #[serde(rename = "levels", skip_serializing_if = "Option::is_none")]
    pub levels: Option<Vec<SiteLevel>>,
}

/// 站点等级阶梯的一级。全部字段都是「达到本级所需」的门槛。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SiteLevel {
    #[serde(rename = "name")]
    pub name: String,
    /// 注册周数
    #[serde(rename = "weeks")]
    pub weeks: f64,
    /// 下载量下限
    #[serde(rename = "downloadedGb")]
    pub downloaded_gb: f64,
    /// 分享率下限
    #[serde(rename = "ratio")]
    pub ratio: f64,
    /// 魔力/猫粮等货币下限
    #[serde(rename = "bonus", skip_serializing_if = "Option::is_none")]
    pub bonus: Option<f64>,
    /// 做种积分下限
    #[serde(rename = "seedBonus", skip_serializing_if = "Option::is_none")]
    pub seed_bonus: Option<f64>,
    /// 发布数下限
    #[serde(rename = "uploads", skip_serializing_if = "Option::is_none")]
    pub uploads: Option<f64>,
    /// 该级封存后不删号
    #[serde(rename = "kept", skip_serializing_if = "Option::is_none")]
    pub kept: Option<bool>,
    #[serde(rename = "alternatives", skip_serializing_if = "Option::is_none")]
    pub alternatives: Option<Vec<SiteLevel>>,
}

/// PT 中心的全局阈值。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PTSettings {
    /// 做种人数低于它即视为「稀缺」。默认 10。
    #[serde(rename = "scarceSeeders")]
    pub scarce_seeders: i32,
    /// 释放目标：磁盘剩余低于它才建议清理，0 = 不判断。
    #[serde(rename = "releaseTargetFreeGb")]
    pub release_target_free_gb: f64,
}

/// MoviePilot 只读数据源配置。
///
/// 本面板按设计不登录站点，站点侧账号数值由 MoviePilot 采集后经 REST API 提供。
/// Token 只存本机状态文件（0600），对外接口一律只回「是否已配置」。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MoviePilotSource {
    #[serde(rename = "enabled")]
    pub enabled: bool,
    /// MoviePilot 根地址，如 http://192.168.1.10:3000（不要带 /api/v1）
    #[serde(rename = "baseUrl")]
    pub base_url: String,
    /// MoviePilot 的 API_TOKEN（请求头 Authorization）
    #[serde(rename = "token")]
    pub token: String,
    /// 自动同步间隔（分钟），0 = 用默认值
    #[serde(rename = "intervalMinutes")]
    pub interval_minutes: i32,
    /// 最近一次成功同步的时间（epoch 秒）
    #[serde(rename = "lastSyncAt")]
    pub last_sync_at: i64,
    /// 最近一次失败原因；成功后清空
    #[serde(rename = "lastError")]
    pub last_error: String,
    /// 最近一次同步写入的快照条数
    #[serde(rename = "lastCount")]
    pub last_count: i32,
    /// 最近一次同步的结果说明
    #[serde(rename = "lastMessage")]
    pub last_message: String,
    /// 数据源侧最新一条站点读数的采集时间（epoch 秒）；0 = 对方没给
    #[serde(rename = "lastDataAt", skip_serializing_if = "Option::is_none")]
    pub last_data_at: Option<i64>,
    /// 连续「写入 0 条、全部数值未变、且没有解析失败」的同步次数
    #[serde(rename = "unchangedSyncs", skip_serializing_if = "Option::is_none")]
    pub unchanged_syncs: Option<i32>,
}

/// 持久化状态
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct State {
    #[serde(rename = "servers")]
    pub servers: Vec<Server>,
    #[serde(rename = "activeServer")]
    pub active_server: i32,
    #[serde(rename = "autoMoveRules")]
    pub auto_move_rules: Vec<AutoMoveRule>,
    #[serde(rename = "seedPolicyRules")]
    pub seed_policy_rules: Vec<SeedPolicyRule>,
    #[serde(rename = "seedPolicyGuard")]
    pub seed_policy_guard: SeedPolicyGuard,
    #[serde(rename = "seedPolicyLogs")]
    pub seed_policy_logs: Vec<SeedPolicyLog>,
    #[serde(rename = "speedPolicyRules")]
    pub speed_policy_rules: Vec<SpeedPolicyRule>,
    #[serde(rename = "speedPolicyGuard")]
    pub speed_policy_guard: SpeedPolicyGuard,
    /// PT 站点规则（PT 中心用；与做种策略规则相互独立）
    #[serde(rename = "siteProfiles")]
    pub site_profiles: Vec<SiteProfile>,
    /// PT 中心的全局阈值（稀缺人数、释放目标剩余空间）
    #[serde(rename = "ptSettings")]
    pub pt_settings: PTSettings,
    /// MoviePilot 只读数据源连接配置与最近一次结果
    #[serde(rename = "moviePilot")]
    pub movie_pilot: MoviePilotSource,
    /// 引擎最近一轮下发给各种子的限速 KB/s 及接管前是否跟随全局限速。
    #[serde(rename = "speedPolicyApplied")]
    pub speed_policy_applied: HashMap<i64, SpeedApplied>,
    /// hashString -> time
    #[serde(rename = "processedMoves")]
    pub processed_moves: HashMap<String, String>,
    /// ruleID+"\x00"+hashString -> time
    #[serde(rename = "processedPolicy")]
    pub processed_policy: HashMap<String, String>,
}

// ---------------------------------------------------------------------------
// 归一化辅助函数
// ---------------------------------------------------------------------------

/// 归一化曲线取值：空串/未知按 atan 处理。
pub fn bonus_curve_of(p: &SiteProfile) -> &'static str {
    if p.bonus_curve.as_deref() == Some(BONUS_CURVE_LOG) {
        BONUS_CURVE_LOG
    } else {
        BONUS_CURVE_ATAN
    }
}

/// 归一化 A 值形态：空串/未知按 classic。
pub fn bonus_a_model_of(p: &SiteProfile) -> &'static str {
    if p.bonus_a_model.as_deref() == Some(BONUS_AMODEL_LOG) {
        BONUS_AMODEL_LOG
    } else {
        BONUS_AMODEL_CLASSIC
    }
}

/// 归一化引擎取值：空串按 NexusPHP；未知取值一律当 none。
pub fn bonus_engine_of(p: &SiteProfile) -> String {
    match p.bonus_engine.as_deref() {
        Some(BONUS_ENGINE_NEXUSPHP) | Some(BONUS_ENGINE_MANUAL) | Some(BONUS_ENGINE_NONE) => {
            p.bonus_engine.clone().unwrap_or_default()
        }
        Some(_) => BONUS_ENGINE_NONE.to_string(),
        None => BONUS_ENGINE_NEXUSPHP.to_string(),
    }
}

/// 把站点名 / announce 主机收敛成可比较的形态：
/// 小写、去协议、去路径与查询、去端口、去尾点、去 www. 前缀。
pub fn normalize_site_host(raw: &str) -> String {
    let mut h = raw.trim().to_lowercase();
    if let Some(i) = h.find("://") {
        h = h[i + 3..].to_string();
    }
    if let Some(i) = h.find(&['/', '?', '#'][..]) {
        h = h[..i].to_string();
    }
    if let Some(i) = h.find(':') {
        if i > 0 {
            h = h[..i].to_string();
        }
    }
    if let Some(rest) = h.strip_prefix("www.") {
        h = rest.to_string();
    }
    h.trim_matches('.').to_string()
}

/// 域名后缀匹配：`m-team.cc` 命中 `tracker.m-team.cc` / `kp.m-team.cc`，
/// 不命中 `m-teambition.com`。
fn site_host_match(host: &str, pattern: &str) -> bool {
    if host.is_empty() || pattern.is_empty() {
        return false;
    }
    host == pattern || host.ends_with(&format!(".{pattern}"))
}

fn is_site_token_boundary(b: u8) -> bool {
    matches!(b, b'.' | b'-' | b'_' | b' ' | b'/' | b':')
}

/// 带词边界的子串匹配（双向由调用方各试一次）。
fn site_loose_match(s: &str, m: &str) -> bool {
    if m.is_empty() || m.len() > s.len() {
        return false;
    }
    let s_bytes = s.as_bytes();
    let mut i = 0usize;
    while i + m.len() <= s.len() {
        let rel = &s[i..];
        let j = match rel.find(m) {
            Some(j) => j,
            None => return false,
        };
        let j = i + j;
        let before = j == 0 || is_site_token_boundary(s_bytes[j - 1]);
        let end = j + m.len();
        let after = end == s.len() || is_site_token_boundary(s_bytes[end]);
        if before && after {
            return true;
        }
        i = j + 1;
    }
    false
}

impl SiteProfile {
    /// 该规则对 host 的匹配强度，0 = 不匹配。
    fn match_score(&self, host: &str) -> i32 {
        let mut best = 0;
        if let Some(name) = normalize_opt(&self.name) {
            if name == host {
                best = 1000 + name.len() as i32;
            }
        }
        if let Some(trackers) = &self.trackers {
            for tr in trackers {
                let t = normalize_site_host(tr);
                if t.is_empty() {
                    continue;
                }
                if t == host {
                    best = best.max(900 + t.len() as i32);
                } else if site_host_match(host, &t) {
                    best = best.max(800 + t.len() as i32);
                }
            }
        }
        if let Some(m) = normalize_opt(&self.r#match) {
            if m == host {
                best = best.max(700 + m.len() as i32);
            } else if site_loose_match(host, &m) || site_loose_match(&m, host) {
                best = best.max(500 + m.len() as i32);
            }
        }
        best
    }
}

fn normalize_opt(s: &str) -> Option<String> {
    let n = normalize_site_host(s);
    if n.is_empty() {
        None
    } else {
        Some(n)
    }
}

/// 在站点规则里找最匹配的一条。
///
/// 匹配顺序：站点名全等 > Trackers 清单（全等 > 域名后缀）> Match 模糊串。
pub fn match_site_profile(profiles: &[SiteProfile], site: &str) -> (SiteProfile, bool) {
    let host = normalize_site_host(site);
    if host.is_empty() {
        return (SiteProfile::default(), false);
    }
    let mut best: Option<&SiteProfile> = None;
    let mut best_score = 0;
    for p in profiles {
        if !p.enabled {
            continue;
        }
        let sc = p.match_score(&host);
        if sc > best_score {
            best = Some(p);
            best_score = sc;
        }
    }
    match best {
        Some(p) => (p.clone(), true),
        None => (SiteProfile::default(), false),
    }
}

/// 把任意一种站点写法收敛成一个规范名：命中规则的站取规则名，
/// 否则退回归一化后的主机名。
pub fn resolve_site_name(profiles: &[SiteProfile], raw: &str) -> String {
    if let (p, true) = match_site_profile(profiles, raw) {
        let name = p.name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
    }
    let h = normalize_site_host(raw);
    if !h.is_empty() {
        return h;
    }
    raw.trim().to_string()
}

// ---------------------------------------------------------------------------
// State 方法
// ---------------------------------------------------------------------------

impl State {
    /// 返回该种子的接管记录（未接管过返回 ok=false）。
    pub fn applied(&self, id: i64) -> (SpeedApplied, bool) {
        match self.speed_policy_applied.get(&id) {
            Some(a) => (a.clone(), true),
            None => (SpeedApplied::default(), false),
        }
    }

    /// 第 idx 台服务器手填的磁盘总容量（字节）；越界或未填返回 0。
    pub fn disk_total(&self, idx: usize) -> i64 {
        self.servers.get(idx).and_then(|s| s.disk_total).unwrap_or(0)
    }

    /// 引擎在某方向下发给该种子的限速（0 表示该方向未接管）。
    pub fn applied_cap(&self, id: i64, dir: &str) -> i64 {
        let (a, ok) = self.applied(id);
        if !ok {
            return 0;
        }
        if dir == SPEED_DIRECTION_UP {
            a.up
        } else {
            a.down
        }
    }

    /// 记录某方向的下发值。种子首次被接管时，honors 写入接管前的原值；
    /// 已有记录时保留原值不动。
    pub fn set_applied_cap(&mut self, id: i64, dir: &str, cap: i64, honors: bool) {
        let a = match self.speed_policy_applied.entry(id) {
            std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(SpeedApplied { honors, ..Default::default() })
            }
        };
        if dir == SPEED_DIRECTION_UP {
            a.up = cap;
        } else {
            a.down = cap;
        }
    }

    /// 清除某方向的接管记录；两个方向都清空时删除整条记录。
    pub fn clear_applied_dir(&mut self, id: i64, dir: &str) {
        let (mut a, ok) = self.applied(id);
        if !ok {
            return;
        }
        if dir == SPEED_DIRECTION_UP {
            a.up = 0;
        } else {
            a.down = 0;
        }
        if a.down <= 0 && a.up <= 0 {
            self.speed_policy_applied.remove(&id);
            return;
        }
        self.speed_policy_applied.insert(id, a);
    }
}

// ---------------------------------------------------------------------------
// 服务器身份 / 工具函数
// ---------------------------------------------------------------------------

/// 为新增服务器生成一个独立身份，供启动归一化与保存接口共用。
pub fn new_server_id() -> String {
    let mut raw = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut raw);
    raw.iter().map(|x| format!("{x:02x}")).collect()
}

/// 构造做种策略已处理标记键。
pub fn policy_key(rule_id: &str, hash_string: &str) -> String {
    format!("{rule_id}\x00{hash_string}")
}

/// 从做种策略已处理标记键中还原 hash（键格式异常时 ok=false）。
pub fn policy_key_hash(key: &str) -> (String, bool) {
    match key.split_once('\x00') {
        Some((_, hash)) => (hash.to_string(), true),
        None => (String::new(), false),
    }
}

/// 删除「关联种子已不存在」的标记，返回删除条数。
///
/// live 为当前全部种子的 hash 集合；key_hash 从键中取出关联 hash。
/// 键格式异常的条目留给人工排查，不猜测。
pub fn prune_hash_map(
    m: &mut HashMap<String, String>,
    live: &HashSet<String>,
    key_hash: fn(&str) -> (String, bool),
) -> i32 {
    let mut removed = 0;
    let mut stale: Vec<String> = Vec::new();
    for k in m.keys() {
        let (h, ok) = key_hash(k);
        if !ok {
            continue;
        }
        if !live.contains(&h) {
            stale.push(k.clone());
        }
    }
    for k in stale {
        m.remove(&k);
        removed += 1;
    }
    removed
}

/// 当前 Unix 时间戳（秒）。
pub fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

// ---------------------------------------------------------------------------
// 存储层
// ---------------------------------------------------------------------------

/// JSON 文件存储（线程安全）。
pub struct Store {
    path: String,
    state: RwLock<State>,
}

impl Store {
    /// 当前状态的只读守卫。
    ///
    /// 调用方在同一守卫内取出所需子结构的克隆即可，避免像 [`Store::get`] 那样
    /// 把整份 `State` 深拷贝一份；守卫存活期间不要跨 `.await` 持有。
    pub fn lock_read(&self) -> RwLockReadGuard<'_, State> {
        self.state.read()
    }

    /// 定向只读快照：在一次读守卫内按闭包取出所需子结构的克隆。
    ///
    /// 与 [`Store::get`] 走同一把读锁；内部状态在加载与每次发布前都已完成
    /// `normalize()`，故闭包取出的子结构与整份快照的归一化结果一致。闭包内不要
    /// 把内部引用带出本函数返回。
    pub fn snapshot<F, T>(&self, f: F) -> T
    where
        F: FnOnce(&State) -> T,
    {
        f(&*self.state.read())
    }

    /// 返回当前状态的深拷贝（调用方可自由修改，不影响内部数据）。
    pub fn get(&self) -> State {
        let mut cp = self.state.read().clone();
        cp.normalize();
        cp
    }

    /// 在锁内修改状态并持久化。先在副本上修改并完成持久化，成功后再发布到内存；
    /// 磁盘写入失败时内存状态保持不变。
    ///
    /// 全程持有写锁：clone → 修改 → 落盘 → 发布串行完成，避免两个并发 `update`
    /// 基于同一旧副本各自修改、后发布者覆盖先发布者造成丢更新（对照 Go `Update`
    /// 全程 `mu.Lock()`）。`save` 为同步磁盘写，持锁期间阻塞其它读写，与 Go 口径一致。
    pub fn update<F>(&self, f: F) -> Result<()>
    where
        F: FnOnce(&mut State),
    {
        let mut guard = self.state.write();
        let mut next = guard.clone();
        f(&mut next);
        next.normalize();
        self.save(&next)?;
        *guard = next;
        Ok(())
    }

    /// 与 [`Store::update`] 相同，但把落盘失败记入日志并返回 false。
    /// 供后台引擎使用：没有可回显错误的响应，不能静默吞掉失败。
    pub fn persist_update<F>(&self, f: F, what: &str) -> bool
    where
        F: FnOnce(&mut State),
    {
        match self.update(f) {
            Ok(()) => true,
            Err(err) => {
                tracing::warn!(what, err = %err);
                false
            }
        }
    }

    fn save(&self, st: &State) -> Result<()> {
        let data = serde_json::to_string_pretty(st).context("序列化状态失败")?;
        let dir = Path::new(&self.path)
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| Path::new(".").to_path_buf());
        fs::create_dir_all(&dir).context("创建状态目录失败")?;

        // 临时文件与目标文件位于同一目录，确保 Rename 在同一文件系统内原子完成。
        let tmp_name = dir.join(format!(
            ".sa-state-{}.tmp",
            Local::now().format("%Y%m%d%H%M%S%f")
        ));
        {
            let mut tmp = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp_name)
                .with_context(|| format!("创建临时状态文件失败: {tmp_name:?}"))?;
            tmp.write_all(data.as_bytes())?;
            tmp.sync_all()?;
            tmp.flush()?;
        }
        if let Err(err) = fs::rename(&tmp_name, &self.path) {
            let _ = fs::remove_file(&tmp_name);
            return Err(anyhow!(err).context("原子替换状态文件失败"));
        }

        // Rename 后同步目录项。部分 NAS/文件系统不支持目录 Sync；
        // 此时文件内容已原子替换，记录告警但不让内存回滚到旧版本。
        if let Err(err) = sync_dir(&dir) {
            tracing::warn!(dir = %dir.display(), err = %err, "同步状态目录失败，文件已替换");
        }
        Ok(())
    }
}

/// 加载状态文件，不存在时创建默认空状态。
/// 文件损坏时不拒绝启动：改名留档后按默认状态继续，用户可自行修好 JSON 再改回原名。
pub fn load(path: &str) -> Result<Store> {
    let s = Store {
        path: path.to_string(),
        state: RwLock::new(State::default()),
    };

    match fs::read(path) {
        Ok(data) => {
            let mut st: State = match serde_json::from_slice(&data) {
                Ok(st) => st,
                Err(parse_err) => {
                    let backup = archive_corrupt_state_file(path, Some(&data))?;
                    tracing::error!(
                        file = %path,
                        backup = %backup,
                        err = %parse_err,
                        "状态文件解析失败，已留档并改用默认状态"
                    );
                    return load_default(&s);
                }
            };
            let changed = st.normalize();
            if changed {
                s.save(&st).context("持久化服务器身份迁移失败")?;
            }
            *s.state.write() = st;
            Ok(s)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => load_default(&s),
        Err(err) => Err(anyhow!(err).context("读取状态文件失败")),
    }
}

fn load_default(s: &Store) -> Result<Store> {
    let mut data = State::default();
    data.servers = Vec::new();
    data.auto_move_rules = Vec::new();
    data.seed_policy_rules = Vec::new();
    data.speed_policy_rules = Vec::new();
    data.site_profiles = Vec::new();
    data.processed_moves = HashMap::new();
    data.processed_policy = HashMap::new();
    s.save(&data)?;
    Ok(Store {
        path: s.path.clone(),
        state: RwLock::new(data),
    })
}

/// 将损坏文件复制到同目录下通过 O_EXCL 排他创建的备份，
/// 同步并关闭备份后才删除原路径。复制中断时保留原件。
fn archive_corrupt_state_file(path: &str, expected: Option<&[u8]>) -> Result<String> {
    let base = format!("{path}.corrupt");
    for i in 0..1000 {
        let candidate = if i == 0 {
            base.clone()
        } else {
            format!("{base}.{}.{i}", Local::now().format("%Y%m%d%H%M%S.%6f"))
        };
        let mut dst = match OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&candidate)
        {
            Ok(f) => f,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(anyhow!(err).context("创建损坏状态备份失败")),
        };

        let mut src = OpenOptions::new()
            .read(true)
            .open(path)
            .map_err(|err| anyhow!(err).context("打开原损坏状态文件失败"))?;

        let mut hasher = Sha256::new();
        let mut copy_buf = [0u8; 64 * 1024];
        let mut copy_err: Option<std::io::Error> = None;
        loop {
            let n = match src.read(&mut copy_buf) {
                Ok(n) => n,
                Err(err) => {
                    copy_err = Some(err);
                    break;
                }
            };
            if n == 0 {
                break;
            }
            hasher.update(&copy_buf[..n]);
            if let Err(err) = dst.write_all(&copy_buf[..n]) {
                copy_err = Some(err);
                break;
            }
        }
        if let Some(want) = expected {
            let digest = hasher.finalize();
            if digest.as_slice() != Sha256::digest(want).as_slice() {
                copy_err = Some(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    "状态文件在读取与归档之间发生变化，拒绝用旧损坏快照替换新文件",
                ));
            }
        }
        if copy_err.is_none() {
            if let Err(err) = dst.sync_all() {
                copy_err = Some(err);
            }
        }
        dst.flush()?;
        drop(dst);
        drop(src);

        if let Some(err) = copy_err {
            let _ = fs::remove_file(&candidate);
            return Err(anyhow!(err).context("归档损坏状态文件失败"));
        }

        if let Err(err) = fs::remove_file(path) {
            // 备份已完整同步；原件仍在时保留两份并安全失败。
            return Err(anyhow!(err).context(format!(
                "备份已创建但无法移除原文件 {path}"
            )));
        }
        return Ok(candidate);
    }
    Err(anyhow!("无法分配唯一的损坏状态备份名：{base}"))
}

/// 补齐反序列化后可能缺失的映射表、服务器稳定身份，并把下线动作降级到安全一侧。
/// 返回值仅表示服务器身份是否发生变化，Load 据此将迁移结果立即持久化。
trait Normalize {
    fn normalize(&mut self) -> bool;
}

impl Normalize for State {
    fn normalize(&mut self) -> bool {
        let mut server_ids_changed = false;
        let mut seen: HashSet<String> = HashSet::new();
        for s in self.servers.iter_mut() {
            if s.id.is_empty() {
                s.id = new_server_id();
                server_ids_changed = true;
            }
            if !seen.insert(s.id.clone()) {
                s.id = new_server_id();
                server_ids_changed = true;
            }
        }
        if self.processed_moves.is_empty() {
            self.processed_moves = HashMap::new();
        }
        if self.processed_policy.is_empty() {
            self.processed_policy = HashMap::new();
        }
        if self.speed_policy_rules.is_empty() {
            self.speed_policy_rules = Vec::new();
        }
        if self.speed_policy_applied.is_empty() {
            self.speed_policy_applied = HashMap::new();
        }
        if self.site_profiles.is_empty() {
            self.site_profiles = Vec::new();
        }
        // 归档（move）已下线：旧规则改成暂停，避免被引擎静默跳过。
        for rule in self.seed_policy_rules.iter_mut() {
            if rule.action == "move" {
                rule.action = POLICY_ACTION_PAUSE.to_string();
            }
        }
        server_ids_changed
    }
}

/// 返回默认状态文件路径。dir 为空时返回当前目录下的 `sa-state.json`。
pub fn default_state_path(dir: &str) -> String {
    if dir.is_empty() {
        "sa-state.json".to_string()
    } else {
        Path::new(dir).join("sa-state.json").to_string_lossy().into_owned()
    }
}

/// 同步目录项（Unix）。失败时由调用方记录告警。
fn sync_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::io::FromRawFd;
        let bytes = dir.as_os_str().as_bytes();
        // libc::open 需要 NUL 结尾的 C 字符串；直接传切片指针会读到相邻垃圾字节导致 ENOENT。
        let c_path = std::ffi::CString::new(bytes).map_err(|_| anyhow!("目录路径包含 NUL 字节"))?;
        let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY) };
        if fd < 0 {
            return Err(anyhow!("打开目录失败: {}", std::io::Error::last_os_error()));
        }
        let file = unsafe { fs::File::from_raw_fd(fd) };
        let result = file.sync_all();
        drop(file);
        result.map_err(anyhow::Error::from)
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn test_normalize_site_host() {
        let cases = [
            ("http://tracker.m-team.cc:8443/announce", "tracker.m-team.cc"),
            ("HTTPS://Tracker.M-Team.CC/announce.php", "tracker.m-team.cc"),
            ("  tracker.m-team.cc  ", "tracker.m-team.cc"),
            ("www.m-team.cc", "m-team.cc"),
            ("m-team.cc.", "m-team.cc"),
            ("M-Team", "m-team"),
            ("", ""),
        ];
        for (raw, want) in cases {
            assert_eq!(normalize_site_host(raw), want, "raw={raw}");
        }
    }

    fn fixtures() -> Vec<SiteProfile> {
        vec![
            SiteProfile {
                id: "mt".into(),
                name: "M-Team".into(),
                r#match: "m-team".into(),
                trackers: Some(vec!["m-team.cc".into(), "kp.m-team.cc".into()]),
                enabled: true,
                ..Default::default()
            },
            SiteProfile {
                id: "ipt".into(),
                name: "IPTorrents".into(),
                r#match: "iptorrents".into(),
                trackers: Some(vec!["iptorrents.com".into(), "stackoverflow.tech".into()]),
                enabled: true,
                ..Default::default()
            },
            SiteProfile {
                id: "off".into(),
                name: "停用的站".into(),
                r#match: "disabled-site".into(),
                enabled: false,
                ..Default::default()
            },
        ]
    }

    #[test]
    fn test_match_site_profile() {
        let profiles = fixtures();
        let cases: [(&str, Option<&str>); 12] = [
            ("m-team.cc", Some("M-Team")),
            ("tracker.m-team.cc", Some("M-Team")),
            ("kp.m-team.cc", Some("M-Team")),
            ("http://tracker.m-team.cc:8443/announce/abc", Some("M-Team")),
            ("TRACKER.M-TEAM.CC", Some("M-Team")),
            ("stackoverflow.tech", Some("IPTorrents")),
            ("t.iptorrents.com", Some("IPTorrents")),
            ("m-teambition.com", None),
            ("disabled-site.cc", None),
            ("passthepopcorn.me", None),
            ("", None),
            ("m-team", Some("M-Team")),
        ];
        for (site, want) in cases {
            let (p, ok) = match_site_profile(&profiles, site);
            match want {
                Some(name) => {
                    assert!(ok, "site={site} 应命中");
                    assert_eq!(p.name, name, "site={site}");
                }
                None => assert!(!ok, "site={site} 不应命中"),
            }
        }
    }

    #[test]
    fn test_resolve_site_name() {
        let profiles = fixtures();
        let cases = [
            ("m-team", "M-Team"),
            ("tracker.m-team.cc", "M-Team"),
            ("  Tracker.M-Team.CC  ", "M-Team"),
            ("passthepopcorn.me", "passthepopcorn.me"),
            ("http://unknown.site:8080/announce", "unknown.site"),
            ("", ""),
        ];
        for (raw, want) in cases {
            assert_eq!(resolve_site_name(&profiles, raw), want, "raw={raw}");
        }
    }

    #[test]
    fn test_policy_key_roundtrip() {
        let key = policy_key("rule-1", "hash-abc");
        let (hash, ok) = policy_key_hash(&key);
        assert!(ok);
        assert_eq!(hash, "hash-abc");
        let (_, ok2) = policy_key_hash("no-nul");
        assert!(!ok2);
    }

    #[test]
    fn test_prune_hash_map() {
        let mut m: HashMap<String, String> = HashMap::new();
        m.insert(policy_key("r1", "hash-a"), "t1".into());
        m.insert(policy_key("r1", "hash-b"), "t2".into());
        m.insert("orphan-no-nul".into(), "t3".into());
        let mut live = HashSet::new();
        live.insert("hash-a".to_string());
        let removed = prune_hash_map(&mut m, &live, |k| policy_key_hash(k));
        assert_eq!(removed, 1);
        assert!(m.contains_key(&policy_key("r1", "hash-a")));
        assert!(m.contains_key("orphan-no-nul"));
    }

    #[test]
    fn test_applied_cap_lifecycle() {
        let mut st = State::default();
        st.set_applied_cap(7, SPEED_DIRECTION_DOWN, 320, true);
        assert_eq!(st.applied_cap(7, SPEED_DIRECTION_DOWN), 320);
        assert_eq!(st.applied_cap(7, SPEED_DIRECTION_UP), 0);
        st.set_applied_cap(7, SPEED_DIRECTION_UP, 180, true);
        st.clear_applied_dir(7, SPEED_DIRECTION_DOWN);
        let (a, ok) = st.applied(7);
        assert!(ok);
        assert_eq!(a.up, 180);
        st.clear_applied_dir(7, SPEED_DIRECTION_UP);
        assert!(!st.applied(7).1);
    }

    #[test]
    fn test_normalize_legacy_state() {
        let legacy: State = serde_json::from_str(
            r#"{"servers":[{"name":"legacy","url":"http://127.0.0.1:9091"}],"seedPolicyRules":[{"id":"old-rule","action":"move"}]}"#,
        )
        .unwrap();
        let mut st = legacy;
        let changed = st.normalize();
        assert!(changed);
        assert_eq!(st.servers.len(), 1);
        assert!(!st.servers[0].id.is_empty());
        assert_eq!(st.seed_policy_rules[0].action, POLICY_ACTION_PAUSE);
        assert!(st.processed_moves.is_empty());
        assert!(st.processed_policy.is_empty());
        assert!(st.speed_policy_applied.is_empty());
        assert!(st.speed_policy_rules.is_empty());
        assert!(st.site_profiles.is_empty());
    }

    #[test]
    fn test_load_and_persist_server_ids() {
        let dir = std::env::temp_dir().join(format!("seedark-state-{:x}", rand::random::<u64>()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        fs::write(
            &path,
            r#"{"servers":[{"name":"one","type":"transmission","url":"http://one","user":"u","pass":"p","enabled":true},{"name":"two","type":"qbittorrent","url":"http://two","user":"u","pass":"p","enabled":true}]}"#,
        )
        .unwrap();
        let store = load(path.to_str().unwrap()).unwrap();
        let first = store.get().servers;
        assert_eq!(first.len(), 2);
        assert!(!first[0].id.is_empty());
        assert!(!first[1].id.is_empty());
        assert_ne!(first[0].id, first[1].id);

        let reloaded = load(path.to_str().unwrap()).unwrap();
        let second = reloaded.get().servers;
        assert_eq!(second[0].id, first[0].id);
        assert_eq!(second[1].id, first[1].id);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_get_returns_deep_copy() {
        let dir = std::env::temp_dir().join(format!("seedark-state-{:x}", rand::random::<u64>()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let store = load(path.to_str().unwrap()).unwrap();
        store
            .update(|st| {
                st.servers.push(Server {
                    name: "original".into(),
                    ..Default::default()
                });
                st.processed_moves.insert("rule-a".into(), "hash-a".into());
            })
            .unwrap();

        let mut copy = store.get();
        copy.servers[0].name = "mutated".into();
        copy.processed_moves.insert("rule-a".into(), "mutated".into());
        copy.processed_moves.insert("new".into(), "entry".into());

        let got = store.get();
        assert_eq!(got.servers[0].name, "original");
        assert_eq!(got.processed_moves["rule-a"], "hash-a");
        assert!(!got.processed_moves.contains_key("new"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_snapshot_only_clones_requested_subtree() {
        let dir = std::env::temp_dir().join(format!("seedark-state-{:x}", rand::random::<u64>()));
        fs::create_dir_all(&dir).unwrap();
        let store = load(dir.join("state.json").to_str().unwrap()).unwrap();
        store
            .update(|st| {
                st.servers.push(Server {
                    id: "s1".into(),
                    name: "one".into(),
                    url: "http://one".into(),
                    ..Default::default()
                });
                st.auto_move_rules.push(AutoMoveRule {
                    id: "r1".into(),
                    name: "mv".into(),
                    target_dir: "/data".into(),
                    ..Default::default()
                });
            })
            .unwrap();

        // 一次读守卫内同时取两台服务器与规则名，快照彼此一致。
        let (servers, rules) = store.snapshot(|st| (st.servers.clone(), st.auto_move_rules.clone()));
        assert_eq!(servers.len(), 1);
        assert_eq!(rules.len(), 1);

        // 快照是独立副本：改动内部状态不回写快照。
        store
            .update(|st| st.servers[0].name = "renamed".into())
            .unwrap();
        assert_eq!(servers[0].name, "one");

        // 与整份 get() 的归一化结果对齐。
        let whole = store.get();
        assert_eq!(servers.len(), whole.servers.len());
        assert_eq!(rules.len(), whole.auto_move_rules.len());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_serializes_concurrent_counter() {
        // STATE-001：并发 update 基于同一旧副本各自修改会造成丢更新。全程持写锁
        // 串行化后，N 个任务各累加 M 次，最终计数必须等于 N*M（对照 Go Update 全程 Lock）。
        use std::sync::Arc;
        let dir = std::env::temp_dir().join(format!("seedark-state-{:x}", rand::random::<u64>()));
        fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(load(dir.join("state.json").to_str().unwrap()).unwrap());

        const TASKS: usize = 16;
        const INC: usize = 8;
        let mut handles = Vec::new();
        for _ in 0..TASKS {
            let s = store.clone();
            handles.push(std::thread::spawn(move || {
                for _ in 0..INC {
                    s.update(|st| {
                        let cur: usize = st
                            .processed_moves
                            .get("counter")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0);
                        st.processed_moves
                            .insert("counter".into(), (cur + 1).to_string());
                    })
                    .unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        let got = store.get();
        let n: usize = got
            .processed_moves
            .get("counter")
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(n, TASKS * INC);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn speed_rule_per_torrent_defaults_false_for_legacy_state() {
        // 旧状态文件缺少 perTorrent 字段时反序列化为 false，保持既有整组共享行为；
        // 显式 perTorrent=true 才按每种子限速。
        let legacy = r#"{
            "id": "r1", "name": "组", "enabled": true,
            "downLimit": 100, "upLimit": 0,
            "sites": [], "labels": [], "nameMatch": ""
        }"#;
        let rule: SpeedPolicyRule = serde_json::from_str(legacy).unwrap();
        assert!(!rule.per_torrent);

        let explicit = r#"{
            "id": "r1", "name": "组", "enabled": true,
            "downLimit": 100, "upLimit": 0, "perTorrent": true,
            "sites": [], "labels": [], "nameMatch": ""
        }"#;
        let rule: SpeedPolicyRule = serde_json::from_str(explicit).unwrap();
        assert!(rule.per_torrent);
    }
}
