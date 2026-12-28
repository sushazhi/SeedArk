//! 流量历史：记录全局上下行流量的历史，供统计面板画折线图。
//!
//! 数据来源只能是下载器自己的累计计数器（Transmission / qBittorrent 都不提供
//! 历史流量），所以这里按固定周期读一次全量种子，把「相对上次的正增量」累加进
//! 时间桶。计数器只增不减、种子又随时会被删/重加，两个方向都得处理：
//! 首见与计数器回退都只重置基线、不计增量，避免把累计量当成一次性流量造出假尖峰。
//!
//! 迁移自 Go `internal/traffic/service.go` / `store.go`。

use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use async_trait::async_trait;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::{Semaphore, SemaphorePermit};

use crate::models::Torrent;

/// 采样周期：60s 与保种台采样一致，5 分钟桶每个装 5 次采样。
const SAMPLE_INTERVAL: Duration = Duration::from_secs(60);

/// 5 分钟桶粒度（秒）。
pub const BUCKET_5M: i64 = 300;
/// 小时桶粒度（秒）。
pub const BUCKET_1H: i64 = 3600;

/// 5 分钟桶保留期：7 天。
const KEEP_5M: ChronoDuration = ChronoDuration::days(7);
/// 小时桶保留期：90 天。
const KEEP_1H: ChronoDuration = ChronoDuration::days(90);
/// 计数器基线只对「最近见过」的种子保留：消失很久的种子回来时直接重新起基线。
const BASE_KEEP: ChronoDuration = ChronoDuration::hours(48);
/// 写盘节流：采样一分钟一次，每次都写盘没必要。
const SAVE_EVERY: Duration = Duration::from_secs(5 * 60);

/// 采样来源：读一次全量种子（`rpc.Manager` 满足）。
/// 只依赖这一个方法，测试里可以喂固定快照。
#[async_trait]
pub trait Source: Send + Sync {
    async fn get_torrents(&self) -> Result<Vec<Torrent>>;
}

/// 下载器管理器直接作为采样来源（与 Go `traffic.New(manager, ...)` 一致）。
#[async_trait]
impl Source for crate::rpc::Manager {
    async fn get_torrents(&self) -> Result<Vec<Torrent>> {
        // Source trait 保持 Vec；边界把 Arc 快照克隆一份，采样逻辑与统计口径不变。
        Ok(self.get_torrents().await?.as_slice().to_vec())
    }
}

/// 一个时间桶内的流量（桶起点 unix 秒 + 该桶内的字节数）。
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Point {
    #[serde(rename = "t")]
    pub t: i64,
    #[serde(rename = "down")]
    pub down: i64,
    #[serde(rename = "up")]
    pub up: i64,
}

/// 一段时间内的合计或峰值。
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Totals {
    #[serde(rename = "down")]
    pub down: i64,
    #[serde(rename = "up")]
    pub up: i64,
}

/// 采样覆盖情况：`since` 为 0 表示本机还没有采到过一次。
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Coverage {
    #[serde(rename = "since")]
    pub since: i64,
    #[serde(rename = "samples")]
    pub samples: i32,
}

/// 一段时间的流量历史。`points` 在整段时间上连续（没有流量的桶补 0），
/// 前端因此可以等距画折线，不用自己补空档。
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Snapshot {
    #[serde(rename = "range")]
    pub range: String,
    #[serde(rename = "bucketSeconds")]
    pub bucket_seconds: i32,
    #[serde(rename = "start")]
    pub start: i64,
    #[serde(rename = "end")]
    pub end: i64,
    #[serde(rename = "points")]
    pub points: Vec<Point>,
    #[serde(rename = "totals")]
    pub totals: Totals,
    #[serde(rename = "peak")]
    pub peak: Totals,
    #[serde(rename = "coverage")]
    pub coverage: Coverage,
}

/// 一档时间范围：桶大小与桶数。
#[derive(Debug, Clone, Copy)]
struct Spec {
    name: &'static str,
    bucket: i64,
    count: i64,
}

const RANGE_24H: Spec = Spec {
    name: "24h",
    bucket: BUCKET_5M,
    count: 24 * 60 / 5,
};
const RANGE_7D: Spec = Spec {
    name: "7d",
    bucket: BUCKET_1H,
    count: 7 * 24,
};
const RANGE_30D: Spec = Spec {
    name: "30d",
    bucket: BUCKET_1H,
    count: 30 * 24,
};

