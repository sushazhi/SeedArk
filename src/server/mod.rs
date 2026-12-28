//! SeedArk 服务启动入口（迁移自 Go `cmd/server/main.go` 与 `cmd/server/services.go`）。
//!
//! 负责配置加载、日志与 applog 接入、下载器管理器与探测、平台识别、应用服务装配、
//! 后台任务启动、MCP 路由与直连端口、静态资源托管、TCP/Unix socket 监听与优雅退出。

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, Context};
use async_trait::async_trait;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::Response;
use axum::Router;
use parking_lot::RwLock as PlRwLock;
use regex::Regex;
use tokio::net::{TcpListener, UnixListener};
use tokio::sync::{oneshot, watch, Notify};
use tracing_subscriber::prelude::*;

use crate::api::geo::GeoService;
use crate::api::websocket::Hub;
use crate::api::{Handler, McpControl};
use crate::applog;
use crate::automove;
use crate::config;
use crate::driver;
use crate::mcpserver;
use crate::middleware;
use crate::notify;
use crate::platform;
use crate::pt;
use crate::rpc;
use crate::seedpolicy;
use crate::speedpolicy;
use crate::state;
use crate::traffic;

pub(crate) mod static_files;

// ---------------------------------------------------------------------------
// 常量与正则
// ---------------------------------------------------------------------------

/// 网关前缀白名单：以 `/` 开头的纯路径段。
/// 该值会被写入 index.html 的属性与重写后的资源 URL，故禁止引号、尖括号、空白与控制字符。
static PREFIX_RE: OnceLock<Regex> = OnceLock::new();

fn prefix_re() -> &'static Regex {
    PREFIX_RE.get_or_init(|| Regex::new(r"^/[A-Za-z0-9._~/-]*$").unwrap())
}

// ---------------------------------------------------------------------------
// 启动入口
// ---------------------------------------------------------------------------

/// 等价 Go `main()`：初始化并阻塞运行至收到退出信号。
pub async fn run() -> Result<(), String> {
    if let Err(err) = run_inner().await {
        return Err(err.to_string());
    }
    Ok(())
}

