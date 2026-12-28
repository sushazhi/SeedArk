//! WebSocket 广播中心（迁移自 Go `internal/api/websocket.go`）。
//!
//! - 唯一拉取协程串行拉取种子快照，避免并发请求互相覆盖；
//! - 首轮推送 `{type:"full"}` 全量信封，之后逐种子字节级 diff，只广播变化部分；
//! - 无客户端时跳过拉取；首个客户端接入时唤醒补拉；
//! - 连接中断 / 恢复、下载完成、任务出错等事件经通知服务推送；
//! - 握手同源判定按宿主平台策略执行，票据鉴权见 [`crate::api::wsticket`]。
//!
//! 实现说明：握手与帧读写均为手写 RFC6455（不经 tungstenite）。写出时仅在栈上
//! 拼最多 10 字节帧头，随后直接 `write_all` 共享 [`Bytes`] 的切片，不在每连接
//! 缓冲里整帧复制；读循环手工解析掩码帧并做长度 / RSV / 控制帧校验。

use std::collections::HashMap;
use std::io::{self, IoSlice};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, Method, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use bytes::Bytes;
use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use parking_lot::{Mutex, RwLock};
use sha1::{Digest, Sha1};
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::mpsc::{self, Receiver, Sender};
use tokio::task::JoinHandle;

use crate::models;
use crate::notify::{self, Notification, CATEGORY_CONNECTION, CATEGORY_TORRENT};
use crate::platform;
use crate::rpc;

const WRITE_WAIT: Duration = Duration::from_secs(10);
const PONG_WAIT: Duration = Duration::from_secs(60);
const PING_PERIOD: Duration = Duration::from_secs(30);
const MAX_SEND_BUFFER: usize = 256;
/// 无在线页面时的后台轮询间隔。通知（下载完成、任务出错、下载器断连/恢复、Tracker
/// 故障）由后端轮询检测生成，不能因为没有页面打开就停止轮询；无人在线时适当降频，
/// 避免对下载器持续高频请求。
const BACKGROUND_POLL_INTERVAL: Duration = Duration::from_secs(15);
/// 无在线页面时，bump 触发的补拉最小间隔（短去抖）：合并连续写请求，避免把后台
/// 周期压成连续全量 RPC；周期 sleep 路径不受影响，通知检测仍受 [`BACKGROUND_POLL_INTERVAL`]
/// 上界约束。有在线页面时不启用，bump 保持立即唤醒。
const BUMP_DEBOUNCE_NO_CLIENT: Duration = Duration::from_millis(500);
/// 入站帧载荷上限，对齐 Go `SetReadLimit(4096)`（浏览器不向服务端发业务消息）。
const MAX_INBOUND_FRAME: usize = 4096;
/// RFC6455 握手 GUID。
const WS_GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

// 帧操作码（RFC6455 §5.2）。
const OP_CONT: u8 = 0x0;
const OP_TEXT: u8 = 0x1;
const OP_BINARY: u8 = 0x2;
const OP_CLOSE: u8 = 0x8;
const OP_PING: u8 = 0x9;
const OP_PONG: u8 = 0xA;

/// 握手后连接的 tokio IO 类型。
type WsIo = TokioIo<Upgraded>;
type WsRead = ReadHalf<WsIo>;
type WsWrite = WriteHalf<WsIo>;

/// 单个 WebSocket 客户端。
struct WsClient {
    id: usize,
    send: mpsc::Sender<Bytes>,
}

/// WebSocket 广播中心。
pub struct Hub {
    rpc: Arc<rpc::Manager>,
    plat: Arc<dyn platform::Platform>,
    pub(crate) notify: RwLock<Option<Arc<notify::Service>>>,
    /// 轮询间隔（纳秒），支持运行期热调整。
    poll_interval_ns: AtomicI64,
    /// 下载器连接是否处于失败状态（只在状态切换时通知）。
    conn_failing: AtomicBool,
    /// tracker 故障通知：按主机记录当前这场连续故障（见 `tracker_alerts` 模块）。
    pub(crate) tracker_alerts: Mutex<HashMap<String, crate::api::tracker_alerts::TrackerAlertEpisode>>,
    clients: RwLock<HashMap<usize, Arc<WsClient>>>,
    client_count: AtomicIsize,
    register_tx: Sender<Arc<WsClient>>,
    register_rx: RwLock<Option<Receiver<Arc<WsClient>>>>,
    unregister_tx: Sender<usize>,
    unregister_rx: RwLock<Option<Receiver<usize>>>,
    broadcast_tx: mpsc::Sender<Bytes>,
    broadcast_rx: RwLock<Option<mpsc::Receiver<Bytes>>>,
    /// 唤醒拉取协程的信号通道（容量 1，多次 Bump 合并为一次补拉，多余信号丢弃）。
    signal_tx: Sender<()>,
    signal_rx: RwLock<Option<Receiver<()>>>,
    /// 退出通知：优雅关闭时唤醒 run/poll 循环排空连接。
    cancel: Arc<tokio::sync::Notify>,
    /// 后台循环任务句柄，供退出时汇合。
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// 最近一轮种子快照（Arc 共享，新客户端接入时全量补发）。
    cur_torrents: RwLock<Option<Arc<Vec<models::Torrent>>>>,
    /// 上一轮每个种子的 JSON 字节（Arc 共享；未变则复用，不重新序列化）。
    prev_by_id: RwLock<HashMap<i64, Arc<[u8]>>>,
    /// 上一轮模型快照（Arc 共享，供事件检测比对，避免每轮深拷贝模型集合）。
    prev_models: RwLock<Option<Arc<Vec<models::Torrent>>>>,
    /// 上一轮 id → 快照下标索引，配合 [`prev_models`] 按 id 定位基准模型。
    prev_index: RwLock<HashMap<i64, usize>>,
    /// 当前快照对应的全量帧缓存：同一份快照 Arc 身份下复用同一份 [`Bytes`]，
    /// 避免每个新连接各自构建 / 持有整份全量信封；快照更换后由 `ptr_eq` 校验 miss。
    full_cache: RwLock<Option<(Arc<Vec<models::Torrent>>, Bytes)>>,
    /// 最近一轮拉取完成时刻，用于无客户端时对 bump 唤醒做短去抖。
    last_poll: Mutex<Option<Instant>>,
    next_id: AtomicUsize,
}

