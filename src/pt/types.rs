//! PT 中心对外 DTO。迁移自 Go `internal/pt/types.go`、`snapstore.go`、`v3.go`。

use crate::state::SiteProfile;
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// 状态 / 归属枚举
// ---------------------------------------------------------------------------

/// 种子的粗粒度状态（前端据此出文案与配色）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub enum Status {
    #[serde(rename = "seeding")]
    Seeding,
    #[serde(rename = "downloading")]
    Downloading,
    #[serde(rename = "paused")]
    Paused,
    #[serde(rename = "error")]
    Error,
    #[serde(rename = "other")]
    #[default]
    Other,
}

impl Status {
    pub fn as_str(&self) -> &'static str {
        match self {
            Status::Seeding => "seeding",
            Status::Downloading => "downloading",
            Status::Paused => "paused",
            Status::Error => "error",
            Status::Other => "other",
        }
    }
}

/// 最早可释放时间的判定依据。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub enum ReleaseReason {
    #[serde(rename = "min_days")]
    MinDays,
    #[serde(rename = "hr")]
    Hr,
    #[serde(rename = "ratio")]
    Ratio,
    #[serde(rename = "unknown")]
    #[default]
    Unknown,
}

impl ReleaseReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReleaseReason::MinDays => "min_days",
            ReleaseReason::Hr => "hr",
            ReleaseReason::Ratio => "ratio",
            ReleaseReason::Unknown => "unknown",
        }
    }
}

/// 做种群体健康档。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub enum Swarm {
    #[serde(rename = "scarce")]
    Scarce,
    #[serde(rename = "normal")]
    Normal,
    #[serde(rename = "abundant")]
    Abundant,
    #[serde(rename = "unknown")]
    #[default]
    Unknown,
}

impl Swarm {
    pub fn as_str(&self) -> &'static str {
        match self {
            Swarm::Scarce => "scarce",
            Swarm::Normal => "normal",
            Swarm::Abundant => "abundant",
            Swarm::Unknown => "unknown",
        }
    }
}

/// 增量可信度（对标 MoviePilot SiteStatistic 的口径标注）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub enum DeltaQuality {
    #[serde(rename = "exact")]
    Exact,
    #[serde(rename = "partial")]
    Partial,
    #[serde(rename = "unknown")]
    #[default]
    Unknown,
    #[serde(rename = "rollback")]
    Rollback,
}

impl DeltaQuality {
    pub fn as_str(&self) -> &'static str {
        match self {
            DeltaQuality::Exact => "exact",
            DeltaQuality::Partial => "partial",
            DeltaQuality::Unknown => "unknown",
            DeltaQuality::Rollback => "rollback",
        }
    }
}

/// 同内容分组结论。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub enum MatrixVerdict {
    #[serde(rename = "shared")]
    Shared,
    #[serde(rename = "duplicate")]
    Duplicate,
    #[serde(rename = "unknown")]
    #[default]
    Unknown,
}

impl MatrixVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            MatrixVerdict::Shared => "shared",
            MatrixVerdict::Duplicate => "duplicate",
            MatrixVerdict::Unknown => "unknown",
        }
    }
}

// ---------------------------------------------------------------------------
// 概览 / 台账
// ---------------------------------------------------------------------------

/// 磁盘余量。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DiskStat {
    #[serde(rename = "path")]
    pub path: String,
    #[serde(rename = "freeBytes")]
    pub free_bytes: i64,
    #[serde(rename = "totalBytes")]
    pub total_bytes: i64,
    #[serde(rename = "usedPercent")]
    pub used_percent: f64,
    #[serde(rename = "lowSpace")]
    pub low_space: bool,
    #[serde(rename = "targetFreeGb")]
    pub target_free_gb: f64,
}

/// 稀缺汇总。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ScarcityStat {
    #[serde(rename = "scarceCount")]
    pub scarce_count: i32,
    #[serde(rename = "scarceBytes")]
    pub scarce_bytes: i64,
    #[serde(rename = "unknownCount")]
    pub unknown_count: i32,
}

