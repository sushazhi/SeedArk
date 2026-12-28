//! 后端建种任务。迁移自 Go `internal/api/createtorrent.go`。
//!
//! 提交一次后端建种任务（服务器路径 → 多线程哈希 → .torrent），任务状态 /
//! 生成文件下载 / 过期惰性清理均在此模块。路径相对 `/api` 前缀。

use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderValue, StatusCode},
    response::Response,
};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use tokio::sync::Semaphore;

use crate::api::Handler;
use crate::platform::open_read_file;
use crate::rpc::sanitize_client_msg;
use crate::torrentcreate::{build_with_opener, Options};

/// 任务结果保留时长，过期后在下次创建或查询时惰性清理。
const CREATE_JOB_TTL: Duration = Duration::from_secs(3600);

/// 全进程同时执行的建种任务数上限；每个任务最多 4 个哈希 worker。
const CREATE_JOB_SLOTS: usize = 2;

static SLOTS: Semaphore = Semaphore::const_new(CREATE_JOB_SLOTS);

// ---------------------------------------------------------------------------
// 任务运行时状态
// ---------------------------------------------------------------------------

/// 一次后端建种任务的运行时状态（内存态，进程重启即失效）。
///
/// 后台构建协程写入、HTTP 查询协程读取，故除 `processed`（原子计数）外的字段
/// 一律经 `inner` 锁保护；`created_at` 入表前写入，之后只读，无需加锁。
pub struct CreateJob {
    inner: Arc<Mutex<JobInner>>,
    processed: Arc<AtomicI64>,
    created_at: Instant,
}

#[derive(Debug, Default)]
struct JobInner {
    /// running | done | error
    status: String,
    total: i64,
    name: String,
    err_msg: String,
    data: Vec<u8>,
    auto_added: bool,
}

impl Clone for CreateJob {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            processed: self.processed.clone(),
            created_at: self.created_at,
        }
    }
}

impl CreateJob {
    fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(JobInner {
                status: "running".to_string(),
                ..Default::default()
            })),
            processed: Arc::new(AtomicI64::new(0)),
            created_at: Instant::now(),
        }
    }

    /// 进度回调（对齐 Go `createJob.progress`）：写入总量并原子更新已处理字节数。
    fn progress(&self, processed: i64, total: i64) {
        self.inner.lock().total = total;
        self.processed.store(processed, Ordering::Relaxed);
    }

    /// 标记任务结束（成功或失败）。
    fn finish(&self, name: String, data: Vec<u8>, err_msg: String) {
        let mut g = self.inner.lock();
        if !err_msg.is_empty() {
            g.status = "error".to_string();
            g.err_msg = err_msg;
            return;
        }
        g.name = name;
        g.data = data;
        g.status = "done".to_string();
    }

    /// 记录自动添加结果（不改变任务状态）。
    fn mark_auto_added(&self, err_msg: String) {
        let mut g = self.inner.lock();
        if !err_msg.is_empty() {
            g.err_msg = err_msg;
            return;
        }
        g.auto_added = true;
    }

    /// 读取任务当前状态。
    fn snapshot(&self) -> (String, String, String, Vec<u8>, i64, bool) {
        let g = self.inner.lock();
        (
            g.status.clone(),
            g.name.clone(),
            g.err_msg.clone(),
            g.data.clone(),
            g.total,
            g.auto_added,
        )
    }

    /// 已结束且超过 TTL 的任务视为过期。
    fn expired(&self, now: Instant) -> bool {
        let g = self.inner.lock();
        g.status != "running" && now.duration_since(self.created_at) > CREATE_JOB_TTL
    }

    /// 读取已生成的种子文件内容快照。
    fn data_snapshot(&self) -> Vec<u8> {
        self.inner.lock().data.clone()
    }
}

// ---------------------------------------------------------------------------
// 任务存储
// ---------------------------------------------------------------------------

/// 生成任务 ID（8 字节随机数十六进制，等价 Go `rand.Read` + `hex.EncodeToString`）。
fn new_job_id() -> String {
    let mut buf = [0u8; 8];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut buf);
    hex::encode(buf)
}

fn store_create_job(h: &Handler, job: CreateJob) -> String {
    let id = new_job_id();
    let mut jobs = h.create_jobs.lock();
    // 惰性清理过期任务。
    let now = Instant::now();
    jobs.retain(|_, j| !j.expired(now));
    jobs.insert(id.clone(), job);
    id
}

fn get_create_job(h: &Handler, id: &str) -> Option<CreateJob> {
    let mut jobs = h.create_jobs.lock();
    let now = Instant::now();
    jobs.retain(|_, j| !j.expired(now));
    jobs.get(id).cloned()
}

