//! 通用部署平台：最小权限，不假设任何宿主能力。
//!
//! 通用平台下 UI 上的宿主专属入口（文件选择器、打开目录、应用更新）
//! 会因为拿不到能力而自动隐藏，核心的下载器管理能力完全不受影响。

use crate::platform::{
    new_file_access, Config, FileAccess, Platform, SecurityPolicy, ID_GENERIC,
};

pub(crate) struct Generic {
    cfg: Config,
    fa: Box<dyn FileAccess>,
}

/// 通用平台（Docker / 物理机 / 任意 Linux 直连部署）
pub fn new_generic(cfg: Config) -> Box<dyn Platform> {
    let fa = new_file_access(!cfg.file_allowed_prefixes.is_empty(), cfg.file_allowed_prefixes.clone());
    Box::new(Generic { cfg, fa })
}

impl Platform for Generic {
    fn id(&self) -> &str {
        ID_GENERIC
    }

    fn gateway_prefix(&self) -> &str {
        &self.cfg.gateway_prefix
    }

    fn security_policy(&self) -> SecurityPolicy {
        SecurityPolicy {
            allow_embedding: false,
            trust_forwarded_headers: false,
            allowed_origins: vec![
                "http://localhost:5173".into(),
                "http://127.0.0.1:5173".into(),
                "https://localhost:5173".into(),
            ],
        }
    }

    fn file_access(&self) -> &dyn FileAccess {
        &*self.fa
    }
}
