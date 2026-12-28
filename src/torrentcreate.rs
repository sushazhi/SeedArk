//! Go `internal/torrentcreate` 的等价 Rust 迁移。
//!
//! 在后端创建 `.torrent` 文件。相比浏览器端单线程实现，本包利用多线程并行
//! 计算各块 SHA1，对数十 GB 的目录也能在秒级完成。路径合法性（白名单、符号链接
//! 逃逸）由调用方（api 层的宿主 FileAccess 策略）校验，本包只做纯构建。

use std::collections::HashMap;
use std::fs::{self, File};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use thiserror::Error;

// ---------------------------------------------------------------------------
// 资源边界
// ---------------------------------------------------------------------------

/// 单个种子包含的文件数上限，避免目录扫描和元数据无限膨胀。
pub const MAX_SOURCE_FILES: i64 = 10_000;
/// 单个种子的源数据体积上限（8 TiB）。
pub const MAX_SOURCE_BYTES: i64 = 8 << 40;
/// 分片数上限，避免用户指定极小 piece length 后分配过大的索引/哈希数组。
pub const MAX_PIECE_COUNT: i64 = 250_000;

/// 建种错误。
#[derive(Debug, Error, Clone)]
pub enum CreateError {
    #[error("文件数量超过建种上限")]
    TooManyFiles,
    #[error("源数据超过建种体积上限")]
    SourceTooLarge,
    #[error("分片数量超过建种上限，请增大分片大小")]
    TooManyPieces,
    #[error("{0}")]
    Message(String),
}

impl CreateError {
    pub fn too_many_files() -> Self {
        Self::TooManyFiles
    }
    pub fn source_too_large() -> Self {
        Self::SourceTooLarge
    }
    pub fn too_many_pieces() -> Self {
        Self::TooManyPieces
    }
    pub fn message(msg: impl Into<String>) -> Self {
        Self::Message(msg.into())
    }
}

/// 创建种子的元信息选项
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// 种子名；留空时从路径推导（目录取目录名，文件取文件名）
    pub name: String,
    /// 主 tracker announce URL
    pub announce: String,
    /// 多 tracker 分层（外层为 tier，内层为该 tier 的 announce URL）
    pub announce_list: Vec<Vec<String>>,
    /// 备注
    pub comment: String,
    /// 私有种子（禁 DHT/PEX/LPD）
    pub private: bool,
    /// 生成器标识
    pub created_by: String,
    /// HTTP/FTP 种子（url-list）
    pub web_seeds: Vec<String>,
    /// 块大小（字节），取 16KB~16MB 之间的 2 的幂；0 = 按总体积自动推荐
    pub piece_length: i64,
}

#[derive(Debug, Clone)]
struct SourceFile {
    abs: String,
    /// 种子内相对路径，保留原始字节（与 Go `sourceFile.rel` 一致），不做 UTF-8 无损转换。
    rel: Vec<u8>,
    size: i64,
}

#[derive(Debug, Clone)]
struct PieceSegment {
    abs: String,
    offset: i64,
    length: i64,
}

// ---------------------------------------------------------------------------
// bencode 编码
// ---------------------------------------------------------------------------

/// 极简 bencode 取值：支持整数 / 字符串（含原始字节，如 pieces 哈希）/ 列表 / 字典。
#[derive(Debug, Clone)]
enum Bval {
    Int(i64),
    Str(Vec<u8>),
    List(Vec<Bval>),
    Dict(Vec<(String, Bval)>),
}

fn bencode_encode(v: &Bval) -> Vec<u8> {
    let mut buf = Vec::new();
    encode_value(&mut buf, v);
    buf
}

fn encode_value(buf: &mut Vec<u8>, v: &Bval) {
    match v {
        Bval::Int(n) => {
            buf.push(b'i');
            buf.extend_from_slice(n.to_string().as_bytes());
            buf.push(b'e');
        }
        Bval::Str(b) => {
            buf.extend_from_slice(b.len().to_string().as_bytes());
            buf.push(b':');
            buf.extend_from_slice(b);
        }
        Bval::List(items) => {
            buf.push(b'l');
            for item in items {
                encode_value(buf, item);
            }
            buf.push(b'e');
        }
        Bval::Dict(entries) => {
            // 字典键按字节序排序（Bencode 规范要求）。
            let mut keys: Vec<&String> = entries.iter().map(|(k, _)| k).collect();
            keys.sort();
            buf.push(b'd');
            for k in keys {
                let (_, value) = entries.iter().find(|(key, _)| key == k).unwrap();
                encode_value(buf, &Bval::Str(k.as_bytes().to_vec()));
                encode_value(buf, value);
            }
            buf.push(b'e');
        }
    }
}

