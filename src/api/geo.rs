//! Peer 地理位置查询服务（迁移自 Go `internal/api/geo.go`）。
//!
//! 基于 MaxMind GeoLite2-City mmdb：本地有文件则加载；损坏/缺失时从镜像下载，
//! 先写临时文件再改名，避免半截文件被当作有效库；下载内容不是有效 mmdb 则删除重下。
//! 数据库缺失时优雅降级为空查询（国家码与城市均返回空串）。
//!
//! 数据库以内存映射（mmap）方式驻留：整库不读入堆，仅按需触碰被查询的页，
//! 空闲 RSS 不再被整库（约 49 MiB）撑大。映射存活期间文件不得被修改或截断。

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use futures_util::StreamExt;
use maxminddb::{geoip2, Reader, Mmap};
use parking_lot::RwLock;
use serde::Deserialize;
use serde_json::json;

use crate::api::util;
use crate::api::Handler;

/// GeoLite2-City 自动下载源（GitHub Release，每日构建；仅本地缺失 mmdb 时使用，
/// 数据约 50MB，下载到数据目录后重启不再重复下载）。
/// 直连 GitHub 在部分网络环境会连接超时，失败后按顺序回退到加速镜像；镜像只做反代，
/// 下载内容是否有效最终仍由 [`GeoService::open`] 校验。
const GEO_GITHUB_URL: &str =
    "https://github.com/P3TERX/GeoLite.mmdb/releases/latest/download/GeoLite2-City.mmdb";

/// 下载源顺序：直连 GitHub → 加速镜像。任一成功即采用该源。
fn geo_download_urls() -> Vec<String> {
    vec![
        GEO_GITHUB_URL.to_string(),
        format!("https://ghproxy.net/{GEO_GITHUB_URL}"),
        format!("https://gh-proxy.com/{GEO_GITHUB_URL}"),
    ]
}

/// 下载约束：单个源异常（连接挂死 / 无限流）时不能把协程与磁盘拖死，也不能让
/// 「直连超时」阻塞镜像回退，因此按「单源总时长 + 建连/握手/响应头短超时」分层限制。
/// 内容是否真的是 mmdb 由 Reader 校验，失败即删除重下，故此处只需限制时长与体积。
const GEO_DIAL_TIMEOUT: Duration = Duration::from_secs(10);
const GEO_HEADER_TIMEOUT: Duration = Duration::from_secs(20);
const GEO_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const GEO_MAX_BYTES: usize = 256 << 20;

/// GeoIP 查询服务（mmdb 文件缺失时优雅降级为空查询）。
///
/// reader 持有 db_path 的只读 mmap；映射存活期间不得修改/截断该文件。
pub struct GeoService {
    reader: RwLock<Option<Reader<Mmap>>>,
}

impl GeoService {
    /// 加载 mmdb 数据库，失败时返回可用的空服务（等价 Go `NewGeoService`）。
    pub fn new(db_path: &str) -> Arc<Self> {
        let svc = Arc::new(Self {
            reader: RwLock::new(None),
        });
        if let Err(e) = svc.open(db_path) {
            let _ = e;
            tracing::info!(path = %db_path, "GeoIP 数据库不可用，归属地功能暂时降级");
        }
        svc
    }

    /// 加载 mmdb 并热替换现有 reader。
    ///
    /// # 生命周期与文件安全
    ///
    /// `Reader<Mmap>` 对 db_path 建立只读映射：映射存在期间，任何进程都不得修改或
    /// 截断该文件，否则会触发未定义行为。本模块保证这一不变量：
    ///
    /// - 下载/替换文件（写临时文件、`rename` 覆盖、失败删除）只发生在当前无 reader
    ///   持有映射时。`ensure_available` 在已加载时直接返回；后台下载任务仅在
    ///   `reader` 为 `None`（本地缺失或上次加载失败）时由 `ensure_available` 拉起，
    ///   加载成功后直接返回，不会再次下载覆盖 db_path。
    /// - 本方法热替换时在写锁内先放入新 reader，再让旧 mmap 随所有权赋值 drop：
    ///   旧映射先被解除（释放 Windows 上占用的文件句柄/文件锁），之后才允许后续流程
    ///   触碰 db_path。
    /// - 跨平台：Linux 与 Windows 均由 `memmap2` 提供 mmap，查询行为与 `Vec<u8>` 版本一致。
    pub fn open(&self, db_path: &str) -> Result<(), anyhow::Error> {
        // SAFETY: 上述不变量保证——映射存活期间 db_path 不会被本模块或其它进程修改/截断；
        // 文件替换（见 `download`）只在无 reader 时发生，热替换时旧 mmap 在写锁内 drop
        // 解除映射、释放句柄后，后续才会触碰文件。
        let reader = unsafe { Reader::open_mmap(db_path)? };
        let old = self.reader.write().replace(reader);
        drop(old); // 旧 mmap 随所有权释放解除映射、关闭文件句柄
        Ok(())
    }