async fn run_inner() -> anyhow::Result<()> {
    // ---- 配置加载 ----
    let cfg = config::load().map_err(|e| anyhow!("加载配置失败: {e}"))?;

    // ---- 日志级别与 applog 接入 ----
    let level = match cfg.log_level.trim().to_lowercase().as_str() {
        "debug" => tracing::Level::DEBUG,
        "warn" => tracing::Level::WARN,
        "error" => tracing::Level::ERROR,
        "" | "info" => tracing::Level::INFO,
        other => {
            tracing::warn!(value = %other, "LOG_LEVEL 无法识别，按 info 处理");
            tracing::Level::INFO
        }
    };

    // 捕获后端日志供「通知与日志」页查询；初始化失败只降级日志页，不影响主服务。
    let log_store: Option<Arc<applog::Store>> = match applog::open(&cfg.data_dir, applog::DEFAULT_CAPACITY) {
        Ok(store) => Some(Arc::new(store)),
        Err(e) => {
            tracing::warn!(err = %e, "日志存储初始化失败，日志页将不可用");
            None
        }
    };

    // 装配全局 tracing 订阅：stderr 文本层 + applog 捕获层。
    let level_filter = tracing_subscriber::filter::LevelFilter::from_level(level);
    match &log_store {
        Some(store) => {
            let fmt_layer = tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_filter(level_filter);
            let registry = tracing_subscriber::registry()
                .with(fmt_layer)
                .with(applog::ApplogLayer::new(store.clone()).with_min_level(Some(level)));
            let _ = tracing::subscriber::set_global_default(registry);
        }
        None => {
            let fmt_layer = tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_filter(level_filter);
            let registry = tracing_subscriber::registry().with(fmt_layer);
            let _ = tracing::subscriber::set_global_default(registry);
        }
    }

    // ---- 下载器管理器（支持运行期热更新连接与多服务器聚合）----
    let kind = driver::Kind::normalize(&cfg.transmission_type);
    let manager = rpc::new_manager(rpc::Credentials {
        kind: kind.clone(),
        url: cfg.transmission_url.clone(),
        user: cfg.user.clone(),
        pass: cfg.password.clone(),
    })
    .map_err(|e| anyhow!("初始化下载器客户端失败: {e}"))?;
    let manager = Arc::new(manager);

    // 启动时检测连接
    match manager.ping().await {
        Ok(version) => tracing::info!(kind = kind.as_str(), version = %version, "已连接下载器"),
        Err(e) => tracing::warn!(
            kind = kind.as_str(),
            err = %e,
            "下载器连接失败，请检查 SA_TYPE/SA_URL/SA_USER/SA_PASS"
        ),
    }

    // ---- 网关前缀校验 ----
    let gateway_prefix = cfg.gateway_prefix.clone();
    if !gateway_prefix.is_empty() && !prefix_re().is_match(&gateway_prefix) {
        return Err(anyhow!(
            "GATEWAY_PREFIX 非法：必须是以 / 开头的纯路径段（value={gateway_prefix}）"
        ));
    }

    // ---- 宿主平台：把网关前缀、安全策略、文件访问白名单等环境差异收敛到一处 ----
    platform::fnos::register_self();
    let plat_cfg = platform::Config {
        gateway_prefix: gateway_prefix.clone(),
        file_allowed_prefixes: {
            let mut roots = cfg.torrent_path_roots.clone();
            roots.push(cfg.data_dir.clone());
            roots
        },
        data_dir: cfg.data_dir.clone(),
    };
    // API Handler 持有 Arc<dyn Platform>；MCP 只取其 FileAccess 子能力与平台标识。
    let plat_arc: Arc<dyn platform::Platform> = Arc::from(platform::detect(&cfg.platform, plat_cfg.clone()));
    tracing::info!(
        platform = plat_arc.id(),
        gatewayPrefix = %gateway_prefix,
        registered = %platform::registered().join(","),
        "宿主平台已就绪"
    );

    // ---- 应用服务装配（等价 newRuntimeServices）----
    let services = build_services(&cfg, &plat_arc, manager.clone(), log_store.clone()).await?;

    // 通知后台任务启动
    if let Some(n) = &services.notify_svc {
        let mut note = notify::Notification::new();
        note.level = notify::LEVEL_INFO.to_string();
        note.category = notify::CATEGORY_SYSTEM.to_string();
        note.event = Some("system.started".to_string());
        note.title = "SeedArk 服务已启动".to_string();
        note.message = "SeedArk 服务已启动，后台任务正在运行。".to_string();
        n.add(note);
    }

    services.handler.sync_aggregate_targets();
    let hub = services.hub.clone();
    let hub_for_mcp = hub.clone();
    let hub_for_start = hub.clone();
    hub_for_start.start();

    // ---- 后台任务 ----
    let background = spawn_background(&services);

    // ---- MCP：种子管理能力以工具形式暴露给 AI 客户端（streamable HTTP + 令牌鉴权）----
    let file_access = platform::new_file_access(
        !plat_cfg.file_allowed_prefixes.is_empty(),
        plat_cfg.file_allowed_prefixes.clone(),
    );
    let mcp_server = mcpserver::new(
        manager.clone(),
        Some(services.policy_svc.clone()),
        Some(services.store.clone()),
        Some(file_access),
        Some(plat_arc.id().to_string()),
        services.mcp.allow_delete.clone(),
        services.mcp.allow_dangerous.clone(),
        Some(Box::new(move || hub_for_mcp.bump()) as Box<dyn Fn() + Send + Sync>),
        services.pt_svc.clone(),
    );

    if cfg.mcp_enabled {
        tracing::info!(
            endpoint = format!("{gateway_prefix}/mcp"),
            token_auth = !cfg.mcp_token.is_empty(),
            allow_delete = cfg.mcp_allow_delete,
            allow_dangerous = cfg.mcp_allow_dangerous,
            "MCP 服务已启用"
        );
    }
    if cfg.mcp_token.is_empty() && cfg.mcp_enabled {
        tracing::warn!("MCP 未启用令牌鉴权，任何可达本服务的客户端均可通过 MCP 工具控制 Transmission");
    }

    let token_getter: Arc<dyn Fn() -> String + Send + Sync + 'static> = {
        let mcp = services.mcp.clone();
        Arc::new(move || mcp.token.read().clone().unwrap_or_default())
    };
    let policy = plat_arc.security_policy();

    // 主路由守卫顺序（外→内）：启用门禁(404) → 同源写守卫 → 动态令牌鉴权。
    // axum 0.8 不再支持 nest("/")：MCP 路由本身就是全路径 fallback，直接合并。
    let mcp_inner = mcp_server.clone().router();
    let mcp_guarded = middleware::dynamic_auth(mcp_inner, token_getter.clone());
    let mcp_guarded = middleware::same_origin_write_guard(mcp_guarded, policy.clone());
    let mcp_guarded = mcp_guarded.layer(from_fn_with_state(
        services.mcp.enabled.clone(),
        mcp_enabled_gate,
    ));

    // ---- 主应用路由 ----
    // api_router / ws_router 内部已绑定 Handler 状态并完成平台专属路由注册，
    // 这里直接挂载，不再传 state。
    let prefix = gateway_prefix.clone();
    let app = Router::new()
        .nest(&format!("{prefix}/api"), services.handler.api_router())
        .nest(&format!("{prefix}/mcp"), mcp_guarded)
        .fallback_service(static_files::fallback_router(&prefix));
    // axum 0.8 禁止 nest("/")：无网关前缀时直接合并自带 `/ws` 的路由；
    // 有前缀时嵌套到前缀下，最终路径为 `<prefix>/ws`。
    let app = if prefix.is_empty() {
        app.merge(services.handler.ws_router())
    } else {
        app.nest(&prefix, services.handler.ws_router())
    };

    // Recovery 置于最外层（对齐 Go `r.Use(gin.Recovery(), ...)`），其次日志/安全头/CORS。
    let app = middleware::recovery(app);
    let app = middleware::logger(app, policy.clone());
    let app = middleware::security_headers_for_platform(app, plat_arc.as_ref());
    let app = middleware::cors_for_platform(app, plat_arc.as_ref());

    // ---- MCP 专用直连端口 ----
    // socket 部署下服务不监听 TCP，外部 AI 客户端无法经宿主网关访问 /mcp；
    // 该端口单独暴露 MCP 端点（复用同一套开关与令牌守卫），不扩大界面 API 暴露面。
    let mcp_direct: Option<(Router<()>, u16)> = if !cfg.mcp_port.is_empty() && cfg.mcp_port != "0" {
        let port: u16 = match cfg.mcp_port.parse() {
            Ok(p) if (1..=65535).contains(&p) => p,
            _ => {
                tracing::error!(value = %cfg.mcp_port, "MCP_PORT 非法：必须是 1-65535 的端口号");
                std::process::exit(1);
            }
        };
        let token_empty = services
            .mcp
            .token
            .read()
            .as_ref()
            .map(|t| t.trim().is_empty())
            .unwrap_or(true);
        if token_empty {
            tracing::error!(
                addr = format!("{}:{}", cfg.host, cfg.mcp_port),
                hint = "请先在「设置 → 自动化 → MCP 服务」配置接入令牌，或清空 MCP_PORT",
                "MCP 直连端口未开启：该端口必须配合令牌鉴权"
            );
            None
        } else {
            // 直连端口不经过宿主网关统一认证，其唯一边界就是接入令牌。
            // 令牌可在设置界面被清空，故每次请求都要求令牌非空（而非仅在启动时检查一次）。
            let direct_inner = Router::new().nest("/mcp", mcp_server.clone().router());
            let direct = middleware::dynamic_auth(direct_inner, token_getter.clone());
            let direct = middleware::same_origin_write_guard(direct, policy.clone());
            let direct = direct.layer(from_fn_with_state(
                services.mcp.enabled.clone(),
                mcp_enabled_gate,
            ));
            let direct = direct.layer(from_fn_with_state(
                token_getter.clone(),
                mcp_direct_token_gate,
            ));
            // 最外层路径门禁：Go 直连 mux 只注册了精确的 /mcp；其它路径不经过鉴权直接 404，
            // /mcp/ 先鉴权再 307 到 /mcp。
            let direct = direct.layer(from_fn_with_state(
                token_getter.clone(),
                mcp_direct_path_gate,
            ));
            // 对齐 Go `mcpRouter.Use(gin.Recovery(), ...)`：panic 恢复层置于最外层。
            let direct = middleware::recovery(direct);
            Some((direct, port))
        }
    } else {
        None
    };

    // ---- 监听 ----
    let socket_path = std::env::var("SERVER_SOCKET").ok().filter(|s| !s.is_empty());

    // 主服务监听
    let (main_shutdown_tx, main_shutdown_rx) = oneshot::channel::<()>();
    let main_listener = match socket_path.as_deref() {
        Some(path) => {
            let _ = std::fs::remove_file(path);
            let ln = UnixListener::bind(path).context("Unix socket 监听失败")?;
            let mode = socket_mode();
            if mode & 0o077 != 0 {
                tracing::warn!(sock = %path, mode = format!("{mode:04o}"), "Unix socket 权限过宽，本机任意用户均可调用管理接口");
            }
            #[cfg(unix)]
            {
                let cpath = std::ffi::CString::new(path).context("socket 路径非法")?;
                if unsafe { libc::chmod(cpath.as_ptr(), mode) } != 0 {
                    tracing::warn!(sock = %path, "设置 socket 权限失败");
                }
            }
            Listener::Unix(ln)
        }
        None => {
            if !middleware::is_loopback(&cfg.host)
                && cfg.api_token.is_empty()
                && std::env::var("ALLOW_INSECURE_REMOTE").ok().as_deref() != Some("1")
            {
                tracing::error!(
                    host = %cfg.host,
                    hint = "本服务默认可被任意调用；如需对外暴露，请设置 API_TOKEN 启用令牌鉴权，或显式设置 ALLOW_INSECURE_REMOTE=1 确认自担风险",
                    "拒绝在非回环地址上无鉴权监听"
                );
                std::process::exit(1);
            }
            if cfg.api_token.is_empty() {
                tracing::warn!(host = %cfg.host, "未启用令牌鉴权，任何可达本端口的客户端均可完整控制 Transmission");
            }
            let addr: SocketAddr = format!("{}:{}", cfg.host, cfg.port)
                .parse()
                .context("监听地址非法")?;
            Listener::Tcp(TcpListener::bind(addr).await.context("TCP 监听失败")?)
        }
    };

    // MCP 直连端口监听（TCP）
    let mut mcp_listener: Option<(TcpListener, String, Router<()>)> = None;
    if let Some((router, port)) = mcp_direct {
        let addr: SocketAddr = format!("{}:{}", cfg.host, port)
            .parse()
            .context("MCP 直连地址非法")?;
        match TcpListener::bind(addr).await {
            Ok(ln) => {
                mcp_listener = Some((ln, addr.to_string(), router));
            }
            Err(e) => {
                tracing::error!(addr = %addr, err = %e, "MCP 端口监听失败");
                std::process::exit(1);
            }
        }
    }

    // ---- 服务启动 ----
    let main_task = match main_listener {
        Listener::Tcp(ln) => {
            let serve = axum::serve(ln, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
                .with_graceful_shutdown(async {
                let _ = main_shutdown_rx.await;
            });
            tokio::spawn(async move {
                if let Err(e) = serve.await {
                    tracing::error!(err = %e, "HTTP 服务启动失败");
                }
            })
        }
        Listener::Unix(ln) => {
            let serve = axum::serve(ln, app)
                .with_graceful_shutdown(async {
                let _ = main_shutdown_rx.await;
            });
            tokio::spawn(async move {
                if let Err(e) = serve.await {
                    tracing::error!(err = %e, "HTTP 服务启动失败");
                }
            })
        }
    };

    let (mcp_shutdown_tx, mcp_shutdown_rx) = oneshot::channel::<()>();
    let mcp_task = match mcp_listener {
        Some((ln, addr, direct)) => {
            let mcp_serve = axum::serve(ln, direct.into_make_service_with_connect_info::<std::net::SocketAddr>())
                .with_graceful_shutdown(async {
                let _ = mcp_shutdown_rx.await;
            });
            tracing::info!(addr = %addr, "MCP 直连端口已开启（强制令牌鉴权）");
            Some(tokio::spawn(async move {
                if let Err(e) = mcp_serve.await {
                    tracing::error!(err = %e, "MCP 直连服务启动失败");
                }
            }))
        }
        None => None,
    };

    // 主服务启动日志
    match socket_path.as_deref() {
        Some(path) => tracing::info!(sock = %path, "服务已启动"),
        None => tracing::info!(addr = %format!("{}:{}", cfg.host, cfg.port), "服务已启动"),
    }

    // ---- 优雅退出 ----
    wait_shutdown().await;
    tracing::info!("正在关闭服务...");

    // 通知后台任务停止（WS 轮询 / 自动文件管理 / 做种策略 / 流量历史）
    background.cancel();
    // 关闭 WS Hub：取消轮询/广播循环、排空存量连接并汇合任务（对齐 Go cancelCtx 后 hub.Wait()）。
    hub.shutdown().await;
    let _ = main_shutdown_tx.send(());
    let _ = mcp_shutdown_tx.send(());

    let _ = main_task.await;
    if let Some(t) = mcp_task {
        let _ = t.await;
    }

    // 服务监听器关闭与后台任务退出使用独立时限，避免 HTTP Shutdown 消耗完
    // 共享 deadline 后，后台任务没有任何收尾时间。
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        background.clone().join_all().await;
    })
    .await;

    if let Some(store) = log_store {
        let _ = store.close();
    }
    tracing::info!("后台任务已全部退出");
    Ok(())
}

