# API 层并行迁移契约

所有 API 模块位于 `src/api/`，共享 `crate::api::Handler`（定义在 `src/api/mod.rs`，由 api-core 代理负责）。
其它 API 代理不得修改 `src/api/mod.rs`、`util.rs`、`handlers` 路由装配（由 api-core 负责），只写各自文件：
- api-core：`mod.rs`（Handler / McpControl / parse_path_mappings / 装配所有子路由）、`session.rs`、`servers.rs`、`settings.rs`、`websocket.rs`、`wsticket.rs`、`geo.rs`、`logs.rs`、`paths.rs`、`groups.rs`、`util.rs`、`notify_api.rs`。
- api-torrents：`torrent.rs`、`createtorrent.rs`、`automove.rs`、`seedpolicy.rs`、`speedpolicy.rs`、`traffic.rs`。
- api-pt：`pt.rs`、`pt_v3.rs`、`pt_source.rs`（合并为一个 `routes()`）。
- mcpserver 独立在 `src/mcpserver/`。

## Handler 字段（api-core 必须按此命名，其他模块按此读取）
```rust
pub struct McpControl {
    pub enabled: std::sync::atomic::AtomicBool,
    pub allow_delete: std::sync::atomic::AtomicBool,
    pub allow_dangerous: std::sync::atomic::AtomicBool,
    pub token: parking_lot::RwLock<Option<String>>, // None 或 Some("") 都表示未启用令牌鉴权
}

pub struct Handler {
    pub rpc: Arc<crate::rpc::Manager>,
    pub hub: Arc<crate::api::websocket::Hub>,
    pub geo: Arc<crate::api::geo::GeoService>,
    pub state: Arc<crate::state::Store>,
    pub automove: Arc<crate::automove::Service>,
    pub seedpolicy: Arc<crate::seedpolicy::Service>,
    pub speedpolicy: Arc<crate::speedpolicy::Service>,
    pub pt_svc: Option<Arc<crate::pt::Service>>,
    pub traffic_svc: Option<Arc<crate::traffic::Service>>,
    pub notify_svc: Option<Arc<crate::notify::Service>>,
    pub logs: Option<Arc<crate::applog::Store>>,
    pub plat: Arc<dyn crate::platform::Platform>,
    pub cfg: crate::config::Config,
    pub data_dir: String,
    pub api_token: String,
    pub mcp: Arc<McpControl>,
    pub path_mappings: Vec<crate::models::PathMapping>,
    pub ws_tickets: parking_lot::Mutex<HashMap<String, std::time::Instant>>,
    pub mcp_port: parking_lot::RwLock<String>,
    pub create_jobs: parking_lot::Mutex<HashMap<String, crate::api::createtorrent::CreateJob>>,
}
```
`Hub` 需提供：`pub fn bump(&self)`（等价 `Signal`/`Bump`，通知 WS 推送）、`pub fn set_poll_interval(&self, interval: Duration)`、`pub fn get_poll_interval(&self) -> Duration`、`pub async fn handle_ws(...)`（或 `ws_handler`）。

## util.rs 公共函数（api-core 必须提供）
```rust
pub fn ok_value(data: serde_json::Value) -> axum::response::Response; // 200 {code:0,message:"success",data}
pub fn ok<T: serde::Serialize>(data: T) -> axum::response::Response;
pub fn err(status: axum::http::StatusCode, msg: impl Into<String>) -> axum::response::Response; // {code:1,message}
pub fn err_code(status: axum::http::StatusCode, code: &str, msg: impl Into<String>) -> axum::response::Response;
pub fn backend_err(action: &str, err: &anyhow::Error) -> axum::response::Response; // Unsupported 501, Invalid 400, 其它 502
pub fn new_id(prefix: &str) -> String;
```
所有错误文案经 `crate::rpc::sanitize_client_msg` 脱敏。`persist_state` 类似 Go `h.persistState` 可作为 Handler 方法或 util 函数。

