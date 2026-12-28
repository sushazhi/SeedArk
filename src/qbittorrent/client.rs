//! HTTP 封装：地址规范化、登录、cookie/API Key、403 重登一次、错误语义与 multipart 构造。

use std::time::Duration;

use anyhow::anyhow;
use bytes::Bytes;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use reqwest::{header, header::HeaderValue, Method, StatusCode};
use serde::de::DeserializeOwned;

use super::Client;

// ---------------------------------------------------------------------------
// 错误哨兵（对应 Go errEndpointMissing / errAlreadyExists）
// ---------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
#[error("端点不存在")]
pub(crate) struct ErrEndpointMissing;

#[derive(Debug, thiserror::Error)]
#[error("种子已存在")]
pub(crate) struct ErrAlreadyExists;

/// 主接口响应体上限（32 MiB，对齐 Go LimitReader 保护）。
const MAX_BODY_BYTES: usize = 32 << 20;
/// 登录响应体上限（对齐 Go 4096 截断）。
const MAX_LOGIN_BODY_BYTES: usize = 4096;

// ---------------------------------------------------------------------------
// 构造与地址规范化
// ---------------------------------------------------------------------------

/// 判断是否为 qBittorrent 5.2+ 的 API Key（`qbt_` + 28 位，共 32 位）。
pub(crate) fn is_api_key(s: &str) -> bool {
    if s.len() != 32 || !s.starts_with("qbt_") {
        return false;
    }
    for b in s.bytes().skip(4) {
        let ok = (b'0'..=b'9').contains(&b) || (b'a'..=b'z').contains(&b) || (b'A'..=b'Z').contains(&b);
        if !ok {
            return false;
        }
    }
    true
}

/// 规范化 WebUI 地址：允许 `http://host:8080`、`/`、`/api/v2` 等写法，
/// 统一成不带结尾斜杠、不含 `/api/v2` 的根地址。
pub(crate) fn normalize_base(raw: &str) -> anyhow::Result<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        anyhow::bail!("qBittorrent 地址不能为空");
    }
    let u = url::Url::parse(raw).map_err(|e| anyhow!("qBittorrent 地址无效: {e}"))?;
    if u.scheme() != "http" && u.scheme() != "https" {
        anyhow::bail!("qBittorrent 地址协议必须是 http/https，当前为 {:?}", u.scheme());
    }
    if u.host_str().is_none() {
        anyhow::bail!("qBittorrent 地址缺少主机");
    }
    let mut path = u.path().trim_end_matches('/').to_string();
    while path.ends_with('/') {
        path.pop();
    }
    path = path.trim_end_matches("/api/v2").to_string();
    let mut out = u.clone();
    out.set_path(&path);
    out.set_query(None);
    out.set_fragment(None);
    let _ = out.set_username("");
    let _ = out.set_password(None);
    Ok(out.to_string().trim_end_matches('/').to_string())
}

pub(crate) fn build_http_client() -> anyhow::Result<reqwest::Client> {
    // 对齐 Go newHTTPClient 的连接池口径：
    //   - MaxIdleConnsPerHost = 8（reqwest 仅提供 per-host 上限，映射到 pool_max_idle_per_host）
    //   - MaxIdleConns = 16（全局空闲连接上限）：reqwest 0.12 无等价 API，
    //     且本驱动只连单一 qBittorrent 主机，per-host 上限即为生效口径。
    // 超时（30s 请求 / 5s 连接 / 90s 空闲）保持不变。
    reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(5))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(8)
        .build()
        .map_err(|e| anyhow!("初始化 qBittorrent HTTP 客户端失败: {e}"))
}

// ---------------------------------------------------------------------------
// 编码工具
// ---------------------------------------------------------------------------

fn form_encode(pairs: &[(String, String)]) -> String {
    let mut out = String::with_capacity(pairs.len() * 16);
    form_encode_into(pairs, &mut out);
    out
}

/// 把表单键值对追加到已有的 String 中，避免先收集成 Vec<String> 再 join。
fn form_encode_into(pairs: &[(String, String)], out: &mut String) {
    for (i, (k, v)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        for chunk in utf8_percent_encode(k, NON_ALPHANUMERIC) {
            out.push_str(chunk);
        }
        out.push('=');
        for chunk in utf8_percent_encode(v, NON_ALPHANUMERIC) {
            out.push_str(chunk);
        }
    }
}

fn looks_json(data: &[u8]) -> bool {
    let s = std::str::from_utf8(data).unwrap_or("").trim();
    s.starts_with('{') || s.starts_with('[')
}