// ---------------------------------------------------------------------------
// 运行期服务集合
// ---------------------------------------------------------------------------

struct RuntimeServices {
    store: Arc<state::Store>,
    hub: Arc<Hub>,
    move_svc: Arc<automove::Service>,
    policy_svc: Arc<seedpolicy::Service>,
    speed_svc: Arc<speedpolicy::Service>,
    pt_svc: Option<Arc<pt::Service>>,
    traffic_svc: Option<Arc<traffic::Service>>,
    notify_svc: Option<Arc<notify::Service>>,
    mcp: Arc<McpControl>,
    handler: Arc<Handler>,
}

/// 构造应用服务。PT/流量服务初始化失败时按原有策略降级，
/// 状态文件等核心依赖初始化失败则返回错误，交由进程入口决定退出策略。
async fn build_services(
    cfg: &config::Config,
    plat: &Arc<dyn platform::Platform>,
    manager: Arc<rpc::Manager>,
    log_store: Option<Arc<applog::Store>>,
) -> anyhow::Result<RuntimeServices> {
    let geo = GeoService::new("mmdb/GeoLite2-City.mmdb");
    {
        let geo = geo.clone();
        let dir = cfg.data_dir.clone();
        tokio::spawn(async move {
            geo.ensure_available(&format!("{dir}/mmdb/GeoLite2-City.mmdb"));
        });
    }

    let store = Arc::new(state::load(&state::default_state_path(&cfg.data_dir))?);

    let hub = Hub::new(manager.clone(), cfg.poll_interval, plat.clone());

    let mut move_svc = automove::Service::new(manager.clone(), store.clone());
    let mut policy_svc = seedpolicy::Service::new(manager.clone(), store.clone());
    let speed_svc = speedpolicy::Service::new(manager.clone(), store.clone());

    // 保种台服务：初始化失败时降级，相关接口不可用。
    let pt_svc: Option<Arc<pt::Service>> = match pt::Service::new(manager.clone(), store.clone(), &cfg.data_dir) {
        Ok(p) => Some(p),
        Err(e) => {
            tracing::warn!(err = %e, "保种台服务初始化失败，相关接口将不可用");
            None
        }
    };
    if let Some(pt) = &pt_svc {
        policy_svc.set_archiver(Some(Box::new(PtArchiver(pt.clone()))));
    }

    // 流量历史服务：初始化失败时降级。
    let traffic_svc: Option<Arc<traffic::Service>> = match traffic::Service::new(
        Arc::new(RpcSource(manager.clone())),
        &cfg.data_dir,
    ) {
        Ok(s) => Some(Arc::new(s)),
        Err(e) => {
            tracing::warn!(err = %e, "流量历史服务初始化失败，相关接口将不可用");
            None
        }
    };

    // 通知服务：初始化失败时降级。
    let notify_svc: Option<Arc<notify::Service>> = match notify::Service::new(&cfg.data_dir) {
        Ok(s) => Some(Arc::new(s)),
        Err(e) => {
            tracing::warn!(err = %e, "通知服务初始化失败，相关接口将不可用");
            None
        }
    };
    if let Some(n) = &notify_svc {
        hub.set_notifier(n.clone());
        let hub_hook = hub.clone();
        n.set_on_add(move |note| hub_hook.broadcast_notify(note));
        move_svc.set_notifier(Some(n.clone()));
        policy_svc.set_notifier(Some(n.clone()));
        n.start_claw_bot_polling();
    }

    let mcp = Arc::new(McpControl {
        enabled: Arc::new(AtomicBool::new(cfg.mcp_enabled)),
        allow_delete: Arc::new(AtomicBool::new(cfg.mcp_allow_delete)),
        allow_dangerous: Arc::new(AtomicBool::new(cfg.mcp_allow_dangerous)),
        token: PlRwLock::new(if cfg.mcp_token.is_empty() {
            None
        } else {
            Some(cfg.mcp_token.clone())
        }),
    });

    let move_svc = Arc::new(move_svc);
    let policy_svc = Arc::new(policy_svc);
    let speed_svc = Arc::new(speed_svc);

    let handler = Arc::new(Handler::new(
        manager.clone(),
        hub.clone(),
        geo.clone(),
        store.clone(),
        move_svc.clone(),
        policy_svc.clone(),
        speed_svc.clone(),
        cfg.clone(),
        plat.clone(),
        mcp.clone(),
        pt_svc.clone(),
        traffic_svc.clone(),
        notify_svc.clone(),
        log_store,
    ));

    Ok(RuntimeServices {
        store,
        hub,
        move_svc,
        policy_svc,
        speed_svc,
        pt_svc,
        traffic_svc,
        notify_svc,
        mcp,
        handler,
    })
}

