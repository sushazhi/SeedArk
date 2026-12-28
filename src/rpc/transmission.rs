//! Transmission JSON-RPC 客户端（迁移自 Go `internal/rpc/client.go` / `raw.go` / `torrent_fetch.go`）。
//!
//! Rust 侧无 transmissionrpc 库，所有方法均经手写 JSON-RPC 通道直连；
//! 会话 ID 409 重试、字段映射、版本门卫、列表缓存与并发合并 flight 语义对齐 Go。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use base64::Engine;
use parking_lot::Mutex;
use reqwest::Method;
use serde_json::{json, Map, Value};
use tokio::time::timeout;

use super::mapper;
use crate::driver::{
    AddTorrentOptions, Backend, Kind, SessionPatch, TorrentFlagPatch, TorrentPatch,
};
use crate::models;

/// 列表缓存有效期（与 Go `listCacheTTL` 一致）。
const LIST_CACHE_TTL: Duration = Duration::from_secs(6);
/// 列表后台拉取硬超时。
const LIST_FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// 代为下载 .torrent 的体积上限（与 Go `platform.MaxTorrentFileSize` 一致：10MB）。
const MAX_FETCHED_TORRENT_SIZE: usize = 10 << 20;

fn set_str(args: &mut Map<String, Value>, key: &str, v: Option<String>) {
    if let Some(x) = v {
        args.insert(key.to_string(), Value::String(x));
    }
}

fn set_i64(args: &mut Map<String, Value>, key: &str, v: Option<i64>) {
    if let Some(x) = v {
        args.insert(key.to_string(), Value::from(x));
    }
}

fn set_bool(args: &mut Map<String, Value>, key: &str, v: Option<bool>) {
    if let Some(x) = v {
        args.insert(key.to_string(), Value::Bool(x));
    }
}

fn set_f64(args: &mut Map<String, Value>, key: &str, v: Option<f64>) {
    if let Some(x) = v {
        args.insert(key.to_string(), Value::from(x));
    }
}

/// 列表接口需要的字段（刻意排除 files/peers/trackers/pieces 等重字段）。
const LIST_FIELDS: &[&str] = &[
    "id",
    "name",
    "hashString",
    "creator",
    "totalSize",
    "sizeWhenDone",
    "percentDone",
    "status",
    "rateDownload",
    "rateUpload",
    "eta",
    "uploadedEver",
    "downloadedEver",
    "uploadRatio",
    "secondsSeeding",
    "error",
    "errorString",
    "labels",
    "queuePosition",
    "peersConnected",
    "peersSendingToUs",
    "peersGettingFromUs",
    "downloadDir",
    "addedDate",
    "dateCreated",
    "doneDate",
    "activityDate",
    "isFinished",
    "isStalled",
    "isPrivate",
    "magnetLink",
    "file-count",
    "haveValid",
    "haveUnchecked",
    "leftUntilDone",
    "comment",
    "peer-limit",
    "seedIdleLimit",
    "seedIdleMode",
    "seedRatioLimit",
    "seedRatioMode",
    "bandwidthPriority",
    "downloadLimited",
    "downloadLimit",
    "uploadLimited",
    "uploadLimit",
    "honorsSessionLimits",
    "trackerStats",
    "sequential_download",
    "group",
];

// ---------------------------------------------------------------------------
// 列表刷新合并飞行记录
// ---------------------------------------------------------------------------

/// 一次列表刷新合并的共享结果。leader 任务写入后对所有等待者只读可见。
struct Flight {
    done: Arc<tokio::sync::Notify>,
    result: Mutex<Option<FlightResult>>,
    force: bool,
    next: Mutex<Option<Arc<Flight>>>,
}

/// flight 最终结果：列表与共享错误（非破坏性，所有等待者读到同一份）。
struct FlightResult {
    list: Arc<Vec<models::Torrent>>,
    err: Option<String>,
}

impl Flight {
    fn new(force: bool) -> Self {
        Self {
            done: Arc::new(tokio::sync::Notify::new()),
            result: Mutex::new(None),
            force,
            next: Mutex::new(None),
        }
    }
}

struct ListState {
    cache: Option<Arc<Vec<models::Torrent>>>,
    cached_at: Option<Instant>,
    flight: Option<Arc<Flight>>,
}

/// 客户端可变/共享状态；经 `Arc` 共享，使 flight leader 可在独立任务中持有句柄。
struct ClientInner {
    url: String,
    user: String,
    pass: String,
    http: reqwest::Client,
    session_id: RwLock<Option<String>>,
    rpc_version: AtomicI64,
    list_mu: Mutex<ListState>,
}

/// Transmission RPC 客户端封装（实现 [`Backend`]）。
///
/// 内部状态经 `Arc<ClientInner>` 共享，故派生 [`Clone`]（克隆共享同一把锁与 HTTP 客户端）。
#[derive(Clone)]
pub struct Client {
    inner: Arc<ClientInner>,
}

fn truncate_str(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= n {
        s.to_string()
    } else {
        chars[..n].iter().collect::<String>() + "…"
    }
}

