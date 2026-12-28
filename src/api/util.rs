//! 响应辅助函数（迁移自 Go `internal/api/util.go` 与 handlers.go 中的 respond* 系列）。
//!
//! 统一响应格式见 [`crate::models::ApiResponse`]：成功 `code=0,message="success"`；
//! 失败 `code=1,message=...[,errorCode=...]`。所有回传文案经
//! [`crate::rpc::sanitize_client_msg`] 脱敏，避免上游错误内嵌带凭据的地址泄露。

use std::time::Duration;

use axum::body::Body;
use axum::http::{header, StatusCode};
use axum::response::Response;
use rand::RngCore;
use serde::Serialize;
use serde_json::Value;

use crate::driver::{ErrInvalid, ErrUnsupported};
use crate::models::{
    ApiResponse, ApiResponseBody, ERR_CODE_INVALID_ARGUMENT, ERR_CODE_UNSUPPORTED,
};
use crate::rpc::sanitize_client_msg;

/// 200 成功信封：`{code:0,message:"success",data}`，载荷随信封一次性序列化，
/// 不先构建 `serde_json::Value` 中间树。
fn success_body<T: Serialize>(data: &T) -> Vec<u8> {
    serde_json::to_vec(&ApiResponseBody {
        code: 0,
        message: "success",
        data: Some(data),
        error_code: None,
    })
    .unwrap_or_default()
}

/// 以 `application/json; charset=utf-8` 把已序列化的 JSON 字节包成响应。
fn into_json(status: StatusCode, body: Vec<u8>) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Body::from(body))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

/// 成功响应：200 `{code:0,message:"success",data}`。
///
/// `data` 已是现成的 `Value`，直接借用其序列化为信封体，不再二次构造包装对象。
pub fn ok_value(data: Value) -> Response {
    into_json(StatusCode::OK, success_body(&data))
}

/// 统一以 `application/json; charset=utf-8` 输出 API 包装响应（与 Gin `c.JSON` 一致）。
pub fn json_api(status: StatusCode, resp: &ApiResponse) -> Response {
    let body = serde_json::to_vec(resp).unwrap_or_default();
    into_json(status, body)
}

/// 成功响应：序列化任意可序列化对象作为 `data`。
///
/// 单次遍历直写响应体，不经过 `Value` 中间表示，大列表（数千条种子 / 台账）
/// 不再产生 Value 树分配与二次遍历。
pub fn ok<T: Serialize>(data: T) -> Response {
    into_json(StatusCode::OK, success_body(&data))
}

/// 失败响应：统一脱敏后按指定状态码返回 `{code:1,message}`。
pub fn err(status: StatusCode, msg: impl Into<String>) -> Response {
    let msg = sanitize_client_msg(&msg.into());
    json_api(status, &ApiResponse::error(msg))
}

/// 带稳定错误码的失败响应（高频且后端可自行判定的错误）。
pub fn err_code(status: StatusCode, code: &str, msg: impl Into<String>) -> Response {
    let msg = sanitize_client_msg(&msg.into());
    json_api(status, &ApiResponse::error_with_code(code, msg))
}

/// 下载器调用失败的统一响应。
///
/// - 能力差异（[`ErrUnsupported`]）：501，让界面据此隐藏入口；
/// - 参数不合法（[`ErrInvalid`]）：400 直说；
/// - 其它上游故障：502。
pub fn backend_err(action: &str, error: &anyhow::Error) -> Response {
    if error.downcast_ref::<ErrUnsupported>().is_some() {
        return err_code(
            StatusCode::NOT_IMPLEMENTED,
            ERR_CODE_UNSUPPORTED,
            format!("{action}：{error}"),
        );
    }
    if error.downcast_ref::<ErrInvalid>().is_some() {
        return err_code(
            StatusCode::BAD_REQUEST,
            ERR_CODE_INVALID_ARGUMENT,
            format!("{action}：{error}"),
        );
    }
    err(StatusCode::BAD_GATEWAY, format!("{action}: {error}"))
}

/// 格式化 Go 风格时长（`2s` / `500ms` / `1m30s` / `1h2m3s`），用于持久化轮询间隔。
pub fn format_duration(d: Duration) -> String {
    let nanos = d.as_nanos();
    if nanos % 1_000_000 != 0 {
        return format!("{nanos}ns");
    }
    let ms = d.as_millis();
    if ms % 1000 != 0 {
        return format!("{ms}ms");
    }
    let secs = d.as_secs();
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    let mut out = String::new();
    if h > 0 {
        out.push_str(&format!("{h}h"));
    }
    if m > 0 {
        out.push_str(&format!("{m}m"));
    }
    if s > 0 || out.is_empty() {
        out.push_str(&format!("{s}s"));
    }
    out
}