// ---------------------------------------------------------------------------
// 对外构建入口
// ---------------------------------------------------------------------------

/// 构建 `.torrent`，返回编码结果与种子名。
///
/// progress 以已处理字节数回调（可传 None）；构建取消时返回取消错误。
/// cancel 为 `Arc<AtomicBool>`，置位即取消。
pub fn build(
    root: &str,
    opts: Options,
    progress: Option<Arc<dyn Fn(i64, i64) + Send + Sync>>,
    cancel: Option<&Arc<AtomicBool>>,
) -> Result<(Vec<u8>, String), CreateError> {
    build_with_opener(
        root,
        opts,
        progress,
        cancel,
        Arc::new(|path| File::open(path)),
    )
}

/// 与 [`build`] 相同，但允许调用方为每个源文件提供经过平台策略校验的打开函数。
/// 打开的文件描述符会被 worker 复用；路径不再由哈希 worker 自行重新解析。
pub fn build_with_opener(
    root: &str,
    opts: Options,
    progress: Option<Arc<dyn Fn(i64, i64) + Send + Sync>>,
    cancel: Option<&Arc<AtomicBool>>,
    opener: Arc<dyn Fn(&str) -> std::io::Result<File> + Send + Sync>,
) -> Result<(Vec<u8>, String), CreateError> {
    let root_stat = fs::metadata(root).map_err(|err| {
        CreateError::Message(format!("源路径不可用: {err}"))
    })?;

    let (files, name) = collect_files(root, &root_stat, &opts.name)?;
    if files.is_empty() {
        return Err(CreateError::Message("没有可用的文件".into()));
    }

    let mut total: i64 = 0;
    let mut expected_sizes: HashMap<String, i64> = HashMap::with_capacity(files.len());
    for f in &files {
        if f.size < 0 || f.size > MAX_SOURCE_BYTES - total {
            return Err(CreateError::SourceTooLarge);
        }
        total += f.size;
        expected_sizes.insert(f.abs.clone(), f.size);
    }

    let piece_length = normalize_piece_length(opts.piece_length, total);
    validate_build_limits(total, files.len(), piece_length)?;
    let segments = plan_pieces(&files, total, piece_length);
    let n_pieces = segments.len();

    // 并行哈希：每个块独立读盘（ReadAt，可并发），结果写入各自互不重叠的区间。
    let hashes = Arc::new(Mutex::new(vec![0u8; n_pieces * 20]));
    let processed = Arc::new(AtomicI64::new(0));
    let workers = match thread::available_parallelism() {
        Ok(n) => n.get(),
        Err(_) => 1,
    };
    // 每个 worker 最多分配一个 16 MiB 缓冲区；限制为 4，避免并发建种时
    // 单任务就占用数百 MiB 的临时内存。
    let workers = workers.clamp(1, 4);

    let (tx, rx): (Sender<usize>, Receiver<usize>) = mpsc::channel();
    let rx = Arc::new(Mutex::new(rx));
    let err_slot: Arc<Mutex<Option<CreateError>>> = Arc::new(Mutex::new(None));
    let expected_sizes = Arc::new(expected_sizes);
    let cancel = cancel.cloned();

    let mut handles = Vec::with_capacity(workers);
    for _ in 0..workers {
        let rx = rx.clone();
        let segments = segments.clone();
        let expected_sizes = expected_sizes.clone();
        let opener = opener.clone();
        let err_slot = err_slot.clone();
        let cancel = cancel.clone();
        let hashes_w = hashes.clone();
        let processed = processed.clone();
        handles.push(thread::spawn(move || {
            hash_worker(
                rx,
                segments,
                piece_length,
                hashes_w,
                processed,
                expected_sizes,
                opener,
                cancel,
                err_slot,
            );
        }));
    }
    drop(rx);

    for i in 0..n_pieces {
        if let Some(c) = &cancel {
            if c.load(Ordering::Relaxed) {
                drop(tx);
                for h in handles {
                    let _ = h.join();
                }
                return Err(CreateError::Message("已取消".into()));
            }
        }
        let _ = tx.send(i);
    }
    drop(tx);
    for h in handles {
        let _ = h.join();
    }

    {
        let slot = err_slot.lock().unwrap();
        if let Some(err) = slot.as_ref() {
            return Err(err.clone());
        }
    }

    if let Some(progress) = progress {
        progress(total, total);
    }

    let final_hashes = Arc::try_unwrap(hashes)
        .map_err(|_| CreateError::Message("哈希结果回收失败".into()))?
        .into_inner()
        .map_err(|_| CreateError::Message("哈希结果回收失败".into()))?;
    let info = build_info(&files, &name, piece_length, &final_hashes, &opts);
    let root_dict = build_root_dict(info, &opts);
    Ok((bencode_encode(&root_dict), name))
}

