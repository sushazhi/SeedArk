//! PT v3 端点：淘汰建议、站点快照、考核目标、PT 全局阈值、站点对照表。
//! 迁移自 Go `internal/api/pt_v3.go`。
//!
//! 全部是「只读输出建议」或「记录用户录入」两类，没有一条会删种、暂停或上站。

use std::collections::HashMap;
use std::sync::Arc;

use axum::{
    Router,
    body::to_bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    response::Response,
    routing,
};
use serde::Deserialize;
use serde_json::json;

use crate::api::pt::{json_body, pt_ready, query_raw};
use crate::api::util;
use crate::api::Handler;
use crate::pt::registry::{bind_tracker, unbind_tracker};
use crate::pt::types::{Exam, SiteSnapshot, SnapshotUpdate};
use crate::pt::PtError;
use crate::state::PTSettings;

/// v3 子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new()
        .route("/pt/eviction", routing::get(pt_eviction))
        .route("/pt/activity", routing::get(pt_activity))
        .route("/pt/lone", routing::get(pt_lone))
        .route("/pt/snapshots", routing::get(pt_snapshots))
        .route("/pt/snapshots", routing::post(pt_add_snapshot))
        .route("/pt/snapshots/import", routing::post(pt_import_snapshots))
        .route("/pt/snapshots/id/{id}", routing::put(pt_update_snapshot))
        .route("/pt/snapshots/id/{id}", routing::delete(pt_delete_snapshot))
        .route("/pt/snapshots/site/{site}", routing::delete(pt_delete_snapshots))
        .route("/pt/exams", routing::get(pt_exams))
        .route("/pt/exams", routing::post(pt_save_exam))
        .route("/pt/exams/{site}", routing::delete(pt_delete_exam))
        .route("/pt/settings", routing::get(pt_get_settings))
        .route("/pt/settings", routing::post(pt_save_settings))
        .route("/pt/sites/registry", routing::get(pt_site_registry))
        .route("/pt/sites/trackers/bind", routing::post(pt_bind_tracker))
        .route("/pt/sites/trackers/unbind", routing::post(pt_unbind_tracker))
}

// ---------------------------------------------------------------------------
// 淘汰建议 / 活跃热力 / 未做种内容
// ---------------------------------------------------------------------------

/// GET /pt/eviction 淘汰建议：磁盘紧张时先放哪几颗。
/// freeGb 可覆盖设置里的释放目标；limit 默认 50。
async fn pt_eviction(State(h): State<Arc<Handler>>, Query(q): Query<HashMap<String, String>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let free_gb = query_raw(&q, "freeGb").parse::<f64>().unwrap_or(0.0);
    let limit = query_raw(&q, "limit").parse::<i32>().unwrap_or(0);
    match svc.eviction(free_gb, limit).await {
        Ok(out) => util::ok(out),
        Err(e) => util::err(StatusCode::BAD_GATEWAY, format!("计算淘汰建议失败: {e}")),
    }
}

/// GET /pt/activity 活跃热力图（7×24，近 14 天）。
async fn pt_activity(State(h): State<Arc<Handler>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.activity().await {
        Ok(out) => util::ok(out),
        Err(e) => util::err(StatusCode::BAD_GATEWAY, format!("计算活跃热力图失败: {e}")),
    }
}

/// GET /pt/lone 下载目录里「有文件但没在做种」的条目（只读提示，不删）。
async fn pt_lone(State(h): State<Arc<Handler>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.lone().await {
        Ok(out) => util::ok(out),
        Err(e) => util::err(StatusCode::BAD_GATEWAY, format!("扫描未做种内容失败: {e}")),
    }
}

// ---------------------------------------------------------------------------
// 站点快照
// ---------------------------------------------------------------------------

/// GET /pt/snapshots 站点侧快照列表与「本地 vs 站点」偏差。
async fn pt_snapshots(State(h): State<Arc<Handler>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.snapshots().await {
        Ok(out) => util::ok(out),
        Err(e) => util::err(StatusCode::BAD_GATEWAY, e),
    }
}