impl Hub {
    /// 创建 Hub（plat 提供 WebSocket 握手的同源判定策略）。
    pub fn new(
        manager: Arc<rpc::Manager>,
        interval: Duration,
        plat: Arc<dyn platform::Platform>,
    ) -> Arc<Self> {
        let (register_tx, register_rx) = mpsc::channel(16);
        let (unregister_tx, unregister_rx) = mpsc::channel(16);
        let (broadcast_tx, broadcast_rx) = mpsc::channel(16);
        let (signal_tx, signal_rx) = mpsc::channel(1);
        Arc::new(Self {
            rpc: manager,
            plat,
            notify: RwLock::new(None),
            poll_interval_ns: AtomicI64::new(interval.as_nanos() as i64),
            conn_failing: AtomicBool::new(false),
            tracker_alerts: Mutex::new(HashMap::new()),
            clients: RwLock::new(HashMap::new()),
            client_count: AtomicIsize::new(0),
            register_tx,
            register_rx: RwLock::new(Some(register_rx)),
            unregister_tx,
            unregister_rx: RwLock::new(Some(unregister_rx)),
            broadcast_tx,
            broadcast_rx: RwLock::new(Some(broadcast_rx)),
            signal_tx,
            signal_rx: RwLock::new(Some(signal_rx)),
            cancel: Arc::new(tokio::sync::Notify::new()),
            tasks: Mutex::new(Vec::new()),
            cur_torrents: RwLock::new(None),
            prev_by_id: RwLock::new(HashMap::new()),
            prev_models: RwLock::new(None),
            prev_index: RwLock::new(HashMap::new()),
            full_cache: RwLock::new(None),
            last_poll: Mutex::new(None),
            next_id: AtomicUsize::new(0),
        })
    }

    /// 注入通知服务（需在 [`Self::start`] 之前调用）。
    pub fn set_notifier(&self, n: Arc<notify::Service>) {
        *self.notify.write() = Some(n);
    }

    /// 通知新增时向所有已连接客户端广播轻量事件：
    /// 前端收到后立即刷新角标并弹出桌面通知，不依赖会被后台节流的定时轮询。
    /// 广播队列满时直接丢弃，前端仍有定时轮询兜底。
    pub fn broadcast_notify(&self, n: notify::Notification) {
        let data = match serde_json::to_vec(&serde_json::json!({
            "type": "notify",
            "data": n,
            "timestamp": chrono::Utc::now().timestamp_millis(),
        })) {
            Ok(d) => d,
            Err(_) => return,
        };
        let _ = self.broadcast_tx.try_send(Bytes::from(data));
    }

    /// 获取当前轮询间隔。
    pub fn get_poll_interval(&self) -> Duration {
        Duration::from_nanos(self.poll_interval_ns.load(Ordering::Relaxed) as u64)
    }

    /// 运行期调整轮询间隔（下限 500ms），并立即打断等待。
    pub fn set_poll_interval(&self, interval: Duration) {
        let interval = interval.max(Duration::from_millis(500));
        self.poll_interval_ns
            .store(interval.as_nanos() as i64, Ordering::Relaxed);
        self.signal();
    }

    /// 打断等待，尽快拉取一次（合并短时间内多次信号；通道满则视为已有待处理信号，丢弃本次）。
    pub fn signal(&self) {
        let _ = self.signal_tx.try_send(());
    }

    /// 数据变更后尽快唤醒轮询；下载器列表刷新完成后会同步更新 TTL 缓存。
    pub fn bump(&self) {
        self.signal();
    }

    /// 启动广播与唯一的拉取协程（串行拉取，避免并发请求互相覆盖）。
    pub fn start(self: Arc<Self>) {
        let run_task = tokio::spawn(self.clone().run());
        let poll_task = tokio::spawn(self.clone().poll_loop());
        self.tasks.lock().extend([run_task, poll_task]);
    }

    /// 优雅关闭：通知两个后台循环退出，排空并关闭存量 WS 连接，汇合任务句柄。
    /// 对照 Go `Start(ctx)` / `ctx.Done()` 排空 clients / `Wait()` 汇合。
    pub async fn shutdown(&self) {
        self.cancel.notify_waiters();
        // 排空客户端：丢弃发送方后，各写循环在 rx 关闭时发 Close 并退出。
        self.clients.write().clear();
        self.client_count.store(0, Ordering::Relaxed);
        let handles: Vec<JoinHandle<()>> = self.tasks.lock().drain(..).collect();
        let _ = tokio::time::timeout(Duration::from_secs(5), async {
            for h in handles {
                let _ = h.await;
            }
        })
        .await;
    }

    // ------------------------------------------------------------------
    // 广播循环
    // ------------------------------------------------------------------

