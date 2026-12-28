//! trim.file.convertPath：把 Transmission 报上来的内部路径（/vol1/...）转成宿主语义路径。
//!
//! 官方规范：token 每次从进程环境读取，不持久化、不打印；错误信息不得包含 token。
//! 迁移自 Go `internal/platform/fnos/trimapi.go`。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

const TRIM_CONVERT_ENDPOINT: &str = "trim.file.convertPath";
const TRIM_API_URL: &str = "http://localhost/api/v1/trimapp";
const TRIM_SOCKET_ENV: &str = "TRIM_API_SOCKET";
const DEFAULT_TRIM_SOCKET: &str = "/var/run/trim_open_gateway_apiscope.socket";
const TRIM_BATCH_SIZE: usize = 64;
const TRIM_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// 解析当前应用的 manifest 包标识（appName）。
///
/// 开放 API 网关按 appName 识别调用方：写死旧包名或别的应用名会被当作
/// 「非本机应用」拒绝，语义路径转换随之全部退回原始路径。
/// 优先取宿主注入的 TRIM_APPNAME（来自 manifest.appname），其次从网关前缀
/// `/app/{appname}` 推导，避免包名调整后还要同步改代码。
pub(crate) fn resolve_trim_app_name(gateway_prefix: &str) -> String {
    for key in ["TRIM_APPNAME", "TRIM_APP_NAME"] {
        if let Ok(v) = std::env::var(key) {
            let v = v.trim();
            if !v.is_empty() {
                return v.to_string();
            }
        }
    }
    let v = gateway_prefix.trim().trim_end_matches('/');
    let last = v.rsplit('/').next().unwrap_or("").trim();
    if last == "." || last == ".." {
        String::new()
    } else {
        last.to_string()
    }
}

/// 开放 API 无法使用（无 token 等），调用方应按「不可用」处理而非故障
#[derive(Debug, thiserror::Error, Clone, Copy, PartialEq, Eq)]
#[error("trim open api unavailable")]
pub struct ErrTrimUnavailable;

type TokenGetter = Arc<dyn Fn() -> String + Send + Sync>;

/// 宿主开放 API 客户端
pub struct TrimPathClient {
    base: String,
    client: reqwest::Client,
    token: TokenGetter,
    app_name: String,
}

impl TrimPathClient {
    pub fn new(gateway_prefix: &str) -> Self {
        let socket = std::env::var(TRIM_SOCKET_ENV).unwrap_or_default();
        let socket = if socket.is_empty() {
            DEFAULT_TRIM_SOCKET.to_string()
        } else {
            socket
        };
        let client = reqwest::ClientBuilder::new()
            .unix_socket(socket)
            .timeout(TRIM_REQUEST_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let token: TokenGetter = Arc::new(|| std::env::var("TRIM_API_TOKEN").unwrap_or_default());
        Self {
            base: TRIM_API_URL.to_string(),
            client,
            token,
            app_name: resolve_trim_app_name(gateway_prefix),
        }
    }

    /// 批量把内部路径转成语义路径，返回 原始路径→语义路径 映射；宿主未返回的项不写入映射。
    pub async fn convert(
        &self,
        paths: &[String],
        language: &str,
    ) -> Result<HashMap<String, String>, anyhow::Error> {
        if (self.token)().is_empty() || self.app_name.trim().is_empty() {
            return Err(ErrTrimUnavailable.into());
        }
        let mut seen = std::collections::HashSet::new();
        let mut uniq: Vec<String> = Vec::new();
        for p in paths {
            let p = p.trim().to_string();
            if p.is_empty() {
                continue;
            }
            if seen.insert(p.clone()) {
                uniq.push(p);
            }
        }
        let mut out = HashMap::new();
        for chunk in uniq.chunks(TRIM_BATCH_SIZE) {
            let m = self
                .convert_batch(TrimConvertData {
                    path: chunk.to_vec(),
                    language: language.to_string(),
                })
                .await?;
            out.extend(m);
        }
        Ok(out)
    }

    async fn convert_batch(
        &self,
        data: TrimConvertData,
    ) -> Result<HashMap<String, String>, anyhow::Error> {
        let body = serde_json::to_string(&TrimConvertReq {
            req_id: trim_req_id(),
            req: TRIM_CONVERT_ENDPOINT.to_string(),
            app_name: self.app_name.clone(),
            data,
        })?;
        let resp = self
            .client
            .post(&self.base)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .header("Authorization", format!("Bearer {}", (self.token)()))
            .body(body)
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("trim api 请求失败: {e}"))?;

        if !resp.status().is_success() {
            // 带上响应体片段（含 code/msg），否则仅有状态码无法定位宿主侧原因
            let status = resp.status().as_u16();
            let snippet = resp.text().await.unwrap_or_default();
            let snippet: String = snippet.chars().take(256).collect();
            anyhow::bail!("trim api 状态码 {}: {}", status, snippet.trim());
        }

        // 网关拦截（如会话失效）会返回 200 + 非 JSON body，同样在此归并为错误
        let env: TrimEnvelope = resp
            .json()
            .await
            .map_err(|e| anyhow::anyhow!("trim api 响应解析失败: {e}"))?;
        if env.code != 0 {
            anyhow::bail!("trim api 错误: {}", env.msg);
        }
        let (items, status) = parse_convert_res(&env.data)?;
        if status != 0 {
            anyhow::bail!("trim api 转换状态 {}", status);
        }
        let mut out = HashMap::new();
        for r in items {
            if !r.path.is_empty() && !r.semantic_path.is_empty() {
                out.insert(r.path, r.semantic_path);
            }
        }
        Ok(out)
    }
}

impl Default for TrimPathClient {
    fn default() -> Self {
        Self::new("")
    }
}