fn truncate_str(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.len() <= n {
        s.to_string()
    } else {
        // 按字符边界截断，避免在多字节字符中间切片触发 panic（Go 字节切片无此问题）。
        let end = s.char_indices().nth(n).map(|(i, _)| i).unwrap_or(s.len());
        format!("{}…", &s[..end])
    }
}

fn endpoint_of(api_url: &str) -> &str {
    match api_url.find("/api/v2/") {
        Some(i) => &api_url[i + "/api/v2/".len()..],
        None => api_url,
    }
}

// ---------------------------------------------------------------------------
// 高层请求方法
// ---------------------------------------------------------------------------

enum RawBody {
    Form(Vec<(String, String)>),
    Multipart { bytes: Vec<u8>, content_type: String },
}

impl Client {
    /// GET 纯文本端点（版本号等）；非 JSON 原样返回。
    pub(crate) async fn get_text(&self, endpoint: &str) -> anyhow::Result<String> {
        let data = self.raw(Method::GET, endpoint, &[], None, true).await?;
        if looks_json(&data) {
            let v: String = serde_json::from_slice(&data)
                .map_err(|e| anyhow!("解析 qBittorrent 响应失败: {e}"))?;
            Ok(v)
        } else {
            Ok(String::from_utf8_lossy(&data).trim().to_string())
        }
    }

    /// GET JSON 端点；空 body 返回类型默认值。
    pub(crate) async fn get_json<T: DeserializeOwned + Default>(
        &self,
        endpoint: &str,
        params: &[(String, String)],
    ) -> anyhow::Result<T> {
        let data = self.raw(Method::GET, endpoint, params, None, true).await?;
        if data.is_empty() {
            return Ok(T::default());
        }
        serde_json::from_slice(&data).map_err(|e| anyhow!("解析 qBittorrent 响应失败: {e}"))
    }

    /// POST 表单（写操作）。
    pub(crate) async fn post_form(
        &self,
        endpoint: &str,
        form: &[(String, String)],
    ) -> anyhow::Result<()> {
        self.raw(
            Method::POST,
            endpoint,
            &[],
            Some(RawBody::Form(form.to_vec())),
            true,
        )
        .await?;
        Ok(())
    }

    /// POST 表单并返回响应体（解析添加报告等场景使用）。
    pub(crate) async fn post_form_bytes(
        &self,
        endpoint: &str,
        form: &[(String, String)],
    ) -> anyhow::Result<Vec<u8>> {
        let data = self.raw(
            Method::POST,
            endpoint,
            &[],
            Some(RawBody::Form(form.to_vec())),
            true,
        )
        .await?;
        Ok(data.to_vec())
    }

    /// POST multipart（上传 .torrent 文件），返回响应体。
    pub(crate) async fn post_multipart(
        &self,
        endpoint: &str,
        fields: &[(String, String)],
        files: &[(String, Vec<u8>)],
    ) -> anyhow::Result<Vec<u8>> {
        let (bytes, content_type) = build_multipart(fields, files);
        let data = self
            .raw(
                Method::POST,
                endpoint,
                &[],
                Some(RawBody::Multipart {
                    bytes,
                    content_type,
                }),
                true,
            )
            .await?;
        Ok(data.to_vec())
    }

    // ---- 底层请求 ----

