//! 部署环境相关能力抽象。迁移自 Go `internal/platform`。
//!
//! 核心业务只依赖本包定义的接口，具体宿主在子包中实现并通过 [`register`] 注册；
//! 未注册的平台一律回退到最小权限的通用实现（generic）。

pub mod file_access;
pub mod fnos;
mod generic;

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use axum::Router;
use http::HeaderMap;
use regex::Regex;

pub use file_access::{
    new_file_access, open_read_file, read_file_capped, ErrFileTooLarge, MAX_TORRENT_FILE_SIZE,
};
pub use generic::new_generic;

/// 内置平台标识：通用部署（Docker / 物理机 / 任意 Linux 直连）
pub const ID_GENERIC: &str = "generic";
/// 内置平台标识：飞牛 fnOS 应用（统一网关 + 文件选择器 + 语义路径）
pub const ID_FNOS: &str = "fnos";

// hostRe 仅接受标准主机名/域名（可带端口），避免把请求头内容拼进响应头
static HOST_RE: OnceLock<Regex> = OnceLock::new();
fn host_re() -> &'static Regex {
    HOST_RE.get_or_init(|| {
        Regex::new(r"^[A-Za-z0-9]([A-Za-z0-9._-]{0,252})(:[0-9]{1,5})?$").unwrap()
    })
}

/// 平台初始化参数。
/// 平台自身不读环境变量，全部由主程序从服务配置传入，便于测试与复用。
#[derive(Debug, Clone, Default)]
pub struct Config {
    /// 宿主反向网关挂载的 URL 前缀（如 /app/transmission），直连部署为空
    pub gateway_prefix: String,
    /// 允许「按路径添加种子」读取的目录前缀（含数据目录）。
    /// 为空表示关闭该能力，避免接口沦为任意文件读取入口。
    pub file_allowed_prefixes: Vec<String>,
    /// 服务数据目录（默认 ~/.seedark）。平台专属落盘必须放在这里。
    pub data_dir: String,
}

/// 安全响应头与同源判定策略。
/// 不同宿主的部署形态不同：直连部署应当严格；经宿网关转发时需放行嵌入并信任转发头。
#[derive(Debug, Clone, Default)]
pub struct SecurityPolicy {
    /// 允许被 iframe 嵌入（宿主通过网关 / iframe 集成时开启）
    pub allow_embedding: bool,
    /// 信任 X-Forwarded-Host。请求经宿主网关或可信反代转发时 Host 会被改写，真实主机只能从转发头取。
    pub trust_forwarded_headers: bool,
    /// 额外放行的 Origin 完整值（如开发前端源 http://localhost:5173）
    pub allowed_origins: Vec<String>,
}

impl SecurityPolicy {
    /// 返回本次请求对外可见的主机（含端口）；缺失或格式异常时返回空串
    pub fn request_host(&self, headers: &HeaderMap) -> String {
        if self.trust_forwarded_headers {
            // 仅网关/可信反代会设置 X-Forwarded-Host，取最左侧一级
            if let Some(xfh) = headers.get("X-Forwarded-Host").and_then(|v| v.to_str().ok()) {
                let host = xfh.split(',').next().unwrap_or("").trim().to_string();
                if host_re().is_match(&host) {
                    return host;
                }
            }
        }
        if let Some(host) = headers.get("Host").and_then(|v| v.to_str().ok()) {
            if host_re().is_match(host) {
                return host.to_string();
            }
        }
        String::new()
    }

    /// 判断浏览器 Origin 是否指向本服务自身（或白名单中的开发前端源）
    pub fn is_same_site_origin(&self, headers: &HeaderMap, origin: &str) -> bool {
        for allowed in &self.allowed_origins {
            if allowed.eq_ignore_ascii_case(origin) {
                return true;
            }
        }
        let host = self.request_host(headers);
        if host.is_empty() || origin.is_empty() {
            return false;
        }
        // Origin 形如 scheme://host（无路径），逐字符比较前先剥掉协议
        let Some(after) = origin.strip_prefix("://") else {
            return false;
        };
        let origin_host = after.split('/').next().unwrap_or(after);
        origin_host.eq_ignore_ascii_case(&host)
    }

    /// 生成 CSP；host 为本次请求对外可见主机（可能来自 X-Forwarded-Host）
    pub fn content_security_policy(&self, host: &str) -> String {
        let mut parts: Vec<String> = vec![
            "default-src 'self'".into(),
            "script-src 'self'".into(),
            "style-src 'self' 'unsafe-inline' https://fonts.googleapis.com".into(),
            "font-src 'self' https://fonts.gstatic.com data:".into(),
            "img-src 'self' data: blob:".into(),
            "manifest-src 'self'".into(),
            "base-uri 'self'".into(),
            "form-action 'self'".into(),
            "object-src 'none'".into(),
        ];
        // connect-src 追加同源 ws/wss：CSP3 下 'self' 已涵盖同源 WebSocket，
        // 但为兼容旧浏览器显式列出同源主机，避免退化成放行任意主机的 ws:/wss:。
        if !host.is_empty() {
            parts.push(format!("connect-src 'self' ws://{} wss://{}", host, host));
        } else {
            parts.push("connect-src 'self'".into());
        }
        if !self.allow_embedding {
            parts.push("frame-ancestors 'none'".into());
        }
        parts.join("; ")
    }
}