/// 时魔上限与逐站明细。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BonusCap {
    #[serde(rename = "perHour")]
    pub per_hour: f64,
    #[serde(rename = "configured")]
    pub configured: bool,
    #[serde(rename = "bestSite", skip_serializing_if = "Option::is_none")]
    pub best_site: Option<String>,
    #[serde(rename = "engine", skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(rename = "configCount")]
    pub config_count: i32,
    #[serde(rename = "measuredCount", skip_serializing_if = "is_zero_i32")]
    pub measured_count: i32,
    #[serde(rename = "totalPerHour")]
    pub total_per_hour: f64,
    #[serde(rename = "totalCount", skip_serializing_if = "is_zero_i32")]
    pub total_count: i32,
    #[serde(rename = "excludedCount", skip_serializing_if = "is_zero_i32")]
    pub excluded_count: i32,
    #[serde(rename = "sites", skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<BonusSiteCard>,
}

/// 概览时魔卡片的单站明细。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BonusSiteCard {
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "engine")]
    pub engine: String,
    #[serde(rename = "perHour")]
    pub per_hour: f64,
    #[serde(rename = "measuredHours")]
    pub measured_hours: f64,
    #[serde(rename = "measuredBySource")]
    pub measured_by_source: bool,
    #[serde(rename = "capPerHour")]
    pub cap_per_hour: f64,
    #[serde(rename = "aModel")]
    pub a_model: String,
    #[serde(rename = "aScale")]
    pub a_scale: f64,
    #[serde(rename = "localSumA")]
    pub local_sum_a: f64,
    #[serde(rename = "count")]
    pub count: i32,
    #[serde(rename = "observedA")]
    pub observed_a: f64,
    #[serde(rename = "excluded")]
    pub excluded: bool,
    #[serde(rename = "verified")]
    pub verified: bool,
}

/// 台账/日历/同内容共用的单颗种子快照。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TorrentRef {
    #[serde(rename = "id")]
    pub id: i64,
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "hash")]
    pub hash: String,
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "serverName", serialize_with = "ser_opt_str_empty")]
    pub server_name: Option<String>,
    #[serde(rename = "kind", serialize_with = "ser_opt_str_empty")]
    pub kind: Option<String>,
    #[serde(rename = "size")]
    pub size: i64,
    #[serde(rename = "seedDays")]
    pub seed_days: f64,
    #[serde(rename = "ratio")]
    pub ratio: f64,
    #[serde(rename = "uploaded30d")]
    pub uploaded_30: i64,
    #[serde(rename = "efficiency")]
    pub efficiency: f64,
    #[serde(rename = "score")]
    pub score: i32,
    #[serde(rename = "lastUpload")]
    pub last_upload: i64,
    #[serde(rename = "status")]
    pub status: Status,
    #[serde(rename = "labels")]
    pub labels: Vec<String>,
    #[serde(rename = "hrRisk")]
    pub hr_risk: bool,
    #[serde(rename = "hrDeadline")]
    pub hr_deadline: i64,
    #[serde(rename = "releaseAt")]
    pub release_at: i64,
    #[serde(rename = "releaseReason")]
    pub reason: ReleaseReason,
    #[serde(rename = "windowDays")]
    pub window_days: i32,
    #[serde(rename = "seeders")]
    pub seeders: i32,
    #[serde(rename = "leechers")]
    pub leechers: i32,
    #[serde(rename = "scarcity")]
    pub scarcity: i32,
    #[serde(rename = "swarm")]
    pub swarm: Swarm,
    #[serde(rename = "safeToRelease")]
    pub safe_to_release: bool,
    #[serde(rename = "releaseNote")]
    pub release_note: String,
    #[serde(rename = "ageDays")]
    pub age_days: f64,
    #[serde(rename = "ageSource")]
    pub age_source: String,
    #[serde(rename = "bonusPerHour")]
    pub bonus_per_hour: f64,
    #[serde(rename = "bonusPerGb")]
    pub bonus_per_gb: f64,
    #[serde(rename = "bonusMethod", skip_serializing_if = "String::is_empty")]
    pub bonus_method: String,
    #[serde(rename = "bonusMethodKey", skip_serializing_if = "String::is_empty")]
    pub bonus_method_key: String,
    #[serde(rename = "savePath", skip_serializing_if = "String::is_empty")]
    pub save_path: String,
    #[serde(rename = "contentPath", skip_serializing_if = "opt_str_is_none_or_empty")]
    pub content_path: Option<String>,
    #[serde(rename = "idleDays")]
    pub idle_days: i32,
    #[serde(rename = "uploadedToday")]
    pub uploaded_today: i64,
    #[serde(rename = "todayQuality")]
    pub today_quality: DeltaQuality,
    /// 仅供内部汇总使用，Go 的 TorrentRef DTO 不对外输出这两个累计值。
    #[serde(skip_serializing, default)]
    pub uploaded_ever: i64,
    #[serde(skip_serializing, default)]
    pub downloaded_ever: i64,
    #[serde(rename = "invalidSeed")]
    pub invalid_seed: bool,
    #[serde(rename = "invalidReason", skip_serializing_if = "String::is_empty")]
    pub invalid_reason: String,
    #[serde(rename = "contractUntil")]
    pub contract_until: i64,
    #[serde(rename = "contractDaysLeft")]
    pub contract_days_left: i32,
    #[serde(rename = "contractBreach")]
    pub contract_breach: bool,
    #[serde(rename = "hasContract")]
    pub has_contract: bool,
}