/// POST /pt/snapshots 手工登记一条站点快照。
async fn pt_add_snapshot(State(h): State<Arc<Handler>>, body: axum::body::Body) -> Response {
    let snap: SiteSnapshot = match json_body(body).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.add_snapshot(snap).await {
        Ok(saved) => util::ok(saved),
        Err(e) => snapshot_error_str(&e),
    }
}

/// POST /pt/snapshots/import 批量导入，支持 {"items":[...]} 或直接数组。
async fn pt_import_snapshots(State(h): State<Arc<Handler>>, body: axum::body::Body) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let bytes = match to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(_) => return util::err(StatusCode::BAD_REQUEST, "读取请求体失败"),
    };
    #[derive(Deserialize, Default)]
    struct ImportBody {
        #[serde(default)]
        items: Vec<SiteSnapshot>,
    }
    let items: Vec<SiteSnapshot> = match serde_json::from_slice::<ImportBody>(&bytes) {
        Ok(b) => b.items,
        Err(_) => match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => {
                return util::err(
                    StatusCode::BAD_REQUEST,
                    "导入文件格式无效，应为 JSON 数组或 {items:[]}",
                )
            }
        },
    };
    match svc.import_snapshots(items).await {
        Ok(n) => util::ok(json!({"imported": n})),
        Err(e) => snapshot_error_str(&e),
    }
}

/// PUT /pt/snapshots/id/:id 编辑单条快照。
async fn pt_update_snapshot(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    body: axum::body::Body,
) -> Response {
    let upd: SnapshotUpdate = match json_body(body).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.update_snapshot(&id, upd).await {
        Ok(saved) => util::ok(saved),
        Err(e) => snapshot_error(&e),
    }
}

/// DELETE /pt/snapshots/id/:id 删除单条快照。
async fn pt_delete_snapshot(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.delete_snapshot(&id).await {
        Ok((true, _)) => util::ok(json!({"deleted": true})),
        Ok((false, _)) => util::err(StatusCode::NOT_FOUND, "快照不存在"),
        Err(e) => snapshot_error_str(&e),
    }
}

/// DELETE /pt/snapshots/site/:site 清空某站快照历史。
async fn pt_delete_snapshots(State(h): State<Arc<Handler>>, Path(site): Path<String>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.delete_snapshots(&site).await {
        Ok((true, _)) => util::ok(json!({"deleted": true})),
        Ok((false, _)) => util::err(StatusCode::NOT_FOUND, "该站点没有快照"),
        Err(e) => snapshot_error_str(&e),
    }
}

/// 快照写错误：资源不存在 404，写盘失败 500，请求不合法 400，上游失败 502
/// （对齐 Go `IsNotFound` / `IsSnapshotSaveError`）。
fn snapshot_error(e: &PtError) -> Response {
    let status = match e {
        PtError::NotFound(_) => StatusCode::NOT_FOUND,
        PtError::Save(_) => StatusCode::INTERNAL_SERVER_ERROR,
        PtError::Upstream(_) => StatusCode::BAD_GATEWAY,
        PtError::BadRequest(_) => StatusCode::BAD_REQUEST,
    };
    util::err(status, e.to_string())
}

/// 字符串错误口径：写盘失败 500，其余 400（对齐 Go `IsSnapshotSaveError` 的前缀判定）。
fn snapshot_error_str(e: &str) -> Response {
    let status = if e.starts_with("保存快照失败") {
        StatusCode::INTERNAL_SERVER_ERROR
    } else {
        StatusCode::BAD_REQUEST
    };
    util::err(status, e)
}

// ---------------------------------------------------------------------------
// 考核目标
// ---------------------------------------------------------------------------

/// GET /pt/exams 考核目标与进度。
async fn pt_exams(State(h): State<Arc<Handler>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.exams().await {
        Ok(out) => util::ok(out),
        Err(e) => util::err(StatusCode::BAD_GATEWAY, e),
    }
}