    /// 是否已有可用数据库。
    pub fn loaded(&self) -> bool {
        self.reader.read().is_some()
    }

    /// 保证 mmdb 可用：已加载直接返回；本地有文件就加载；
    /// 都没有则从镜像下载到 dbPath 后热加载。失败只记日志，不影响服务启动。
    pub fn ensure_available(self: &Arc<Self>, db_path: &str) {
        if self.loaded() {
            return;
        }
        if PathBuf::from(db_path).exists() {
            if self.open(db_path).is_ok() {
                tracing::info!(path = %db_path, "GeoIP 数据库已加载");
                return;
            }
            tracing::warn!(path = %db_path, "GeoIP 数据库加载失败，尝试重新下载");
        }
        let svc = self.clone();
        let db_path = db_path.to_string();
        // 下载为 IO 密集的异步流程，放进后台任务，不阻塞启动。
        tokio::spawn(async move {
            match svc.download(&db_path).await {
                Ok(src) => tracing::info!(path = %db_path, source = %src, "GeoIP 数据库下载完成，归属地功能已启用"),
                Err(e) => tracing::warn!(err = %e, "GeoIP 数据库下载失败，归属地将显示为 -"),
            }
        });
    }

    /// 下载专用客户端：保留环境变量代理支持，并对建连、TLS 握手与响应头阶段设置短超时，
    /// 使不可达源能尽快失败并切换到下一个源。
    fn geo_http_client() -> Result<reqwest::Client, anyhow::Error> {
        reqwest::Client::builder()
            .connect_timeout(GEO_DIAL_TIMEOUT)
            .read_timeout(GEO_HEADER_TIMEOUT)
            .timeout(GEO_DOWNLOAD_TIMEOUT)
            .build()
            .map_err(Into::into)
    }

    /// 依次尝试各下载源，任一成功即返回使用的源地址。
    async fn download(&self, db_path: &str) -> Result<String, anyhow::Error> {
        self.download_with(db_path, &geo_download_urls()).await
    }

    /// 依次尝试给定下载源（测试可注入本地服务地址），任一成功即返回使用的源地址。
    async fn download_with(
        &self,
        db_path: &str,
        urls: &[String],
    ) -> Result<String, anyhow::Error> {
        let dir = PathBuf::from(db_path)
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        std::fs::create_dir_all(&dir)?;

        let client = Self::geo_http_client()?;
        let mut errs: Vec<String> = Vec::new();
        for src in urls {
            match self.download_from(&client, src, db_path).await {
                Ok(()) => return Ok(src.clone()),
                Err(e) => errs.push(format!("{src}: {e}")),
            }
        }
        anyhow::bail!("{}", errs.join("; "));
    }

    /// 从单个源拉取 mmdb 到 dbPath（先写临时文件再改名，避免半截文件被当作有效库）。
    async fn download_from(
        &self,
        client: &reqwest::Client,
        src: &str,
        db_path: &str,
    ) -> Result<(), anyhow::Error> {
        let resp = client.get(src).send().await?;
        if !resp.status().is_success() {
            anyhow::bail!("下载返回状态 {}", resp.status());
        }
        if let Some(len) = resp.content_length() {
            if len > GEO_MAX_BYTES as u64 {
                anyhow::bail!("数据库体积异常: {len} 字节");
            }
        }

        let tmp = format!("{db_path}.tmp");
        let mut file = std::fs::File::create(&tmp)?;
        let mut total: u64 = 0;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            total += chunk.len() as u64;
            // 多读 1 字节用于判定「超出上限」，避免无界写入。
            if total > (GEO_MAX_BYTES as u64) + 1 {
                let _ = std::fs::remove_file(&tmp);
                anyhow::bail!("下载内容超过大小上限 ({} MB)", GEO_MAX_BYTES >> 20);
            }
            std::io::Write::write_all(&mut file, &chunk)?;
        }
        drop(file);

        if total > GEO_MAX_BYTES as u64 {
            let _ = std::fs::remove_file(&tmp);
            anyhow::bail!("下载内容超过大小上限 ({} MB)", GEO_MAX_BYTES >> 20);
        }
        if total == 0 {
            let _ = std::fs::remove_file(&tmp);
            anyhow::bail!("下载内容为空");
        }

        // Windows 上 rename 不能覆盖已存在文件，先移除（该路径仅在加载失败时会存在残留）。
        let _ = std::fs::remove_file(db_path);
        if let Err(e) = std::fs::rename(&tmp, db_path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        if let Err(e) = self.open(db_path) {
            // 下载内容不是有效 mmdb（如镜像返回错误页），删掉避免下次误判。
            let _ = std::fs::remove_file(db_path);
            return Err(e);
        }
        Ok(())
    }