/// 采样窗口覆盖情况。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SampleCoverage {
    #[serde(rename = "days")]
    pub days: i32,
    #[serde(rename = "from")]
    pub from: String,
    #[serde(rename = "to")]
    pub to: String,
    #[serde(rename = "lastSample")]
    pub last_sample: i64,
    #[serde(rename = "full")]
    pub full: bool,
}

/// 保种契约。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Contract {
    #[serde(rename = "hash")]
    pub hash: String,
    #[serde(rename = "until")]
    pub until: i64,
    #[serde(rename = "note", skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(rename = "createdAt")]
    pub created_at: i64,
}

/// 设置契约入参。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ContractRequest {
    #[serde(rename = "hash")]
    pub hash: String,
    #[serde(rename = "days")]
    pub days: i32,
    #[serde(rename = "until")]
    pub until: i64,
    #[serde(rename = "note")]
    pub note: String,
}

/// 站点维度的体积/数量统计。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SiteSize {
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "count")]
    pub count: i32,
    #[serde(rename = "size")]
    pub size: i64,
}

/// 站点维度的完整统计（概览用）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SiteStat {
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "count")]
    pub count: i32,
    #[serde(rename = "size")]
    pub size: i64,
    #[serde(rename = "uploaded30d")]
    pub uploaded_30: i64,
    #[serde(rename = "ratio")]
    pub ratio: f64,
    #[serde(rename = "budgetBytes")]
    pub budget_bytes: i64,
    #[serde(rename = "overBudget")]
    pub over_budget: bool,
    #[serde(rename = "uploadedToday")]
    pub uploaded_today: i64,
    #[serde(rename = "todayQuality")]
    pub today_quality: DeltaQuality,
    #[serde(rename = "bonusSet", skip_serializing_if = "is_false_bool")]
    pub bonus_set: bool,
    #[serde(rename = "bonusPerHour", skip_serializing_if = "is_zero_f64")]
    pub bonus_per_hour: f64,
    #[serde(rename = "bonusCapPerHour", skip_serializing_if = "is_zero_f64")]
    pub bonus_cap_per_hour: f64,
    #[serde(rename = "bonusEngine", skip_serializing_if = "String::is_empty")]
    pub bonus_engine: String,
    #[serde(rename = "bonusMeasuredHours", skip_serializing_if = "is_zero_f64")]
    pub bonus_measured_hours: f64,
    #[serde(rename = "bonusMeasuredBySource", skip_serializing_if = "is_false_bool")]
    pub bonus_measured_by_source: bool,
    #[serde(rename = "bonusAModel", skip_serializing_if = "String::is_empty")]
    pub bonus_a_model: String,
    #[serde(rename = "bonusAScale", skip_serializing_if = "is_zero_f64")]
    pub bonus_a_scale: f64,
    #[serde(rename = "bonusPendingReason", skip_serializing_if = "String::is_empty")]
    pub bonus_pending_reason: String,
    #[serde(rename = "bonusMeasuredPoints", skip_serializing_if = "is_zero_i32")]
    pub bonus_measured_points: i32,
    #[serde(rename = "trackers", skip_serializing_if = "Option::is_none")]
    pub trackers: Option<Vec<String>>,
}