// ---------------------------------------------------------------------------
// 路由装配
// ---------------------------------------------------------------------------

/// 合并建种相关子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new()
        .route("/torrent-create", axum::routing::post(create_torrent))
        .route("/torrent-create/{jobId}", axum::routing::get(create_torrent_status))
        .route(
            "/torrent-create/{jobId}/file",
            axum::routing::get(create_torrent_file),
        )
}

// ---------------------------------------------------------------------------
// 处理器
// ---------------------------------------------------------------------------

/// 提交一次后端建种任务（服务器路径 + 多线程哈希）。
///
/// 路径合法性（白名单、符号链接逃逸）由宿主 FileAccess 策略校验。
pub async fn create_torrent(State(h): State<Arc<Handler>>, body: Body) -> Response {
    let bytes = match read_body(body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let body: CreateTorrentBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return crate::api::util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };

    if body.path.trim().is_empty() {
        return crate::api::util::err(StatusCode::BAD_REQUEST, "缺少源路径");
    }

    let fa = h.plat.file_access();
    if !fa.enabled() {
        return crate::api::util::err(
            StatusCode::FORBIDDEN,
            "当前部署未启用按路径读取文件（需配置 TORRENT_PATH_ROOTS）",
        );
    }

    // 目录或文件分别校验；目录建种时逐文件再过 AllowRead 防软链逃逸白名单。
    let root = match fs::metadata(&body.path) {
        Ok(meta) if meta.is_dir() => fa.allow_read_dir(&body.path),
        _ => fa.allow_read(&body.path),
    };
    let root = match root {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(path = %body.path, err = %e, "后端建种路径被拒");
            return crate::api::util::err(StatusCode::FORBIDDEN, "源路径不可用");
        }
    };

    let opts = Options {
        announce: body.announce,
        announce_list: parse_announce_tiers(body.announce_list),
        comment: body.comment,
        private: body.private,
        created_by: "SeedArk".to_string(),
        web_seeds: body.web_seeds,
        piece_length: body.piece_length,
        ..Default::default()
    };

    // 全局并发上限：避免多个大目录同时哈希导致 CPU、内存和磁盘 I/O 争用。
    let permit = match SLOTS.try_acquire() {
        Ok(p) => p,
        Err(_) => {
            return crate::api::util::err(
                StatusCode::TOO_MANY_REQUESTS,
                "当前建种任务较多，请稍后重试",
            )
        }
    };

    let job = CreateJob::new();
    let job_id = store_create_job(&h, job.clone());

    // 后台执行：请求立即返回 jobId，前端轮询进度。
    let h2 = h.clone();
    let root_clone = root.clone();
    tokio::spawn(async move {
        let _permit = permit;
        let h3 = h2.clone();
        let opener: Arc<dyn Fn(&str) -> std::io::Result<fs::File> + Send + Sync> =
            Arc::new(move |path| {
                open_read_file(h3.plat.file_access(), path).map_err(|e| std::io::Error::other(e))
            });
        let cancel = Arc::new(AtomicBool::new(false));
        let progress: Arc<dyn Fn(i64, i64) + Send + Sync> = {
            let job_p = job.clone();
            Arc::new(move |p, t| job_p.progress(p, t))
        };

        // 哈希/读盘是阻塞 CPU 密集任务，放到 blocking 线程池执行，避免占用 tokio worker；
        // 构建结果回到异步任务后再执行自动添加 RPC（对齐 Go 后台协程模型）。
        let build = tokio::task::spawn_blocking(move || {
            build_with_opener(&root_clone, opts, Some(progress), Some(&cancel), opener)
        })
        .await;

        match build {
            Ok(Ok((data, name))) => {
                job.finish(name, data, String::new());
                if body.auto_add {
                    // 建种完成后自动添加到下载器（暂停态可选）。
                    let result = tokio::time::timeout(
                        Duration::from_secs(60),
                        h2.rpc.add_torrent_by_file(
                            job.data_snapshot(),
                            body.download_dir.clone(),
                            body.paused,
                            body.labels.clone(),
                            None,
                            Vec::new(),
                            Vec::new(),
                            None,
                        ),
                    )
                    .await;
                    match result {
                        Ok(Ok(_)) => {
                            job.mark_auto_added(String::new());
                            h2.hub.bump();
                        }
                        Ok(Err(e)) => {
                            tracing::error!(err = %e, "后端建种后自动添加失败");
                            job.mark_auto_added(format!(
                                "种子已生成，但自动添加失败: {}",
                                sanitize_client_msg(&e.to_string())
                            ));
                        }
                        Err(_) => {
                            job.mark_auto_added("种子已生成，但自动添加失败: 超时".to_string());
                        }
                    }
                }
            }
            Ok(Err(e)) => {
                job.finish(String::new(), Vec::new(), sanitize_client_msg(&e.to_string()));
                tracing::error!(path = %body.path, err = %e, "后端建种失败");
            }
            Err(join) => {
                job.finish(
                    String::new(),
                    Vec::new(),
                    format!("构建任务异常退出: {join}"),
                );
                tracing::error!(err = %join, "建种阻塞任务 join 失败");
            }
        }
    });

    crate::api::util::ok(json!({"jobId": job_id}))
}