impl Client {
    /// 创建 RPC 客户端。仅做 URL 校验，不发起网络请求。
    pub fn new(url: &str, user: &str, pass: &str) -> Result<Client> {
        let parsed = reqwest::Url::parse(url)
            .map_err(|e| anyhow!("Transmission URL 无效: {e}"))?;
        if parsed.scheme() != "http" && parsed.scheme() != "https" {
            bail!("Transmission URL 协议必须是 http/https，当前为 {:?}", parsed.scheme());
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(5))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(90))
            .user_agent("Mozilla/5.0 (compatible; SeedArk)")
            .build()
            .map_err(|e| anyhow!("初始化 Transmission 客户端失败: {e}"))?;
        Ok(Client {
            inner: Arc::new(ClientInner {
                url: url.to_string(),
                user: user.to_string(),
                pass: pass.to_string(),
                http,
                session_id: RwLock::new(None),
                rpc_version: AtomicI64::new(0),
                list_mu: Mutex::new(ListState {
                    cache: None,
                    cached_at: None,
                    flight: None,
                }),
            }),
        })
    }

    /// 原始 RPC 调用（绕过库未实现的字段/方法）。
    pub async fn raw_call(
        &self,
        method: &str,
        args: Option<&Value>,
        timeout: Duration,
    ) -> Result<Value, anyhow::Error> {
        let mut body = Map::new();
        body.insert("method".to_string(), Value::String(method.to_string()));
        if let Some(a) = args {
            body.insert("arguments".to_string(), a.clone());
        }
        let payload = Value::Object(body).to_string();

        let sid = self.inner.session_id.read().unwrap().clone();
        let resp = self.do_request(&payload, sid.as_deref(), timeout).await?;
        let status = resp.status();
        // Transmission 在 409 时返回新的会话 ID，重试一次。
        if status.as_u16() == 409 {
            let new_sid = resp
                .headers()
                .get("x-transmission-session-id")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            if let Some(s) = &new_sid {
                *self.inner.session_id.write().unwrap() = Some(s.clone());
            }
            let _ = resp.bytes().await;
            let resp = self.do_request(&payload, new_sid.as_deref(), timeout).await?;
            self.read_response(resp, method).await
        } else {
            self.read_response(resp, method).await
        }
    }

    async fn do_request(
        &self,
        payload: &str,
        sid: Option<&str>,
        timeout: Duration,
    ) -> Result<reqwest::Response, anyhow::Error> {
        let mut req = self
            .inner
            .http
            .request(Method::POST, &self.inner.url)
            .timeout(timeout)
            .header("Content-Type", "application/json")
            .body(payload.to_string());
        if let Some(s) = sid {
            req = req.header("X-Transmission-Session-Id", s);
        }
        if !self.inner.user.is_empty() {
            req = req.basic_auth(&self.inner.user, Some(&self.inner.pass));
        }
        req.send()
            .await
            .map_err(|e| anyhow!("请求 Transmission 失败: {e}"))
    }

    async fn read_response(
        &self,
        resp: reqwest::Response,
        method: &str,
    ) -> Result<Value, anyhow::Error> {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if status.as_u16() != 200 {
            bail!(
                "Transmission RPC 失败 (HTTP {}): {}",
                status.as_u16(),
                truncate_str(&text, 200)
            );
        }
        let mut v: Value = serde_json::from_str(&text)
            .map_err(|e| anyhow!("解析 RPC 响应失败: {e}"))?;
        let result = v.get("result").and_then(|r| r.as_str()).unwrap_or("");
        if result != "success" {
            bail!("Transmission RPC 错误: {result}");
        }
        // 直接从响应 Value 中摘出 arguments 子树，避免对整包种子数据再做一次深拷贝。
        let args = v
            .get_mut("arguments")
            .map(std::mem::take)
            .unwrap_or(Value::Null);
        if method == "session-get" {
            if let Some(rv) = args.get("rpc-version").and_then(|x| x.as_i64()) {
                self.inner.rpc_version.store(rv, Ordering::Relaxed);
            }
        }
        Ok(args)
    }

    // ---- 内部 RPC 助手 ----

    async fn torrent_get(
        &self,
        fields: &[&str],
        ids: &[i64],
    ) -> Result<Vec<Value>, anyhow::Error> {
        let mut args = json!({ "fields": fields });
        if !ids.is_empty() {
            args["ids"] = Value::Array(ids.iter().map(|i| Value::from(*i)).collect());
        }
        let mut out = self
            .raw_call("torrent-get", Some(&args), Duration::from_secs(10))
            .await?;
        // 摘取数组元素而非逐条克隆 Value：映射阶段只做只读遍历，归属后即丢弃。
        Ok(out
            .get_mut("torrents")
            .and_then(|t| t.as_array_mut())
            .map(std::mem::take)
            .unwrap_or_default())
    }

    /// 读取块位图（pieces / pieceCount / pieceSize）。
    async fn get_torrent_pieces(
        &self,
        ids: &[i64],
    ) -> Result<HashMap<i64, Value>, anyhow::Error> {
        let args = json!({
            "fields": ["id", "pieces", "pieceCount", "pieceSize"],
            "ids": ids,
        });
        let out = self
            .raw_call("torrent-get", Some(&args), Duration::from_secs(10))
            .await?;
        let mut result = HashMap::new();
        if let Some(arr) = out.get("torrents").and_then(|t| t.as_array()) {
            for item in arr {
                let id = item.get("id").and_then(|x| x.as_i64()).unwrap_or(0);
                result.insert(id, item.clone());
            }
        }
        Ok(result)
    }

    /// 缓存会话中拿到的 rpc-version；无效值不覆盖缓存。
    fn cache_rpc_version(&self, v: i64) {
        if v <= 0 {
            return;
        }
        self.inner.rpc_version.store(v, Ordering::Relaxed);
    }

    /// 报告远端 rpc-version 是否 >= v。未获取过会话时惰性查询一次；
    /// 查询失败返回错误——通信故障不得被当成版本过旧。
    pub async fn rpc_version_at_least(&self, v: i64) -> Result<bool, anyhow::Error> {
        let known = self.inner.rpc_version.load(Ordering::Relaxed);
        if known <= 0 {
            let sess = self.get_session().await?;
            self.cache_rpc_version(sess.rpc_version);
            Ok(sess.rpc_version >= v)
        } else {
            Ok(known >= v)
        }
    }
}