fn spec_for(rng: &str) -> Option<&'static Spec> {
    match rng {
        "24h" => Some(&RANGE_24H),
        "7d" => Some(&RANGE_7D),
        "30d" => Some(&RANGE_30D),
        _ => None,
    }
}

/// 不支持的时间范围（接口按 400 回，提示可用值）。
pub fn err_bad_range(rng: &str) -> anyhow::Error {
    anyhow::anyhow!("不支持的时间范围：{rng}（可用 24h / 7d / 30d）")
}

// ---------------------------------------------------------------------------
// 落盘存储
// ---------------------------------------------------------------------------

/// 一个时间桶内的上下行字节数。
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
struct Bucket {
    #[serde(rename = "down")]
    down: i64,
    #[serde(rename = "up")]
    up: i64,
}

/// 某颗种子上次见到的计数器读数。
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
struct Baseline {
    #[serde(rename = "up")]
    up: i64,
    #[serde(rename = "down")]
    down: i64,
    #[serde(rename = "at")]
    at: i64,
}

/// 流量历史的落盘结构（独立文件，不挤进 sa-state.json：
/// 它是高频追加的时间序列，与配置类状态的写入节奏完全不同）。
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct HistoryFile {
    #[serde(rename = "bucket5m", default)]
    bucket5m: HashMap<i64, Bucket>,
    #[serde(rename = "bucket1h", default)]
    bucket1h: HashMap<i64, Bucket>,
    #[serde(rename = "baselines", default)]
    baselines: HashMap<String, Baseline>,
    #[serde(rename = "startedAt", default)]
    started_at: i64,
    #[serde(rename = "updatedAt", default)]
    updated_at: i64,
}

struct StoreInner {
    path: String,
    file: HistoryFile,
    last_save: Option<Instant>,
    dirty: bool,
}

struct TrafficStore(Mutex<StoreInner>);

