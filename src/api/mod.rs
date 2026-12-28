//! API 层（迁移自 Go `internal/api`）。
//!
//! [`Handler`] 持有全部跨模块依赖，聚合各子模块路由；中间件链（请求体上限、
//! 同源写守卫、可选令牌鉴权）在 [`Handler::api_router`] 统一装配，
//! WebSocket 握手票据鉴权在 [`Handler::ws_router`] 装配。
//!
//! 子模块路由约定：每个模块导出 `pub fn routes() -> Router<Arc<Handler>>`，
//! 路径相对 `/api` 前缀，不含前缀本身。

pub mod automove;
pub mod createtorrent;
pub mod geo;
pub mod groups;
pub mod logs;
pub mod notify_api;
pub mod paths;
pub mod pt;
pub mod pt_source;
pub mod pt_v3;
pub mod seedpolicy;
pub mod servers;
pub mod session;
pub mod settings;
pub mod speedpolicy;
pub mod tracker_alerts;
pub mod traffic;
pub mod torrent;
pub mod util;
pub mod websocket;
pub mod wsticket;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use axum::routing::get;
use axum::Router;
use parking_lot::{Mutex, RwLock};

use crate::applog;
use crate::config;
use crate::driver::Backend;
use crate::models;
use crate::notify;
use crate::platform;
use crate::rpc;
use crate::state;
// 顶层业务服务模块与本目录 api 子模块同名，使用别名避免冲突。
use crate::automove as automove_svc;
use crate::seedpolicy as seedpolicy_svc;
use crate::speedpolicy as speedpolicy_svc;

// ---------------------------------------------------------------------------
// MCP 运行期开关
// ---------------------------------------------------------------------------

/// MCP 服务的运行期开关：`/mcp` 路由常驻注册，由此控制是否服务请求，
/// 设置界面修改后立即生效；下次启动的初值仍来自配置文件 / 环境变量。
/// Token 为 MCP 接入令牌（`None` 或 `Some("")` 都表示未启用令牌鉴权），
/// 设置界面可热更新。
pub struct McpControl {
    /// `Arc<AtomicBool>`：`mcpserver::new` 与设置页热更新共享同一组开关；
    /// 经 Deref 调用 `.load()/.store()` 行为不变。
    pub enabled: Arc<AtomicBool>,
    pub allow_delete: Arc<AtomicBool>,
    pub allow_dangerous: Arc<AtomicBool>,
    pub token: RwLock<Option<String>>,
}

// ---------------------------------------------------------------------------
// Handler 错误
// ---------------------------------------------------------------------------

/// 成员后端解析失败的业务错误。
#[derive(Debug, thiserror::Error)]
pub enum HandlerError {
    #[error("服务器不存在")]
    ServerNotFound,
    #[error("该服务器未启用或未填写地址")]
    ServerUnavailable,
    #[error("{0}")]
    Other(String),
}

// ---------------------------------------------------------------------------
// Handler
// ---------------------------------------------------------------------------

/// API 处理器。持有下载器 RPC 管理器、WebSocket 广播中心、GeoIP 服务、
/// 持久化状态与各业务服务实例，是各 HTTP 子模块共享的上下文。
pub struct Handler {
    pub rpc: Arc<rpc::Manager>,
    pub hub: Arc<websocket::Hub>,
    pub geo: Arc<geo::GeoService>,
    pub state: Arc<state::Store>,
    pub automove: Arc<automove_svc::Service>,
    pub seedpolicy: Arc<seedpolicy_svc::Service>,
    pub speedpolicy: Arc<speedpolicy_svc::Service>,
    pub pt_svc: Option<Arc<crate::pt::Service>>,
    pub traffic_svc: Option<Arc<crate::traffic::Service>>,
    pub notify_svc: Option<Arc<notify::Service>>,
    pub logs: Option<Arc<applog::Store>>,
    pub plat: Arc<dyn platform::Platform>,
    pub cfg: config::Config,
    pub data_dir: String,
    pub api_token: String,
    pub mcp: Arc<McpControl>,
    pub path_mappings: Vec<models::PathMapping>,
    /// 一次性 WebSocket 握手票据（票据 -> 过期时刻）。
    pub ws_tickets: Mutex<HashMap<String, Instant>>,
    /// MCP 直连端口：设置界面可改，读写跨请求并发，必须加锁。
    pub mcp_port: RwLock<String>,
    /// 后端建种任务表（见 `createtorrent` 模块）。
    pub create_jobs: Mutex<HashMap<String, createtorrent::CreateJob>>,
}