// ---------------------------------------------------------------------------
// 列表缓存与并发合并
// ---------------------------------------------------------------------------

impl Client {
    async fn fetch_torrent_list(&self) -> Result<Vec<models::Torrent>> {
        let torrents = self.torrent_get(LIST_FIELDS, &[]).await?;
        Ok(torrents.iter().map(|t| mapper::map_torrent(t, false)).collect())
    }

    /// 执行一轮 flight 并将后续链式 next 交给调用方继续驱动。
    async fn drive_flight(&self, flight: &Arc<Flight>) -> Option<Arc<Flight>> {
        let fetch = timeout(LIST_FETCH_TIMEOUT, self.fetch_torrent_list()).await;
        let (list, err) = match fetch {
            Ok(Ok(l)) => (Some(l), None),
            Ok(Err(e)) => (None, Some(e.to_string())),
            Err(_) => (None, Some("获取种子列表超时".to_string())),
        };
        let list = list.map(Arc::new);

        let next: Option<Arc<Flight>>;
        {
            let mut st = self.inner.list_mu.lock();
            let err_ok = err.is_none();
            *flight.result.lock() = Some(FlightResult {
                list: list.clone().unwrap_or_default(),
                err,
            });
            if err_ok {
                if let Some(list) = list {
                    st.cache = Some(list);
                    st.cached_at = Some(Instant::now());
                }
            }
            next = flight.next.lock().clone();
            if let Some(cur) = st.flight.as_ref() {
                if Arc::ptr_eq(cur, flight) {
                    st.flight = next.clone();
                }
            }
        }
        flight.done.notify_waiters();
        next
    }

    async fn get_torrents_merged(&self, force: bool) -> Result<Arc<Vec<models::Torrent>>> {
        let flight: Arc<Flight>;
        let started: bool;
        {
            let mut st = self.inner.list_mu.lock();
            if !force
                && st.cache.is_some()
                && st.cached_at.map_or(false, |t| t.elapsed() < LIST_CACHE_TTL)
            {
                return Ok(st.cache.clone().unwrap_or_default());
            }
            match st.flight.clone() {
                Some(f) if !force || f.force => {
                    flight = f;
                    started = false;
                }
                Some(f) => {
                    let mut next = f.next.lock();
                    if next.is_none() {
                        *next = Some(Arc::new(Flight::new(true)));
                    }
                    flight = next.clone().expect("排队的 next flight 已就位");
                    started = false;
                }
                None => {
                    let f = Arc::new(Flight::new(force));
                    st.flight = Some(f.clone());
                    flight = f;
                    started = true;
                }
            }
        }

        // leader 在独立任务中执行，与调用者任务生命周期解耦（对照 Go detached goroutine）。
        if started {
            let this = self.clone();
            let flight = flight.clone();
            tokio::spawn(async move { Self::run_flight_chain_impl(this, flight).await });
        }

        // 等待共享结果。先查 `result` 再等通知：迟到到达的等待者读到已落定结果即可返回，
        // 等价 Go 已关闭 channel 对迟到接收者立即放行的广播语义。
        loop {
            {
                let guard = flight.result.lock();
                if let Some(r) = guard.as_ref() {
                    return match &r.err {
                        Some(e) => Err(anyhow!("{e}")),
                        None => Ok(r.list.clone()),
                    };
                }
            }
            flight.done.notified().await;
        }
    }

    /// 驱动一条 flight 链（独立任务入口，避免递归 async 导致 Future 非 Send/无限大小）。
    async fn run_flight_chain_impl(client: Client, mut flight: Arc<Flight>) {
        while let Some(next) = client.drive_flight(&flight).await {
            flight = next;
        }
    }

    /// 代为下载 http(s) 种子链接，返回 .torrent 内容。
    async fn fetch_http_torrent(&self, link: &str) -> Result<Vec<u8>> {
        use futures_util::StreamExt;
        let resp = self
            .inner
            .http
            .get(link.trim())
            .timeout(Duration::from_secs(30))
            .header("Accept", "application/x-bittorrent, */*")
            .header("User-Agent", "Mozilla/5.0 (compatible; SeedArk)")
            .send()
            .await
            .map_err(|e| anyhow!("请求种子链接失败: {e}"))?;
        if !resp.status().is_success() {
            bail!("种子链接返回 HTTP {}", resp.status().as_u16());
        }
        // 流式累计、超上限即中断（对照 Go `io.LimitReader(max+1)`），避免整包先入内存。
        let mut body: Vec<u8> = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| anyhow!("读取种子内容失败: {e}"))?;
            if body.len() + chunk.len() > MAX_FETCHED_TORRENT_SIZE {
                bail!(
                    "种子文件过大（上限 {}MB）",
                    MAX_FETCHED_TORRENT_SIZE >> 20
                );
            }
            body.extend_from_slice(&chunk);
        }
        if body.is_empty() {
            bail!("种子链接返回空内容");
        }
        // .torrent 是 bencode 字典，合法文件以 'd' 开头；HTML 错误页等直接拒绝。
        if !valid_torrent_body(&body) {
            bail!("种子链接返回的内容不是有效的 .torrent 文件");
        }
        Ok(body)
    }
}