    async fn run(self: Arc<Self>) {
        let mut register_rx = self.register_rx.write().take().unwrap();
        let mut unregister_rx = self.unregister_rx.write().take().unwrap();
        let mut broadcast_rx = self.broadcast_rx.write().take().unwrap();
        loop {
            tokio::select! {
                Some(client) = register_rx.recv() => {
                    let id = client.id;
                    self.clients.write().insert(id, client.clone());
                    // 首个客户端接入时刷新一次数据（无客户端期间未轮询，缓存可能过期）。
                    if self.client_count.fetch_add(1, Ordering::Relaxed) == 0 {
                        self.bump();
                    }
                    // 新连接立即推送当前全量快照（增量 diff 只对已持有全量的客户端有意义）。
                    let snapshot = self.cur_torrents.read().clone();
                    if let Some(cur) = snapshot {
                        let data = self.full_envelope_cached(&cur);
                        let _ = client.send.try_send(data);
                    }
                }
                Some(id) = unregister_rx.recv() => {
                    if self.clients.write().remove(&id).is_some() {
                        self.client_count.fetch_sub(1, Ordering::Relaxed);
                    }
                }
                Some(data) = broadcast_rx.recv() => {
                    let mut dead: Vec<usize> = Vec::new();
                    for client in self.clients.read().values() {
                        if client.send.try_send(data.clone()).is_err() {
                            // 发送缓冲区满，判定客户端过慢，断开；计数必须在这里一起减掉。
                            dead.push(client.id);
                        }
                    }
                    if !dead.is_empty() {
                        let mut clients = self.clients.write();
                        for id in dead {
                            clients.remove(&id);
                            self.client_count.fetch_sub(1, Ordering::Relaxed);
                        }
                    }
                }
                _ = self.cancel.notified() => {
                    // 服务退出：排空连接并退出广播循环。
                    self.clients.write().clear();
                    self.client_count.store(0, Ordering::Relaxed);
                    break;
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // 轮询循环
    // ------------------------------------------------------------------

    async fn poll_loop(self: Arc<Self>) {
        let mut signal_rx = self.signal_rx.write().take().unwrap();
        loop {
            // 始终由后端轮询：通知生成不依赖是否有页面在线，否则关闭界面后下载完成、
            // 任务出错、下载器断连与 Tracker 故障都不会产生通知；无客户端时仅降低频率。
            self.poll_locked().await;
            *self.last_poll.lock() = Some(Instant::now());
            // 等待一个轮询周期；期间被 Signal/Bump 唤醒则进入下一轮拉取：有在线页面时
            // 立即唤醒，无页面时先经短去抖合并连续写请求（周期 sleep 路径不受影响）。
            tokio::select! {
                _ = tokio::time::sleep(self.poll_delay()) => {}
                _ = signal_rx.recv() => {
                    match self.bump_debounce() {
                        Some(wait) => {
                            tokio::select! {
                                _ = tokio::time::sleep(wait) => {}
                                _ = self.cancel.notified() => break,
                            }
                        }
                        None => {}
                    }
                }
                _ = self.cancel.notified() => break,
            }
        }
    }

    /// 本轮到下一轮的等待时长：有在线页面时遵守 `poll_interval`，无页面时至少间隔
    /// [`BACKGROUND_POLL_INTERVAL`]，兼顾通知时效与下载器负载。
    fn poll_delay(&self) -> Duration {
        let mut d = self.get_poll_interval();
        if self.client_count.load(Ordering::Relaxed) == 0 && d < BACKGROUND_POLL_INTERVAL {
            d = BACKGROUND_POLL_INTERVAL;
        }
        d
    }

    /// 无客户端时 bump 唤醒的短去抖等待时长：距上一轮拉取不足 [`BUMP_DEBOUNCE_NO_CLIENT`]
    /// 则返回剩余窗口，期间新的 bump 继续合并进容量 1 的信号，下一轮再判定，不丢最后
    /// 一次唤醒；有客户端返回 `None`（立即唤醒，保持实时）。
    fn bump_debounce(&self) -> Option<Duration> {
        if self.client_count.load(Ordering::Relaxed) > 0 {
            return None;
        }
        match *self.last_poll.lock() {
            Some(last) => match last.elapsed() >= BUMP_DEBOUNCE_NO_CLIENT {
                true => None,
                false => Some(BUMP_DEBOUNCE_NO_CLIENT - last.elapsed()),
            },
            None => None,
        }
    }

    /// 为新接入客户端组装全量信封：优先复用 [`prev_by_id`] 中已有的最新字节；
    /// 任一种子缺缓存才回退到模型序列化。不再经 `Value` 双向转换。
    fn full_envelope_from_snapshot(&self, cur: &[models::Torrent]) -> Bytes {
        let cached: Vec<Option<Arc<[u8]>>> = {
            let prev = self.prev_by_id.read();
            cur.iter()
                .map(|t| prev.get(&t.id).cloned())
                .collect()
        };
        let bodies: Vec<Arc<[u8]>> = match cached.iter().all(|c| c.is_some()) {
            true => cached.into_iter().map(|c| c.expect("缓存命中")).collect(),
            false => cur.iter().map(serialize_torrent).collect(),
        };
        marshal_full_envelope_bytes(&bodies, chrono::Utc::now().timestamp_millis())
    }

    /// 全量帧缓存：同一份快照 Arc 身份（[`Arc::ptr_eq`]）下复用同一份 [`Bytes`]；
    /// 快照更换后身份必然不同，旧缓存条目在轮询时清空，绝不跨快照复用。
    fn full_envelope_cached(&self, cur: &Arc<Vec<models::Torrent>>) -> Bytes {
        {
            let cache = self.full_cache.read();
            if let Some((snap, bytes)) = cache.as_ref() {
                if Arc::ptr_eq(snap, cur) {
                    return bytes.clone();
                }
            }
        }
        let data = self.full_envelope_from_snapshot(cur.as_slice());
        *self.full_cache.write() = Some((cur.clone(), data.clone()));
        data
    }

    /// 实际拉取逻辑（仅由 pollLoop 单协程调用）。
    /// 与上一轮逐种子比较字节级差异，只广播变化部分。
    async fn poll_locked(self: &Arc<Self>) {
        let torrents = match self.rpc.get_torrents_fresh().await {
            Ok(t) => t,
            Err(e) => {
                tracing::error!("轮询种子失败: {e}");
                self.note_connection_failure(&e);
                return;
            }
        };
        self.note_connection_recovered();

        let prev_by_id = self.prev_by_id.read().clone();
        let prev_models = self.prev_models.read().clone();
        let prev_index = self.prev_index.read().clone();
        let prev_snapshot = prev_models.as_deref();

        // 本轮模型快照已是 Arc：cur_torrents 与 prev_models 共享同一份，
        // 避免每轮对全量模型做两次深拷贝。
        let snap: Arc<Vec<models::Torrent>> = torrents;

        // 逐种子：先按模型 PartialEq 与上一轮快照比较；未变直接复用基准字节，
        // 变更/新增才序列化一次。
        let mut bodies: Vec<Arc<[u8]>> = Vec::with_capacity(snap.len());
        let mut by_id: HashMap<i64, Arc<[u8]>> = HashMap::with_capacity(snap.len());
        let mut added: Vec<Arc<[u8]>> = Vec::new();
        let mut updated: Vec<Arc<[u8]>> = Vec::new();

        for t in snap.iter() {
            let old_model = prev_index
                .get(&t.id)
                .and_then(|&i| prev_snapshot.and_then(|v| v.get(i)));
            let old_bytes = prev_by_id.get(&t.id).cloned();
            let body = resolve_body(old_model, old_bytes, t);
            let changed = match old_model {
                Some(old) => old != t,
                None => true,
            };
            by_id.insert(t.id, body.clone());
            bodies.push(body.clone());
            match old_model {
                None => added.push(body),
                Some(_) if changed => updated.push(body),
                _ => {}
            }
        }

        let mut removed: Vec<i64> = Vec::new();
        for id in prev_by_id.keys() {
            if !by_id.contains_key(id) {
                removed.push(*id);
            }
        }

        // 事件检测（基于上一轮 Arc 快照 + id 索引，不 clone 模型集合）。
        self.detect_torrent_events(prev_snapshot.as_deref().map(|v| v.as_slice()), &prev_index, snap.as_slice());
        self.detect_tracker_alerts(snap.as_slice(), chrono::Utc::now().timestamp());

        let timestamp = chrono::Utc::now().timestamp_millis();
        let data: Bytes;
        // 首轮判定对齐 Go `prev == nil`（以「是否存在上一轮快照」为准，而非字节表是否为空）：
        // 首轮拉到空列表后，下一轮非空应走 diff（added），不能误判为再次全量。
        if prev_models.is_none() {
            // 首轮：全量信封，直接按字节拼接。
            data = marshal_full_envelope_bytes(&bodies, timestamp);
        } else if added.is_empty() && updated.is_empty() && removed.is_empty() {
            // 完全无变化：仅推进基准（内容等价），跳过广播。
            let next_index = index_of(snap.as_slice());
            *self.cur_torrents.write() = Some(snap.clone());
            *self.prev_by_id.write() = by_id;
            *self.prev_models.write() = Some(snap.clone());
            *self.prev_index.write() = next_index;
            // 快照已换新 Arc：失效旧 full 帧缓存。
            *self.full_cache.write() = None;
            return;
        } else {
            data = marshal_diff_envelope(&added, &updated, &removed, timestamp);
        }

        let next_index = index_of(snap.as_slice());
        *self.cur_torrents.write() = Some(snap.clone());
        *self.prev_by_id.write() = by_id;
        *self.prev_models.write() = Some(snap.clone());
        *self.prev_index.write() = next_index;
        // 快照已换新 Arc：失效旧 full 帧缓存。
        *self.full_cache.write() = None;
        let _ = self.broadcast_tx.send(data).await;
    }

    // ------------------------------------------------------------------
    // 事件与连接状态通知
    // ------------------------------------------------------------------

    /// 下载器连接异常：只在正常→失败的状态切换时发一次通知，避免每轮刷屏。
    fn note_connection_failure(&self, err: &anyhow::Error) {
        let Some(notify) = self.notify.read().clone() else { return };
        if self.conn_failing.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut n = Notification::new();
        n.level = notify::LEVEL_ERROR.to_string();
        n.category = CATEGORY_CONNECTION.to_string();
        n.event = Some("connection.lost".into());
        n.title = "下载器连接中断".into();
        n.message = format!("无法从下载器获取种子列表：{err}");
        n.params = Some(HashMap::from([("error".into(), err.to_string())]));
        notify.add(n);
    }

    /// 下载器连接恢复：只在失败→正常的切换时通知。
    fn note_connection_recovered(&self) {
        let Some(notify) = self.notify.read().clone() else { return };
        if !self.conn_failing.swap(false, Ordering::SeqCst) {
            return;
        }
        let mut n = Notification::new();
        n.level = notify::LEVEL_SUCCESS.to_string();
        n.category = CATEGORY_CONNECTION.to_string();
        n.event = Some("connection.restored".into());
        n.title = "下载器连接已恢复".into();
        n.message = "已重新连接到下载器，种子列表恢复更新。".into();
        notify.add(n);
    }

    /// 对比相邻两轮快照，为「下载完成」与「任务新出现错误」生成通知。
    /// 首轮（prev 快照为空）不通知，避免启动时把历史错误一次性刷出来。
    /// tracker 级错误（连接失败/警告）是站点级问题，由 `tracker_alerts` 按主机聚合
    /// 通知，这里只保留本地硬错误，避免一个站挂掉时按种子数量刷屏。
    fn detect_torrent_events(
        &self,
        prev: Option<&[models::Torrent]>,
        prev_index: &HashMap<i64, usize>,
        current: &[models::Torrent],
    ) {
        let Some(notify) = self.notify.read().clone() else { return };
        let Some(prev) = prev else { return };
        for t in current {
            let Some(&i) = prev_index.get(&t.id) else { continue };
            let Some(old) = prev.get(i) else { continue };
            if old.percent_done < 1.0 && t.percent_done >= 1.0 {
                let mut n = Notification::new();
                n.level = notify::LEVEL_SUCCESS.to_string();
                n.category = CATEGORY_TORRENT.to_string();
                n.event = Some("torrent.completed".into());
                n.title = "下载完成".into();
                n.message = format!("「{}」已下载完成", t.name);
                n.params = Some(HashMap::from([("name".into(), t.name.clone())]));
                notify.add(n);
            }
            if models::tracker::active_error(t)
                && !models::tracker::is_tracker_level_error(t.error)
                && old.error != t.error
            {
                let msg = if t.error_string.is_empty() {
                    format!("错误码 {}", t.error)
                } else {
                    t.error_string.clone()
                };
                let mut n = Notification::new();
                n.level = notify::LEVEL_WARNING.to_string();
                n.category = CATEGORY_TORRENT.to_string();
                n.event = Some("torrent.error".into());
                n.title = "任务出错".into();
                n.message = format!("「{}」出现错误：{msg}", t.name);
                n.params = Some(HashMap::from([
                    ("name".into(), t.name.clone()),
                    ("error".into(), msg.clone()),
                ]));
                n.dedupe_key = format!("torrent-error:{}:{msg}", t.hash_string);
                n.dedupe_window = 3600;
                notify.add(n);
            }
        }
    }

    // ------------------------------------------------------------------
    // 连接接入
    // ------------------------------------------------------------------

    /// WebSocket 握手入口：同源判定后手工完成 RFC6455 升级。
    pub async fn handle_ws(self: Arc<Self>, mut req: Request<Body>) -> Response {
        let pol = self.plat.security_policy();
        let headers = req.headers();
        // WebSocket 不受 CORS 约束，浏览器同源策略拦不住跨站订阅，任意网页都能静默收到
        // 全量种子数据。Sec-Fetch-Site 由浏览器强制写入、页面脚本无法伪造，先拒掉跨站握手。
        if headers
            .get("Sec-Fetch-Site")
            .and_then(|v| v.to_str().ok())
            == Some("cross-site")
        {
            return crate::api::util::err(
                StatusCode::FORBIDDEN,
                "跨站 WebSocket 连接已被拒绝",
            );
        }
        // 网关模式（AllowEmbedding）：宿主统一认证 + 服务仅本机可达，信任网关转发，
        // 跳过 Origin 同源判定；直连部署保持严格同源校验。
        if !pol.allow_embedding {
            if let Some(origin) = headers.get("Origin").and_then(|v| v.to_str().ok()) {
                if !origin.is_empty() && !pol.is_same_site_origin(headers, origin) {
                    return crate::api::util::err(
                        StatusCode::FORBIDDEN,
                        "Origin 不被信任",
                    );
                }
            }
        }

        // 方法约束：路由挂在 GET 上，这里再兜底一次非 GET 请求。
        if req.method() != Method::GET {
            return crate::api::util::err(
                StatusCode::METHOD_NOT_ALLOWED,
                "仅允许 GET 升级 WebSocket",
            );
        }

        // 手工校验 RFC6455 握手头；任一缺失 / 非法即按 400 拒绝。
        let key = match headers.get("Sec-WebSocket-Key").and_then(|v| v.to_str().ok()) {
            Some(k) if !k.is_empty() => k,
            _ => return bad_upgrade("缺少 Sec-WebSocket-Key"),
        };
        let upgrade = headers
            .get(header::UPGRADE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !upgrade.eq_ignore_ascii_case("websocket") {
            return bad_upgrade("Upgrade 必须为 websocket");
        }
        let connection = headers
            .get(header::CONNECTION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !connection
            .split(',')
            .any(|t| t.trim().eq_ignore_ascii_case("upgrade"))
        {
            return bad_upgrade("Connection 必须包含 upgrade");
        }
        let version = headers
            .get("Sec-WebSocket-Version")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if version != "13" {
            return bad_upgrade("Sec-WebSocket-Version 必须为 13");
        }

        let mut hasher = Sha1::new();
        hasher.update(key.as_bytes());
        hasher.update(WS_GUID);
        let accept = BASE64.encode(hasher.finalize());

        let on_upgrade = hyper::upgrade::on(&mut req);
        let resp = Response::builder()
            .status(StatusCode::SWITCHING_PROTOCOLS)
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header("Sec-WebSocket-Accept", accept)
            .body(Body::empty())
            .unwrap_or_else(|_| Response::new(Body::empty()));

        tokio::spawn(async move {
            match on_upgrade.await {
                Ok(upgraded) => self.on_client(upgraded).await,
                Err(e) => tracing::debug!(error = %e, "WebSocket 升级失败"),
            }
        });
        resp
    }

    async fn on_client(self: Arc<Self>, upgraded: Upgraded) {
        let io = TokioIo::new(upgraded);
        let (read, write) = tokio::io::split(io);
        let (send_tx, send_rx) = mpsc::channel(MAX_SEND_BUFFER);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let client = Arc::new(WsClient { id, send: send_tx });

        let _ = self.register_tx.send(client).await;
        // 读写任务共享写半边：互斥锁只包住单帧写出，保证控制帧（Pong/Close）不会与数据帧交错。
        let write = Arc::new(tokio::sync::Mutex::new(write));
        let write_task = tokio::spawn(write_loop(send_rx, write.clone()));

        read_loop(id, read, write).await;

        let _ = self.unregister_tx.send(id).await;
        write_task.abort();
    }
}

/// 构造握手失败响应（400 + 统一 JSON 错误信封）。
fn bad_upgrade(msg: &str) -> Response {
    crate::api::util::err(StatusCode::BAD_REQUEST, msg)
}

/// 写协程：推送队列消息，周期发送 Ping 保活。
async fn write_loop(
    mut rx: mpsc::Receiver<Bytes>,
    write: Arc<tokio::sync::Mutex<WsWrite>>,
) {
    let mut ticker = tokio::time::interval(PING_PERIOD);
    loop {
        tokio::select! {
            maybe = rx.recv() => {
                match maybe {
                    Some(msg) => {
                        // 写超时：停滞客户端不得阻塞写循环，对齐 Go SetWriteDeadline(writeWait)。
                        let mut w = write.lock().await;
                        let ok = tokio::time::timeout(WRITE_WAIT, write_text(&mut *w, &msg))
                            .await
                            .map(|r| r.is_ok())
                            .unwrap_or(false);
                        drop(w);
                        if !ok {
                            break;
                        }
                    }
                    None => {
                        let mut w = write.lock().await;
                        let _ = tokio::time::timeout(WRITE_WAIT, write_close(&mut *w, 1000)).await;
                        break;
                    }
                }
            }
            _ = ticker.tick() => {
                let mut w = write.lock().await;
                let ok = tokio::time::timeout(WRITE_WAIT, write_ping(&mut *w, &[]))
                    .await
                    .map(|r| r.is_ok())
                    .unwrap_or(false);
                drop(w);
                if !ok {
                    break;
                }
            }
        }
    }
}

/// 读协程：解析入站帧，回 Pong / Close；业务帧仅消费并受长度上限约束。
async fn read_loop(
    id: usize,
    mut read: WsRead,
    write: Arc<tokio::sync::Mutex<WsWrite>>,
) {
    loop {
        let frame = match tokio::time::timeout(PONG_WAIT, read_frame(&mut read)).await {
            Ok(Ok(f)) => f,
            Ok(Err(e)) => {
                tracing::debug!(client = id, error = %e, "WebSocket 协议错误，断开");
                break;
            }
            Err(_) => {
                tracing::debug!(client = id, "读超时（Pong 未复位死线），断开僵死连接");
                break;
            }
        };
        if frame.payload.len() > MAX_INBOUND_FRAME {
            tracing::debug!(client = id, size = frame.payload.len(), "入站帧超过上限，断开");
            break;
        }
        match frame.opcode {
            OP_CLOSE => {
                let mut w = write.lock().await;
                let _ = tokio::time::timeout(WRITE_WAIT, write_close(&mut *w, 1000)).await;
                break;
            }
            OP_PING => {
                let mut w = write.lock().await;
                let _ = tokio::time::timeout(
                    WRITE_WAIT,
                    write_pong(&mut *w, &frame.payload),
                )
                .await;
            }
            OP_PONG => {
                // 活动帧已复位本轮死线，继续等待下一帧。
            }
            OP_TEXT | OP_BINARY | OP_CONT => {}
            _ => {}
        }
    }
}

/// 出站帧头：FIN + 操作码 + 7/16/64 位长度编码（栈上最多 10 字节）。
fn frame_header(opcode: u8, len: usize) -> ([u8; 10], usize) {
    let mut hdr = [0u8; 10];
    hdr[0] = 0x80 | opcode;
    let n = match len {
        l if l <= 125 => {
            hdr[1] = l as u8;
            2
        }
        l if l <= 0xFFFF => {
            hdr[1] = 126;
            hdr[2..4].copy_from_slice(&(l as u16).to_be_bytes());
            4
        }
        l => {
            hdr[1] = 127;
            hdr[2..10].copy_from_slice(&(l as u64).to_be_bytes());
            10
        }
    };
    (hdr, n)
}

/// 用一次 vectored write 写出帧头 + 载荷（小帧避免 Nagle/延迟 ACK，大帧不复制）。
async fn write_parts<W: AsyncWriteExt + Unpin>(
    w: &mut W,
    hdr: &[u8],
    payload: &[u8],
) -> io::Result<()> {
    let mut rest_hdr = hdr;
    let mut rest_payload = payload;
    while !rest_hdr.is_empty() || !rest_payload.is_empty() {
        let bufs = [IoSlice::new(rest_hdr), IoSlice::new(rest_payload)];
        let n = w.write_vectored(&bufs).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "failed to write whole WebSocket frame",
            ));
        }
        if n < rest_hdr.len() {
            rest_hdr = &rest_hdr[n..];
        } else {
            let payload_n = (n - rest_hdr.len()).min(rest_payload.len());
            rest_hdr = &[];
            rest_payload = &rest_payload[payload_n..];
        }
    }
    Ok(())
}

/// 写文本帧：帧头之后直接写共享 [`Bytes`] 切片，不整帧复制进连接缓冲。
async fn write_text<W: AsyncWriteExt + Unpin>(w: &mut W, payload: &Bytes) -> io::Result<()> {
    let (hdr, n) = frame_header(OP_TEXT, payload.len());
    write_parts(w, &hdr[..n], payload.as_ref()).await
}

/// 写 Ping 帧。
async fn write_ping<W: AsyncWriteExt + Unpin>(w: &mut W, payload: &[u8]) -> io::Result<()> {
    let (hdr, n) = frame_header(OP_PING, payload.len());
    write_parts(w, &hdr[..n], payload).await
}

/// 写 Pong 帧（回 Ping 载荷）。
async fn write_pong<W: AsyncWriteExt + Unpin>(w: &mut W, payload: &[u8]) -> io::Result<()> {
    let (hdr, n) = frame_header(OP_PONG, payload.len());
    write_parts(w, &hdr[..n], payload).await
}

/// 写 Close 帧（状态码 1000 正常关闭）。
async fn write_close<W: AsyncWriteExt + Unpin>(w: &mut W, code: u16) -> io::Result<()> {
    let payload = code.to_be_bytes();
    let (hdr, n) = frame_header(OP_CLOSE, payload.len());
    write_parts(w, &hdr[..n], &payload).await
}

/// 入站帧。
struct Frame {
    opcode: u8,
    payload: Vec<u8>,
}

/// 解析一个客户端帧：校验 RSV / 掩码 / 长度 / 控制帧上限，payload 原地解掩码。
async fn read_frame<R: AsyncReadExt + Unpin>(read: &mut R) -> io::Result<Frame> {
    let mut b01 = [0u8; 2];
    read.read_exact(&mut b01).await?;
    let b0 = b01[0];
    let b1 = b01[1];

    if b0 & 0x70 != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "RSV 位非零"));
    }
    let opcode = b0 & 0x0F;
    if b1 & 0x80 == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "客户端帧未掩码"));
    }

    let len: usize = match b1 & 0x7F {
        126 => {
            let mut buf = [0u8; 2];
            read.read_exact(&mut buf).await?;
            u16::from_be_bytes(buf) as usize
        }
        127 => {
            let mut buf = [0u8; 8];
            read.read_exact(&mut buf).await?;
            let v = u64::from_be_bytes(buf);
            v.try_into()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "帧长度溢出"))?
        }
        l => l as usize,
    };

    if matches!(opcode, OP_CLOSE | OP_PING | OP_PONG) && len > 125 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "控制帧载荷超过 125 字节",
        ));
    }
    if len > MAX_INBOUND_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "入站帧载荷超过上限",
        ));
    }

    let mut mask = [0u8; 4];
    read.read_exact(&mut mask).await?;
    let mut payload = vec![0u8; len];
    read.read_exact(&mut payload).await?;
    for (i, b) in payload.iter_mut().enumerate() {
        *b ^= mask[i & 3];
    }
    Ok(Frame { opcode, payload })
}

