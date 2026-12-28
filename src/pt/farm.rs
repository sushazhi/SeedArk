//! 站点刷流看板：农场流量日聚合与站点促销（倍率）。迁移自 Go `internal/pt/farm.go`。
//!
//! 全套数据只有本地采样的实测增量；站点侧数字只来自手工登记的快照，算不出就留空。

use crate::pt::store::SampleDelta;
use crate::pt::types::SampleCoverage;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const FARM_MIN_DAYS: i32 = 7;
pub const FARM_MAX_DAYS: i32 = 30;
pub const FARM_TOP_N: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FarmDay {
    #[serde(rename = "date")]
    pub date: String,
    #[serde(rename = "up", default)]
    pub up: i64,
    #[serde(rename = "down", default)]
    pub down: i64,
    /// Known=false 表示当天缺可比基线，前端画空档而不是 0。
    #[serde(rename = "known", default)]
    pub known: bool,
    #[serde(rename = "downKnown", default)]
    pub down_known: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FarmTop {
    #[serde(rename = "hash")]
    pub hash: String,
    #[serde(rename = "name")]
    pub name: String,
    #[serde(rename = "size", default)]
    pub size: i64,
    #[serde(rename = "uploaded", default)]
    pub uploaded: i64,
    #[serde(rename = "downloaded", default)]
    pub downloaded: i64,
    #[serde(rename = "efficiency", default)]
    pub efficiency: f64,
    #[serde(rename = "deleted", default)]
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FarmPromo {
    #[serde(rename = "siteUploadedFrom", default)]
    pub site_uploaded_from: i64,
    #[serde(rename = "siteUploadedTo", default)]
    pub site_uploaded_to: i64,
    #[serde(rename = "siteDelta", default)]
    pub site_delta: i64,
    #[serde(rename = "localDelta", default)]
    pub local_delta: i64,
    #[serde(rename = "fromAt", default)]
    pub from_at: i64,
    #[serde(rename = "toAt", default)]
    pub to_at: i64,
    #[serde(rename = "spanDays", default)]
    pub span_days: f64,
    #[serde(rename = "localDays", default)]
    pub local_days: i32,
}

fn is_false(v: &bool) -> bool { !*v }
fn is_zero_i64(v: &i64) -> bool { *v == 0 }
fn is_zero_f64(v: &f64) -> bool { *v == 0.0 }

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SiteFarm {
    #[serde(rename = "site")]
    pub site: String,
    #[serde(rename = "days", default)]
    pub days: Vec<FarmDay>,
    #[serde(rename = "uploaded", default)]
    pub uploaded: i64,
    #[serde(rename = "downloaded", default)]
    pub downloaded: i64,
    #[serde(rename = "knownDays", default)]
    pub known_days: i32,
    #[serde(rename = "downDays", default)]
    pub down_days: i32,
    #[serde(rename = "dailyUpload", default)]
    pub daily_upload: f64,
    #[serde(rename = "coverage", default)]
    pub coverage: f64,
    #[serde(rename = "count", default)]
    pub count: i32,
    #[serde(rename = "size", default)]
    pub size: i64,
    #[serde(rename = "siteUploadedSet", skip_serializing_if = "is_false")]
    pub site_uploaded_set: bool,
    #[serde(rename = "siteUploaded", skip_serializing_if = "is_zero_i64")]
    pub site_uploaded: i64,
    #[serde(rename = "siteDownloaded", skip_serializing_if = "is_zero_i64")]
    pub site_downloaded: i64,
    #[serde(rename = "siteRatio", skip_serializing_if = "is_zero_f64")]
    pub site_ratio: f64,
    #[serde(rename = "siteAt", skip_serializing_if = "is_zero_i64")]
    pub site_at: i64,
    #[serde(rename = "promo", skip_serializing_if = "Option::is_none")]
    pub promo: Option<f64>,
    #[serde(rename = "promoDays", skip_serializing_if = "is_zero_f64")]
    pub promo_days: f64,
    #[serde(rename = "promoNote", skip_serializing_if = "String::is_empty")]
    pub promo_note: String,
    #[serde(rename = "promoDetail", skip_serializing_if = "Option::is_none")]
    pub promo_detail: Option<FarmPromo>,
    #[serde(rename = "top", default)]
    pub top: Vec<FarmTop>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FarmTotals {
    #[serde(rename = "uploaded", default)]
    pub uploaded: i64,
    #[serde(rename = "downloaded", default)]
    pub downloaded: i64,
    #[serde(rename = "dailyUpload", default)]
    pub daily_upload: f64,
    #[serde(rename = "knownDays", default)]
    pub known_days: i32,
    #[serde(rename = "count", default)]
    pub count: i32,
    #[serde(rename = "size", default)]
    pub size: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FarmReport {
    #[serde(rename = "days", default)]
    pub days: i32,
    #[serde(rename = "from")]
    pub from: String,
    #[serde(rename = "to")]
    pub to: String,
    #[serde(rename = "series", default)]
    pub series: Vec<String>,
    #[serde(rename = "sites", default)]
    pub sites: Vec<SiteFarm>,
    #[serde(rename = "totals", default)]
    pub totals: FarmTotals,
    #[serde(rename = "coverage")]
    pub coverage: SampleCoverage,
    #[serde(rename = "expectedDays", default)]
    pub expected_days: i32,
    #[serde(rename = "sampledDays", default)]
    pub sampled_days: i32,
    #[serde(rename = "coverageRatio", default)]
    pub coverage_ratio: f64,
    #[serde(rename = "sampleGaps", default)]
    pub sample_gaps: Vec<String>,
    #[serde(rename = "unattributedUploaded", skip_serializing_if = "is_zero_i64")]
    pub unattributed_uploaded: i64,
    #[serde(rename = "unattributedDownloaded", skip_serializing_if = "is_zero_i64")]
    pub unattributed_downloaded: i64,
    #[serde(rename = "note", default)]
    pub note: String,
}

pub fn ratio_float(a: i32, b: i32) -> f64 {
    if b <= 0 {
        return 0.0;
    }
    round2(a as f64 / b as f64)
}

pub fn site_uploaded_present(s: &crate::pt::types::SiteSnapshot) -> bool {
    s.has_uploaded || s.uploaded > 0
}

pub fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

pub fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// 把 Unix 秒转成宿主本地时区的日期时间（与 Go `time.Unix(...).In(time.Local)` 一致）。
pub fn local_dt(t: i64) -> chrono::DateTime<chrono::Local> {
    chrono::DateTime::from_timestamp(t, 0)
        .map(|dt| dt.with_timezone(&chrono::Local))
        .unwrap_or_else(chrono::Local::now)
}

pub fn day_key(t: i64) -> String {
    local_dt(t).format("%Y-%m-%d").to_string()
}

/// 占位：deltas 类型别名，供 mod.rs 组装。
pub type Deltas = HashMap<String, HashMap<String, SampleDelta>>;

/// 单种在窗口内的上传/下载累计。
#[derive(Debug, Clone, Default)]
pub struct Contrib {
    pub up: i64,
    pub down: i64,
}