#[derive(Debug, Serialize)]
struct TrimConvertReq {
    #[serde(rename = "reqId")]
    req_id: String,
    #[serde(rename = "req")]
    req: String,
    #[serde(rename = "appName")]
    app_name: String,
    #[serde(rename = "data")]
    data: TrimConvertData,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct TrimConvertData {
    #[serde(rename = "path")]
    path: Vec<String>,
    #[serde(rename = "language")]
    language: String,
}

#[derive(Debug, Deserialize)]
struct TrimEnvelope {
    #[serde(rename = "code")]
    code: i32,
    #[serde(rename = "msg")]
    msg: String,
    #[serde(rename = "data")]
    data: Value,
}

#[derive(Debug, Deserialize, Clone)]
struct TrimConverted {
    #[serde(rename = "path")]
    path: String,
    #[serde(rename = "semanticPath")]
    semantic_path: String,
}

#[derive(Debug, Deserialize)]
struct TrimConvertResObj {
    #[serde(rename = "status")]
    status: i32,
    #[serde(rename = "result")]
    result: Vec<TrimConverted>,
}

/// convertPath 的 data 字段存在两种格式（生产环境实测，参考 fnos-logmanager）：
/// 1. 数组：[{path, semanticPath}, ...] —— 实际网关的返回；
/// 2. 对象：{status, result: [...]} —— 文档描述格式，部分版本如此返回。
/// 若只按其中一种解析，真机上可能解码失败并被误判为「开放 API 不可用」。
fn parse_convert_res(
    data: &Value,
) -> Result<(Vec<TrimConverted>, i32), anyhow::Error> {
    if let Ok(arr) = serde_json::from_value::<Vec<TrimConverted>>(data.clone()) {
        return Ok((arr, 0));
    }
    if let Ok(obj) = serde_json::from_value::<TrimConvertResObj>(data.clone()) {
        return Ok((obj.result, obj.status));
    }
    Err(anyhow::anyhow!("trim api 响应 data 格式无法解析"))
}

/// 请求关联 ID。用纯十进制数字（与宿主自身 reqId 同形），避免网关解析异常。
fn trim_req_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    nanos.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_client(token: String, app_name: String) -> TrimPathClient {
        TrimPathClient {
            base: "http://127.0.0.1:1".to_string(),
            client: reqwest::Client::new(),
            token: Arc::new(move || token.clone()),
            app_name,
        }
    }

    #[test]
    fn resolve_name_from_gateway_prefix() {
        let prev_a = std::env::var("TRIM_APPNAME").ok();
        let prev_b = std::env::var("TRIM_APP_NAME").ok();
        std::env::remove_var("TRIM_APPNAME");
        std::env::remove_var("TRIM_APP_NAME");

        assert_eq!(
            resolve_trim_app_name("/app/Transmission-SeedArk"),
            "Transmission-SeedArk"
        );
        assert_eq!(
            resolve_trim_app_name("/app/Transmission-SeedArk/"),
            "Transmission-SeedArk"
        );
        assert_eq!(resolve_trim_app_name(""), "");

        // TRIM_APPNAME 优先于网关前缀
        std::env::set_var("TRIM_APPNAME", "Transmission-SeedArk");
        assert_eq!(resolve_trim_app_name("/app/old-name"), "Transmission-SeedArk");
        // TRIM_APP_NAME 作为后备
        std::env::remove_var("TRIM_APPNAME");
        std::env::set_var("TRIM_APP_NAME", "Custom-App");
        assert_eq!(resolve_trim_app_name("/app/old-name"), "Custom-App");

        match prev_a {
            Some(v) => std::env::set_var("TRIM_APPNAME", v),
            None => std::env::remove_var("TRIM_APPNAME"),
        }
        match prev_b {
            Some(v) => std::env::set_var("TRIM_APP_NAME", v),
            None => std::env::remove_var("TRIM_APP_NAME"),
        }
    }

    #[tokio::test]
    async fn convert_no_token_unavailable() {
        let c = test_client(String::new(), "Test-App".into());
        let err = c.convert(&["/vol1/a".into()], "zh-CN").await.unwrap_err();
        assert!(
            err.downcast_ref::<ErrTrimUnavailable>().is_some(),
            "{err}"
        );
    }

    #[tokio::test]
    async fn convert_no_app_name_unavailable() {
        let c = test_client("tok".into(), String::new());
        let err = c.convert(&["/vol1/a".into()], "zh-CN").await.unwrap_err();
        assert!(
            err.downcast_ref::<ErrTrimUnavailable>().is_some(),
            "{err}"
        );
    }

    #[tokio::test]
    async fn convert_empty_input_ok() {
        let c = test_client("tok".into(), "Test-App".into());
        let m = c.convert(&[], "zh-CN").await.unwrap();
        assert!(m.is_empty());
    }

    #[test]
    fn parse_array_data() {
        let data = serde_json::json!([
            {"path": "/vol1/1000/photo", "semanticPath": "存储空间1/admin 的文件/photo"},
            {"path": "/vol1/1000/missing", "semanticPath": ""}
        ]);
        let (items, status) = parse_convert_res(&data).unwrap();
        assert_eq!(status, 0);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].semantic_path, "存储空间1/admin 的文件/photo");
    }

    #[test]
    fn parse_object_data() {
        let data = serde_json::json!({"status": 2, "result": []});
        let (items, status) = parse_convert_res(&data).unwrap();
        assert_eq!(status, 2);
        assert!(items.is_empty());
    }

    #[test]
    fn req_id_is_decimal() {
        let id = trim_req_id();
        assert!(id.chars().all(|c| c.is_ascii_digit()));
    }
}
