//! Go `internal/applog` 的等价 Rust 迁移。
//!
//! 捕获后端日志到内存环形缓冲并落盘（JSONL 追加，超容量定期压缩保留最新条目），
//! 供「通知与日志」页按级别/来源/关键字检索。Rust 侧通过 [`ApplogLayer`]
//! 接入 `tracing` 订阅链；`Store` 本身不依赖日志门面，可直接被其它日志器调用。

use anyhow::{anyhow, Context};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use tracing::Subscriber;
use tracing_subscriber::layer::Layer;

/// 日志页最多保留的条数。
pub const DEFAULT_CAPACITY: i32 = 1500;

/// 一条捕获到的日志。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Entry {
    /// Unix 毫秒
    #[serde(rename = "time")]
    pub time: i64,
    #[serde(rename = "level")]
    pub level: String,
    #[serde(rename = "source")]
    pub source: String,
    #[serde(rename = "message")]
    pub message: String,
    #[serde(rename = "fields", skip_serializing_if = "Option::is_none")]
    pub fields: Option<HashMap<String, String>>,
}

/// 日志查询参数
#[derive(Debug, Clone, Default)]
pub struct Query {
    /// debug|info|warn|error，空或 all 表示不过滤
    pub level: String,
    /// 空或 all 表示不过滤
    pub source: String,
    /// 关键字（不区分大小写，匹配消息、来源与字段）
    pub search: String,
    pub limit: i32,
    pub offset: i32,
}

/// 日志查询结果
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Result {
    #[serde(rename = "items")]
    pub items: Vec<Entry>,
    #[serde(rename = "total")]
    pub total: i32,
    #[serde(rename = "counts")]
    pub counts: HashMap<String, i32>,
    #[serde(rename = "capacity")]
    pub capacity: i32,
}

#[derive(Default)]
struct Inner {
    entries: Vec<Entry>,
    file: Option<fs::File>,
    appends: i32,
}

/// 日志环形存储。
pub struct Store {
    path: String,
    capacity: i32,
    inner: Mutex<Inner>,
}

/// 打开（或创建）日志存储。dataDir 为空时返回错误。
pub fn open(data_dir: &str, capacity: i32) -> anyhow::Result<Store> {
    if data_dir.trim().is_empty() {
        return Err(anyhow!("data dir is empty"));
    }
    let capacity = if capacity <= 0 { DEFAULT_CAPACITY } else { capacity };
    fs::create_dir_all(data_dir).context("创建日志目录失败")?;
    let path = Path::new(data_dir).join("applog.jsonl");
    let path_str = path.to_string_lossy().into_owned();

    let mut entries: Vec<Entry> = Vec::new();
    let mut trimmed = false;
    if let Ok(existing) = fs::read_to_string(&path) {
        for line in existing.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Ok(e) = serde_json::from_str::<Entry>(line) {
                entries.push(e);
            }
        }
        if entries.len() > capacity as usize {
            let start = entries.len() - capacity as usize;
            entries.drain(..start);
            trimmed = true;
        }
    }

    let f = OpenOptions::new()
        .create(true)
        .write(true)
        .append(true)
        .open(&path)
        .context("打开日志文件失败")?;

    let store = Store {
        path: path_str,
        capacity,
        inner: Mutex::new(Inner {
            entries,
            file: Some(f),
            appends: 0,
        }),
    };
    // 启动时若历史条目被裁剪，需要压缩落盘。
    if trimmed {
        let mut inner = store.inner.lock();
        compact_locked(&store.path, &mut inner);
    }
    Ok(store)
}

impl Store {
    /// 追加一条日志（内存超限时丢弃最旧条目，文件定期压缩）。
    pub fn append(&self, mut e: Entry) {
        if e.time == 0 {
            e.time = now_millis();
        }
        if e.level.is_empty() {
            e.level = "info".into();
        }
        if e.source.is_empty() {
            e.source = "app".into();
        }
        let mut inner = self.inner.lock();
        inner.entries.push(e);
        if inner.entries.len() > self.capacity as usize {
            let start = inner.entries.len() - self.capacity as usize;
            inner.entries.drain(..start);
        }
        let bytes = serde_json::to_vec(&inner.entries[inner.entries.len() - 1])
            .map(|mut b| {
                b.push(b'\n');
                b
            });
        if let Some(file) = inner.file.as_mut() {
            if let Ok(bytes) = bytes {
                let _ = file.write_all(&bytes);
            }
        }
        inner.appends += 1;
        if inner.appends >= self.capacity {
            compact_locked(&self.path, &mut inner);
        }
    }