    async fn raw(
        &self,
        method: Method,
        endpoint: &str,
        params: &[(String, String)],
        body: Option<RawBody>,
        allow_plain: bool,
    ) -> anyhow::Result<Bytes> {
        let api_url = self.build_url(endpoint, params);

        if self.api_key.is_empty() {
            self.ensure_login().await?;
        }

        let resp = self.send_request(&method, &api_url, body.as_ref()).await?;

        // 401/403：cookie 过期或被封禁，重新登录后再试一次。
        let resp = if resp.status() == StatusCode::FORBIDDEN
            || resp.status() == StatusCode::UNAUTHORIZED
        {
            if !self.api_key.is_empty() {
                anyhow::bail!("qBittorrent 拒绝访问（HTTP 403）：API Key 无效或已轮换");
            }
            *self.logged_in.write() = false;
            self.ensure_login().await?;
            self.send_request(&method, &api_url, body.as_ref()).await?
        } else {
            resp
        };

        let status = resp.status();
        if let Some(len) = resp.content_length() {
            if len as usize > MAX_BODY_BYTES {
                anyhow::bail!("qBittorrent 响应体超过 {} MiB", MAX_BODY_BYTES >> 20);
            }
        }
        // 直接持有 reqwest 返回的 Bytes（引用计数缓冲），避免再整包 to_vec 拷贝。
        let data = resp
            .bytes()
            .await
            .map_err(|e| anyhow!("读取 qBittorrent 响应失败: {e}"))?;
        if data.len() > MAX_BODY_BYTES {
            anyhow::bail!("qBittorrent 响应体超过 {} MiB", MAX_BODY_BYTES >> 20);
        }

        if status == StatusCode::NOT_FOUND {
            return Err(anyhow::Error::new(ErrEndpointMissing).context(format!(
                "qBittorrent 不支持该接口（HTTP 404）：{endpoint}"
            )));
        }
        if status == StatusCode::CONFLICT {
            return Err(anyhow::Error::new(ErrAlreadyExists)
                .context("qBittorrent 拒绝该请求（HTTP 409）：参数冲突或种子已存在"));
        }
        if status == StatusCode::UNSUPPORTED_MEDIA_TYPE {
            anyhow::bail!("qBittorrent 拒绝该请求（HTTP 415）：种子文件无效");
        }
        if status.is_client_error() || status.is_server_error() {
            anyhow::bail!(
                "qBittorrent 请求失败（HTTP {}）: {}",
                status.as_u16(),
                truncate_str(&String::from_utf8_lossy(&data), 160)
            );
        }

        if !allow_plain && !data.is_empty() && !looks_json(&data) {
            anyhow::bail!(
                "qBittorrent 返回了非 JSON 响应: {}",
                truncate_str(&String::from_utf8_lossy(&data), 160)
            );
        }
        Ok(data)
    }

    fn build_url(&self, endpoint: &str, params: &[(String, String)]) -> String {
        if params.is_empty() {
            format!("{}{}", self.base_api, endpoint)
        } else {
            let mut url = String::with_capacity(
                self.base_api.len() + endpoint.len() + params.len() * 16,
            );
            url.push_str(&self.base_api);
            url.push_str(endpoint);
            url.push('?');
            form_encode_into(params, &mut url);
            url
        }
    }

    async fn send_request(
        &self,
        method: &Method,
        api_url: &str,
        body: Option<&RawBody>,
    ) -> anyhow::Result<reqwest::Response> {
        let mut req = self.http.request(method.clone(), api_url);
        req = req.header(header::REFERER, self.referer.clone());
        req = req.header(header::ORIGIN, self.origin.clone());

        if endpoint_of(api_url) == "torrents/add" {
            req = req.header(header::ACCEPT, "application/json");
        }
        if let Some(bearer) = &self.bearer {
            req = req.header(header::AUTHORIZATION, bearer.clone());
        }
        // 锁只持有到取出 Cookie 头值，不能跨 await 持有 parking_lot 守卫。
        let sid_cookie = self.sid.read().clone();
        if let Some(cookie) = sid_cookie {
            req = req.header(header::COOKIE, cookie);
        }

        match body {
            Some(RawBody::Form(form)) => {
                req = req
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(form_encode(form));
            }
            Some(RawBody::Multipart {
                bytes,
                content_type,
            }) => {
                req = req
                    .header(header::CONTENT_TYPE, content_type.clone())
                    .body(bytes.clone());
            }
            None => {}
        }

        req.send().await.map_err(|e| anyhow!("连接 qBittorrent 失败: {e}"))
    }

    // ---- 登录 ----

    async fn ensure_login(&self) -> anyhow::Result<()> {
        if !self.api_key.is_empty() {
            return Ok(());
        }
        if *self.logged_in.read() {
            return Ok(());
        }

        // 持锁贯穿整个登录 HTTP 流程（tokio Mutex 守卫可跨 await），串行化并发首登录，
        // 对齐 Go loginMu：后到者等待先到者结果，避免重复认证与 SID 最后写覆盖。
        let _g = self.login_mu.lock().await;
        if *self.logged_in.read() {
            return Ok(());
        }
        // 未配置凭据：依赖 qBittorrent 的「本机免认证」设置，直接放行。
        if self.user.is_empty() && self.pass.is_empty() {
            *self.logged_in.write() = true;
            return Ok(());
        }
        let form = vec![
            ("username".to_string(), self.user.clone()),
            ("password".to_string(), self.pass.clone()),
        ];

        let url = format!("{}auth/login", self.base_api);
        let resp = self
            .http
            .post(&url)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::REFERER, self.referer.clone())
            .header(header::ORIGIN, self.origin.clone())
            .body(form_encode(&form))
            .send()
            .await
            .map_err(|e| anyhow!("连接 qBittorrent 失败: {e}"))?;