/// 校验下载内容是否为合法 .torrent（bencode 字典，忽略 UTF-8 BOM 与首尾空白）。
fn valid_torrent_body(body: &[u8]) -> bool {
    let no_bom = body.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(body);
    let trimmed = no_bom.trim_ascii();
    !trimmed.is_empty() && trimmed[0] == b'd'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_fields_include_sequential_and_group() {
        // C2：列表一次 torrent-get 即携带顺序下载与带宽组字段，无需第二次 RPC。
        assert!(LIST_FIELDS.contains(&"sequential_download"));
        assert!(LIST_FIELDS.contains(&"group"));
    }

    #[test]
    fn torrent_body_validation() {
        // RPC-004：合法 .torrent 以 bencode 字典 'd' 开头；HTML / 空内容 / 磁力串拒绝。
        assert!(valid_torrent_body(b"d4:info3:abc"));
        assert!(valid_torrent_body(&[0xef, 0xbb, 0xbf, b'd', b'1']));
        assert!(valid_torrent_body(b"  d x "));
        assert!(!valid_torrent_body(b"<html>"));
        assert!(!valid_torrent_body(b""));
        assert!(!valid_torrent_body(b"magnet:?xt=urn:btih:abc"));
    }

    #[test]
    fn http_link_detection() {
        assert!(is_http_torrent_link("https://example.com/a.torrent"));
        assert!(is_http_torrent_link("http://example.com/a.torrent"));
        assert!(!is_http_torrent_link("magnet:?xt=urn:btih:abc"));
        assert!(!is_http_torrent_link("file:///etc/passwd"));
    }

    #[tokio::test]
    async fn list_flight_shares_error_to_concurrent_waiters() {
        // RPC-003：列表 flight leader 独立执行，错误非破坏性共享给所有等待者，
        // 不依赖 leader 任务存活。指向不可达地址，拉取必然失败；并发等待者都应读到错误。
        let client = Client::new("http://127.0.0.1:1/transmission/rpc", "", "").unwrap();
        let mut tasks = Vec::new();
        for _ in 0..3 {
            let c = client.clone();
            tasks.push(tokio::spawn(async move { c.get_torrents_merged(true).await }));
        }
        let mut errs = 0;
        for t in tasks {
            if t.await.unwrap().is_err() {
                errs += 1;
            }
        }
        assert_eq!(errs, 3);
    }
}

fn is_http_torrent_link(link: &str) -> bool {
    let u = reqwest::Url::parse(link.trim());
    match u {
        Ok(u) => matches!(u.scheme(), "http" | "https") && u.host_str().is_some(),
        Err(_) => false,
    }
}

fn is_fetch_url_failure(err: &anyhow::Error) -> bool {
    let msg = err.to_string().to_lowercase();
    msg.contains("couldn't fetch torrent") || msg.contains("couldn’t fetch torrent")
}

// ---------------------------------------------------------------------------
// Backend 实现
// ---------------------------------------------------------------------------

#[async_trait]
impl Backend for Client {
    fn kind(&self) -> Kind {
        crate::driver::KIND_TRANSMISSION.clone()
    }

    fn capabilities(&self) -> models::Capabilities {
        models::Capabilities {
            bandwidth_groups: true,
            blocklist: true,
            free_space: true,
            port_test: true,
            sequential_download: true,
            queue_move: true,
            rename_file: true,
            system_command: true,
            alt_speed_schedule: true,
            tracker_replace: true,
            piece_bitmap: true,
            incomplete_dir: true,
            script_hooks: true,
            global_seed_ratio: true,
            queue_stalled: true,
            peer_limit: true,
            per_torrent_limits: true,
            honors_session_limits: true,
            file_handling: true,
            utp_toggle: true,
            add_sequential: false,
            add_first_last_piece: false,
            add_skip_hash_check: false,
            add_content_layout: false,
            add_speed_limit: false,
            add_category: false,
            add_rename: false,
            add_auto_tmm: false,
            add_download_path: false,
            add_stop_condition: false,
            add_queue_top: false,
            add_forced: false,
            add_share_limits: false,
            add_verify_after_add: true,
        }
    }

    async fn settings_schema(&self) -> Vec<crate::driver::SettingsSection> {
        Vec::new()
    }

    async fn ping(&self) -> Result<String, anyhow::Error> {
        let out = self
            .raw_call("session-get", None, Duration::from_secs(5))
            .await?;
        let v = out.get("version").and_then(|x| x.as_str()).unwrap_or("");
        if v.is_empty() {
            bail!("会话无版本信息");
        }
        Ok(v.to_string())
    }

    async fn get_torrents(&self) -> Result<Arc<Vec<models::Torrent>>, anyhow::Error> {
        self.get_torrents_merged(false).await
    }

    async fn get_torrents_fresh(&self) -> Result<Arc<Vec<models::Torrent>>, anyhow::Error> {
        self.get_torrents_merged(true).await
    }

    async fn get_torrent_detail(&self, id: i64) -> Result<models::Torrent, anyhow::Error> {
        let mut fields: Vec<String> = LIST_FIELDS.iter().map(|s| s.to_string()).collect();
        fields.extend([
            "files".to_string(),
            "fileStats".to_string(),
            "trackers".to_string(),
            "peers".to_string(),
            "pieces".to_string(),
            "pieceCount".to_string(),
            "pieceSize".to_string(),
        ]);
        let args = json!({ "ids": [id], "fields": fields });
        let out = self
            .raw_call("torrent-get", Some(&args), Duration::from_secs(10))
            .await?;
        let arr = out
            .get("torrents")
            .and_then(|t| t.as_array())
            .cloned()
            .unwrap_or_default();
        let raw = arr
            .first()
            .ok_or_else(|| anyhow!("种子 {id} 不存在"))?;
        let mut t = mapper::map_torrent(raw, true);
        if let Some(m) = self.get_torrent_pieces(&[id]).await.ok().and_then(|m| m.get(&id).cloned()) {
            if let Some(pieces) = m.get("pieces").and_then(|x| x.as_str()) {
                t.pieces = Some(pieces.to_string());
            }
            if let Some(n) = m.get("pieceCount").and_then(|x| x.as_i64()) {
                t.piece_count = Some(n);
            }
            if let Some(n) = m.get("pieceSize").and_then(|x| x.as_i64()) {
                t.piece_size = Some(n);
            }
        }
        Ok(t)
    }