    /// 按条件查询日志（最新在前）。
    /// Counts 是按来源/关键字过滤后、按级别过滤前的各等级计数。
    pub fn query(&self, q: Query) -> Result {
        let mut res = Result {
            items: Vec::new(),
            total: 0,
            counts: HashMap::from([
                ("debug".to_string(), 0),
                ("info".to_string(), 0),
                ("warn".to_string(), 0),
                ("error".to_string(), 0),
            ]),
            capacity: self.capacity,
        };
        let inner = self.inner.lock();
        res.capacity = self.capacity;

        let level = q.level.trim().to_lowercase();
        let level = if level == "all" { String::new() } else { level };
        let source = q.source.trim().to_string();
        let source = if source == "all" { String::new() } else { source };
        let search = q.search.trim().to_lowercase();

        let mut matched: Vec<Entry> = Vec::new();
        for e in inner.entries.iter().rev() {
            if !source.is_empty() && e.source != source {
                continue;
            }
            if !search.is_empty() && !entry_matches(e, &search) {
                continue;
            }
            *res.counts.entry(e.level.clone()).or_insert(0) += 1;
            if !level.is_empty() && e.level != level {
                continue;
            }
            matched.push(e.clone());
        }
        res.total = matched.len() as i32;

        let mut limit = q.limit;
        if limit <= 0 {
            limit = 200;
        }
        if limit > 1000 {
            limit = 1000;
        }
        let mut offset = q.offset;
        if offset < 0 {
            offset = 0;
        }
        if (offset as usize) < matched.len() {
            let end = ((offset + limit) as usize).min(matched.len());
            res.items = matched[offset as usize..end].to_vec();
        }
        res
    }

    /// 清空内存与磁盘日志。
    pub fn clear(&self) {
        let mut inner = self.inner.lock();
        inner.entries.clear();
        inner.file.take();
        let _ = fs::write(&self.path, b"");
        reopen_locked(&self.path, &mut inner);
        inner.appends = 0;
    }

    /// 关闭日志文件。
    pub fn close(&self) -> anyhow::Result<()> {
        let mut inner = self.inner.lock();
        inner.file.take();
        Ok(())
    }
}

fn compact_locked(path: &str, inner: &mut Inner) {
    inner.file.take();
    let tmp = format!("{path}.tmp");
    let mut f = match OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&tmp)
    {
        Ok(f) => f,
        Err(_) => {
            reopen_locked(path, inner);
            return;
        }
    };
    let mut buf = Vec::new();
    for e in &inner.entries {
        if let Ok(mut line) = serde_json::to_vec(e) {
            line.push(b'\n');
            buf.extend_from_slice(&line);
        }
    }
    if f.write_all(&buf).is_err() || f.sync_all().is_err() {
        let _ = fs::remove_file(&tmp);
        drop(f);
        reopen_locked(path, inner);
        return;
    }
    drop(f);
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
        reopen_locked(path, inner);
        return;
    }
    reopen_locked(path, inner);
    inner.appends = 0;
}

fn reopen_locked(path: &str, inner: &mut Inner) {
    if let Ok(f) = OpenOptions::new()
        .create(true)
        .write(true)
        .append(true)
        .open(path)
    {
        inner.file = Some(f);
    }
}