// ---------------------------------------------------------------------------
// 后台任务句柄与生命周期
// ---------------------------------------------------------------------------

struct Background {
    join: Vec<tokio::task::JoinHandle<()>>,
    auto_cancel: Arc<AtomicBool>,
    seed_tx: watch::Sender<bool>,
    speed_tx: Arc<parking_lot::Mutex<Option<oneshot::Sender<()>>>>,
    pt_stop: Arc<Notify>,
}

impl Background {
    fn cancel(&self) {
        self.auto_cancel.store(true, Ordering::Relaxed);
        let _ = self.seed_tx.send(true);
        if let Some(tx) = self.speed_tx.lock().take() {
            let _ = tx.send(());
        }
        self.pt_stop.notify_waiters();
    }

    async fn join_all(self: Arc<Self>) {
        if let Some(this) = Arc::into_inner(self) {
            for h in this.join {
                let _ = h.await;
            }
        }
    }
}

/// 启动各后台循环，收集 join 句柄与取消信号。
fn spawn_background(services: &RuntimeServices) -> Arc<Background> {
    let auto_cancel = Arc::new(AtomicBool::new(false));
    let (seed_tx, seed_rx) = watch::channel(false);
    let (speed_tx, speed_rx) = oneshot::channel::<()>();
    let speed_tx = Arc::new(parking_lot::Mutex::new(Some(speed_tx)));
    let pt_stop = Arc::new(Notify::new());
    let mut join = Vec::new();

    let move_svc = services.move_svc.clone();
    let c = auto_cancel.clone();
    join.push(tokio::spawn(async move { move_svc.run(&c).await }));

    let policy_svc = services.policy_svc.clone();
    join.push(tokio::spawn(async move { policy_svc.run(seed_rx).await }));

    let speed_svc = services.speed_svc.clone();
    join.push(tokio::spawn(async move { speed_svc.run(speed_rx).await }));

    if let Some(pt) = &services.pt_svc {
        let pt1 = pt.clone();
        let stop1 = pt_stop.clone();
        join.push(tokio::spawn(async move { pt1.run(&stop1).await }));
        let pt2 = pt.clone();
        let stop2 = pt_stop.clone();
        join.push(tokio::spawn(async move { pt2.run_mp_source(&stop2).await }));
    }

    if let Some(t) = &services.traffic_svc {
        let t = t.clone();
        let c = auto_cancel.clone();
        join.push(tokio::spawn(async move { t.run(&c).await }));
    }

    Arc::new(Background {
        join,
        auto_cancel,
        seed_tx,
        speed_tx,
        pt_stop,
    })
}