/// 汇总参与建种的文件列表。
///
/// 目录输入：种子名为目录名，文件相对路径含顶层目录（与前端行为一致）；
/// 单文件输入：种子名为文件名。
fn collect_files(
    root: &str,
    root_stat: &fs::Metadata,
    name_override: &str,
) -> Result<(Vec<SourceFile>, String), CreateError> {
    if !root_stat.is_dir() {
        let name = Path::new(root)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = if !name_override.is_empty() {
            name_override.to_string()
        } else {
            name
        };
        return Ok((
            vec![SourceFile {
                abs: root.to_string(),
                rel: name.as_bytes().to_vec(),
                size: root_stat.len() as i64,
            }],
            name,
        ));
    }

    let dir_name = Path::new(root)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = if !name_override.is_empty() {
        name_override.to_string()
    } else {
        dir_name.clone()
    };

    let mut files: Vec<SourceFile> = Vec::new();
    walk_dir(Path::new(root), Path::new(root), dir_name.as_bytes(), &mut files)?;
    if files.len() as i64 >= MAX_SOURCE_FILES {
        return Err(CreateError::TooManyFiles);
    }
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok((files, name))
}

fn walk_dir(
    root: &Path,
    dir: &Path,
    dir_name: &[u8],
    files: &mut Vec<SourceFile>,
) -> Result<(), CreateError> {
    let entries = fs::read_dir(dir).map_err(|err| {
        CreateError::Message(format!("遍历目录失败: {err}"))
    })?;
    for entry in entries {
        let entry = entry.map_err(|err| {
            CreateError::Message(format!("遍历目录失败: {err}"))
        })?;
        let path = entry.path();
        let meta = entry.metadata().map_err(|err| {
            CreateError::Message(format!("遍历目录失败: {err}"))
        })?;
        if meta.is_dir() {
            // 递归按 Path 传递，非 UTF-8 目录名不再经过 to_str().unwrap()。
            walk_dir(root, &path, dir_name, files)?;
            continue;
        }
        // 跳过软链/设备等非常规文件。
        let sym = fs::symlink_metadata(&path)
            .map_err(|err| CreateError::Message(format!("遍历目录失败: {err}")))?;
        if sym.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        if files.len() as i64 >= MAX_SOURCE_FILES {
            return Err(CreateError::TooManyFiles);
        }
        let rel = path
            .strip_prefix(root)
            .map_err(|err| CreateError::Message(format!("遍历目录失败: {err}")))?;
        // 相对路径保留原始字节：目录名 + "/" + 相对路径（对齐 Go `dirName + "/" + rel`）。
        let rel_bytes: Vec<u8> = [dir_name, b"/".as_slice(), rel.as_os_str().as_bytes()]
            .concat();
        files.push(SourceFile {
            abs: path.to_string_lossy().into_owned(),
            rel: rel_bytes,
            size: meta.len() as i64,
        });
    }
    Ok(())
}

/// 在分配分片计划和哈希缓冲区前拒绝超限任务。
fn validate_build_limits(total: i64, file_count: usize, piece_length: i64) -> Result<(), CreateError> {
    if file_count as i64 > MAX_SOURCE_FILES {
        return Err(CreateError::TooManyFiles);
    }
    if total < 0 || total > MAX_SOURCE_BYTES {
        return Err(CreateError::SourceTooLarge);
    }
    if total > 0 {
        if piece_length <= 0 {
            return Err(CreateError::Message("分片大小无效".into()));
        }
        let pieces = (total - 1) / piece_length + 1;
        if pieces > MAX_PIECE_COUNT {
            return Err(CreateError::TooManyPieces);
        }
    }
    Ok(())
}