fn entry_matches(e: &Entry, search: &str) -> bool {
    if e.message.to_lowercase().contains(search)
        || e.level.to_lowercase().contains(search)
        || e.source.to_lowercase().contains(search)
    {
        return true;
    }
    if let Some(fields) = &e.fields {
        for (k, v) in fields {
            if k.to_lowercase().contains(search) || v.to_lowercase().contains(search) {
                return true;
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// 来源归类 / 噪声过滤
// ---------------------------------------------------------------------------

/// 按日志消息前缀归入来源，供日志页按来源筛选。
pub fn derive_source(msg: &str) -> String {
    if msg == "request" {
        return "http".into();
    }
    if msg.starts_with("做种策略") {
        return "policy".into();
    }
    if msg.starts_with("自动文件管理") {
        return "automove".into();
    }
    if msg.starts_with("PT") || msg.starts_with("保种") {
        return "pt".into();
    }
    if msg.contains("流量") {
        return "traffic".into();
    }
    if msg.starts_with("通知") {
        return "notify".into();
    }
    "app".into()
}

/// 过滤日志页轮询自身产生的请求与静态资源请求，避免日志被刷屏。
pub fn skip_entry(msg: &str, fields: &HashMap<String, String>) -> bool {
    if msg != "request" {
        return false;
    }
    let path = fields.get("path").map(|s| s.as_str()).unwrap_or("");
    if path.contains("/api/logs") || path.contains("/api/notifications") {
        return true;
    }
    if path.contains("/api/") || path.ends_with("/ws") || path.contains("/mcp") {
        return false;
    }
    true
}

// ---------------------------------------------------------------------------
// tracing Layer 接入
// ---------------------------------------------------------------------------

/// 接入 `tracing` 订阅链的日志捕获层：事件照常由其它层输出，同时写入日志存储。
///
/// 级别过滤沿用订阅链上其它 filter（如 `tracing-subscriber` 的 env-filter）；
/// 如需在本层兜底，可用 [`ApplogLayer::with_min_level`] 设置最低级别。
pub struct ApplogLayer {
    store: Arc<Store>,
    min_level: Option<tracing::Level>,
}

impl ApplogLayer {
    pub fn new(store: Arc<Store>) -> Self {
        Self {
            store,
            min_level: None,
        }
    }

    /// 兜底最低级别：低于该级别的事件不捕获。
    pub fn with_min_level(mut self, level: Option<tracing::Level>) -> Self {
        self.min_level = level;
        self
    }
}

impl<S> Layer<S> for ApplogLayer
where
    S: Subscriber,
{
    fn enabled(
        &self,
        meta: &tracing::Metadata<'_>,
        _: tracing_subscriber::layer::Context<'_, S>,
    ) -> bool {
        match self.min_level {
            // tracing::Level 的 Ord 按严重度反向排序，故用 <= 表示「不低于 min」。
            Some(min) => meta.level() <= &min,
            None => true,
        }
    }

    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut visitor = FieldVisitor::default();
        event.record(&mut visitor);
        let mut fields = visitor.fields;
        let message = fields
            .remove("message")
            .unwrap_or_else(|| event.metadata().target().to_string());

        let level = level_name(event.metadata().level());
        let source = derive_source(&message);
        if skip_entry(&message, &fields) {
            return;
        }
        let entry = Entry {
            time: now_millis(),
            level,
            source,
            message,
            fields: if fields.is_empty() { None } else { Some(fields) },
        };
        self.store.append(entry);
    }
}

#[derive(Default)]
struct FieldVisitor {
    fields: HashMap<String, String>,
}

impl tracing::field::Visit for FieldVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.fields.insert(field.name().into(), value.to_string());
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.fields
            .insert(field.name().into(), format!("{value:?}"));
    }

    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        self.fields.insert(field.name().into(), value.to_string());
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.fields.insert(field.name().into(), value.to_string());
    }

    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        self.fields.insert(field.name().into(), value.to_string());
    }
}

fn level_name(level: &tracing::Level) -> String {
    match *level {
        tracing::Level::ERROR => "error".into(),
        tracing::Level::WARN => "warn".into(),
        tracing::Level::INFO => "info".into(),
        _ => "debug".into(),
    }
}

fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "seedark-applog-{}-{:x}",
            tag,
            rand::random::<u64>()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_append_query_and_persistence() {
        let dir = tmp_dir("store");
        let store = open(dir.to_str().unwrap(), 3).unwrap();
        let entries = [
            Entry { level: "info".into(), source: "app".into(), message: "one".into(), time: 1000, ..Default::default() },
            Entry { level: "warn".into(), source: "policy".into(), message: "two".into(), fields: Some(HashMap::from([("rule".into(), "r1".into())])), time: 1001, ..Default::default() },
            Entry { level: "error".into(), source: "http".into(), message: "Three".into(), fields: Some(HashMap::from([("status".into(), "500".into())])), time: 1002, ..Default::default() },
            Entry { level: "info".into(), source: "app".into(), message: "four".into(), time: 1003, ..Default::default() },
        ];
        for e in entries {
            store.append(e);
        }

        let res = store.query(Query::default());
        assert_eq!(res.total, 3);
        assert_eq!(res.items.len(), 3);
        assert_eq!(res.capacity, 3);
        assert_eq!(res.items[0].message, "four");
        assert_eq!(res.items[2].message, "two");
        assert_eq!(res.counts["info"], 1);
        assert_eq!(res.counts["warn"], 1);
        assert_eq!(res.counts["error"], 1);

        let by_level = store.query(Query { level: "warn".into(), ..Default::default() });
        assert_eq!(by_level.total, 1);
        assert_eq!(by_level.items[0].message, "two");
        assert_eq!(by_level.counts["info"], 1);

        let by_source = store.query(Query { source: "http".into(), ..Default::default() });
        assert_eq!(by_source.total, 1);
        assert_eq!(by_source.items[0].message, "Three");

        let by_search = store.query(Query { search: "r1".into(), ..Default::default() });
        assert_eq!(by_search.total, 1);
        assert_eq!(by_search.items[0].message, "two");

        let paged = store.query(Query { limit: 1, offset: 1, ..Default::default() });
        assert_eq!(paged.total, 3);
        assert_eq!(paged.items.len(), 1);
        assert_eq!(paged.items[0].message, "Three");
        store.close().unwrap();

        // 重新打开验证落盘与容量裁剪
        let re = open(dir.to_str().unwrap(), 3).unwrap();
        let r2 = re.query(Query::default());
        assert_eq!(r2.total, 3);
        assert_eq!(r2.items[0].message, "four");
        re.clear();
        let r3 = re.query(Query::default());
        assert_eq!(r3.total, 0);
        assert!(r3.items.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_source_and_skip() {
        assert_eq!(derive_source("request"), "http");
        assert_eq!(derive_source("做种策略执行完成"), "policy");
        assert_eq!(derive_source("自动文件管理完成"), "automove");
        assert_eq!(derive_source("PT 概览"), "pt");
        assert_eq!(derive_source("保种日历"), "pt");
        assert_eq!(derive_source("流量统计"), "traffic");
        assert_eq!(derive_source("通知已发送"), "notify");
        assert_eq!(derive_source("其它"), "app");

        let fields = HashMap::from([("path".into(), "/api/torrents".into())]);
        assert!(!skip_entry("request", &fields));
        let noisy = HashMap::from([("path".into(), "/api/logs".into())]);
        assert!(skip_entry("request", &noisy));
        let static_js = HashMap::from([("path".into(), "/assets/app.js".into())]);
        assert!(skip_entry("request", &static_js));
        let ws = HashMap::from([("path".into(), "/app/ws".into())]);
        assert!(!skip_entry("request", &ws));
        assert!(!skip_entry("其它消息", &HashMap::new()));
    }

    #[test]
    fn test_layer_capture() {
        use tracing_subscriber::prelude::*;
        let dir = tmp_dir("layer");
        let store = Arc::new(open(dir.to_str().unwrap(), 100).unwrap());
        let layer = ApplogLayer::new(store.clone());
        let subscriber = tracing_subscriber::registry().with(layer);

        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!(k = "v", "debug message");
            tracing::info!(component = "tester", paused = 2, "做种策略执行完成");
            tracing::warn!(err = "EOF", "请求失败");
            tracing::info!(method = "GET", path = "/api/torrents", status = 200, "request");
            tracing::info!(method = "GET", path = "/api/logs", status = 200, "request");
            tracing::info!(method = "GET", path = "/assets/app.js", status = 200, "request");
            tracing::info!(method = "GET", path = "/app/ws", status = 101, "request");
        });

        let res = store.query(Query::default());
        // 应捕获：debug、policy、warn、/api/torrents、/app/ws；跳过 /api/logs 与静态资源
        assert_eq!(res.total, 5, "got: {res:?}");

        let mut saw_debug = false;
        let mut saw_policy = false;
        let mut saw_warn = false;
        let mut saw_http = false;
        for e in &res.items {
            match e.message.as_str() {
                "debug message" => saw_debug = e.level == "debug" && e.fields.as_ref().unwrap()["k"] == "v",
                "做种策略执行完成" => {
                    saw_policy = e.source == "policy"
                        && e.fields.as_ref().unwrap()["paused"] == "2"
                        && e.fields.as_ref().unwrap()["component"] == "tester";
                }
                "请求失败" => saw_warn = e.level == "warn" && e.fields.as_ref().unwrap()["err"] == "EOF",
                "request" => {
                    let path = e.fields.as_ref().unwrap()["path"].clone();
                    saw_http = e.source == "http" && (path == "/api/torrents" || path == "/app/ws");
                }
                _ => {}
            }
            assert_ne!(e.fields.as_ref().map(|f| f.get("path").cloned()).flatten(), Some("/api/logs".into()));
            assert_ne!(e.fields.as_ref().map(|f| f.get("path").cloned()).flatten(), Some("/assets/app.js".into()));
        }
        assert!(saw_debug && saw_policy && saw_warn && saw_http);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_layer_respects_min_level() {
        use tracing_subscriber::prelude::*;
        let dir = tmp_dir("level");
        let store = Arc::new(open(dir.to_str().unwrap(), 10).unwrap());
        let layer = ApplogLayer::new(store.clone())
            .with_min_level(Some(tracing::Level::WARN));
        let subscriber = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("hidden info");
            tracing::warn!("visible warn");
        });
        let res = store.query(Query::default());
        assert_eq!(res.total, 1);
        assert_eq!(res.items[0].message, "visible warn");
        let _ = fs::remove_dir_all(&dir);
    }
}