/// 未来可释放日期。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpcomingDay {
    #[serde(rename = "date")]
    pub date: String,
    #[serde(rename = "count")]
    pub count: i32,
    #[serde(rename = "bytes")]
    pub bytes: i64,
}

/// 概览页数据。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Overview {
    #[serde(rename = "torrentCount")]
    pub torrent_count: i32,
    #[serde(rename = "seedCount")]
    pub seed_count: i32,
    #[serde(rename = "totalSize")]
    pub total_size: i64,
    #[serde(rename = "uploaded30d")]
    pub uploaded_30: i64,
    #[serde(rename = "avgEfficiency")]
    pub avg_efficiency: f64,
    #[serde(rename = "hrRiskCount")]
    pub hr_risk_count: i32,
    #[serde(rename = "readyCount")]
    pub ready_count: i32,
    #[serde(rename = "readyBytes")]
    pub ready_bytes: i64,
    #[serde(rename = "vaultCount")]
    pub vault_count: i32,
    #[serde(rename = "vaultBytes")]
    pub vault_bytes: i64,
    #[serde(rename = "groupCount")]
    pub group_count: i32,
    #[serde(rename = "reclaimableBytes")]
    pub reclaimable_bytes: i64,
    #[serde(rename = "sharedGroups")]
    pub shared_groups: i32,
    #[serde(rename = "sites")]
    pub sites: Vec<SiteStat>,
    #[serde(rename = "upcoming")]
    pub upcoming: Vec<UpcomingDay>,
    #[serde(rename = "generatedAt")]
    pub generated_at: i64,
    #[serde(rename = "coverage")]
    pub coverage: SampleCoverage,
    #[serde(rename = "windowDays")]
    pub window_days: i32,
    #[serde(rename = "disk")]
    pub disk: DiskStat,
    #[serde(rename = "scarcity")]
    pub scarcity: ScarcityStat,
    #[serde(rename = "bonusCap")]
    pub bonus_cap: BonusCap,
    #[serde(rename = "idleCount")]
    pub idle_count: i32,
    #[serde(rename = "idleBytes")]
    pub idle_bytes: i64,
    #[serde(rename = "invalidCount")]
    pub invalid_count: i32,
    #[serde(rename = "invalidBytes")]
    pub invalid_bytes: i64,
    #[serde(rename = "contractCount")]
    pub contract_count: i32,
    #[serde(rename = "contractBreach")]
    pub contract_breach: i32,
    #[serde(rename = "contractDueCount")]
    pub contract_due_count: i32,
    #[serde(rename = "contractDueBytes")]
    pub contract_due_bytes: i64,
    #[serde(rename = "overBudgetCount")]
    pub over_budget_count: i32,
    #[serde(rename = "overBudgetBytes")]
    pub over_budget_bytes: i64,
    #[serde(rename = "warnings")]
    pub warnings: Vec<String>,
    #[serde(rename = "uploadedToday")]
    pub uploaded_today: i64,
    #[serde(rename = "todayQuality")]
    pub today_quality: DeltaQuality,
    #[serde(rename = "todayNote")]
    pub today_note: String,
}

/// 台账汇总。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LedgerTotals {
    #[serde(rename = "count")]
    pub count: i32,
    #[serde(rename = "size")]
    pub size: i64,
    #[serde(rename = "uploaded30d")]
    pub uploaded_30: i64,
    #[serde(rename = "avgEfficiency")]
    pub avg_efficiency: f64,
    #[serde(rename = "zeroUpload")]
    pub zero_upload: i32,
    #[serde(rename = "windowDays")]
    pub window_days: i32,
    #[serde(rename = "idleCount")]
    pub idle_count: i32,
    #[serde(rename = "invalidCount")]
    pub invalid_count: i32,
    #[serde(rename = "contractBreach")]
    pub contract_breach: i32,
}