impl TrafficStore {
    fn new(data_dir: &str) -> Result<Self> {
        let dir = std::path::Path::new(data_dir).join("traffic");
        std::fs::create_dir_all(&dir).context("创建流量历史目录失败")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let path = dir.join("history.json").to_string_lossy().into_owned();

        let mut file = HistoryFile::default();
        match std::fs::read(&path) {
            Ok(buf) => {
                // 解析失败不让整个服务起不来：从空历史重新开始，日志里留痕。
                // 这份文件是统计数据，丢了最多是曲线短一截，不值得让面板打不开。
                // 旧文件/异常文件可能缺 map，serde default 已兜底补齐。
                match serde_json::from_slice::<HistoryFile>(&buf) {
                    Ok(parsed) => file = parsed,
                    Err(err) => {
                        tracing::warn!(path = %path, err = %err, "流量历史文件解析失败，已从空历史重新开始");
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err).context("读取流量历史文件失败"),
        }

        Ok(Self(Mutex::new(StoreInner {
            path,
            file,
            last_save: None,
            dirty: false,
        })))
    }

    /// 把本次采样相对上次的增量累加进当前时间桶。
    /// 首见（新种子）与计数器回退（种子被重加、换过下载器）都只重置基线不计增量：
    /// 否则一次重加就会把几百 GB 的累计量记成「这一分钟传了这么多」。
    fn record(&self, now: DateTime<Utc>, torrents: &[Torrent]) {
        let mut inner = self.0.lock();
        let mut d_down: i64 = 0;
        let mut d_up: i64 = 0;

        for t in torrents {
            if t.hash_string.is_empty() {
                continue;
            }
            if let Some(prev) = inner.file.baselines.get(&t.hash_string) {
                if t.uploaded_ever >= prev.up && t.downloaded_ever >= prev.down {
                    d_up += t.uploaded_ever - prev.up;
                    d_down += t.downloaded_ever - prev.down;
                } else {
                    // 计数器回退：换下载器、种子被重加。只重置基线，不补一个负数。
                    tracing::debug!(hash = %t.hash_string, "上下行计数器回退，已重置基线");
                }
            }
            inner.file.baselines.insert(
                t.hash_string.clone(),
                Baseline {
                    up: t.uploaded_ever,
                    down: t.downloaded_ever,
                    at: now.timestamp(),
                },
            );
        }

        if inner.file.started_at == 0 {
            // 第一次采样就记下起点：即使这一分钟没有流量，覆盖范围也是从此刻算。
            inner.file.started_at = now.timestamp();
        }
        if d_up != 0 || d_down != 0 {
            let key5m = now.timestamp() - now.timestamp() % BUCKET_5M;
            let key1h = now.timestamp() - now.timestamp() % BUCKET_1H;
            let b5 = inner.file.bucket5m.entry(key5m).or_default();
            b5.down += d_down;
            b5.up += d_up;
            let b1h = inner.file.bucket1h.entry(key1h).or_default();
            b1h.down += d_down;
            b1h.up += d_up;
        }
        inner.file.updated_at = now.timestamp();
        inner.dirty = true;
        self.prune_locked(&mut inner, now);
        let due = match inner.last_save {
            Some(last) => Instant::now() - last >= SAVE_EVERY,
            None => true,
        };
        if due {
            self.save_locked(&mut inner);
        }
    }

    /// 丢掉超出保留期的桶与长期没见过的基线。
    fn prune_locked(&self, inner: &mut StoreInner, now: DateTime<Utc>) {
        let cut5m = (now - KEEP_5M).timestamp();
        inner.file.bucket5m.retain(|k, _| *k >= cut5m);
        let cut1h = (now - KEEP_1H).timestamp();
        inner.file.bucket1h.retain(|k, _| *k >= cut1h);
        let cut_base = (now - BASE_KEEP).timestamp();
        inner.file
            .baselines
            .retain(|_, v| v.at >= cut_base);
    }

    fn flush(&self) {
        let mut inner = self.0.lock();
        if !inner.dirty {
            return;
        }
        self.save_locked(&mut inner);
    }

    /// 原子写：临时文件 + rename，权限 0600（调用方已持锁）。
    fn save_locked(&self, inner: &mut StoreInner) {
        let buf = match serde_json::to_vec(&inner.file) {
            Ok(buf) => buf,
            Err(err) => {
                tracing::warn!(err = %err, "流量历史序列化失败");
                return;
            }
        };
        let tmp = format!("{}.tmp", inner.path);
        {
            let mut opts = std::fs::OpenOptions::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts
                .create(true)
                .write(true)
                .truncate(true)
                .open(&tmp)
            {
                Ok(mut f) => {
                    if let Err(err) = f.write_all(&buf) {
                        tracing::warn!(path = %tmp, err = %err, "流量历史写入失败");
                        let _ = std::fs::remove_file(&tmp);
                        return;
                    }
                    let _ = f.sync_all();
                }
                Err(err) => {
                    tracing::warn!(path = %tmp, err = %err, "流量历史写入失败");
                    return;
                }
            }
        }
        if let Err(err) = std::fs::rename(&tmp, &inner.path) {
            tracing::warn!(path = %inner.path, err = %err, "流量历史落盘失败");
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        inner.last_save = Some(Instant::now());
        inner.dirty = false;
    }

    /// 按范围组装连续的点列。桶缺失补 0，前端不用自己补空档。
    fn history(&self, rng: &str, now: DateTime<Utc>) -> Result<Snapshot> {
        let spec = match spec_for(rng) {
            Some(spec) => spec,
            None => return Err(err_bad_range(rng)),
        };
        let inner = self.0.lock();

        let end = now.timestamp() - now.timestamp() % spec.bucket;
        let start = end - (spec.count - 1) * spec.bucket;
        let src = if spec.bucket == BUCKET_1H {
            &inner.file.bucket1h
        } else {
            &inner.file.bucket5m
        };

        let mut points = Vec::with_capacity(spec.count as usize);
        let mut totals = Totals::default();
        let mut peak = Totals::default();
        let mut sampled = 0i32;
        for i in 0..spec.count {
            let t = start + i * spec.bucket;
            let b = src.get(&t).copied().unwrap_or_default();
            points.push(Point {
                t,
                down: b.down,
                up: b.up,
            });
            totals.down += b.down;
            totals.up += b.up;
            if b.down > peak.down {
                peak.down = b.down;
            }
            if b.up > peak.up {
                peak.up = b.up;
            }
            if b.down != 0 || b.up != 0 {
                sampled += 1;
            }
        }
        Ok(Snapshot {
            range: spec.name.to_string(),
            bucket_seconds: spec.bucket as i32,
            start,
            end,
            points,
            totals,
            peak,
            coverage: Coverage {
                since: inner.file.started_at,
                samples: sampled,
            },
        })
    }
}

// ---------------------------------------------------------------------------
// 服务
// ---------------------------------------------------------------------------

/// 流量历史服务。
pub struct Service {
    src: Arc<dyn Source>,
    local: TrafficStore,
    /// 串行化采样，同时允许排队者响应取消。
    sample_sem: Semaphore,
}

impl Service {
    /// 创建流量历史服务，数据落在 `data_dir/traffic` 下。
    pub fn new(src: Arc<dyn Source>, data_dir: &str) -> Result<Self> {
        let local = TrafficStore::new(data_dir)?;
        Ok(Self {
            src,
            local,
            sample_sem: Semaphore::new(1),
        })
    }

    /// 后台循环：每 60s 采一次，退出前落盘。
    /// 采样失败只记日志——下载器暂时连不上不该让面板里的其余数字一起消失。
    pub async fn run(&self, cancel: &Arc<AtomicBool>) {
        tracing::info!("流量历史服务已启动");
        let mut ticker = tokio::time::interval(SAMPLE_INTERVAL);
        loop {
            if let Err(err) = self.sample(cancel).await {
                if !cancel.load(Ordering::Relaxed) {
                    tracing::warn!(err = %err, "流量历史：采样失败");
                }
            }
            tokio::select! {
                _ = ticker.tick() => {}
                _ = cancel_wait(cancel) => {
                    self.local.flush();
                    return;
                }
            }
        }
    }

    /// 串行化采样，同时允许排队者响应 Context 取消。
    async fn acquire_sample(&self, cancel: &Arc<AtomicBool>) -> Result<SemaphorePermit<'_>> {
        tokio::select! {
            permit = self.sample_sem.acquire() => {
                if cancel.load(Ordering::Relaxed) {
                    return Err(ErrSampleCanceled.into());
                }
                permit.map_err(anyhow::Error::from)
            }
            _ = cancel_wait(cancel) => Err(ErrSampleCanceled.into()),
        }
    }

    /// 采一次：把每颗种子的计数器增量累加进当前时间桶。
    /// 排队等待与在途 RPC 都响应服务级取消（对齐 Go `Sample(ctx)` 贯穿 `ctx`）。
    pub async fn sample(&self, cancel: &Arc<AtomicBool>) -> Result<()> {
        let _permit = self.acquire_sample(cancel).await?;
        if cancel.load(Ordering::Relaxed) {
            return Err(ErrSampleCanceled.into());
        }
        let torrents = self.src.get_torrents().await?;
        if cancel.load(Ordering::Relaxed) {
            // 退出取消：结果不落盘，避免在途数据混入历史桶。
            return Err(ErrSampleCanceled.into());
        }
        self.local.record(Utc::now(), &torrents);
        Ok(())
    }

    /// 取一段时间的流量历史。`rng`：24h / 7d / 30d，空串按 24h。
    pub fn history(&self, rng: &str) -> Result<Snapshot> {
        let rng = rng.trim();
        let rng = if rng.is_empty() { "24h" } else { rng };
        self.local.history(rng, Utc::now())
    }

    /// 落盘（进程退出或测试收尾用）。
    pub fn flush(&self) {
        self.local.flush();
    }
}

/// 排队中的采样被取消（对应 Go `context.Canceled`）。
#[derive(Debug, thiserror::Error)]
#[error("context canceled")]
pub struct ErrSampleCanceled;

/// 轮询取消标志：取消置位后尽快唤醒等待方。
async fn cancel_wait(cancel: &Arc<AtomicBool>) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    struct FakeSource {
        torrents: Mutex<Vec<Torrent>>,
        err: Mutex<Option<anyhow::Error>>,
    }

    #[async_trait]
    impl Source for FakeSource {
        async fn get_torrents(&self) -> Result<Vec<Torrent>> {
            match &*self.err.lock() {
                Some(err) => Err(anyhow::anyhow!("{err}")),
                None => Ok(self.torrents.lock().clone()),
            }
        }
    }

    fn torrent(hash: &str, up: i64, down: i64) -> Torrent {
        Torrent {
            hash_string: hash.to_string(),
            uploaded_ever: up,
            downloaded_ever: down,
            ..Default::default()
        }
    }

    fn new_test_service() -> (Service, Arc<FakeSource>) {
        let src = Arc::new(FakeSource {
            torrents: Mutex::new(Vec::new()),
            err: Mutex::new(None),
        });
        let svc = Service::new(src.clone() as Arc<dyn Source>, &temp_dir()).unwrap();
        (svc, src)
    }

    fn temp_dir() -> String {
        let dir = std::env::temp_dir().join(format!("traffic-test-{}", uuid_like()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.to_string_lossy().into_owned()
    }

    fn uuid_like() -> String {
        use rand::Rng;
        let mut rng = rand::thread_rng();
        let n: u64 = rng.gen();
        format!("{n:x}")
    }

    // 两次采样之间计数器增长的差值要落进同一个 5 分钟桶。
    #[test]
    fn record_accumulates_deltas() {
        let (svc, src) = new_test_service();
        let base = Utc.with_ymd_and_hms(2026, 10, 27, 12, 0, 0).unwrap();

        *src.torrents.lock() = vec![torrent("a", 1000, 2000)];
        svc.local.record(base, &src.torrents.lock());
        // 第一次采样只立基线，不能把累计量算成这一分钟的流量。
        let key0 = base.timestamp() - base.timestamp() % BUCKET_5M;
        let got0 = svc.local.0.lock().file.bucket5m.get(&key0).copied().unwrap_or_default();
        assert_eq!((got0.up, got0.down), (0, 0));

        let later = base + chrono::Duration::seconds(60);
        *src.torrents.lock() = vec![torrent("a", 1500, 2400)];
        svc.local.record(later, &src.torrents.lock());

        let key = later.timestamp() - later.timestamp() % BUCKET_5M;
        let got = svc.local.0.lock().file.bucket5m.get(&key).copied().unwrap_or_default();
        assert_eq!((got.up, got.down), (500, 400));
        // 同一时刻的小时桶也要有同样的量。
        let hkey = later.timestamp() - later.timestamp() % BUCKET_1H;
        let h = svc.local.0.lock().file.bucket1h.get(&hkey).copied().unwrap_or_default();
        assert_eq!((h.up, h.down), (500, 400));
    }

    // 新加的种子首见即基线：不该把它已有的累计量当成一次流量尖峰。
    #[test]
    fn new_torrent_does_not_spike() {
        let (svc, _) = new_test_service();
        let now = Utc::now();
        svc.local.record(now, &[torrent("a", 100, 100)]);
        svc.local.record(
            now + chrono::Duration::seconds(60),
            &[torrent("a", 200, 100), torrent("b", 900_000, 500_000)],
        );

        let mut key = (now + chrono::Duration::seconds(60)).timestamp();
        key -= key % BUCKET_5M;
        let got = svc.local.0.lock().file.bucket5m.get(&key).copied().unwrap_or_default();
        assert_eq!((got.up, got.down), (100, 0));
    }

    // 种子被删（计数器消失）不应记成负数；计数器回退同理。
    #[test]
    fn counter_rollback_ignored() {
        let (svc, _) = new_test_service();
        let now = Utc::now();
        svc.local.record(now, &[torrent("a", 5000, 5000)]);
        // 回退：重新添加同一颗种子，计数器从 0 开始。
        svc.local.record(now + chrono::Duration::seconds(60), &[torrent("a", 10, 20)]);

        let mut key = (now + chrono::Duration::seconds(60)).timestamp();
        key -= key % BUCKET_5M;
        let got = svc.local.0.lock().file.bucket5m.get(&key).copied().unwrap_or_default();
        assert_eq!((got.up, got.down), (0, 0));
        // 基线要跟着回退，否则下一次正常增长会被当成负数丢掉。
        svc.local.record(now + chrono::Duration::seconds(120), &[torrent("a", 60, 70)]);
        let mut key2 = (now + chrono::Duration::seconds(120)).timestamp();
        key2 -= key2 % BUCKET_5M;
        let got2 = svc.local.0.lock().file.bucket5m.get(&key2).copied().unwrap_or_default();
        assert_eq!((got2.up, got2.down), (50, 50));
    }

    // 点列必须连续覆盖整段范围、桶数固定，前端才能等距画线。
    #[test]
    fn history_is_continuous() {
        let (svc, src) = new_test_service();
        let now = Utc::now();
        svc.local.record(now, &[torrent("a", 0, 0)]);
        *src.torrents.lock() = vec![torrent("a", 1234, 4321)];
        svc.local.record(now + chrono::Duration::minutes(1), &src.torrents.lock());

        let snap = svc
            .local
            .history("24h", now + chrono::Duration::minutes(2))
            .unwrap();
        assert_eq!(snap.points.len(), RANGE_24H.count as usize);
        assert_eq!(snap.bucket_seconds, BUCKET_5M as i32);
        for i in 1..snap.points.len() {
            assert_eq!(
                snap.points[i].t - snap.points[i - 1].t,
                BUCKET_5M
            );
        }
        assert_eq!(snap.points.last().unwrap().t, snap.end);
        assert_eq!((snap.totals.up, snap.totals.down), (1234, 4321));
        assert_eq!(snap.peak.up, 1234);
        assert_ne!(snap.coverage.since, 0);
        assert_eq!(snap.coverage.samples, 1);
    }

    // 空串按 24h；不认识的档位报错（接口层按 400 回）。
    #[test]
    fn history_range_parsing() {
        let (svc, _) = new_test_service();
        let snap = svc.history("").unwrap();
        assert_eq!(snap.range, "24h");
        assert!(svc.history("3h").is_err());
        for r in ["7d", "30d"] {
            let snap = svc.history(r).unwrap();
            assert_eq!(snap.bucket_seconds, BUCKET_1H as i32);
        }
    }

    // 超出保留期的桶与长期没见过的基线要被清掉，文件不会无限长大。
    #[test]
    fn prune_drops_old_data() {
        let (svc, _) = new_test_service();
        let now = Utc::now();
        svc.local.record(now, &[torrent("a", 0, 0)]);

        let old5m = (now - KEEP_5M - chrono::Duration::hours(1)).timestamp();
        let old1h = (now - KEEP_1H - chrono::Duration::hours(1)).timestamp();
        let old_base = (now - BASE_KEEP - chrono::Duration::hours(1)).timestamp();
        {
            let mut inner = svc.local.0.lock();
            inner.file.bucket5m.insert(old5m, Bucket { up: 1, down: 0 });
            inner.file.bucket1h.insert(old1h, Bucket { up: 1, down: 0 });
            inner
                .file
                .baselines
                .insert("gone".to_string(), Baseline { up: 0, down: 0, at: old_base });
            svc.local.prune_locked(&mut inner, now);
        }
        let inner = svc.local.0.lock();
        assert!(!inner.file.bucket5m.contains_key(&old5m));
        assert!(!inner.file.bucket1h.contains_key(&old1h));
        assert!(!inner.file.baselines.contains_key("gone"));
    }

    // 落盘后重启能读回同一份历史（面板重启不该丢曲线）。
    #[test]
    fn persist_round_trip() {
        let dir = temp_dir();
        let src = Arc::new(FakeSource {
            torrents: Mutex::new(vec![torrent("a", 0, 0)]),
            err: Mutex::new(None),
        });
        let svc = Service::new(src.clone() as Arc<dyn Source>, &dir).unwrap();
        let now = Utc::now();
        svc.local.record(now, &src.torrents.lock());
        *src.torrents.lock() = vec![torrent("a", 777, 888)];
        svc.local.record(now + chrono::Duration::minutes(1), &src.torrents.lock());
        svc.flush();

        let again = Service::new(
            Arc::new(FakeSource {
                torrents: Mutex::new(Vec::new()),
                err: Mutex::new(None),
            }) as Arc<dyn Source>,
            &dir,
        )
        .unwrap();
        let snap = again
            .local
            .history("24h", now + chrono::Duration::minutes(2))
            .unwrap();
        assert_eq!((snap.totals.up, snap.totals.down), (777, 888));
    }

    // Sample 走 Source：取种子失败时返回错误，但不影响已有历史。
    #[tokio::test]
    async fn sample_propagates_source_error() {
        let (svc, src) = new_test_service();
        *src.err.lock() = Some(anyhow::anyhow!("deadline exceeded"));
        let cancel = Arc::new(AtomicBool::new(false));
        assert!(svc.sample(&cancel).await.is_err());
    }

    // 取消置位后采样立即返回取消错误，且不落盘历史桶。
    #[tokio::test]
    async fn sample_honors_cancellation() {
        let (svc, src) = new_test_service();
        let cancel = Arc::new(AtomicBool::new(true));
        let err = svc.sample(&cancel).await.unwrap_err();
        assert!(err.downcast_ref::<ErrSampleCanceled>().is_some());
        // 取消当次的种子不应写入基线。
        assert!(src.torrents.lock().is_empty());
    }

    // 排队的采样不得在取消后拖住服务退出。
    #[tokio::test]
    async fn acquire_sample_honors_cancellation() {
        let src = Arc::new(FakeSource {
            torrents: Mutex::new(Vec::new()),
            err: Mutex::new(None),
        });
        let svc = Service::new(src as Arc<dyn Source>, &temp_dir()).unwrap();
        let _permit = svc.sample_sem.acquire().await.unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        cancel.store(true, Ordering::Relaxed);
        let err = svc.acquire_sample(&cancel).await.unwrap_err();
        assert!(err.downcast_ref::<ErrSampleCanceled>().is_some());
    }
}