/// 解析整数查询参数；缺省返回 `default`，解析失败（含空串/非法值）回落 0。
///
/// 对齐 Go `strconv.Atoi(c.DefaultQuery(key, default))` 忽略解析错误的容错口径：非法值
/// 不再让 axum Query 提取器整体 400，而是按 0 处理，避免前端历史链接因畸形分页参数被拒。
pub fn parse_query_i64(raw: Option<&str>, default: i64) -> i64 {
    match raw {
        None => default,
        Some(s) => s.trim().parse::<i64>().unwrap_or(0),
    }
}

/// 生成带前缀的唯一 ID（随机 4 字节十六进制 + 时分秒戳）。
pub fn new_id(prefix: &str) -> String {
    let mut buf = [0u8; 4];
    rand::thread_rng().fill_bytes(&mut buf);
    let hex = buf.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let stamp = chrono::Local::now().format("%H%M%S").to_string();
    format!("{prefix}-{hex}-{stamp}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use serde_json::json;

    async fn body_bytes(resp: Response) -> Vec<u8> {
        axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("响应体可读")
            .to_vec()
    }

    #[test]
    fn parse_query_i64_falls_back_per_go() {
        assert_eq!(parse_query_i64(None, 200), 200);
        assert_eq!(parse_query_i64(Some("42"), 100), 42);
        // 非法值与空串回落 0，对齐 Go `strconv.Atoi` 忽略错误。
        assert_eq!(parse_query_i64(Some("abc"), 100), 0);
        assert_eq!(parse_query_i64(Some(""), 100), 0);
        assert_eq!(parse_query_i64(Some("  -7 "), 100), -7);
    }

    #[tokio::test]
    async fn ok_wraps_payload_in_success_envelope() {
        let resp = ok(json!({"name": "种子", "n": 3}));
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_TYPE)
                .map(|v| v.to_str().unwrap())
                .unwrap(),
            "application/json; charset=utf-8"
        );
        let bytes = body_bytes(resp).await;
        // 字段顺序与信封骨架：code, message, data。
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(
            text.starts_with(r#"{"code":0,"message":"success","data":"#),
            "envelope 布局异常: {text}"
        );
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["code"], 0);
        assert_eq!(v["message"], "success");
        assert_eq!(v["data"]["name"], "种子");
        assert_eq!(v["data"]["n"], 3);
    }

    #[tokio::test]
    async fn ok_value_keeps_existing_value() {
        let resp = ok_value(json!({"ids": [1, 2, 3]}));
        let v: Value = serde_json::from_slice(&body_bytes(resp).await).unwrap();
        assert_eq!(v["code"], 0);
        assert_eq!(v["message"], "success");
        assert_eq!(v["data"]["ids"], json!([1, 2, 3]));
    }

    #[tokio::test]
    async fn ok_null_data_serializes_null() {
        // 与原行为一致：data 恒序列化，载荷为 null 时输出 `"data":null`。
        let resp = ok(Value::Null);
        let text = String::from_utf8(body_bytes(resp).await).unwrap();
        assert_eq!(text, r#"{"code":0,"message":"success","data":null}"#);
    }

    #[tokio::test]
    async fn err_response_carries_code_status_and_message() {
        let resp = err(StatusCode::BAD_GATEWAY, "上游故障");
        assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
        let v: Value = serde_json::from_slice(&body_bytes(resp).await).unwrap();
        assert_eq!(v["code"], 1);
        assert!(v["message"].as_str().unwrap().contains("上游故障"));
        assert!(v.get("data").is_none());
        assert!(v.get("errorCode").is_none());

        let resp = err_code(StatusCode::NOT_IMPLEMENTED, "unsupported", "不支持");
        assert_eq!(resp.status(), StatusCode::NOT_IMPLEMENTED);
        let v: Value = serde_json::from_slice(&body_bytes(resp).await).unwrap();
        assert_eq!(v["code"], 1);
        assert_eq!(v["errorCode"], "unsupported");
    }

    #[tokio::test]
    async fn ok_escapes_payload_strings() {
        let resp = ok(json!({"s": "a\"b\nc<>&"}));
        let v: Value = serde_json::from_slice(&body_bytes(resp).await).unwrap();
        assert_eq!(v["data"]["s"], "a\"b\nc<>&");
    }
}