    async fn get_torrent_sites(
        &self,
    ) -> Result<HashMap<i64, Vec<String>>, anyhow::Error> {
        let torrents = self.torrent_get(&["id", "trackers"], &[]).await?;
        let mut result: HashMap<i64, Vec<String>> = HashMap::new();
        for t in torrents {
            let Some(id) = t.get("id").and_then(|x| x.as_i64()) else {
                continue;
            };
            let mut seen: HashSet<String> = HashSet::new();
            let mut sites: Vec<String> = Vec::new();
            if let Some(trs) = t.get("trackers").and_then(|x| x.as_array()) {
                for tr in trs {
                    let mut name = tr.get("sitename").and_then(|x| x.as_str()).unwrap_or("");
                    if name.is_empty() {
                        name = tr.get("announce").and_then(|x| x.as_str()).unwrap_or("");
                    }
                    if name.is_empty() || !seen.insert(name.to_string()) {
                        continue;
                    }
                    sites.push(name.to_string());
                }
            }
            if !sites.is_empty() {
                result.insert(id, sites);
            }
        }
        Ok(result)
    }

    async fn add_torrent_by_file(
        &self,
        data: Vec<u8>,
        download_dir: String,
        paused: bool,
        labels: Vec<String>,
        priority: Option<i64>,
        files_wanted: Vec<i64>,
        files_unwanted: Vec<i64>,
        _opts: Option<&AddTorrentOptions>,
    ) -> Result<i64, anyhow::Error> {
        let meta = base64::engine::general_purpose::STANDARD.encode(&data);
        let mut args = json!({ "metainfo": meta, "paused": paused });
        if !download_dir.is_empty() {
            args["download-dir"] = Value::String(download_dir);
        }
        if !labels.is_empty() {
            args["labels"] = Value::Array(labels.into_iter().map(Value::String).collect());
        }
        if let Some(p) = priority {
            args["bandwidthPriority"] = Value::from(p);
        }
        if !files_wanted.is_empty() {
            args["files-wanted"] = Value::Array(files_wanted.iter().map(|v| Value::from(*v)).collect());
        }
        if !files_unwanted.is_empty() {
            args["files-unwanted"] = Value::Array(files_unwanted.iter().map(|v| Value::from(*v)).collect());
        }
        let out = self
            .raw_call("torrent-add", Some(&args), Duration::from_secs(30))
            .await?;
        let added = out
            .get("torrent-added")
            .or_else(|| out.get("torrent-duplicate"))
            .ok_or_else(|| anyhow!("添加成功但未返回 ID"))?;
        let id = added
            .get("id")
            .and_then(|x| x.as_i64())
            .ok_or_else(|| anyhow!("添加成功但未返回 ID"))?;
        Ok(id)
    }

    async fn add_torrent_by_url(
        &self,
        link: String,
        download_dir: String,
        paused: bool,
        labels: Vec<String>,
        priority: Option<i64>,
        _opts: Option<&AddTorrentOptions>,
    ) -> Result<i64, anyhow::Error> {
        let mut args = json!({ "filename": link.clone(), "paused": paused });
        if !download_dir.is_empty() {
            args["download-dir"] = Value::String(download_dir.clone());
        }
        if !labels.is_empty() {
            args["labels"] = Value::Array(labels.iter().map(|l| Value::String(l.clone())).collect());
        }
        if let Some(p) = priority {
            args["bandwidthPriority"] = Value::from(p);
        }
        let result = self
            .raw_call("torrent-add", Some(&args), Duration::from_secs(30))
            .await;
        if let Err(e) = result {
            // Transmission 自己拉取种子链接失败（代理/DNS/TLS/对端屏蔽等）时，
            // 改由 SeedArk 代为下载 .torrent 内容，再以文件方式提交给下载器。
            if is_http_torrent_link(&link) && is_fetch_url_failure(&e) {
                let data = self.fetch_http_torrent(&link).await.map_err(|fe| {
                    anyhow!("{e}；由面板代为下载种子也失败: {fe}")
                })?;
                return self
                    .add_torrent_by_file(data, download_dir, paused, labels, priority, vec![], vec![], None)
                    .await;
            }
            return Err(e);
        }
        let out = result?;
        let added = out
            .get("torrent-added")
            .or_else(|| out.get("torrent-duplicate"))
            .ok_or_else(|| anyhow!("添加成功但未返回 ID"))?;
        let id = added
            .get("id")
            .and_then(|x| x.as_i64())
            .ok_or_else(|| anyhow!("添加成功但未返回 ID"))?;
        Ok(id)
    }

