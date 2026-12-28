//! 通知中心端点（迁移自 Go `internal/api/notify.go`）。

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{delete, get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::json;

use crate::api::util;
use crate::api::Handler;
use crate::notify::{
    self, Channel, CATEGORY_SYSTEM, LEVEL_SUCCESS, ListQuery, Notification, PushSubscription,
};

// ---------------------------------------------------------------------------
// 路由
// ---------------------------------------------------------------------------

/// 合并通知中心子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new()
        .route("/notifications", get(list_notifications).delete(clear_notifications))
        .route("/notifications/summary", get(notification_summary))
        .route("/notifications/read", post(mark_notifications_read))
        .route("/notifications/read-all", post(mark_all_notifications_read))
        .route("/notifications/test", post(test_notification))
        .route("/notifications/settings", get(get_notification_settings).put(save_notification_settings))
        .route("/notifications/push/key", get(push_public_key))
        .route("/notifications/push/subscribe", post(save_push_subscription))
        .route("/notifications/push/unsubscribe", post(delete_push_subscription))
        .route("/notifications/clawbot/status", get(claw_bot_status))
        .route("/notifications/clawbot/qrcode", post(claw_bot_qrcode))
        .route("/notifications/clawbot/logout", post(claw_bot_logout))
        .route("/notifications/qqbot/status", get(qq_bot_status))
        .route("/notifications/qqbot/qrcode", post(qq_bot_qrcode))
        .route("/notifications/qqbot/logout", post(qq_bot_logout))
        .route("/notifications/feishu/status", get(feishu_auth_status))
        .route("/notifications/feishu/qrcode", post(feishu_auth_qrcode))
        .route("/notifications/feishu/logout", post(feishu_auth_logout))
        .route("/notifications/dingtalk/status", get(dingtalk_auth_status))
        .route("/notifications/dingtalk/qrcode", post(dingtalk_auth_qrcode))
        .route("/notifications/dingtalk/logout", post(dingtalk_auth_logout))
        .route("/notifications/{id}", delete(delete_notification))
}

// ---------------------------------------------------------------------------
// 辅助
// ---------------------------------------------------------------------------

fn notify_ready(h: &Handler) -> Option<&Arc<notify::Service>> {
    h.notify_svc.as_ref()
}

/// 解析状态端点的 `refresh` 查询参数。
///
/// 对齐 Go `c.DefaultQuery("refresh", "1") != "0"`：缺省与任何非 `"0"` 取值均为 true，
/// 仅字面 `"0"` 表示只读本地状态。
fn parse_refresh(q: &HashMap<String, String>) -> bool {
    q.get("refresh").map(|v| v.trim()).unwrap_or("1") != "0"
}

#[derive(Debug, Default, Deserialize)]
struct IdsBody {
    #[serde(default)]
    ids: Vec<String>,
    #[serde(default)]
    read: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ClearQuery {
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct TestBody {
    #[serde(default)]
    channel: String,
}

#[derive(Debug, Default, Deserialize)]
struct SettingsBody {
    #[serde(default)]
    channels: Vec<Channel>,
}

#[derive(Debug, Default, Deserialize)]
pub struct NotificationQuery {
    #[serde(default)]
    filter: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    limit: Option<String>,
    #[serde(default)]
    offset: Option<String>,
}

// ---------------------------------------------------------------------------
// 列表 / 摘要 / 已读 / 删除
// ---------------------------------------------------------------------------

/// GET /api/notifications 通知列表（filter=unread、category、分页）。
pub async fn list_notifications(
    State(h): State<Arc<Handler>>,
    Query(q): Query<NotificationQuery>,
) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    let res = svc.list(ListQuery {
        filter: q.filter,
        category: q.category,
        limit: util::parse_query_i64(q.limit.as_deref(), 100),
        offset: util::parse_query_i64(q.offset.as_deref(), 0),
    });
    util::ok(res)
}

/// GET /api/notifications/summary 未读摘要（顶栏角标轮询用）。
pub async fn notification_summary(State(h): State<Arc<Handler>>) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    util::ok(svc.summary())
}

/// POST /api/notifications/read 标记指定通知已读/未读。
pub async fn mark_notifications_read(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    let body: IdsBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    if body.ids.is_empty() {
        return util::err(StatusCode::BAD_REQUEST, "缺少通知 ID");
    }
    let updated = svc.set_read(&body.ids, body.read.unwrap_or(true));
    let unread = svc.summary().unread;
    util::ok(json!({ "updated": updated, "unread": unread }))
}