// ---------------------------------------------------------------------------
// MCP 守卫中间件
// ---------------------------------------------------------------------------

/// 启用门禁：路由常驻注册，关闭时按 404 处理，不暴露端点存在性。
async fn mcp_enabled_gate(
    State(enabled): State<Arc<AtomicBool>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    if !enabled.load(Ordering::Relaxed) {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap_or_else(|_| Response::new(Body::empty()));
    }
    next.run(req).await
}

/// 直连端口路径门禁：仅精确 `/mcp` 进入后续鉴权与 MCP 处理；`/mcp/` 鉴权后 307 到 `/mcp`；
/// 其它路径直接 404（与 Go 直连 mux 一致，不暴露鉴权状态）。
async fn mcp_direct_path_gate(
    State(get_token): State<Arc<dyn Fn() -> String + Send + Sync>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    if path == "/mcp" {
        return next.run(req).await;
    }
    if path == "/mcp/" {
        let want = get_token().trim().to_string();
        let mut got = req
            .headers()
            .get("X-Auth-Token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        if got.is_empty() {
            if let Some(auth) = req.headers().get("Authorization").and_then(|v| v.to_str().ok()) {
                if let Some(after) = auth.strip_prefix("Bearer ") {
                    got = after.trim().to_string();
                }
            }
        }
        if want.is_empty() {
            return Response::builder()
                .status(StatusCode::FORBIDDEN)
                .body(Body::empty())
                .unwrap_or_else(|_| Response::new(Body::empty()));
        }
        if got != want {
            return crate::api::util::json_api(
                StatusCode::UNAUTHORIZED,
                &crate::models::ApiResponse::error_with_code(
                    crate::models::ERR_CODE_UNAUTHORIZED,
                    "未授权：缺少或错误的访问令牌",
                ),
            );
        }
        return Response::builder()
            .status(StatusCode::TEMPORARY_REDIRECT)
            .header(axum::http::header::LOCATION, "/mcp")
            .body(Body::empty())
            .unwrap_or_else(|_| Response::new(Body::empty()));
    }
    crate::server::static_files::plain_404()
}