## 子模块路由约定
每个 API 文件/模块导出：
```rust
pub fn routes() -> axum::Router<Arc<Handler>>  // 路径相对 /api，不含 /api 前缀
```
api-core 的 `mod.rs` 提供：
```rust
impl Handler {
    pub fn api_router(self: &Arc<Self>) -> axum::Router; // 挂载 prefix+"/api" 下所有子路由 + 中间件（BodyLimit/SameOriginWriteGuard/Auth）
    pub fn ws_router(self: &Arc<Self>) -> axum::Router;  // prefix+"/ws" + ws_guard + Hub::handle_ws
}
```
`routes()` 内把多个子 router merge，例如 api-torrents：
```rust
pub fn routes() -> Router<Arc<Handler>> {
    torrent::routes()
        .merge(createtorrent::routes())
        .merge(automove::routes())
        .merge(seedpolicy::routes())
        .merge(speedpolicy::routes())
        .merge(traffic::routes())
}
```
api-pt 的 `pt.rs::routes()` 合并 pt_v3/pt_source。
api-core 负责在 `api_router` 中 merge `torrent::routes()`、`pt::routes()`、`notify_api::routes()` 等。

## 每个 handler 签名建议
```rust
pub async fn get_torrent(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Response
```
需要复用 Handler 时可 `h.clone()` 到异步任务。

## handler 函数名（与 Go 方法同名 snake_case）
### api-core
get_session, set_session, session_status, session_stats, port_test, blocklist_update, free_space, list_groups, save_group, get_settings, update_settings, list_servers, save_servers, delete_server, switch_server, get_server_session, set_server_session, server_free_space, server_groups, lookup_peers, list_path_mappings, system_command, issue_ws_ticket, list_notifications, notification_summary, mark_notifications_read, mark_all_notifications_read, test_notification, get_notification_settings, save_notification_settings, claw_bot_status, claw_bot_qrcode, claw_bot_logout, qq_bot_status, qq_bot_qrcode, qq_bot_logout, feishu_auth_status, feishu_auth_qrcode, feishu_auth_logout, dingtalk_auth_status, dingtalk_auth_qrcode, dingtalk_auth_logout, delete_notification, clear_notifications, list_logs, clear_logs
### api-torrents
list_torrents, torrent_sites, get_torrent, add_torrent, add_torrent_batch, create_torrent, create_torrent_status, create_torrent_file, replace_tracker, start_torrent, start_now_torrent, stop_torrent, verify_torrent, reannounce_torrent, move_torrent, rename_torrent, queue_move, update_torrent, delete_torrent, start_torrents, start_now_torrents, stop_torrents, move_torrents, update_torrents, delete_torrents, start_all_torrents, pause_all_torrents, reannounce_all_torrents, list_auto_move_rules, save_auto_move_rule, delete_auto_move_rule, run_auto_move, list_seed_policy, save_seed_policy_rule, delete_seed_policy_rule, save_seed_policy_guard, run_seed_policy, reset_seed_policy, clear_seed_policy_logs, list_speed_policy, save_speed_policy_rule, delete_speed_policy_rule, save_speed_policy_guard, run_speed_policy, traffic_history
### api-pt
pt_overview, pt_ledger, pt_calendar, pt_vault, pt_vault_detail, pt_vault_file, pt_vault_revive, pt_vault_delete, pt_matrix, pt_sites, pt_save_site, pt_seed_sites, pt_delete_site, pt_site_registry, pt_bind_tracker, pt_unbind_tracker, pt_sample, pt_farm_traffic, pt_set_contract, pt_delete_contract, pt_eviction, pt_activity, pt_lone, pt_snapshots, pt_add_snapshot, pt_import_snapshots, pt_update_snapshot, pt_delete_snapshot, pt_delete_snapshots, pt_exams, pt_save_exam, pt_delete_exam, pt_get_settings, pt_save_settings, pt_source_status, pt_save_source, pt_sync_source