/// 构建 id → 快照下标的索引。
fn index_of(list: &[models::Torrent]) -> HashMap<i64, usize> {
    list.iter().enumerate().map(|(i, t)| (t.id, i)).collect()
}

fn serialize_torrent(cur: &models::Torrent) -> Arc<[u8]> {
    Arc::from(serde_json::to_vec(cur).unwrap_or_default().into_boxed_slice())
}

/// 逐种子解析本轮字节：模型与基准一致则复用缓存 `Arc<[u8]>`（零重新序列化）；
/// 新增或变更才序列化当前模型一次。基准模型在但缓存字节缺失（异常不一致）时
/// 回退到重新序列化，不 panic。
fn resolve_body(
    old: Option<&models::Torrent>,
    cached: Option<Arc<[u8]>>,
    cur: &models::Torrent,
) -> Arc<[u8]> {
    match old {
        Some(old) if old == cur => cached.unwrap_or_else(|| serialize_torrent(cur)),
        _ => serialize_torrent(cur),
    }
}

/// 全量信封：`{"type":"full","data":[<种子字节>...],"timestamp":ms}`。
/// 直接按 JSON 字节拼接，字段名/顺序与 Go 及原实现一致，不再经 `Value` 双向转换。
fn marshal_full_envelope_bytes(bodies: &[Arc<[u8]>], timestamp: i64) -> Bytes {
    let mut out = Vec::new();
    out.extend_from_slice(b"{\"type\":\"full\",\"data\":[");
    for (i, b) in bodies.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        out.extend_from_slice(&**b);
    }
    out.extend_from_slice(b"],\"timestamp\":");
    out.extend_from_slice(timestamp.to_string().as_bytes());
    out.push(b'}');
    Bytes::from(out)
}