/// POST /api/notifications/read-all 全部标记已读。
pub async fn mark_all_notifications_read(State(h): State<Arc<Handler>>) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    let updated = svc.mark_all_read();
    let unread = svc.summary().unread;
    util::ok(json!({ "updated": updated, "unread": unread }))
}

/// DELETE /api/notifications/:id 删除单条通知。
pub async fn delete_notification(State(h): State<Arc<Handler>>, Path(id): Path<String>) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    if !svc.delete(&id) {
        return util::err(StatusCode::NOT_FOUND, "通知不存在");
    }
    let unread = svc.summary().unread;
    util::ok(json!({ "deleted": true, "unread": unread }))
}

/// DELETE /api/notifications 清空通知（scope=all 全部 / unread 仅未读）。
pub async fn clear_notifications(
    State(h): State<Arc<Handler>>,
    Query(q): Query<ClearQuery>,
) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    let scope = q
        .scope
        .unwrap_or_else(|| "read".to_string())
        .trim()
        .to_lowercase();
    if scope != "read" && scope != "all" {
        return util::err(StatusCode::BAD_REQUEST, "scope 仅支持 read 或 all");
    }
    let cleared = svc.clear(&scope);
    let unread = svc.summary().unread;
    util::ok(json!({ "cleared": cleared, "unread": unread }))
}

// ---------------------------------------------------------------------------
// 测试 / 渠道设置
// ---------------------------------------------------------------------------

/// POST /api/notifications/test 向指定渠道发一条测试消息。
pub async fn test_notification(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    // Go 用 `_ = c.ShouldBindJSON(&body)` 忽略解析失败，按空渠道处理（写站内测试通知）。
    let body: TestBody = serde_json::from_slice(&bytes).unwrap_or_default();
    let channel = body.channel.trim().to_lowercase();
    if !channel.is_empty() {
        if let Err(e) = svc.test_channel(&channel).await {
            return util::err(StatusCode::BAD_REQUEST, e.to_string());
        }
        return util::ok(json!({ "ok": true }));
    }
    let mut n = Notification::new();
    n.level = LEVEL_SUCCESS.to_string();
    n.category = CATEGORY_SYSTEM.to_string();
    n.event = Some("notify.test".into());
    n.title = "测试通知".into();
    n.message = "这是一条测试通知，用于验证通知中心与推送渠道是否正常。".into();
    let item = svc.add(n.clone()).unwrap_or(n);
    util::ok(item)
}

/// GET /api/notifications/settings 通知渠道配置。
pub async fn get_notification_settings(State(h): State<Arc<Handler>>) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    util::ok(svc.channels())
}

/// PUT /api/notifications/settings 保存通知渠道配置。
pub async fn save_notification_settings(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    let body: SettingsBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(_) => return util::err(StatusCode::BAD_REQUEST, "请求参数错误"),
    };
    if let Err(e) = svc.save_channels(body.channels) {
        return util::err(StatusCode::BAD_REQUEST, e.to_string());
    }
    util::ok(svc.channels())
}

// ---------------------------------------------------------------------------
// 浏览器 Web Push
// ---------------------------------------------------------------------------

/// GET /api/notifications/push/key 返回 VAPID 公钥（前端用作 `applicationServerKey`）。
pub async fn push_public_key(State(h): State<Arc<Handler>>) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    util::ok(json!({ "publicKey": svc.web_push_public_key() }))
}

/// POST /api/notifications/push/subscribe 保存或更新当前浏览器的推送订阅（按 endpoint 去重）。
pub async fn save_push_subscription(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    let sub: PushSubscription = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(_) => return util::err(StatusCode::BAD_REQUEST, "请求参数错误"),
    };
    if let Err(e) = svc.save_push_subscription(sub) {
        return util::err(StatusCode::BAD_REQUEST, e);
    }
    util::ok(json!({ "ok": true }))
}

#[derive(Debug, Default, Deserialize)]
struct UnsubscribeBody {
    #[serde(default)]
    endpoint: String,
}

/// POST /api/notifications/push/unsubscribe 移除当前浏览器的推送订阅。
pub async fn delete_push_subscription(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    let body: UnsubscribeBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(_) => return util::err(StatusCode::BAD_REQUEST, "请求参数错误"),
    };
    if let Err(e) = svc.delete_push_subscription(&body.endpoint) {
        return util::err(StatusCode::BAD_REQUEST, e);
    }
    util::ok(json!({ "ok": true }))
}