/// POST /pt/exams 保存考核目标。
async fn pt_save_exam(State(h): State<Arc<Handler>>, body: axum::body::Body) -> Response {
    let exam: Exam = match json_body(body).await {
        Ok(e) => e,
        Err(r) => return r,
    };
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.save_exam(exam).await {
        Ok(saved) => util::ok(saved),
        Err(e) => util::err(StatusCode::BAD_REQUEST, e),
    }
}

/// DELETE /pt/exams/:site 删除考核目标。
async fn pt_delete_exam(State(h): State<Arc<Handler>>, Path(site): Path<String>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.delete_exam(&site).await {
        Ok((true, _)) => util::ok(json!({"deleted": true})),
        Ok((false, _)) => util::err(StatusCode::NOT_FOUND, "该站点没有考核目标"),
        Err(e) => snapshot_error_str(&e),
    }
}

// ---------------------------------------------------------------------------
// PT 全局阈值
// ---------------------------------------------------------------------------

/// GET /pt/settings 读取 PT 全局阈值。
async fn pt_get_settings(State(h): State<Arc<Handler>>) -> Response {
    let mut st = h.state.snapshot(|st| st.pt_settings.clone());
    if st.scarce_seeders <= 0 {
        st.scarce_seeders = 10; // 与 pt.defaultScarceSeeders 一致
    }
    util::ok(st)
}

/// POST /pt/settings 保存 PT 全局阈值。
/// ScarceSeeders 为 0 时按默认值处理；ReleaseTargetFreeGB 为 0 表示不做磁盘触发。
async fn pt_save_settings(State(h): State<Arc<Handler>>, body: axum::body::Body) -> Response {
    let in_cfg: PTSettings = match json_body(body).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if in_cfg.scarce_seeders < 0 || in_cfg.release_target_free_gb < 0.0 {
        return util::err(StatusCode::BAD_REQUEST, "阈值不能为负数");
    }
    if let Err(e) = h.state.update(|s| s.pt_settings = in_cfg.clone()) {
        return util::err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    if let Some(svc) = &h.pt_svc {
        svc.invalidate_refs();
    }
    util::ok(in_cfg)
}

// ---------------------------------------------------------------------------
// 站点对照表（tracker 主机 ↔ 站点）
// ---------------------------------------------------------------------------

/// 绑定/解绑请求体。站点用名字而不是 ID。
#[derive(Deserialize, Default)]
#[serde(default)]
struct TrackerRef {
    site: String,
    host: String,
}

/// GET /pt/sites/registry 站点对照表：每个站名下有哪些 announce 主机、哪些主机还没站认领。
async fn pt_site_registry(State(h): State<Arc<Handler>>) -> Response {
    let svc = match pt_ready(&h) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.site_registry().await {
        Ok(out) => util::ok(out),
        Err(e) => util::err(StatusCode::BAD_GATEWAY, format!("生成站点对照表失败: {e}")),
    }
}

/// POST /pt/sites/trackers/bind 把一个 announce 主机登记到站点名下。
async fn pt_bind_tracker(State(h): State<Arc<Handler>>, body: axum::body::Body) -> Response {
    let in_ref: TrackerRef = match json_body(body).await {
        Ok(r) => r,
        Err(r) => return r,
    };
    match bind_tracker(&h.state, &in_ref.site, &in_ref.host) {
        Ok(saved) => {
            if let Some(svc) = &h.pt_svc {
                svc.invalidate_refs();
            }
            util::ok(saved)
        }
        Err(e) => util::err(StatusCode::BAD_REQUEST, e),
    }
}

/// POST /pt/sites/trackers/unbind 从站点规则里移除一个 tracker 主机。
async fn pt_unbind_tracker(State(h): State<Arc<Handler>>, body: axum::body::Body) -> Response {
    let in_ref: TrackerRef = match json_body(body).await {
        Ok(r) => r,
        Err(r) => return r,
    };
    match unbind_tracker(&h.state, &in_ref.site, &in_ref.host) {
        Ok(saved) => {
            if let Some(svc) = &h.pt_svc {
                svc.invalidate_refs();
            }
            util::ok(saved)
        }
        Err(e) => util::err(StatusCode::BAD_REQUEST, e),
    }
}