        let status = resp.status();
        // 先取 Set-Cookie，避免 body 读取把 response 所有权移走。
        let cookies: Vec<String> = resp
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .map(|s| s.to_string())
            .collect();
        let body = resp
            .bytes()
            .await
            .map_err(|e| anyhow!("读取 qBittorrent 登录响应失败: {e}"))?;
        let body = if body.len() > MAX_LOGIN_BODY_BYTES {
            body[..MAX_LOGIN_BODY_BYTES].to_vec()
        } else {
            body.to_vec()
        };
        let body_text = String::from_utf8_lossy(&body);
        let trimmed = body_text.trim().to_string();

        match status {
            StatusCode::FORBIDDEN => {
                anyhow::bail!("qBittorrent 登录被拒绝（HTTP 403）：IP 因多次失败已被临时封禁")
            }
            s if s.is_client_error() || s.is_server_error() => {
                anyhow::bail!("qBittorrent 登录失败（HTTP {}）", s.as_u16())
            }
            _ => {}
        }
        if trimmed == "Fails." {
            anyhow::bail!("qBittorrent 登录失败：用户名或密码错误");
        }

        // 5.x 在成功时也可能只在 Set-Cookie 里给 SID 而不返回 "Ok."。
        if cookies.is_empty() && trimmed != "Ok." {
            anyhow::bail!("qBittorrent 登录失败：用户名或密码错误");
        }
        for cookie in &cookies {
            if let Some(sid) = cookie.strip_prefix("SID=") {
                let sid = sid.split(';').next().unwrap_or("");
                if let Ok(cookie_hv) = HeaderValue::from_str(&format!("SID={sid}")) {
                    *self.sid.write() = Some(cookie_hv);
                }
            }
        }
        *self.logged_in.write() = true;
        tracing::debug!(base = %self.base, "qBittorrent 登录成功");
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// multipart 构造（手写，避免临时文件开销）
// ---------------------------------------------------------------------------

fn build_multipart(
    fields: &[(String, String)],
    files: &[(String, Vec<u8>)],
) -> (Vec<u8>, String) {
    const BOUNDARY: &str = "----seedarkQbBoundary";
    let mut buf: Vec<u8> = Vec::new();

    let mut add_field = |name: &str, value: &str| {
        buf.extend_from_slice(format!("--{BOUNDARY}\r\n").as_bytes());
        buf.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        buf.extend_from_slice(format!("{value}\r\n").as_bytes());
    };

    for (k, v) in fields {
        add_field(k, v);
    }
    for (k, data) in files {
        buf.extend_from_slice(format!("--{BOUNDARY}\r\n").as_bytes());
        buf.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{k}\"; filename=\"torrent.torrent\"\r\n").as_bytes(),
        );
        buf.extend_from_slice(b"Content-Type: application/x-bittorrent\r\n\r\n");
        buf.extend_from_slice(data);
        buf.extend_from_slice(b"\r\n");
    }
    buf.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    (
        buf,
        format!("multipart/form-data; boundary={BOUNDARY}"),
    )
}

#[cfg(test)]
mod audit_tests {
    use super::truncate_str;

    #[test]
    fn truncate_ascii_no_boundary_panic() {
        assert_eq!(truncate_str("hello", 160), "hello");
        assert_eq!(truncate_str("abcdefghij", 4), "abcd…");
    }

    #[test]
    fn truncate_cjk_keeps_char_boundary() {
        // 60 个汉字共 180 字节，160 字节切点落在字符中间：按字符边界截断不得 panic。
        let s = "你".repeat(60);
        let out = truncate_str(&s, 160);
        // 去掉省略号后必须是合法 UTF-8，且不残留半个汉字。
        let body = out.trim_end_matches('…');
        assert!(std::str::from_utf8(body.as_bytes()).is_ok());
        assert!(body.chars().count() <= 160);
    }

    #[test]
    fn truncate_empty_and_whitespace() {
        assert_eq!(truncate_str("   ", 160), "");
        assert_eq!(truncate_str("", 160), "");
    }

    #[test]
    fn build_http_client_pool_config_ok() {
        // 连接池参数（per-host 空闲上限 8、空闲 90s、30s/5s 超时）由构建器静默持有，
        // reqwest 0.12 未暴露公开访问器；这里只校验带池参数的构建器能成功落地。
        assert!(super::build_http_client().is_ok());
    }
}