/// 预先计算每个块的字节段（可能跨文件），使哈希阶段可以乱序并行、
/// 无需在内存中拼接整个数据流。
fn plan_pieces(files: &[SourceFile], total: i64, piece_length: i64) -> Vec<Vec<PieceSegment>> {
    if total == 0 {
        return Vec::new();
    }
    let n_pieces = ((total + piece_length - 1) / piece_length) as usize;
    // 文件起始偏移表（sizes 单调，可二分）
    let mut starts = vec![0i64; files.len()];
    let mut acc = 0i64;
    for (i, f) in files.iter().enumerate() {
        starts[i] = acc;
        acc += f.size;
    }
    let file_at = |global: i64| -> usize {
        let mut lo = 0usize;
        let mut hi = files.len() - 1;
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            if starts[mid] <= global {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        lo
    };
    let mut out: Vec<Vec<PieceSegment>> = Vec::with_capacity(n_pieces);
    for i in 0..n_pieces as i64 {
        let begin = i * piece_length;
        let mut end = begin + piece_length;
        if end > total {
            end = total;
        }
        let mut segs: Vec<PieceSegment> = Vec::new();
        let mut pos = begin;
        while pos < end {
            let fi = file_at(pos);
            let f = &files[fi];
            let file_end = starts[fi] + f.size;
            let mut seg_end = end;
            if file_end < seg_end {
                seg_end = file_end;
            }
            segs.push(PieceSegment {
                abs: f.abs.clone(),
                offset: pos - starts[fi],
                length: seg_end - pos,
            });
            pos = seg_end;
        }
        out.push(segs);
    }
    out
}

/// 消费块序号，读取字节段并计算 SHA1 写入共享结果区（互不重叠，无需加锁）。
#[allow(clippy::too_many_arguments)]
fn hash_worker(
    rx: Arc<Mutex<Receiver<usize>>>,
    segments: Vec<Vec<PieceSegment>>,
    piece_length: i64,
    hashes: Arc<Mutex<Vec<u8>>>,
    processed: Arc<AtomicI64>,
    expected_sizes: Arc<HashMap<String, i64>>,
    opener: Arc<dyn Fn(&str) -> std::io::Result<File> + Send + Sync>,
    cancel: Option<Arc<AtomicBool>>,
    err_slot: Arc<Mutex<Option<CreateError>>>,
) {
    use std::collections::HashMap;
    // 每 worker 维护文件句柄缓存，避免小块高频开关文件。
    let mut open_files: HashMap<String, File> = HashMap::new();

    let mut get_file = |path: &str| -> Result<File, CreateError> {
        if let Some(f) = open_files.get(path) {
            return Ok(f.try_clone().map_err(|err| {
                CreateError::Message(format!("读取 {path} 失败: {err}"))
            })?);
        }
        let f = opener(path).map_err(|err| {
            CreateError::Message(format!("读取 {path} 失败: {err}"))
        })?;
        let info = f.metadata().map_err(|err| {
            CreateError::Message(format!("读取 {path} 失败: {err}"))
        })?;
        if !info.is_file() || info.len() as i64 != expected_sizes.get(path).copied().unwrap_or(-1) {
            return Err(CreateError::Message(
                "源文件在扫描后发生变化，请重新选择".into(),
            ));
        }
        let clone = f.try_clone().map_err(|err| {
            CreateError::Message(format!("读取 {path} 失败: {err}"))
        })?;
        open_files.insert(path.to_string(), f);
        Ok(clone)
    };

    let mut buf = vec![0u8; piece_length as usize];
    while let Ok(idx) = rx.lock().unwrap().recv() {
        if let Some(c) = &cancel {
            if c.load(Ordering::Relaxed) {
                let mut slot = err_slot.lock().unwrap();
                if slot.is_none() {
                    *slot = Some(CreateError::Message("已取消".into()));
                }
                return;
            }
        }
        let mut n = 0i64;
        for seg in &segments[idx] {
            let f = match get_file(&seg.abs) {
                Ok(f) => f,
                Err(err) => {
                    let mut slot = err_slot.lock().unwrap();
                    if slot.is_none() {
                        *slot = Some(err);
                    }
                    return;
                }
            };
            // 对齐 Go `ReadAt` 语义：必须读满 seg.length 字节；短读 / EOF 直接报错，
            // 不能在缺字节的缓冲上算哈希（否则产出静默错误的 piece 摘要）。
            let mut remaining = seg.length;
            let mut off = seg.offset;
            let mut base = n;
            while remaining > 0 {
                let read = match f.read_at(
                    &mut buf[base as usize..(base + remaining) as usize],
                    off as u64,
                ) {
                    Ok(read) => read,
                    Err(err) => {
                        let err = CreateError::Message(format!("读取 {} 失败: {err}", seg.abs));
                        let mut slot = err_slot.lock().unwrap();
                        if slot.is_none() {
                            *slot = Some(err);
                        }
                        return;
                    }
                };
                if read == 0 {
                    // 0 字节读到即 EOF：文件在扫描后被截断，对齐 Go 的 ErrUnexpectedEOF。
                    let err = CreateError::Message(format!(
                        "读取 {} 失败: 源文件在扫描后发生变化或被截断",
                        seg.abs
                    ));
                    let mut slot = err_slot.lock().unwrap();
                    if slot.is_none() {
                        *slot = Some(err);
                    }
                    return;
                }
                base += read as i64;
                off += read as i64;
                remaining -= read as i64;
            }
            n = base;
        }
        let digest = sha1_digest(&buf[..n as usize]);
        {
            let mut h = hashes.lock().unwrap();
            h[idx * 20..idx * 20 + 20].copy_from_slice(&digest);
        }
        processed.fetch_add(n, Ordering::Relaxed);
    }
}

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    use sha1::{Digest, Sha1};
    let mut hasher = Sha1::new();
    hasher.update(data);
    let out = hasher.finalize();
    let mut digest = [0u8; 20];
    digest.copy_from_slice(&out);
    digest
}