/// 「按路径添加种子」与「后端建种」的本地文件读取策略。
/// 默认实现拒绝一切读取，避免把服务变成任意文件读取接口。
pub trait FileAccess: Send + Sync + 'static {
    /// 宿主是否支持按路径读取种子文件
    fn enabled(&self) -> bool;
    /// 校验是否允许读取该路径，返回解析过符号链接后的真实路径。
    /// 调用方必须打开返回的路径而非原始入参，否则校验的是一个路径、读取的是另一个路径。
    /// 仅允许普通文件。
    fn allow_read(&self, path: &str) -> Result<String, anyhow::Error>;
    /// 校验是否允许以目录为单位读取（后端建种场景），
    /// 返回解析过符号链接后的真实目录路径。仅允许普通目录。
    fn allow_read_dir(&self, path: &str) -> Result<String, anyhow::Error>;
}

/// 宿主平台。新增宿主只需实现本接口并在初始化时调用 [`register`]。
pub trait Platform: Send + Sync + 'static {
    /// 平台标识
    fn id(&self) -> &str;
    /// 宿网关挂载的 URL 前缀，直连部署为空
    fn gateway_prefix(&self) -> &str;
    /// 安全响应头与同源判定策略
    fn security_policy(&self) -> SecurityPolicy;
    /// 本地文件读取策略
    fn file_access(&self) -> &dyn FileAccess;
    /// 注册平台专属路由（如 fnOS 的语义路径转换），无专属能力时为空实现
    fn register_routes(&self, _router: &mut Router) {}
}

// ---------------------------------------------------------------------------
// 注册表
// ---------------------------------------------------------------------------

type Factory = Arc<dyn Fn(Config) -> Box<dyn Platform> + Send + Sync>;

static REGISTRY: OnceLock<RwLock<HashMap<String, Factory>>> = OnceLock::new();

fn registry() -> &'static RwLock<HashMap<String, Factory>> {
    REGISTRY.get_or_init(|| RwLock::new(HashMap::new()))
}

/// 注册一个宿主平台实现（通常在子包初始化时调用）。
/// 重复注册同一标识时后注册者生效。
pub fn register(id: &str, f: Factory) {
    registry()
        .write()
        .expect("platform registry lock poisoned")
        .insert(id.to_string(), f);
}

/// 已注册的平台标识（排序后返回，便于日志输出与排错）
pub fn registered() -> Vec<String> {
    let mut out: Vec<String> = registry()
        .read()
        .expect("platform registry lock poisoned")
        .keys()
        .cloned()
        .collect();
    out.sort();
    out
}

/// 按标识解析平台；未注册时回退到通用实现，保证服务始终可启动
pub fn resolve(id: &str, cfg: Config) -> Box<dyn Platform> {
    let factory = registry()
        .read()
        .expect("platform registry lock poisoned")
        .get(id)
        .cloned();
    match factory {
        Some(f) => f(cfg),
        None => new_generic(cfg),
    }
}

/// 推断当前宿主平台，优先级：
///  1. 显式指定（服务配置的 platform 字段，或 PLATFORM 环境变量）
///  2. 宿主注入的运行时环境变量（fnOS 应用提供 TRIM_APPDEST）
///  3. 配置了网关前缀（由宿主网关挂载到子路径）
///  4. 以上都不满足 → 通用部署
pub fn detect(id: &str, cfg: Config) -> Box<dyn Platform> {
    let mut id = id.trim().to_string();
    if id.is_empty() {
        id = std::env::var("PLATFORM").unwrap_or_default();
    }
    if !id.is_empty() {
        return resolve(&id.to_lowercase(), cfg);
    }
    if std::env::var("TRIM_APPDEST").unwrap_or_default() != "" {
        return resolve(ID_FNOS, cfg);
    }
    if !cfg.gateway_prefix.is_empty() {
        return resolve(ID_FNOS, cfg);
    }
    new_generic(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 从测试运行目录向上查找仓库根目录，读取指定的仓库内文件。
    /// 兼容 cargo test 在包目录与仓库根目录两种执行位置。
    fn repo_file(rel: &str) -> Option<String> {
        let mut dir = std::env::var("CARGO_MANIFEST_DIR").ok()?;
        for _ in 0..6 {
            let candidate = std::path::Path::new(&dir).join(rel);
            if let Ok(data) = std::fs::read_to_string(&candidate) {
                return Some(data);
            }
            let parent = std::path::Path::new(&dir).parent()?.to_path_buf();
            dir = parent.to_string_lossy().into_owned();
        }
        None
    }

    #[test]
    fn csp_keeps_script_src_self() {
        let policy = SecurityPolicy::default().content_security_policy("example.com");
        let script_src = policy
            .split(';')
            .map(|d| d.trim())
            .find(|d| d.starts_with("script-src"))
            .unwrap_or_default();
        assert!(!script_src.is_empty(), "CSP 缺少 script-src 指令: {policy}");
        assert!(
            script_src.contains("'self'"),
            "script-src 应保留 'self': {policy}"
        );
        assert!(
            !script_src.contains("'unsafe-inline'"),
            "script-src 不应放行 unsafe-inline: {policy}"
        );
    }

    #[test]
    fn frontend_index_has_no_inline_script() {
        let html = repo_file("frontend/index.html").expect("未找到 frontend/index.html");
        assert!(
            html.contains(r#"src="./heal-cache.js""#),
            "index.html 应通过外部静态脚本引入缓存自愈脚本"
        );
        assert!(!html.contains("<script>"), "index.html 不应包含内联脚本");
    }
}