/// 查询建种任务进度。
pub async fn create_torrent_status(
    State(h): State<Arc<Handler>>,
    axum::extract::Path(job_id): axum::extract::Path<String>,
) -> Response {
    let Some(job) = get_create_job(&h, &job_id) else {
        return crate::api::util::err(StatusCode::NOT_FOUND, "任务不存在或已过期");
    };
    let (status, name, err_msg, _, total, auto_added) = job.snapshot();
    crate::api::util::ok(json!({
        "status": status,
        "processed": job.processed.load(Ordering::Relaxed),
        "total": total,
        "name": name,
        "error": err_msg,
        "autoAdded": auto_added,
    }))
}

/// 下载已生成的 .torrent 文件。
pub async fn create_torrent_file(
    State(h): State<Arc<Handler>>,
    axum::extract::Path(job_id): axum::extract::Path<String>,
) -> Response {
    let Some(job) = get_create_job(&h, &job_id) else {
        return crate::api::util::err(StatusCode::NOT_FOUND, "任务不存在、未完成或已过期");
    };
    let (status, name, _, data, _, _) = job.snapshot();
    if status != "done" || data.is_empty() {
        return crate::api::util::err(StatusCode::NOT_FOUND, "任务不存在、未完成或已过期");
    }
    let file_name = if name.is_empty() { "torrent".to_string() } else { name };

    let mut response = Response::new(data.into());
    if let Ok(disposition) =
        HeaderValue::from_str(&format!("attachment; filename=\"{file_name}.torrent\""))
    {
        response.headers_mut().insert(axum::http::header::CONTENT_DISPOSITION, disposition);
    }
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-bittorrent"),
    );
    response
}

// ---------------------------------------------------------------------------
// 解析辅助
// ---------------------------------------------------------------------------

/// 解析多 tracker 分层输入：每行一个 tier，行内逗号分隔。
fn parse_announce_tiers(lines: Vec<String>) -> Vec<Vec<String>> {
    let mut tiers: Vec<Vec<String>> = Vec::new();
    for line in lines {
        let mut tier: Vec<String> = Vec::new();
        for part in line.split(',') {
            let u = part.trim().to_string();
            if !u.is_empty() {
                tier.push(u);
            }
        }
        if !tier.is_empty() {
            tiers.push(tier);
        }
    }
    tiers
}

/// JSON 建种请求体。
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CreateTorrentBody {
    #[serde(rename = "path")]
    path: String,
    #[serde(rename = "announce")]
    announce: String,
    #[serde(rename = "announceList")]
    announce_list: Vec<String>,
    #[serde(rename = "comment")]
    comment: String,
    #[serde(rename = "private")]
    private: bool,
    #[serde(rename = "pieceLength")]
    piece_length: i64,
    #[serde(rename = "webSeeds")]
    web_seeds: Vec<String>,
    #[serde(rename = "autoAdd")]
    auto_add: bool,
    #[serde(rename = "downloadDir")]
    download_dir: String,
    #[serde(rename = "paused")]
    paused: bool,
    #[serde(rename = "labels")]
    labels: Vec<String>,
}

/// 读取请求体为字节数组；超限或读取失败时返回已写好的 400 响应。
async fn read_body(body: Body) -> Result<Vec<u8>, Response> {
    let limit = (crate::platform::MAX_TORRENT_FILE_SIZE + (1 << 20)) as usize;
    match axum::body::to_bytes(body, limit).await {
        Ok(b) => Ok(b.to_vec()),
        Err(e) => Err(crate::api::util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_progress_writes_total_and_processed() {
        let job = CreateJob::new();
        job.progress(40_000, 40_000);
        let (status, _name, _err, _data, total, _auto) = job.snapshot();
        assert_eq!(status, "running");
        assert_eq!(total, 40_000);
        assert_eq!(job.processed.load(Ordering::Relaxed), 40_000);
    }
}