// ---------------------------------------------------------------------------
// ClawBot 微信机器人
// ---------------------------------------------------------------------------

/// GET /api/notifications/clawbot/status ClawBot 登录状态。
pub async fn claw_bot_status(
    State(h): State<Arc<Handler>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    util::ok(svc.claw_bot_status(parse_refresh(&q)).await)
}

/// POST /api/notifications/clawbot/qrcode 刷新 ClawBot 登录二维码。
pub async fn claw_bot_qrcode(State(h): State<Arc<Handler>>) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    match svc.claw_bot_refresh_qrcode().await {
        Ok(status) => util::ok(status),
        Err(e) => util::err(StatusCode::BAD_REQUEST, format!("刷新二维码失败: {e}")),
    }
}

/// POST /api/notifications/clawbot/logout 退出 ClawBot 登录。
pub async fn claw_bot_logout(State(h): State<Arc<Handler>>) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    util::ok(svc.claw_bot_logout().await)
}

// ---------------------------------------------------------------------------
// QQ 机器人
// ---------------------------------------------------------------------------

/// GET /api/notifications/qqbot/status QQ 机器人登录状态。
pub async fn qq_bot_status(
    State(h): State<Arc<Handler>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    util::ok(svc.qq_bot_status(parse_refresh(&q)).await)
}

/// POST /api/notifications/qqbot/qrcode 刷新 QQ 机器人二维码。
pub async fn qq_bot_qrcode(State(h): State<Arc<Handler>>) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    match svc.qq_bot_refresh_qrcode().await {
        Ok(status) => util::ok(status),
        Err(e) => util::err(StatusCode::BAD_REQUEST, format!("刷新二维码失败: {e}")),
    }
}

/// POST /api/notifications/qqbot/logout 退出 QQ 机器人登录。
pub async fn qq_bot_logout(State(h): State<Arc<Handler>>) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    util::ok(svc.qq_bot_logout().await)
}

// ---------------------------------------------------------------------------
// 飞书
// ---------------------------------------------------------------------------

/// GET /api/notifications/feishu/status 飞书授权状态。
pub async fn feishu_auth_status(
    State(h): State<Arc<Handler>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    util::ok(svc.feishu_auth_status(parse_refresh(&q)).await)
}

/// POST /api/notifications/feishu/qrcode 刷新飞书授权二维码。
pub async fn feishu_auth_qrcode(State(h): State<Arc<Handler>>) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    match svc.feishu_auth_refresh_qrcode().await {
        Ok(status) => util::ok(status),
        Err(e) => util::err(StatusCode::BAD_REQUEST, format!("刷新二维码失败: {e}")),
    }
}

/// POST /api/notifications/feishu/logout 退出飞书授权。
pub async fn feishu_auth_logout(State(h): State<Arc<Handler>>) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    util::ok(svc.feishu_auth_logout().await)
}

// ---------------------------------------------------------------------------
// 钉钉
// ---------------------------------------------------------------------------

/// GET /api/notifications/dingtalk/status 钉钉授权状态。
pub async fn dingtalk_auth_status(
    State(h): State<Arc<Handler>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    util::ok(svc.dingtalk_auth_status(parse_refresh(&q)).await)
}

/// POST /api/notifications/dingtalk/qrcode 刷新钉钉授权二维码。
pub async fn dingtalk_auth_qrcode(State(h): State<Arc<Handler>>) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    match svc.dingtalk_auth_refresh_qrcode().await {
        Ok(status) => util::ok(status),
        Err(e) => util::err(StatusCode::BAD_REQUEST, format!("刷新二维码失败: {e}")),
    }
}

/// POST /api/notifications/dingtalk/logout 退出钉钉授权。
pub async fn dingtalk_auth_logout(State(h): State<Arc<Handler>>) -> Response {
    let Some(svc) = notify_ready(&h) else {
        return util::err(StatusCode::SERVICE_UNAVAILABLE, "通知服务未启用");
    };
    util::ok(svc.dingtalk_auth_logout().await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_param_defaults_true() {
        assert!(parse_refresh(&HashMap::new()));
    }

    #[test]
    fn refresh_param_explicit_values() {
        let mut q = HashMap::new();
        q.insert("refresh".into(), "0".into());
        assert!(!parse_refresh(&q));

        q.insert("refresh".into(), "1".into());
        assert!(parse_refresh(&q));
        // 对齐 Go：除字面 "0" 外一律视为 true（含 "false" 等非 "0" 取值）。
        q.insert("refresh".into(), "false".into());
        assert!(parse_refresh(&q));
    }
}