    /// 查询 IP 归属地，返回 (国家代码, 城市)。
    pub fn lookup(&self, ip: &str) -> (String, String) {
        let guard = self.reader.read();
        let Some(reader) = guard.as_ref() else {
            return ("".to_string(), "".to_string());
        };
        // Transmission 返回的 Peer 地址可能带端口（ip:port），先剥离再解析。
        let host = match ip.parse::<SocketAddr>() {
            Ok(addr) => addr.ip().to_string(),
            Err(_) => ip.trim().to_string(),
        };
        let parsed: IpAddr = match host.parse() {
            Ok(p) => p,
            Err(_) => return ("".to_string(), "".to_string()),
        };
        let record = match reader.lookup(parsed) {
            Ok(lookup) => match lookup.decode::<geoip2::City>() {
                Ok(Some(record)) => record,
                _ => return ("".to_string(), "".to_string()),
            },
            Err(_) => return ("".to_string(), "".to_string()),
        };
        let country = record.country.iso_code.unwrap_or("").to_string();
        // 城市名优先简体中文，缺失回退英文（与 Go `Names["zh-CN"]` → `Names["en"]` 一致）。
        let city = record
            .city
            .names
            .simplified_chinese
            .or(record.city.names.english)
            .unwrap_or("")
            .to_string();
        (country, city)
    }

    /// 释放资源。
    pub fn close(&self) {
        self.reader.write().take();
    }
}

#[derive(Debug, Deserialize)]
struct PeerGeoRequest {
    #[serde(default)]
    ips: Vec<String>,
}

/// POST /api/peers/geo 批量查询 Peer IP 地理位置。
pub async fn lookup_peers(
    State(h): State<Arc<Handler>>,
    body: Body,
) -> Response {
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    let req: PeerGeoRequest = match serde_json::from_slice(&bytes) {
        Ok(r) => r,
        Err(e) => return util::err(StatusCode::BAD_REQUEST, format!("请求体无效: {e}")),
    };
    if req.ips.len() > 500 {
        return util::err(StatusCode::BAD_REQUEST, "单次查询 IP 数量不能超过 500");
    }
    let mut result = serde_json::Map::new();
    for ip in req.ips {
        let (country, city) = h.geo.lookup(&ip);
        result.insert(ip, json!({ "country": country, "city": city }));
    }
    util::ok(json!(result))
}

/// 合并 GeoIP 子路由（路径相对 /api）。
pub fn routes() -> Router<Arc<Handler>> {
    Router::new().route("/peers/geo", post(lookup_peers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use parking_lot::Mutex;

    #[derive(Clone)]
    struct Hits(Arc<Mutex<Vec<String>>>);

    async fn direct(State(hits): State<Hits>) -> (StatusCode, &'static str) {
        hits.0.lock().push("/direct".into());
        (StatusCode::BAD_GATEWAY, "blocked")
    }

    async fn mirror(State(hits): State<Hits>) -> (StatusCode, &'static str) {
        hits.0.lock().push("/mirror".into());
        // 镜像返回的并非有效 mmdb，应校验失败并清理残留文件。
        (StatusCode::OK, "<html>error page</html>")
    }

    /// 直连源失败时必须继续尝试后续镜像；所有源失败时错误信息保留每个源的失败原因，
    /// 且无效内容/临时文件不留存（对齐 Go `TestGeoDownloadFallsBackAcrossSources`）。
    #[tokio::test]
    async fn download_falls_back_across_sources() {
        let hits = Hits(Arc::new(Mutex::new(Vec::new())));
        let app = Router::new()
            .route("/direct", get(direct))
            .route("/mirror", get(mirror))
            .with_state(hits.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = std::env::temp_dir().join(format!("seedark-geo-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("GeoLite2-City.mmdb");
        let urls = vec![
            format!("http://{addr}/direct"),
            format!("http://{addr}/mirror"),
        ];

        let svc = GeoService { reader: RwLock::new(None) };
        let err = svc
            .download_with(db_path.to_str().unwrap(), &urls)
            .await
            .unwrap_err();
        let msg = err.to_string();

        let seen = hits.0.lock().clone();
        assert_eq!(seen, vec!["/direct".to_string(), "/mirror".to_string()]);
        assert!(msg.contains("/direct"), "{msg}");
        assert!(msg.contains("/mirror"), "{msg}");
        assert!(!db_path.exists(), "无效内容不应保留为 mmdb");
        assert!(!PathBuf::from(format!("{}.tmp", db_path.display())).exists(), "临时文件应被清理");
    }
}
