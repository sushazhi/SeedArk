//! 版本兼容层：把「上游 Web API 版本差异」的处理集中到这一个文件，
//! 业务方法只声明端点候选链或版本门卫，不感知具体版本号。

use std::time::{Duration, Instant};

use anyhow::anyhow;

use super::client::ErrEndpointMissing;
use super::Client;

/// 端点缺失记忆的有效期（服务器可能在进程存活期间升级，过期后重新探测）。
const ENDPOINT_GONE_TTL: Duration = Duration::from_secs(30 * 60);

impl Client {
    /// 依次尝试同义端点候选链（新版本在前，旧版本在后）：
    /// 命中即返回；HTTP 404 → 记忆该端点缺失并尝试下一个；
    /// 其他错误（网络 / 409 / 415 等）原样返回，不回退。
    pub(crate) async fn post_fallback(
        &self,
        form: &[(String, String)],
        endpoints: &[&str],
    ) -> anyhow::Result<()> {
        if endpoints.is_empty() {
            anyhow::bail!("端点候选链为空");
        }
        let missing: usize = endpoints.iter().filter(|ep| self.known_missing(ep)).count();
        let mut last_err: Option<anyhow::Error> = None;

        for (i, ep) in endpoints.iter().enumerate() {
            let forced_tail = missing == endpoints.len() && i == endpoints.len() - 1;
            if self.known_missing(ep) && !forced_tail {
                continue;
            }
            match self.post_form(ep, form).await {
                Ok(()) => return Ok(()),
                Err(e) => {
                    if e.downcast_ref::<ErrEndpointMissing>().is_some() {
                        self.note_missing(ep);
                        last_err = Some(e);
                        continue;
                    }
                    return Err(e);
                }
            }
        }
        match last_err {
            Some(e) => Err(e),
            None => Err(anyhow!("端点候选链为空")),
        }
    }

    /// 单端点请求 + 缺失记忆：404 时记忆并返回 [`ErrEndpointMissing`]，
    /// 供调用方走替代动作（如 setTags → addTags/removeTags 差集回退）。
    pub(crate) async fn post_known(
        &self,
        endpoint: &str,
        form: &[(String, String)],
    ) -> anyhow::Result<()> {
        if self.known_missing(endpoint) {
            return Err(anyhow::Error::new(ErrEndpointMissing).context(endpoint.to_string()));
        }
        match self.post_form(endpoint, form).await {
            Ok(()) => Ok(()),
            Err(e) => {
                if e.downcast_ref::<ErrEndpointMissing>().is_some() {
                    self.note_missing(endpoint);
                }
                Err(e)
            }
        }
    }

    fn known_missing(&self, endpoint: &str) -> bool {
        let gone = self.gone_mu.read();
        match gone.get(endpoint) {
            Some(at) => at.elapsed() < ENDPOINT_GONE_TTL,
            None => false,
        }
    }

    fn note_missing(&self, endpoint: &str) {
        self.gone_mu
            .write()
            .insert(endpoint.to_string(), Instant::now());
    }

    /// 清空端点缺失记忆（Ping 成功时调用）。
    pub(crate) fn clear_missing(&self) {
        self.gone_mu.write().clear();
    }

    /// 判断远端 Web API 版本是否 >= major.minor。版本在运行期间不变，首次探测后缓存；
    /// 探测失败返回错误，调用方应走保守路径（回退链）。
    pub(crate) async fn webapi_at_least(&self, major: i32, minor: i32) -> anyhow::Result<bool> {
        let (maj, min, known) = {
            let c = self.compat_mu.lock();
            (c.webapi_major, c.webapi_minor, c.webapi_known)
        };
        if !known {
            let raw = self.get_text("app/webapiVersion").await?;
            let (m, n) = parse_webapi_version(&raw)?;
            let mut c = self.compat_mu.lock();
            c.webapi_major = m;
            c.webapi_minor = n;
            c.webapi_known = true;
            return Ok(m > major || (m == major && n >= minor));
        }
        Ok(maj > major || (maj == major && min >= minor))
    }

    /// 解析服务端版本号主版本："v5.3.1" → 5。
    pub(crate) fn parse_major_version(s: &str) -> anyhow::Result<i32> {
        let s = s.trim().trim_start_matches('v');
        let head = s.split('.').next().unwrap_or("");
        if head.is_empty() {
            anyhow::bail!("版本号格式无效: {s:?}");
        }
        let major: i32 = head.parse().map_err(|_| anyhow!("版本号主版本无效: {s:?}"))?;
        if major < 0 {
            anyhow::bail!("版本号主版本无效: {s:?}");
        }
        Ok(major)
    }

    /// 记录已读到的服务端版本主版本（Ping / GetSession 共用）。
    pub(crate) fn note_server_major(&self, version: &str) {
        if let Ok(major) = Self::parse_major_version(version) {
            let mut c = self.compat_mu.lock();
            c.server_major = major;
            c.server_major_known = true;
        }
    }

    /// 判断服务端主版本是否 >= major（缓存；用于 4.x / 5.x 偏好键差异）。
    pub(crate) async fn server_major_at_least(&self, major: i32) -> anyhow::Result<bool> {
        let (maj, known) = {
            let c = self.compat_mu.lock();
            (c.server_major, c.server_major_known)
        };
        if !known {
            let raw = self.get_text("app/version").await?;
            let parsed = Self::parse_major_version(&raw)?;
            let mut c = self.compat_mu.lock();
            c.server_major = parsed;
            c.server_major_known = true;
            return Ok(parsed >= major);
        }
        Ok(maj >= major)
    }
}

/// 解析 "2.15.1" / "v2.15.1" → (2, 15)；补丁位不参与比较。
fn parse_webapi_version(s: &str) -> anyhow::Result<(i32, i32)> {
    let s = s.trim().trim_start_matches('v');
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() < 2 {
        anyhow::bail!("WebAPI 版本格式无效: {s:?}");
    }
    let major: i32 = parts[0]
        .parse()
        .map_err(|_| anyhow!("WebAPI 主版本无效: {s:?}"))?;
    let minor: i32 = parts[1]
        .parse()
        .map_err(|_| anyhow!("WebAPI 次版本无效: {s:?}"))?;
    Ok((major, minor))
}