/// 增量信封：`{"type":"diff","added":[...],"updated":[...],"removed":[...],"timestamp":ms}`。
fn marshal_diff_envelope(
    added: &[Arc<[u8]>],
    updated: &[Arc<[u8]>],
    removed: &[i64],
    timestamp: i64,
) -> Bytes {
    fn join_bodies(out: &mut Vec<u8>, bodies: &[Arc<[u8]>]) {
        out.push(b'[');
        for (i, b) in bodies.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            out.extend_from_slice(&**b);
        }
        out.push(b']');
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"{\"type\":\"diff\",\"added\":");
    join_bodies(&mut out, added);
    out.extend_from_slice(b",\"updated\":");
    join_bodies(&mut out, updated);
    out.extend_from_slice(b",\"removed\":[");
    for (i, id) in removed.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        out.extend_from_slice(id.to_string().as_bytes());
    }
    out.extend_from_slice(b"],\"timestamp\":");
    out.extend_from_slice(timestamp.to_string().as_bytes());
    out.push(b'}');
    Bytes::from(out)
}

/// WS 入口：从 `Handler` 状态取出广播中心后握手。
pub async fn ws_entry(
    State(h): State<Arc<crate::api::Handler>>,
    req: Request<Body>,
) -> Response {
    h.hub.clone().handle_ws(req).await
}