/// 资产台账。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Ledger {
    #[serde(rename = "rows")]
    pub rows: Vec<TorrentRef>,
    #[serde(rename = "totals")]
    pub totals: LedgerTotals,
    #[serde(rename = "sites")]
    pub sites: Vec<SiteSize>,
}

/// 日历当日清单条目。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CalendarTorrent {
    #[serde(rename = "id")]
    pub id: i64,
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "size")]
    pub size: i64,
    #[serde(rename = "seedDays")]
    pub seed_days: f64,
    #[serde(rename = "hrRisk")]
    pub hr_risk: bool,
    #[serde(rename = "releaseAt")]
    pub release_at: i64,
    #[serde(rename = "reason")]
    pub reason: ReleaseReason,
}

/// 一个有释放计划的日期。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CalendarDay {
    #[serde(rename = "date")]
    pub date: String,
    #[serde(rename = "count")]
    pub count: i32,
    #[serde(rename = "bytes")]
    pub bytes: i64,
    #[serde(rename = "ready")]
    pub ready: bool,
    #[serde(rename = "hrRisk")]
    pub hr_risk: i32,
    #[serde(rename = "torrents")]
    pub torrents: Vec<CalendarTorrent>,
    #[serde(rename = "contractDue")]
    pub contract_due: i32,
}

/// 日历顶部汇总。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CalendarSummary {
    #[serde(rename = "todayBytes")]
    pub today_bytes: i64,
    #[serde(rename = "weekBytes")]
    pub week_bytes: i64,
    #[serde(rename = "monthBytes")]
    pub month_bytes: i64,
    #[serde(rename = "hrCount")]
    pub hr_count: i32,
    #[serde(rename = "contractDue")]
    pub contract_due: i32,
    #[serde(rename = "contractBreach")]
    pub contract_breach: i32,
}

/// 只有数量与体积的统计。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CountBytes {
    #[serde(rename = "count")]
    pub count: i32,
    #[serde(rename = "bytes")]
    pub bytes: i64,
}

/// 释放日历。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Calendar {
    #[serde(rename = "month")]
    pub month: String,
    #[serde(rename = "days")]
    pub days: Vec<CalendarDay>,
    #[serde(rename = "unknown")]
    pub unknown: CountBytes,
    #[serde(rename = "summary")]
    pub summary: CalendarSummary,
}

/// 档案里的文件条目。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VaultFile {
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "size")]
    pub size: i64,
}

/// 档案条目（对外 DTO）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VaultEntry {
    #[serde(rename = "id")]
    pub id: String,
    #[serde(rename = "hash")]
    pub hash: String,
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "size")]
    pub size: i64,
    #[serde(rename = "deletedAt")]
    pub deleted_at: i64,
    #[serde(rename = "seedDays")]
    pub seed_days: f64,
    #[serde(rename = "ratio")]
    pub ratio: f64,
    #[serde(rename = "uploadedEver")]
    pub uploaded_ever: i64,
    #[serde(rename = "labels")]
    pub labels: Vec<String>,
    #[serde(rename = "serverName", serialize_with = "ser_opt_str_empty")]
    pub server_name: Option<String>,
    #[serde(rename = "kind", serialize_with = "ser_opt_str_empty")]
    pub kind: Option<String>,
    #[serde(rename = "savePath")]
    pub save_path: String,
    #[serde(rename = "hasTorrent")]
    pub has_torrent: bool,
    #[serde(rename = "canRevive")]
    pub can_revive: bool,
    #[serde(rename = "reason")]
    pub reason: String,
    #[serde(rename = "reasonNote")]
    pub reason_note: String,
}

/// 档案列表响应。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VaultList {
    #[serde(rename = "entries")]
    pub entries: Vec<VaultEntry>,
    #[serde(rename = "total")]
    pub total: i32,
    #[serde(rename = "bytes")]
    pub bytes: i64,
}