/// `/api` 请求体整体上限（20MB）：最大单项是 10MB 的种子文件，留出 multipart 元数据余量。
pub const MAX_API_BODY_SIZE: i64 = 20 << 20;

impl Handler {
    /// 构造处理器（等价 Go `NewHandler`）。
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        rpc: Arc<rpc::Manager>,
        hub: Arc<websocket::Hub>,
        geo: Arc<geo::GeoService>,
        state: Arc<state::Store>,
        automove: Arc<automove_svc::Service>,
        seedpolicy: Arc<seedpolicy_svc::Service>,
        speedpolicy: Arc<speedpolicy_svc::Service>,
        cfg: config::Config,
        plat: Arc<dyn platform::Platform>,
        mcp: Arc<McpControl>,
        pt_svc: Option<Arc<crate::pt::Service>>,
        traffic_svc: Option<Arc<crate::traffic::Service>>,
        notify_svc: Option<Arc<notify::Service>>,
        logs: Option<Arc<applog::Store>>,
    ) -> Self {
        let data_dir = cfg.data_dir.clone();
        let api_token = cfg.api_token.clone();
        let mcp_port = cfg.mcp_port.trim().to_string();
        Self {
            rpc,
            hub,
            geo,
            state,
            automove,
            seedpolicy,
            speedpolicy,
            pt_svc,
            traffic_svc,
            notify_svc,
            logs,
            plat,
            path_mappings: parse_path_mappings(&cfg.path_mappings),
            cfg,
            data_dir,
            api_token,
            mcp,
            ws_tickets: Mutex::new(HashMap::new()),
            mcp_port: RwLock::new(mcp_port),
            create_jobs: Mutex::new(HashMap::new()),
        }
    }

    // ------------------------------------------------------------------
    // 路由装配
    // ------------------------------------------------------------------

    /// 装配 `/api` 下全部子路由 + 中间件（BodyLimit 20MB / SameOriginWriteGuard / 可选 Auth）。
    /// 子路由先在 `Router<Arc<Handler>>` 上合并，再 `with_state` 固化状态；
    /// 宿主平台专属路由（state 已固化为 `Router<()>`）在其后挂载。
    pub fn api_router(self: &Arc<Self>) -> Router {
        let policy = self.plat.security_policy();
        let router = Router::<Arc<Self>>::new()
            .merge(session::routes())
            .merge(servers::routes())
            .merge(settings::routes())
            .merge(groups::routes())
            .merge(geo::routes())
            .merge(paths::routes())
            .merge(logs::routes())
            .merge(notify_api::routes())
            .merge(wsticket::routes())
            .merge(pt::routes())
            // api-torrents 子模块（占位路由由对应代理填充）
            .merge(torrent::routes())
            .merge(createtorrent::routes())
            .merge(automove::routes())
            .merge(seedpolicy::routes())
            .merge(speedpolicy::routes())
            .merge(traffic::routes());

        let mut router = router.with_state(self.clone());
        // Gin 默认不启用 HandleMethodNotAllowed：路径存在但方法不符也按 404「接口不存在」返回。
        router = router.method_not_allowed_fallback(method_not_allowed_as_not_found);

        // 宿主平台专属接口（如 fnOS 语义路径转换；通用平台为空实现）。
        self.plat.register_routes(&mut router);

        let router = crate::middleware::body_limit(router, MAX_API_BODY_SIZE);
        let router = crate::middleware::same_origin_write_guard(router, policy);
        let router = if self.api_token.is_empty() {
            router
        } else {
            crate::middleware::auth(router, &self.api_token)
        };
        router
    }

    /// 装配 `/ws` WebSocket 路由：握手票据鉴权（启用令牌时）+ `Hub::handle_ws`。
    pub fn ws_router(self: &Arc<Self>) -> Router {
        let router = Router::<Arc<Self>>::new().route("/ws", get(websocket::ws_entry));
        let router = if self.api_token.is_empty() {
            router
        } else {
            // 优先接受一次性票据，兼容仍带 ?token= 的旧客户端。
            router.layer(axum::middleware::from_fn_with_state(
                self.clone(),
                wsticket::ws_guard,
            ))
        };
        router.with_state(self.clone())
    }

    // ------------------------------------------------------------------
    // 聚合成员同步
    // ------------------------------------------------------------------

    /// 按持久化的服务器列表刷新聚合成员。
    /// 只要有 2 台以上启用的服务器，面板就进入「聚合视图」：种子列表与统计为
    /// 所有服务器合并结果，写操作按种子 ID 路由回各自的服务器。
    pub fn sync_aggregate_targets(&self) {
        let servers = self.state.snapshot(|st| st.servers.clone());
        let mut targets: Vec<rpc::Target> = Vec::with_capacity(servers.len());
        for (i, s) in servers.iter().enumerate() {
            if !s.enabled || s.url.is_empty() {
                continue;
            }
            targets.push(rpc::Target {
                server_id: s.id.clone(),
                index: i as i32,
                kind: crate::driver::Kind::normalize(&s.r#type),
                name: s.name.clone(),
                url: s.url.clone(),
                user: s.user.clone(),
                pass: s.pass.clone(),
                enabled: true,
            });
        }
        self.rpc.set_targets(targets);
        if self.rpc.aggregate_enabled() {
            tracing::info!(
                "已启用多下载器聚合视图 servers={}",
                self.rpc.aggregate_indexes().len()
            );
        }
    }

    // ------------------------------------------------------------------
    // MCP 端口读写
    // ------------------------------------------------------------------

    /// 读取 MCP 直连端口；"0" 与空等价，统一按空返回，避免前端把它当有效端口拼地址。
    pub fn get_mcp_port(&self) -> String {
        let port = self.mcp_port.read().clone();
        if port == "0" {
            String::new()
        } else {
            port
        }
    }

    /// 写入 MCP 直连端口。
    pub fn set_mcp_port(&self, port: String) {
        *self.mcp_port.write() = port;
    }

    // ------------------------------------------------------------------
    // 连接配置汇总
    // ------------------------------------------------------------------

    /// 汇总当前生效的连接与 MCP 配置，用于整文件重写 `.env.local`。
    /// 任何保存入口都必须携带全部受管键，避免某个入口漏传（切换服务器曾漏传
    /// MCP_TOKEN，导致令牌被静默清空）。
    pub fn current_local_settings(
        &self,
        cred: rpc::Credentials,
        poll: String,
    ) -> config::LocalSettings {
        let token = self.mcp.token.read().clone().unwrap_or_default();
        config::LocalSettings {
            r#type: cred.kind.as_str().to_string(),
            transmission_url: cred.url,
            user: cred.user,
            pass: cred.pass,
            poll_interval: poll,
            mcp_enabled: self.mcp.enabled.load(std::sync::atomic::Ordering::Relaxed),
            mcp_allow_delete: self
                .mcp
                .allow_delete
                .load(std::sync::atomic::Ordering::Relaxed),
            mcp_allow_dangerous: self
                .mcp
                .allow_dangerous
                .load(std::sync::atomic::Ordering::Relaxed),
            mcp_token: token,
            mcp_port: self.get_mcp_port(),
        }
    }

    // ------------------------------------------------------------------
    // 状态持久化
    // ------------------------------------------------------------------

    /// 执行状态修改并持久化。
    /// 磁盘写入失败（磁盘满、IO 错误等）时内存中的修改依然生效，但重启后会丢失：
    /// 记录告警并返回提示文案（空串表示成功），由调用方把 warning 附加到响应。
    pub fn persist_state<F>(&self, f: F) -> String
    where
        F: FnOnce(&mut state::State),
    {
        match self.state.update(f) {
            Ok(()) => String::new(),
            Err(e) => {
                tracing::warn!("状态持久化失败，重启后将丢失本次修改: {e}");
                format!("修改已生效，但写入磁盘失败：{e}")
            }
        }
    }

    // ------------------------------------------------------------------
    // 活动服务器 / 成员后端解析
    // ------------------------------------------------------------------

    /// 当前连接实际指向的服务器索引（状态列表里没有这一台时返回 -1）。
    pub fn active_server_index(&self) -> i32 {
        let guard = self.state.lock_read();
        self.active_server_index_in(&guard)
    }

    /// 同 [`Self::active_server_index`]，但用调用方给的状态快照匹配。
    pub fn active_server_index_in(&self, st: &state::State) -> i32 {
        let cred = self.rpc.credentials();
        for (i, s) in st.servers.iter().enumerate() {
            if !s.url.is_empty() && same_cred(&cred, s) {
                return i as i32;
            }
        }
        -1
    }

    /// 解析指定服务器索引对应的下载器后端。
    pub fn member_backend(&self, idx: i32) -> Result<Arc<dyn Backend>, HandlerError> {
        let guard = self.state.lock_read();
        self.member_backend_in(idx, &guard)
    }

    /// 同 [`Self::member_backend`]，由调用方传入状态快照：响应里还要用到服务器名
    /// 与「是否活动」，各读一次状态会在并发增删服务器时拼出不一致的应答。
    pub fn member_backend_in(
        &self,
        idx: i32,
        st: &state::State,
    ) -> Result<Arc<dyn Backend>, HandlerError> {
        if idx < 0 || idx as usize >= st.servers.len() {
            return Err(HandlerError::ServerNotFound);
        }
        if idx == self.active_server_index_in(st) {
            return Ok(self.rpc.client());
        }
        if let Some(b) = self.rpc.backend_at(idx) {
            return Ok(b);
        }
        // 索引标着「活动」但当前连接其实是别的下载器（切服务器时 .env.local 写盘
        // 失败等）：宁可报错也不能读改另一台的配置。
        if idx == st.active_server {
            return Err(HandlerError::Other(format!(
                "当前连接与「{}」不一致，请重新切换到该服务器",
                st.servers[idx as usize].name
            )));
        }
        // 成员实例建不起来的原因（不可达、认证失败……）记在聚合错误里，
        // 回显给界面比笼统的「未启用」有用。
        if let Some(msg) = self.rpc.aggregate_errors().get(&idx) {
            return Err(HandlerError::Other(format!("连接该服务器失败：{msg}")));
        }
        Err(HandlerError::ServerUnavailable)
    }

    /// 把成员后端解析错误映射为 HTTP 响应（不存在 404，其余 400）。
    pub fn backend_error_response(&self, err: &HandlerError) -> axum::response::Response {
        match err {
            HandlerError::ServerNotFound => {
                crate::api::util::err(axum::http::StatusCode::NOT_FOUND, err.to_string())
            }
            _ => crate::api::util::err(axum::http::StatusCode::BAD_REQUEST, err.to_string()),
        }
    }
}