/// 占位路由（Hub 不挂 HTTP 子路由，WS 入口由 `Handler::ws_router` 装配）。
pub fn routes() -> Router<Arc<crate::api::Handler>> {
    Router::new()
}

/// 入站帧大小守卫（对齐 Go `SetReadLimit(4096)`）：超上限的帧在读取循环中断开。
#[cfg(test)]
fn inbound_frame_ok(size: usize) -> bool {
    size <= MAX_INBOUND_FRAME
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform;
    use crate::rpc::{self, Credentials};
    use crate::driver::Kind;
    use std::sync::Arc;

    fn test_hub() -> Arc<Hub> {
        hub_with_interval(Duration::from_secs(30))
    }

    fn hub_with_interval(interval: Duration) -> Arc<Hub> {
        let cred = Credentials {
            kind: Kind::normalize("transmission"),
            url: "http://127.0.0.1:1/transmission/rpc".to_string(),
            user: String::new(),
            pass: String::new(),
        };
        let manager = Arc::new(rpc::new_manager(cred).expect("构造测试 Manager"));
        let plat: Arc<dyn platform::Platform> = Arc::from(platform::new_generic(platform::Config {
            gateway_prefix: String::new(),
            file_allowed_prefixes: Vec::new(),
            data_dir: String::new(),
        }));
        Hub::new(manager, interval, plat)
    }

    #[test]
    fn inbound_frame_size_guard() {
        // WS-001：入站帧上限 4096，超限拒绝。
        assert!(inbound_frame_ok(0));
        assert!(inbound_frame_ok(MAX_INBOUND_FRAME));
        assert!(!inbound_frame_ok(MAX_INBOUND_FRAME + 1));
    }

    #[tokio::test]
    async fn signal_channel_merges_bumps() {
        // WS-004：信号通道容量 1，多次 Bump 合并为一次；多余信号丢弃，只收到一条。
        let hub = test_hub();
        hub.signal();
        hub.signal();
        hub.signal();

        let mut rx = hub.signal_rx.write().take().expect("信号接收器存在");
        assert!(rx.try_recv().is_ok(), "应有一条合并后的信号");
        assert!(rx.try_recv().is_err(), "多余信号已被丢弃");
    }

    #[test]
    fn poll_delay_background_floor_without_clients() {
        // 无客户端：后台轮询不低于 BACKGROUND_POLL_INTERVAL（15s 通知检测上界）；
        // 有客户端：保持配置间隔，不被后台下限拉长。
        let hub = hub_with_interval(Duration::from_secs(2));
        assert_eq!(hub.poll_delay(), BACKGROUND_POLL_INTERVAL);
        hub.client_count.store(1, Ordering::Relaxed);
        assert_eq!(hub.poll_delay(), Duration::from_secs(2));
    }

    #[test]
    fn bump_debounce_skipped_when_clients_present() {
        // 有在线页面：bump 立即唤醒，不去抖（无论距上轮拉取多久）。
        let hub = test_hub();
        hub.client_count.store(1, Ordering::Relaxed);
        *hub.last_poll.lock() = Some(Instant::now());
        assert!(hub.bump_debounce().is_none());
    }

    #[test]
    fn bump_debounce_coalesces_without_clients() {
        // 无客户端：刚拉过则补睡到去抖窗口；超过窗口立即唤醒；无历史时刻也立即唤醒。
        let hub = test_hub();
        *hub.last_poll.lock() = Some(Instant::now());
        let wait = hub.bump_debounce().expect("近期拉过应走去抖");
        assert!(wait > Duration::ZERO && wait <= BUMP_DEBOUNCE_NO_CLIENT);

        *hub.last_poll.lock() =
            Some(Instant::now() - BUMP_DEBOUNCE_NO_CLIENT - Duration::from_millis(100));
        assert!(hub.bump_debounce().is_none());

        *hub.last_poll.lock() = None;
        assert!(hub.bump_debounce().is_none());
    }

    #[tokio::test]
    async fn shutdown_cancels_loops_and_joins() {
        // WS-003：退出时取消轮询/广播循环、排空存量连接并汇合任务句柄。
        let hub = test_hub();
        hub.clone().start();
        // 等待后台循环注册句柄。
        tokio::time::timeout(Duration::from_millis(200), async {
            while hub.tasks.lock().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("后台任务已启动");

        hub.shutdown().await;

        assert!(hub.tasks.lock().is_empty(), "任务句柄已汇合清空");
        assert_eq!(hub.client_count.load(Ordering::Relaxed), 0, "连接已排空");
    }

    fn test_torrent(id: i64, name: &str, percent: f64) -> models::Torrent {
        models::Torrent {
            id,
            name: name.into(),
            percent_done: percent,
            ..Default::default()
        }
    }

    #[test]
    fn full_envelope_field_order_and_body() {
        // 全量信封：type/data/timestamp 字段名与顺序固定，data 直接复用种子字节。
        let t = test_torrent(1, "seed", 0.5);
        let body = Arc::from(serde_json::to_vec(&t).unwrap().into_boxed_slice());
        let data = marshal_full_envelope_bytes(&[body], 1_700_000_000_000);

        let raw = String::from_utf8_lossy(&data).into_owned();
        assert!(raw.starts_with(r#"{"type":"full","data":["#));
        assert!(raw.contains(r#"],"timestamp":1700000000000}"#));

        let v: serde_json::Value = serde_json::from_slice(raw.as_bytes()).unwrap();
        assert_eq!(v["type"], "full");
        assert_eq!(v["data"][0], serde_json::to_value(&t).unwrap());
        assert_eq!(v["timestamp"].as_i64(), Some(1_700_000_000_000));
    }

    #[test]
    fn diff_envelope_arrays_and_order() {
        // 增量信封：added/updated/removed 数组与 timestamp，字段顺序固定。
        let added = Arc::from(
            serde_json::to_vec(&test_torrent(2, "new", 0.0))
                .unwrap()
                .into_boxed_slice(),
        );
        let updated = Arc::from(
            serde_json::to_vec(&test_torrent(1, "upd", 0.9))
                .unwrap()
                .into_boxed_slice(),
        );
        let data = marshal_diff_envelope(&[added], &[updated], &[7], 1_700_000_000_001);

        let raw = String::from_utf8_lossy(&data).into_owned();
        assert!(raw.starts_with(r#"{"type":"diff","added":["#));
        assert!(raw.contains(r#","updated":["#));
        assert!(raw.contains(r#","removed":[7],"timestamp":1700000000001}"#));

        let v: serde_json::Value = serde_json::from_slice(raw.as_bytes()).unwrap();
        assert_eq!(v["type"], "diff");
        assert_eq!(v["added"][0]["id"], 2);
        assert_eq!(v["updated"][0]["id"], 1);
        assert_eq!(v["removed"][0], 7);
        assert_eq!(v["timestamp"].as_i64(), Some(1_700_000_000_001));
    }

    #[test]
    fn resolve_body_reuses_cached_bytes_when_unchanged() {
        // 字节复用：模型与基准一致时返回同一缓存 Arc；变更才生成新字节。
        let old = test_torrent(1, "seed", 0.5);
        let cached: Arc<[u8]> =
            Arc::from(serde_json::to_vec(&old).unwrap().into_boxed_slice());

        let same = test_torrent(1, "seed", 0.5);
        let reused = resolve_body(Some(&old), Some(cached.clone()), &same);
        assert!(Arc::ptr_eq(&reused, &cached), "未变应复用缓存字节");

        let changed = test_torrent(1, "seed2", 0.5);
        let fresh = resolve_body(Some(&old), Some(cached.clone()), &changed);
        assert!(!Arc::ptr_eq(&fresh, &cached), "变更应重新序列化");

        // 新增（无基准）：无缓存也应序列化一次。
        let new = test_torrent(3, "new", 0.0);
        let created = resolve_body(None, None, &new);
        assert!(!created.is_empty());

        // 基准模型在但缓存字节缺失（异常不一致）：回退重新序列化，不 panic。
        let stale = test_torrent(1, "seed", 0.5);
        let fallback = resolve_body(Some(&old), None, &stale);
        assert!(!fallback.is_empty());
        assert_eq!(fallback.to_vec(), serde_json::to_vec(&stale).unwrap());
    }

    #[test]
    fn snapshot_index_and_partial_eq() {
        let list = vec![test_torrent(1, "a", 0.0), test_torrent(2, "b", 0.0)];
        let idx = index_of(&list);
        assert_eq!(idx[&1], 0);
        assert_eq!(idx[&2], 1);
        assert_eq!(list[0], test_torrent(1, "a", 0.0));
        assert_ne!(list[0], test_torrent(1, "x", 0.0));
    }
}
