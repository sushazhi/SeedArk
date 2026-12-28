//! MCP（Model Context Protocol）工具服务。
//!
//! 迁移自 Go `internal/mcpserver`：把种子管理能力以 MCP 工具暴露给 AI 客户端，
//! streamable HTTP 传输（JSON-RPC 2.0）。鉴权开关 / 令牌由外层中间件处理，
//! 本模块只接收共享的 `allow_delete` / `allow_dangerous` 原子开关与写操作回调。
//!
//! 工具清单随当前下载器能力自适应（见 [`tools::build_tools`]），并按驱动签名缓存，
//! 避免 stateless 模式下每次请求都重算全量工具定义的 JSON Schema。

mod diagnostics;
mod errors;
mod pt_tools;
mod protocol;
mod tasks;
mod tools;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, RwLock};
use std::time::Instant;

use axum::Router;

use crate::platform;
use crate::pt;
use crate::rpc;
use crate::seedpolicy;
use crate::state;

pub use protocol::mcp_router;

/// 驱动签名：下载器类型 + 能力自述（均为可比较值，直接作缓存键）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DriverSig {
    kind: String,
    /// 能力位掩码（全部为 bool，按位打包以便作哈希键）。
    caps: u64,
}

/// 一份按当前驱动注册好的工具清单。
struct ToolSet {
    tools: Vec<tools::ToolDesc>,
}

/// MCP 工具服务：复用 RPC 管理器、做种策略引擎与文件访问白名单。
pub struct Server {
    manager: Arc<rpc::Manager>,
    policy: Option<Arc<seedpolicy::Service>>,
    store: Option<Arc<state::Store>>,
    /// 本地种子文件读取白名单（按 path 添加种子用）。`Platform` trait 含泛型路由方法，
    /// 不是 dyn-safe，这里只依赖其 `FileAccess` 子能力；平台标识单独传入。
    plat: Option<Box<dyn platform::FileAccess>>,
    plat_id: Option<String>,
    /// 保种台数据服务（台账/日历/档案/同内容）。数据目录不可写时为 `None`，
    /// 此时不注册保种台相关工具（AI 客户端看不到用不上的工具）。
    pt_svc: Option<Arc<pt::Service>>,
    /// 控制删除类工具是否可用（高危操作，默认关闭）；指向共享原子开关，
    /// 设置界面修改后无需重启即生效。
    allow_delete: Arc<AtomicBool>,
    /// 控制移动 / 重命名 / 立即执行做种策略等其它高危工具（默认关闭）。
    allow_dangerous: Arc<AtomicBool>,
    /// 写操作成功后回调（触发 WebSocket 立即刷新），可为 `None`。
    on_mutation: Option<Arc<dyn Fn() + Send + Sync>>,
    /// 可轮询、可取消的后台批量校验 / 重宣告任务。
    tasks: Arc<tasks::BatchTaskManager>,
    /// 进程启动时刻，供诊断工具回答「跑了多久」。
    started_at: Instant,
    /// 按驱动签名缓存工具服务实例（见 [`Server::tool_set`]）。
    cache: RwLock<HashMap<DriverSig, Arc<ToolSet>>>,
}

/// 创建 MCP 服务。`pt_svc` 可为 `None`（保种台不可用时不注册相关工具）。
pub fn new(
    manager: Arc<rpc::Manager>,
    policy: Option<Arc<seedpolicy::Service>>,
    store: Option<Arc<state::Store>>,
    file_access: Option<Box<dyn platform::FileAccess>>,
    platform_id: Option<String>,
    allow_delete: Arc<AtomicBool>,
    allow_dangerous: Arc<AtomicBool>,
    on_mutation: Option<Box<dyn Fn() + Send + Sync>>,
    pt_svc: Option<Arc<pt::Service>>,
) -> Arc<Server> {
    let on_mutation: Option<Arc<dyn Fn() + Send + Sync>> = on_mutation.map(Arc::from);
    let bump = on_mutation.clone();
    let tasks = Arc::new(tasks::BatchTaskManager::new(manager.clone(), bump));
    Arc::new(Server {
        manager,
        policy,
        store,
        plat: file_access,
        plat_id: platform_id,
        pt_svc,
        allow_delete,
        allow_dangerous,
        on_mutation,
        tasks,
        started_at: Instant::now(),
        cache: RwLock::new(HashMap::new()),
    })
}

impl Server {
    /// 构建可挂载到任意 HTTP 路由的 MCP streamable HTTP 处理器。
    pub fn router(self: Arc<Self>) -> Router<()> {
        mcp_router(self)
    }

    /// 当前驱动对应的工具清单实例。注册工具要为每个入参结构体生成 JSON Schema，
    /// stateless 模式下每次请求都会重新取实例；按签名缓存，切换下载器后签名变化，
    /// 自动按新驱动的能力重建清单。
    fn tool_set(self: &Arc<Self>) -> Arc<ToolSet> {
        let kind = self.manager.kind();
        let caps = self.manager.capabilities();
        let sig = DriverSig {
            kind: kind.as_str().to_string(),
            caps: tools::caps_bitmask(&caps),
        };
        if let Some(set) = self.cache.read().expect("cache lock poisoned").get(&sig) {
            return set.clone();
        }
        let pt_ok = self.pt_svc.is_some();
        let tools = tools::build_tools(&kind, &caps, pt_ok);
        let set = Arc::new(ToolSet { tools });
        self.cache
            .write()
            .expect("cache lock poisoned")
            .insert(sig, set.clone());
        set
    }

    /// 通知前端立即刷新（写操作之后）。
    fn bump(&self) {
        if let Some(f) = &self.on_mutation {
            f();
        }
    }

    /// 模块版本（Rust 无 build info 主版本注入），兜底 `dev`。
    fn version() -> String {
        "dev".to_string()
    }
}

fn _assert_send_sync<T: Send + Sync>() {}
fn _check_send_sync() {
    _assert_send_sync::<Server>();
}