/// 直连端口令牌门禁：每次请求都要求令牌非空（而非仅启动时检查一次）。
async fn mcp_direct_token_gate(
    State(get_token): State<Arc<dyn Fn() -> String + Send + Sync>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    if get_token().trim().is_empty() {
        return Response::builder()
            .status(StatusCode::FORBIDDEN)
            .body(Body::empty())
            .unwrap_or_else(|_| Response::new(Body::empty()));
    }
    next.run(req).await
}

// ---------------------------------------------------------------------------
// 适配层：把 PT 服务接入做种策略的留档能力
// ---------------------------------------------------------------------------

struct PtArchiver(Arc<pt::Service>);

#[async_trait::async_trait]
impl seedpolicy::Archiver for PtArchiver {
    async fn capture_reason(
        &self,
        id: i64,
        reason: &str,
        note: &str,
    ) -> anyhow::Result<()> {
        self.0
            .capture_reason(id, reason, note)
            .await
            .map_err(|e| anyhow::anyhow!(e))
    }
}

/// 流量历史采样来源：RPC 管理器直接作为来源（与 Go `traffic.New(manager, ...)` 一致）。
struct RpcSource(Arc<rpc::Manager>);

#[async_trait]
impl traffic::Source for RpcSource {
    async fn get_torrents(&self) -> Result<Vec<crate::models::Torrent>, anyhow::Error> {
        // Source trait 保持 Vec；采样低频，在边界把 Arc 快照克隆一份即可。
        Ok(self.0.get_torrents().await?.as_slice().to_vec())
    }
}

// ---------------------------------------------------------------------------
// 内部辅助
// ---------------------------------------------------------------------------

enum Listener {
    Tcp(TcpListener),
    Unix(UnixListener),
}

/// 解析 SERVER_SOCKET_MODE（八进制），缺省 0666 以兼容既有网关部署。
fn socket_mode() -> u32 {
    let raw = std::env::var("SERVER_SOCKET_MODE").unwrap_or_default();
    let raw = raw.trim().to_string();
    if raw.is_empty() {
        return 0o666;
    }
    match u32::from_str_radix(&raw, 8) {
        Ok(v) if v <= 0o777 => v,
        _ => {
            tracing::warn!(value = %raw, "SERVER_SOCKET_MODE 非法，按默认值 0666 处理");
            0o666
        }
    }
}

/// 等待退出信号（Ctrl+C / SIGTERM）。
async fn wait_shutdown() {
    #[cfg(unix)]
    {
        let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("注册 SIGTERM 信号失败");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = sigterm.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