/// 同内容分组里的一个副本。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContentCopy {
    #[serde(rename = "id")]
    pub id: i64,
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "serverName", serialize_with = "ser_opt_str_empty")]
    pub server_name: Option<String>,
    #[serde(rename = "kind", serialize_with = "ser_opt_str_empty")]
    pub kind: Option<String>,
    #[serde(rename = "status")]
    pub status: Status,
    #[serde(rename = "size")]
    pub size: i64,
    #[serde(rename = "uploaded")]
    pub uploaded: i64,
    #[serde(rename = "labels")]
    pub labels: Vec<String>,
}

/// 同一个内容在多个站/多台下载器上的副本集合。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContentGroup {
    #[serde(rename = "key")]
    pub key: String,
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "size")]
    pub size: i64,
    #[serde(rename = "totalBytes")]
    pub total_bytes: i64,
    #[serde(rename = "reclaimableBytes")]
    pub reclaimable_bytes: i64,
    #[serde(rename = "verdict")]
    pub verdict: MatrixVerdict,
    #[serde(rename = "sites")]
    pub sites: Vec<String>,
    #[serde(rename = "sameDownloader")]
    pub same_downloader: bool,
    #[serde(rename = "multiServer")]
    pub multi_server: bool,
    #[serde(rename = "copies")]
    pub copies: Vec<ContentCopy>,
}

/// 同内容汇总。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MatrixSummary {
    #[serde(rename = "groups")]
    pub groups: i32,
    #[serde(rename = "reclaimableBytes")]
    pub reclaimable_bytes: i64,
    #[serde(rename = "sharedGroups")]
    pub shared_groups: i32,
}

/// 同内容矩阵。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Matrix {
    #[serde(rename = "groups")]
    pub groups: Vec<ContentGroup>,
    #[serde(rename = "summary")]
    pub summary: MatrixSummary,
}

/// 当前快照里检测到的站点。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DetectedSite {
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "count")]
    pub count: i32,
}

/// 站点规则响应。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SitesResponse {
    #[serde(rename = "profiles")]
    pub profiles: Vec<SiteProfile>,
    #[serde(rename = "detected")]
    pub detected: Vec<DetectedSite>,
}

// ---------------------------------------------------------------------------
// 快照 / 考核
// ---------------------------------------------------------------------------

/// 一次站点侧快照。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SiteSnapshot {
    #[serde(rename = "id")]
    pub id: String,
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "siteName", skip_serializing_if = "String::is_empty")]
    pub site_name: String,
    #[serde(rename = "domain", skip_serializing_if = "String::is_empty")]
    pub domain: String,
    #[serde(rename = "at")]
    pub at: i64,
    #[serde(rename = "source", skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(rename = "sourceAt", skip_serializing_if = "is_zero_i64")]
    pub source_at: i64,
    #[serde(rename = "uploaded", skip_serializing_if = "is_zero_i64")]
    pub uploaded: i64,
    #[serde(rename = "hasUploaded", skip_serializing_if = "is_false_bool")]
    pub has_uploaded: bool,
    #[serde(rename = "downloaded", skip_serializing_if = "is_zero_i64")]
    pub downloaded: i64,
    #[serde(rename = "ratio", skip_serializing_if = "is_zero_f64")]
    pub ratio: f64,
    #[serde(rename = "bonus", skip_serializing_if = "is_zero_f64")]
    pub bonus: f64,
    #[serde(rename = "seedBonus", skip_serializing_if = "is_zero_f64")]
    pub seed_bonus: f64,
    #[serde(rename = "levelName", skip_serializing_if = "String::is_empty")]
    pub level_name: String,
    #[serde(rename = "seedingCount", skip_serializing_if = "is_zero_i32")]
    pub seeding_count: i32,
    #[serde(rename = "seedingSize", skip_serializing_if = "is_zero_i64")]
    pub seeding_size: i64,
    #[serde(rename = "hnrUnsatisfied", skip_serializing_if = "is_zero_i32")]
    pub hnr_unsatisfied: i32,
    #[serde(rename = "hnrPreWarning", skip_serializing_if = "is_zero_i32")]
    pub hnr_pre_warning: i32,
    #[serde(rename = "lastAccessAt", skip_serializing_if = "is_zero_i64")]
    pub last_access_at: i64,
    #[serde(rename = "note", skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// 编辑快照的入参。`Option::None` 表示请求未提供该字段，沿用旧值；