/// 组装 info 字典（bencode 字典键需按字典序编码，由编码器保证）。
fn build_info(
    files: &[SourceFile],
    name: &str,
    piece_length: i64,
    hashes: &[u8],
    opts: &Options,
) -> Bval {
    let mut info: Vec<(String, Bval)> = vec![
        ("name".into(), Bval::Str(name.as_bytes().to_vec())),
        ("piece length".into(), Bval::Int(piece_length)),
        ("pieces".into(), Bval::Str(hashes.to_vec())),
    ];
    if opts.private {
        info.push(("private".into(), Bval::Int(1)));
    }
    let is_multi = files.len() > 1
        || (files.len() == 1 && !files[0].rel.is_empty() && contains_slash(&files[0].rel));
    if is_multi {
        let mut file_list: Vec<Bval> = Vec::with_capacity(files.len());
        for f in files {
            let parts: Vec<Bval> = split_rel(&f.rel)
                .into_iter()
                .map(Bval::Str)
                .collect();
            file_list.push(Bval::Dict(vec![
                ("length".into(), Bval::Int(f.size)),
                ("path".into(), Bval::List(parts)),
            ]));
        }
        info.push(("files".into(), Bval::List(file_list)));
    } else if files.len() == 1 {
        info.push(("length".into(), Bval::Int(files[0].size)));
    }
    Bval::Dict(info)
}

fn build_root_dict(info: Bval, opts: &Options) -> Bval {
    let mut root: Vec<(String, Bval)> = vec![
        ("info".into(), info),
        // 固定时间戳：同源数据可复现，且避免无谓的不确定输出。
        ("creation date".into(), Bval::Int(0)),
    ];
    if !opts.announce.is_empty() {
        root.push(("announce".into(), Bval::Str(opts.announce.as_bytes().to_vec())));
    }
    if !opts.announce_list.is_empty() {
        let tiers: Vec<Bval> = opts
            .announce_list
            .iter()
            .map(|tier| {
                Bval::List(
                    tier.iter()
                        .map(|u| Bval::Str(u.as_bytes().to_vec()))
                        .collect(),
                )
            })
            .collect();
        root.push(("announce-list".into(), Bval::List(tiers)));
    }
    if !opts.comment.is_empty() {
        root.push(("comment".into(), Bval::Str(opts.comment.as_bytes().to_vec())));
    }
    if !opts.created_by.is_empty() {
        root.push(("created by".into(), Bval::Str(opts.created_by.as_bytes().to_vec())));
    }
    if !opts.web_seeds.is_empty() {
        let urls: Vec<Bval> = opts
            .web_seeds
            .iter()
            .map(|u| Bval::Str(u.as_bytes().to_vec()))
            .collect();
        root.push(("url-list".into(), Bval::List(urls)));
    }
    Bval::Dict(root)
}