/// 判断活动连接是否就是状态列表里的这一台（只比驱动与地址，
/// 密码不参与：状态文件里可能是掩码值，拿它比对会把同一台判成两台）。
fn same_cred(cred: &rpc::Credentials, s: &state::Server) -> bool {
    if crate::driver::Kind::normalize(cred.kind.as_str())
        != crate::driver::Kind::normalize(&s.r#type)
    {
        return false;
    }
    fn trim(u: &str) -> &str {
        u.trim().trim_end_matches('/')
    }
    trim(cred.url.as_str()).eq_ignore_ascii_case(trim(s.url.as_str())) && cred.user == s.user
}

/// 解析「远端路径=本地路径」映射配置，非法项忽略并告警。
fn parse_path_mappings(raw: &[String]) -> Vec<models::PathMapping> {
    let mut out = Vec::new();
    for item in raw {
        let Some((from, to)) = item.split_once('=') else {
            tracing::warn!(item, "PATH_MAPPINGS 配置项非法，已忽略（应为 远端路径=本地路径）");
            continue;
        };
        let from = from.trim().to_string();
        let to = to.trim().to_string();
        if from.is_empty() || to.is_empty() {
            tracing::warn!(item, "PATH_MAPPINGS 配置项非法，已忽略（应为 远端路径=本地路径）");
            continue;
        }
        out.push(models::PathMapping { from, to });
    }
    out
}


/// 方法不匹配统一按 404「接口不存在」返回（对齐 Gin 默认行为）。
async fn method_not_allowed_as_not_found() -> axum::response::Response {
    use axum::body::Body;
    let body = serde_json::json!({"code": 1, "message": "接口不存在"});
    axum::response::Response::builder()
        .status(axum::http::StatusCode::NOT_FOUND)
        .header(axum::http::header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Body::from(body.to_string()))
        .unwrap_or_else(|_| axum::response::Response::new(Body::empty()))
}