/// `Some` 才覆盖（包括显式置 0 / 空串）。Source/SourceAt/Domain 是数据源自动采集的
/// 元数据，手工编辑不允许改动，合并时一律保留旧值，因此这里不提供对应字段。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SnapshotUpdate {
    #[serde(rename = "site")]
    pub site: Option<String>,
    #[serde(rename = "at")]
    pub at: Option<i64>,
    #[serde(rename = "uploaded")]
    pub uploaded: Option<i64>,
    #[serde(rename = "hasUploaded")]
    pub has_uploaded: Option<bool>,
    #[serde(rename = "downloaded")]
    pub downloaded: Option<i64>,
    #[serde(rename = "ratio")]
    pub ratio: Option<f64>,
    #[serde(rename = "bonus")]
    pub bonus: Option<f64>,
    #[serde(rename = "seedBonus")]
    pub seed_bonus: Option<f64>,
    #[serde(rename = "levelName")]
    pub level_name: Option<String>,
    #[serde(rename = "seedingCount")]
    pub seeding_count: Option<i32>,
    #[serde(rename = "seedingSize")]
    pub seeding_size: Option<i64>,
    #[serde(rename = "hnrUnsatisfied")]
    pub hnr_unsatisfied: Option<i32>,
    #[serde(rename = "hnrPreWarning")]
    pub hnr_pre_warning: Option<i32>,
    #[serde(rename = "lastAccessAt")]
    pub last_access_at: Option<i64>,
    #[serde(rename = "note")]
    pub note: Option<String>,
}

/// 本地口径与站点口径的比值。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SnapshotDiff {
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "sites", skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<String>,
    #[serde(rename = "daysSince")]
    pub days_since: f64,
    #[serde(rename = "localVsSiteRatio")]
    pub local_vs_site_ratio: f64,
    #[serde(rename = "bonusPerHourMeasured", skip_serializing_if = "is_zero_f64")]
    pub bonus_per_hour_measured: f64,
    #[serde(rename = "bonusMeasuredHours", skip_serializing_if = "is_zero_f64")]
    pub bonus_measured_hours: f64,
    #[serde(rename = "bonusMeasuredOk", skip_serializing_if = "is_false_bool")]
    pub bonus_measured_ok: bool,
    #[serde(rename = "bonusMeasuredBySource", skip_serializing_if = "is_false_bool")]
    pub bonus_measured_by_source: bool,
    #[serde(rename = "bonusPerHourFormula", skip_serializing_if = "is_zero_f64")]
    pub bonus_per_hour_formula: f64,
    #[serde(rename = "bonusSumA", skip_serializing_if = "is_zero_f64")]
    pub bonus_sum_a: f64,
    #[serde(rename = "bonusASumObserved", skip_serializing_if = "is_zero_f64")]
    pub bonus_a_sum_observed: f64,
    #[serde(rename = "bonusAScale", skip_serializing_if = "is_zero_f64")]
    pub bonus_a_scale: f64,
}

/// GET /pt/snapshots 响应。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SnapshotsResponse {
    #[serde(rename = "items")]
    pub items: Vec<SiteSnapshot>,
    #[serde(rename = "diff")]
    pub diff: Vec<SnapshotDiff>,
}

/// 站点考核目标。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Exam {
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "deadline", skip_serializing_if = "is_zero_i64")]
    pub deadline: i64,
    #[serde(rename = "minRatio", skip_serializing_if = "is_zero_f64")]
    pub min_ratio: f64,
    #[serde(rename = "minUploadGb", skip_serializing_if = "is_zero_f64")]
    pub min_upload_gb: f64,
    #[serde(rename = "minSeedingSizeGb", skip_serializing_if = "is_zero_f64")]
    pub min_seeding_size_gb: f64,
    #[serde(rename = "minSeedDays", skip_serializing_if = "is_zero_f64")]
    pub min_seed_days: f64,
}