/// 校正块大小：16KB~16MB 之间的 2 的幂；0 = 自动推荐。
fn normalize_piece_length(requested: i64, total: i64) -> i64 {
    const MIN_PIECE: i64 = 16 * 1024;
    const MAX_PIECE: i64 = 16 * 1024 * 1024;
    if requested > 0 {
        // 归整到 2 的幂并夹取范围
        let mut p = MIN_PIECE;
        while p < requested && p < MAX_PIECE {
            p *= 2;
        }
        if p > MAX_PIECE {
            p = MAX_PIECE;
        }
        return p;
    }
    // 与前端 suggestPieceLength 保持一致
    match total {
        t if t < 256 << 20 => 256 * 1024,
        t if t < 1 << 30 => 512 * 1024,
        t if t < 4 << 30 => 1 << 20,
        t if t < 16 << 30 => 4 << 20,
        _ => 16 << 20,
    }
}

fn contains_slash(s: &[u8]) -> bool {
    s.contains(&b'/')
}

fn split_rel(rel: &[u8]) -> Vec<Vec<u8>> {
    rel.split(|&b| b == b'/')
        .filter(|p| !p.is_empty())
        .map(|p| p.to_vec())
        .collect()
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Debug, Clone)]
    enum Dec {
        Int(i64),
        Bytes(Vec<u8>),
        List(Vec<Dec>),
        Map(HashMap<String, Dec>),
    }

    impl Dec {
        fn as_list(&self) -> Option<&[Dec]> {
            match self {
                Dec::List(l) => Some(l),
                _ => None,
            }
        }
    }

    fn decode_value(data: &[u8]) -> (Dec, usize) {
        if data.is_empty() {
            panic!("decode: empty");
        }
        match data[0] {
            b'i' => {
                let end = data.iter().position(|&b| b == b'e').unwrap();
                let n: i64 = std::str::from_utf8(&data[1..end])
                    .unwrap()
                    .parse()
                    .unwrap();
                (Dec::Int(n), end + 1)
            }
            b'l' => {
                let mut out = Vec::new();
                let mut pos = 1usize;
                while pos < data.len() && data[pos] != b'e' {
                    let (v, n) = decode_value(&data[pos..]);
                    out.push(v);
                    pos += n;
                }
                (Dec::List(out), pos + 1)
            }
            b'd' => {
                let mut out = HashMap::new();
                let mut pos = 1usize;
                while pos < data.len() && data[pos] != b'e' {
                    let (kv, n) = decode_value(&data[pos..]);
                    let key = match kv {
                        Dec::Bytes(b) => String::from_utf8_lossy(&b).into_owned(),
                        _ => panic!("decode: key not bytes"),
                    };
                    let (vv, n2) = decode_value(&data[pos + n..]);
                    out.insert(key, vv);
                    pos += n + n2;
                }
                (Dec::Map(out), pos + 1)
            }
            _ => {
                let colon = data.iter().position(|&b| b == b':').unwrap();
                let n: usize = std::str::from_utf8(&data[..colon]).unwrap().parse().unwrap();
                let end = colon + 1 + n;
                (Dec::Bytes(data[colon + 1..end].to_vec()), end)
            }
        }
    }

    fn dec_str(v: &Dec) -> String {
        match v {
            Dec::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
            _ => panic!("not a string: {v:?}"),
        }
    }

    fn dec_map(v: &Dec) -> &HashMap<String, Dec> {
        match v {
            Dec::Map(m) => m,
            _ => panic!("not a map: {v:?}"),
        }
    }

    fn hash_sum(b: &[u8]) -> Vec<u8> {
        sha1_digest(b).to_vec()
    }

    #[test]
    fn test_normalize_piece_length() {
        let cases = [
            (0, 100 << 20, 256 * 1024),
            (20 * 1024, 1, 32 * 1024),
            (1 << 20, 1, 1 << 20),
            (64 << 20, 1, 16 << 20),
            (100 * 1024, 1, 128 * 1024),
        ];
        for (inp, total, want) in cases {
            assert_eq!(normalize_piece_length(inp, total), want, "in={inp}");
        }
    }

    #[test]
    fn test_validate_build_limits() {
        assert!(validate_build_limits(1 << 30, 100, 1 << 20).is_ok());
        assert!(matches!(
            validate_build_limits(1, MAX_SOURCE_FILES as usize + 1, 16 * 1024),
            Err(CreateError::TooManyFiles)
        ));
        assert!(matches!(
            validate_build_limits(MAX_SOURCE_BYTES + 1, 1, 16 * 1024),
            Err(CreateError::SourceTooLarge)
        ));
        assert!(matches!(
            validate_build_limits(
                (MAX_PIECE_COUNT + 1) * (16 * 1024),
                1,
                16 * 1024
            ),
            Err(CreateError::TooManyPieces)
        ));
        assert!(validate_build_limits(1, 1, 0).is_err());
    }

    #[test]
    fn test_build_single_file() {
        let dir = std::env::temp_dir().join(format!("seedark-torrent-{:x}", rand::random::<u64>()));
        fs::create_dir_all(&dir).unwrap();
        let content = b"hello seedark ".repeat(4096); // 57344 字节
        let src = dir.join("sample.bin");
        fs::write(&src, &content).unwrap();

        let (data, name) = build(
            src.to_str().unwrap(),
            Options {
                announce: "http://tracker/announce".into(),
                private: true,
                piece_length: 16384,
                ..Default::default()
            },
            None,
            None,
        )
        .unwrap();
        assert_eq!(name, "sample.bin");

        let (root, _) = decode_value(&data);
        let info = dec_map(dec_map(&root).get("info").unwrap());
        assert_eq!(dec_str(info.get("name").unwrap()), "sample.bin");
        match info.get("length").unwrap() {
            Dec::Int(n) => assert_eq!(*n, content.len() as i64),
            _ => panic!("length not int"),
        }
        match info.get("private").unwrap() {
            Dec::Int(n) => assert_eq!(*n, 1),
            _ => panic!("private not int"),
        }

        let pieces = match info.get("pieces").unwrap() {
            Dec::Bytes(b) => b.clone(),
            _ => panic!("pieces not bytes"),
        };
        let expect_pieces = (content.len() + 16383) / 16384;
        assert_eq!(pieces.len(), expect_pieces * 20);
        assert_eq!(&pieces[..20], &hash_sum(&content[..16384])[..]);
        let last_start = (expect_pieces - 1) * 16384;
        assert_eq!(
            &pieces[(expect_pieces - 1) * 20..],
            &hash_sum(&content[last_start..])[..]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_build_multi_file_cross_piece() {
        let dir = std::env::temp_dir().join(format!("seedark-torrent-{:x}", rand::random::<u64>()));
        let sub = dir.join("bundle");
        fs::create_dir_all(&sub).unwrap();
        let fa = vec![0xAAu8; 20000];
        let fb = vec![0xBBu8; 20000];
        fs::write(sub.join("a.txt"), &fa).unwrap();
        fs::write(sub.join("b.txt"), &fb).unwrap();

        let (data, name) = build(
            sub.to_str().unwrap(),
            Options {
                piece_length: 16384,
                ..Default::default()
            },
            None,
            None,
        )
        .unwrap();
        assert_eq!(name, "bundle");

        let (root, _) = decode_value(&data);
        let info = dec_map(dec_map(&root).get("info").unwrap());
        let files = match info.get("files").unwrap() {
            Dec::List(l) => l,
            _ => panic!("files not list"),
        };
        assert_eq!(files.len(), 2);
        let f0 = dec_map(&files[0]);
        let path0 = match f0.get("path").unwrap() {
            Dec::List(l) => l,
            _ => panic!("path not list"),
        };
        assert_eq!(dec_str(&path0[0]), "bundle");
        assert_eq!(dec_str(&path0[1]), "a.txt");
        match f0.get("length").unwrap() {
            Dec::Int(n) => assert_eq!(*n, 20000),
            _ => panic!("length not int"),
        }

        let pieces = match info.get("pieces").unwrap() {
            Dec::Bytes(b) => b.clone(),
            _ => panic!("pieces not bytes"),
        };
        assert_eq!(pieces.len(), 3 * 20);
        // 块 0：a[0:16384]
        assert_eq!(&pieces[..20], &hash_sum(&fa[..16384])[..]);
        // 块 1：跨文件 a[16384:20000] + b[0:12768]
        let mut piece1 = fa[16384..].to_vec();
        piece1.extend_from_slice(&fb[..12768]);
        assert_eq!(&pieces[20..40], &hash_sum(&piece1)[..]);
        // 块 2：b[12768:20000]
        assert_eq!(&pieces[40..], &hash_sum(&fb[12768..])[..]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_build_announce_list() {
        let dir = std::env::temp_dir().join(format!("seedark-torrent-{:x}", rand::random::<u64>()));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("x.bin");
        fs::write(&src, b"x").unwrap();

        let (data, _) = build(
            src.to_str().unwrap(),
            Options {
                announce: "http://a/announce".into(),
                announce_list: vec![
                    vec!["http://a/announce".into(), "http://b/announce".into()],
                    vec!["http://c/announce".into()],
                ],
                web_seeds: vec!["http://seed/1".into()],
                comment: "测试备注".into(),
                ..Default::default()
            },
            None,
            None,
        )
        .unwrap();

        let (root, _) = decode_value(&data);
        let root_map = dec_map(&root);
        assert_eq!(dec_str(root_map.get("announce").unwrap()), "http://a/announce");
        let tiers = match root_map.get("announce-list").unwrap() {
            Dec::List(l) => l,
            _ => panic!("announce-list not list"),
        };
        assert_eq!(tiers.len(), 2);
        assert_eq!(tiers[0].as_list().unwrap().len(), 2);
        assert_eq!(tiers[1].as_list().unwrap().len(), 1);
        assert_eq!(dec_str(root_map.get("comment").unwrap()), "测试备注");
        let seeds = match root_map.get("url-list").unwrap() {
            Dec::List(l) => l,
            _ => panic!("url-list not list"),
        };
        assert_eq!(seeds.len(), 1);
        assert_eq!(dec_str(&seeds[0]), "http://seed/1");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_opener_rejects_source_changed_after_scan() {
        let dir = std::env::temp_dir().join(format!("seedark-torrent-{:x}", rand::random::<u64>()));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("changing.bin");
        fs::write(&src, b"seedark".repeat(4096)).unwrap();

        // 扫描后把文件截断，再由打开器打开，触发大小校验失败。
        let opener = |path: &str| -> std::io::Result<File> {
            fs::write(path, b"x").unwrap();
            File::open(path)
        };
        let err = build_with_opener(
            src.to_str().unwrap(),
            Options {
                piece_length: 16 * 1024,
                ..Default::default()
            },
            None,
            None,
            Arc::new(opener),
        )
        .unwrap_err();
        match err {
            CreateError::Message(msg) => {
                assert!(msg.contains("源文件在扫描后发生变化"));
            }
            other => panic!("unexpected error: {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn progress_callback_reports_total_and_processed() {
        let dir = std::env::temp_dir().join(format!("seedark-torrent-{:x}", rand::random::<u64>()));
        fs::create_dir_all(&dir).unwrap();
        let content = vec![0x5Cu8; 40_000];
        let src = dir.join("progress.bin");
        fs::write(&src, &content).unwrap();

        let processed = Arc::new(AtomicI64::new(0));
        let total = Arc::new(AtomicI64::new(0));
        let pc = processed.clone();
        let tc = total.clone();
        let progress: Arc<dyn Fn(i64, i64) + Send + Sync> =
            Arc::new(move |p, t| {
                pc.store(p, Ordering::Relaxed);
                tc.store(t, Ordering::Relaxed);
            });

        let (_data, _name) = build(
            src.to_str().unwrap(),
            Options {
                piece_length: 16384,
                ..Default::default()
            },
            Some(progress),
            None,
        )
        .unwrap();

        assert_eq!(total.load(Ordering::Relaxed), content.len() as i64);
        assert_eq!(processed.load(Ordering::Relaxed), content.len() as i64);
        let _ = fs::remove_dir_all(&dir);
    }

    // 非 UTF-8 文件名：种子内相对路径保留原始字节，不做 lossy 替换。
    #[test]
    fn collect_files_keeps_non_utf8_rel_bytes() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let dir = std::env::temp_dir().join(format!("seedark-torrent-{:x}", rand::random::<u64>()));
        fs::create_dir_all(&dir).unwrap();
        let root = dir.join("bundle");
        fs::create_dir_all(&root).unwrap();
        let bad = OsStr::from_bytes(b"file-\xff.bin");
        fs::write(root.join(&bad), b"hello").unwrap();

        let root_stat = fs::metadata(&root).unwrap();
        let (files, name) = collect_files(root.to_str().unwrap(), &root_stat, "").unwrap();
        assert_eq!(name, "bundle");
        assert_eq!(files.len(), 1);
        let want: Vec<u8> = [b"bundle/".as_slice(), bad.as_bytes()].concat();
        assert_eq!(files[0].rel, want);
        let _ = fs::remove_dir_all(&dir);
    }
}