    async fn start_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        self.simple_id_call("torrent-start", &ids).await
    }

    async fn start_torrents_now(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        self.simple_id_call("torrent-start-now", &ids).await
    }

    async fn stop_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        self.simple_id_call("torrent-stop", &ids).await
    }

    async fn verify_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        self.simple_id_call("torrent-verify", &ids).await
    }

    async fn reannounce_torrents(&self, ids: Vec<i64>) -> Result<(), anyhow::Error> {
        self.simple_id_call("torrent-reannounce", &ids).await
    }

    async fn remove_torrents(
        &self,
        ids: Vec<i64>,
        delete_data: bool,
    ) -> Result<(), anyhow::Error> {
        let args = json!({ "ids": ids, "deleteLocalData": delete_data });
        self.raw_call("torrent-remove", Some(&args), Duration::from_secs(10))
            .await?;
        Ok(())
    }

    async fn set_torrent(
        &self,
        ids: Vec<i64>,
        patch: TorrentPatch,
    ) -> Result<(), anyhow::Error> {
        let mut args = json!({ "ids": ids });
        if !patch.labels.is_empty() {
            args["labels"] = Value::Array(patch.labels.into_iter().map(Value::String).collect());
        }
        if !patch.tracker_list.is_empty() {
            args["trackerList"] = Value::String(patch.tracker_list.join("\n"));
        }
        if let Some(v) = patch.bandwidth_priority {
            args["bandwidthPriority"] = Value::from(v);
        }
        if let Some(v) = patch.download_limited {
            args["downloadLimited"] = Value::Bool(v);
        }
        if let Some(v) = patch.download_limit {
            args["downloadLimit"] = Value::from(v);
        }
        if let Some(v) = patch.upload_limited {
            args["uploadLimited"] = Value::Bool(v);
        }
        if let Some(v) = patch.upload_limit {
            args["uploadLimit"] = Value::from(v);
        }
        if let Some(v) = patch.honors_session_limits {
            args["honorsSessionLimits"] = Value::Bool(v);
        }
        if let Some(v) = patch.peer_limit {
            args["peer-limit"] = Value::from(v);
        }
        if let Some(v) = patch.seed_ratio_limit {
            args["seedRatioLimit"] = Value::from(v);
        }
        if let Some(v) = patch.seed_ratio_mode {
            args["seedRatioMode"] = Value::from(v);
        }
        if let Some(v) = patch.queue_position {
            args["queuePosition"] = Value::from(v);
        }
        if !patch.files_wanted.is_empty() {
            args["files-wanted"] = Value::Array(patch.files_wanted.iter().map(|v| Value::from(*v)).collect());
        }
        if !patch.files_unwanted.is_empty() {
            args["files-unwanted"] = Value::Array(patch.files_unwanted.iter().map(|v| Value::from(*v)).collect());
        }
        if !patch.priority_high.is_empty() {
            args["priority-high"] = Value::Array(patch.priority_high.iter().map(|v| Value::from(*v)).collect());
        }
        if !patch.priority_low.is_empty() {
            args["priority-low"] = Value::Array(patch.priority_low.iter().map(|v| Value::from(*v)).collect());
        }
        if !patch.priority_normal.is_empty() {
            args["priority-normal"] = Value::Array(patch.priority_normal.iter().map(|v| Value::from(*v)).collect());
        }
        if let Some(v) = patch.seed_idle_mode {
            args["seedIdleMode"] = Value::from(v);
        }
        if let Some(v) = patch.seed_idle_limit_min {
            args["seedIdleLimit"] = Value::from(v);
        }
        self.raw_call("torrent-set", Some(&args), Duration::from_secs(10))
            .await?;
        Ok(())
    }

    async fn set_torrent_flags(
        &self,
        ids: Vec<i64>,
        flags: TorrentFlagPatch,
    ) -> Result<(), anyhow::Error> {
        if flags.empty() {
            return Ok(());
        }
        let mut raw: Map<String, Value> = Map::new();
        if let Some(seq) = flags.sequential_download {
            match self.rpc_version_at_least(18).await {
                Ok(true) => {
                    raw.insert("sequential_download".to_string(), Value::Bool(seq));
                }
                Ok(false) => tracing::warn!("Transmission：当前 RPC 版本不支持顺序下载，跳过该字段"),
                Err(e) => tracing::warn!("Transmission：无法确认顺序下载支持版本，跳过该字段: {e}"),
            }
        }
        if !flags.groups.is_empty() {
            // Transmission 每个种子只能归属一个带宽组；空列表表示移出当前组。
            let group = flags.groups.first().cloned().unwrap_or_default();
            raw.insert("group".to_string(), Value::String(group));
        }
        if raw.is_empty() {
            return Ok(());
        }
        let mut args = json!({ "ids": ids });
        for (k, v) in raw {
            args[k] = v;
        }
        self.raw_call("torrent-set", Some(&args), Duration::from_secs(10))
            .await?;
        Ok(())
    }

    async fn set_torrent_location(
        &self,
        id: i64,
        location: String,
        r#move: bool,
    ) -> Result<(), anyhow::Error> {
        let args = json!({ "ids": [id], "location": location, "move": r#move });
        self.raw_call("torrent-set-location", Some(&args), Duration::from_secs(10))
            .await?;
        Ok(())
    }

    async fn queue_move(
        &self,
        ids: Vec<i64>,
        direction: String,
    ) -> Result<(), anyhow::Error> {
        let method = match direction.as_str() {
            "top" => "queue-move-top",
            "up" => "queue-move-up",
            "down" => "queue-move-down",
            "bottom" => "queue-move-bottom",
            other => bail!("无效的队列方向: {other}"),
        };
        self.simple_id_call(method, &ids).await
    }

    async fn rename_file(
        &self,
        id: i64,
        path: String,
        name: String,
    ) -> Result<(), anyhow::Error> {
        let args = json!({ "ids": [id], "path": path, "name": name });
        self.raw_call("torrent-rename-path", Some(&args), Duration::from_secs(10))
            .await?;
        Ok(())
    }

    async fn replace_tracker(
        &self,
        from: String,
        to: String,
        append_mode: bool,
    ) -> Result<(i64, Vec<String>), anyhow::Error> {
        let torrents = self.torrent_get(&["id", "name", "trackers"], &[]).await?;
        let re = regex::Regex::new(&from);
        let mut affected: i64 = 0;
        let mut names: Vec<String> = Vec::new();
        for t in torrents {
            let Some(id) = t.get("id").and_then(|x| x.as_i64()) else {
                continue;
            };
            let trackers = t.get("trackers").and_then(|x| x.as_array());
            let Some(trackers) = trackers else { continue };
            let mut matched = false;
            let mut urls: Vec<String> = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();
            for tracker in trackers {
                let u = tracker.get("announce").and_then(|x| x.as_str()).unwrap_or("");
                if u.is_empty() {
                    continue;
                }
                let is_match = match re.as_ref() {
                    Ok(r) => r.is_match(u),
                    Err(_) => u.contains(&from),
                };
                if is_match {
                    matched = true;
                    if append_mode {
                        if u == to {
                            if seen.insert(u.to_string()) {
                                urls.push(u.to_string());
                            }
                            continue;
                        }
                        if seen.insert(u.to_string()) {
                            urls.push(u.to_string());
                        }
                        if seen.insert(to.to_string()) {
                            urls.push(to.to_string());
                        }
                        continue;
                    }
                    let u = to.clone();
                    if seen.insert(u.to_string()) {
                        urls.push(u.to_string());
                    }
                    continue;
                }
                if seen.insert(u.to_string()) {
                    urls.push(u.to_string());
                }
            }
            if matched && !urls.is_empty() {
                let args = json!({ "ids": [id], "trackerList": urls.join("\n") });
                self.raw_call("torrent-set", Some(&args), Duration::from_secs(30))
                    .await?;
                affected += 1;
                let name = t.get("name").and_then(|x| x.as_str()).unwrap_or("");
                names.push(name.to_string());
            }
        }
        Ok((affected, names))
    }

    async fn get_session(&self) -> Result<models::Session, anyhow::Error> {
        let out = self
            .raw_call("session-get", None, Duration::from_secs(10))
            .await?;
        let sess = mapper::map_session(&out);
        self.cache_rpc_version(sess.rpc_version);
        Ok(sess)
    }

    async fn set_session(&self, patch: SessionPatch) -> Result<(), anyhow::Error> {
        let mut args = Map::new();
        set_str(&mut args, "download-dir", patch.download_dir);
        set_i64(&mut args,"speed-limit-down", patch.speed_limit_down);
        set_bool(&mut args,"speed-limit-down-enabled", patch.speed_limit_down_on);
        set_i64(&mut args,"speed-limit-up", patch.speed_limit_up);
        set_bool(&mut args,"speed-limit-up-enabled", patch.speed_limit_up_on);
        set_i64(&mut args,"alt-speed-down", patch.alt_speed_down);
        set_i64(&mut args,"alt-speed-up", patch.alt_speed_up);
        set_bool(&mut args,"alt-speed-enabled", patch.alt_speed_enabled);
        set_bool(&mut args,"start-added-torrents", patch.start_added);
        set_i64(&mut args,"peer-limit-global", patch.peer_limit_global);
        set_i64(&mut args,"peer-limit-per-torrent", patch.peer_limit_per_torrent);
        set_bool(&mut args,"pex-enabled", patch.pex_enabled);
        set_bool(&mut args,"dht-enabled", patch.dht_enabled);
        set_bool(&mut args,"lpd-enabled", patch.lpd_enabled);
        set_bool(&mut args,"utp-enabled", patch.utp_enabled);
        set_f64(&mut args,"seedRatioLimit", patch.seed_ratio_limit);
        set_bool(&mut args,"seedRatioLimited", patch.seed_ratio_limited);
        set_bool(&mut args,"download-queue-enabled", patch.download_queue_enabled);
        set_i64(&mut args,"download-queue-size", patch.download_queue_size);
        set_bool(&mut args,"seed-queue-enabled", patch.seed_queue_enabled);
        set_i64(&mut args,"seed-queue-size", patch.seed_queue_size);
        set_bool(&mut args,"queue-stalled-enabled", patch.queue_stalled_enabled);
        set_i64(&mut args,"queue-stalled-minutes", patch.queue_stalled_minutes);
        set_bool(&mut args,"blocklist-enabled", patch.blocklist_enabled);
        set_str(&mut args,"blocklist-url", patch.blocklist_url);
        set_bool(&mut args,"port-forwarding-enabled", patch.port_forwarding_enabled);
        set_str(&mut args,"incomplete-dir", patch.incomplete_dir);
        set_bool(&mut args,"incomplete-dir-enabled", patch.incomplete_dir_enabled);
        set_i64(&mut args,"cache-size-mb", patch.cache_size_mb);
        set_bool(&mut args,"alt-speed-time-enabled", patch.alt_speed_time_enabled);
        set_i64(&mut args,"alt-speed-time-begin", patch.alt_speed_time_begin);
        set_i64(&mut args,"alt-speed-time-end", patch.alt_speed_time_end);
        set_i64(&mut args,"alt-speed-time-day", patch.alt_speed_time_day);
        set_bool(&mut args,"script-torrent-added-enabled", patch.script_torrent_added_enabled);
        set_str(&mut args,"script-torrent-added-filename", patch.script_torrent_added_filename);
        set_bool(&mut args,"script-torrent-done-enabled", patch.script_torrent_done_enabled);
        set_str(&mut args,"script-torrent-done-filename", patch.script_torrent_done_filename);
        set_bool(&mut args,"script-torrent-done-seeding-enabled", patch.script_torrent_done_seeding_enabled);
        set_str(&mut args,"script-torrent-done-seeding-filename", patch.script_torrent_done_seeding_filename);
        if !patch.default_trackers.is_empty() {
            args.insert(
                "default-trackers".to_string(),
                Value::Array(patch.default_trackers.into_iter().map(Value::String).collect()),
            );
        }
        set_bool(&mut args,"rename-partial-files", patch.rename_partial_files);
        set_bool(&mut args,"trash-original-torrent-files", patch.trash_original_torrent_files);
        set_bool(&mut args,"idle-seeding-limit-enabled", patch.idle_seeding_limit_enabled);
        set_i64(&mut args,"idle-seeding-limit", patch.idle_seeding_limit);
        set_i64(&mut args,"peer-port", patch.peer_port);
        set_bool(&mut args,"peer-port-random-on-start", patch.peer_port_random_on_start);
        if let Some(enc) = patch.encryption {
            args.insert("encryption".to_string(), Value::String(enc));
        }
        let args = Value::Object(args);
        self.raw_call("session-set", Some(&args), Duration::from_secs(10))
            .await?;
        Ok(())
    }

    async fn get_session_stats(&self) -> Result<models::SessionStats, anyhow::Error> {
        let out = self
            .raw_call("session-stats", None, Duration::from_secs(10))
            .await?;
        Ok(mapper::map_stats(&out))
    }

    async fn test_port(&self) -> Result<bool, anyhow::Error> {
        let out = self
            .raw_call("port-test", None, Duration::from_secs(10))
            .await?;
        Ok(out.get("port-is-open").and_then(|x| x.as_bool()).unwrap_or(false))
    }

    async fn update_blocklist(&self) -> Result<i64, anyhow::Error> {
        let out = self
            .raw_call("blocklist-update", None, Duration::from_secs(30))
            .await?;
        Ok(out.get("blocklist-size").and_then(|x| x.as_i64()).unwrap_or(0))
    }

    async fn get_free_space(&self, path: String) -> Result<(i64, i64), anyhow::Error> {
        let args = json!({ "path": path });
        let out = self
            .raw_call("free-space", Some(&args), Duration::from_secs(10))
            .await?;
        let free = out.get("size-bytes").and_then(|x| x.as_i64()).unwrap_or(0);
        let total = out
            .get("total_size")
            .or_else(|| out.get("total-size"))
            .and_then(|x| x.as_i64())
            .unwrap_or(0);
        // 与 mapper 同理：wire 直接返回字节，不做 bit/byte 换算。
        Ok((free, total))
    }

    async fn get_session_groups(
        &self,
    ) -> Result<Vec<models::BandwidthGroup>, anyhow::Error> {
        let args = json!({
            "fields": ["name", "speed-limit-down", "speed-limit-up",
                "speed-limit-down-enabled", "speed-limit-up-enabled", "honorsSessionLimits"]
        });
        let out = self.raw_call("group-get", Some(&args), Duration::from_secs(10)).await?;
        let mut groups = Vec::new();
        if let Some(arr) = out.get("group").and_then(|x| x.as_array()) {
            for g in arr {
                let name = g.get("name").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
                if name.is_empty() {
                    continue;
                }
                groups.push(models::BandwidthGroup {
                    name,
                    down_kb: g.get("speed-limit-down").and_then(|x| x.as_i64()).unwrap_or(0),
                    up_kb: g.get("speed-limit-up").and_then(|x| x.as_i64()).unwrap_or(0),
                    down_enabled: g.get("speed-limit-down-enabled").and_then(|x| x.as_bool()).unwrap_or(false),
                    up_enabled: g.get("speed-limit-up-enabled").and_then(|x| x.as_bool()).unwrap_or(false),
                    honors_session_limits: g.get("honorsSessionLimits").and_then(|x| x.as_bool()).unwrap_or(false),
                });
            }
        }
        groups.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(groups)
    }

    async fn set_session_group(
        &self,
        name: String,
        fields: Map<String, Value>,
    ) -> Result<(), anyhow::Error> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            bail!("带宽组名不能为空");
        }
        let allowed = [
            "speed-limit-down",
            "speed-limit-up",
            "speed-limit-down-enabled",
            "speed-limit-up-enabled",
            "honorsSessionLimits",
        ];
        let mut args = Map::new();
        args.insert("name".to_string(), Value::String(trimmed.to_string()));
        for (k, v) in fields {
            if allowed.contains(&k.as_str()) {
                args.insert(k, v);
            }
        }
        let args = Value::Object(args);
        self.raw_call("group-set", Some(&args), Duration::from_secs(10))
            .await?;
        Ok(())
    }

    async fn system_command(&self, action: String) -> Result<(), anyhow::Error> {
        match action.as_str() {
            // Transmission RPC 本身没有关机/重启能力，两者都只能停止会话（session-close）。
            "shutdown" | "reboot" => {
                self.raw_call("session-close", None, Duration::from_secs(10))
                    .await?;
                Ok(())
            }
            other => bail!("不支持的系统命令: {other}"),
        }
    }

    async fn raw_call(
        &self,
        method: &str,
        args: Map<String, Value>,
    ) -> Result<Map<String, Value>, anyhow::Error> {
        let value = Value::Object(args);
        let out = self
            .raw_call(method, Some(&value), Duration::from_secs(10))
            .await?;
        match out {
            Value::Object(m) => Ok(m),
            _ => Ok(Map::new()),
        }
    }
}

impl Client {
    async fn simple_id_call(&self, method: &str, ids: &[i64]) -> Result<(), anyhow::Error> {
        let args = json!({ "ids": ids });
        self.raw_call(method, Some(&args), Duration::from_secs(10))
            .await?;
        Ok(())
    }
}
