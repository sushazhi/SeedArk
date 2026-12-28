//! 飞牛 fnOS 宿主适配：统一网关集成、文件选择器路径、语义路径转换。
//!
//! 本包只在 [`register_self`] 中向 platform 注册表登记自身，业务代码不直接依赖它。
//! 主程序启动时调用 [`register_self`]（等价 Go 的空导入 init）；
//! 不登记时服务自动降级为通用部署，飞牛专属能力全部不可用。

pub mod dirprobe;
pub mod paths;
pub mod trimapi;

use std::sync::Arc;

use axum::Router;

use crate::platform::{
    new_file_access, register, Config, FileAccess, Platform, SecurityPolicy, ID_FNOS,
};

/// 平台标识
pub const ID: &str = ID_FNOS;

/// fnOS 宿主平台
pub struct FnosPlatform {
    prefix: String,
    file_access: Box<dyn FileAccess>,
    paths: Arc<paths::PathHandler>,
}

/// 向 platform 注册表登记 fnOS 平台。重复注册同一标识时后注册者生效。
pub fn register_self() {
    register(
        ID,
        Arc::new(|cfg: Config| Box::new(FnosPlatform::new(cfg))),
    );
}

impl FnosPlatform {
    fn new(cfg: Config) -> Self {
        // fnOS 文件选择器返回宿主语义路径，默认允许读取；
        // 配置 FILE_ALLOWED_PREFIXES 后可把范围收紧到指定目录，不影响其它能力。
        Self {
            prefix: cfg.gateway_prefix.clone(),
            file_access: new_file_access(true, cfg.file_allowed_prefixes),
            paths: Arc::new(paths::PathHandler::new(&cfg.gateway_prefix)),
        }
    }
}

impl Platform for FnosPlatform {
    fn id(&self) -> &str {
        ID
    }

    fn gateway_prefix(&self) -> &str {
        &self.prefix
    }

    fn security_policy(&self) -> SecurityPolicy {
        // 经 fnOS 统一网关部署时被 iframe 嵌入，且 Host 会被网关改写：
        // 放行嵌入并信任 X-Forwarded-Host 以还原真实主机做同源判定，
        // 访问控制由网关统一认证负责。直连部署（无前缀）则保持严格策略。
        let gateway = !self.prefix.is_empty();
        SecurityPolicy {
            allow_embedding: gateway,
            trust_forwarded_headers: gateway,
            allowed_origins: vec![
                "http://localhost:5173".into(),
                "http://127.0.0.1:5173".into(),
            ],
        }
    }

    fn file_access(&self) -> &dyn FileAccess {
        &*self.file_access
    }

    fn register_routes(&self, router: &mut Router) {
        let routes = self.paths.routes().merge(dirprobe::routes());
        *router = std::mem::take(router).merge(routes);
    }
}