/// 考核进度。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ExamProgress {
    #[serde(rename = "localUploadGb")]
    pub local_upload_gb: f64,
    #[serde(rename = "localSeedingSizeGb")]
    pub local_seeding_size_gb: f64,
    #[serde(rename = "localRatio")]
    pub local_ratio: f64,
    #[serde(rename = "daysLeft")]
    pub days_left: f64,
    #[serde(rename = "met")]
    pub met: Vec<String>,
    #[serde(rename = "missing")]
    pub missing: Vec<String>,
}

/// 一条考核 + 进度。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ExamItem {
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "deadline", skip_serializing_if = "is_zero_i64")]
    pub deadline: i64,
    #[serde(rename = "minRatio", skip_serializing_if = "is_zero_f64")]
    pub min_ratio: f64,
    #[serde(rename = "minUploadGb", skip_serializing_if = "is_zero_f64")]
    pub min_upload_gb: f64,
    #[serde(rename = "minSeedingSizeGb", skip_serializing_if = "is_zero_f64")]
    pub min_seeding_size_gb: f64,
    #[serde(rename = "minSeedDays", skip_serializing_if = "is_zero_f64")]
    pub min_seed_days: f64,
    #[serde(rename = "siteName", skip_serializing_if = "String::is_empty")]
    pub site_name: String,
    #[serde(rename = "progress")]
    pub progress: ExamProgress,
    #[serde(rename = "lowerBound")]
    pub lower_bound: bool,
    #[serde(rename = "note")]
    pub note: String,
}

/// 一条本地生成的提醒。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ExamAlert {
    #[serde(rename = "level")]
    pub level: String,
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "title")]
    pub title: String,
    #[serde(rename = "detail")]
    pub detail: String,
}

/// GET /pt/exams 响应。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ExamResponse {
    #[serde(rename = "items")]
    pub items: Vec<ExamItem>,
    #[serde(rename = "alerts")]
    pub alerts: Vec<ExamAlert>,
}

// ---------------------------------------------------------------------------
// 淘汰建议（v3.go）
// ---------------------------------------------------------------------------

/// 淘汰建议触发条件。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EvictionTrigger {
    #[serde(rename = "freeBytes")]
    pub free_bytes: i64,
    #[serde(rename = "targetFreeGb")]
    pub target_free_gb: f64,
    #[serde(rename = "needBytes")]
    pub need_bytes: i64,
    #[serde(rename = "low")]
    pub low: bool,
}

/// 一条淘汰建议。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EvictionCandidate {
    #[serde(rename = "hash")]
    pub hash: String,
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "size")]
    pub size: i64,
    #[serde(rename = "seeders")]
    pub seeders: i32,
    #[serde(rename = "scarcity")]
    pub scarcity: i32,
    #[serde(rename = "bonusPerGb")]
    pub bonus_per_gb: f64,
    #[serde(rename = "bonusEff", skip_serializing_if = "Option::is_none")]
    pub bonus_eff: Option<f64>,
    #[serde(rename = "efficiency")]
    pub efficiency: f64,
    #[serde(rename = "safeToRelease")]
    pub safe_to_release: bool,
    #[serde(rename = "reason")]
    pub reason: String,
    #[serde(rename = "cumulativeBytes")]
    pub cumulative_bytes: i64,
}

/// 淘汰建议响应。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Eviction {
    #[serde(rename = "trigger")]
    pub trigger: EvictionTrigger,
    #[serde(rename = "candidates")]
    pub candidates: Vec<EvictionCandidate>,
    #[serde(rename = "totalBytes")]
    pub total_bytes: i64,
    #[serde(rename = "note")]
    pub note: String,
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

fn is_false_bool(v: &bool) -> bool {
    !*v
}

fn ser_opt_str_empty<S>(v: &Option<String>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(v.as_deref().unwrap_or(""))
}

fn opt_str_is_none_or_empty(v: &Option<String>) -> bool {
    v.as_deref().map(|x| x.is_empty()).unwrap_or(true)
}
