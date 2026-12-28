//! fnOS 专属：探测下载目录是否存在且当前进程身份可写（提交 c213405）。
//!
//! fnOS 应用改名/升级后运行账号可能变化，旧下载目录 ACL 未授权给新账号，
//! 下载器无法写入。本模块以当前进程身份真实写入一次目录（只创建并立即删除
//! 一个临时文件，不改动目录里的任何已有内容），供前端在宿主目录授权缺失时
//! 实测可写性。通用部署（Docker/Web）不注册本路由，不会带上平台专属行为。
//!
//! 迁移自 Go `internal/platform/fnos/dirprobe.go`。

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::Query;
use axum::http::StatusCode;
use axum::{routing::get, Json, Router};
use libc::{EACCES, EIO, ENOENT, ENOSPC, EROFS};
use serde::Serialize;

use crate::models::ApiResponse;

/// 目录探测结果（与 Go `dirProbeResult` JSON 对齐）。
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct DirProbeResult {
    path: String,
    exists: bool,
    writable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

/// stat 失败原因归类：缺失 / 无权限 / 其它。
fn classify_stat_err(err: &io::Error) -> &'static str {
    match err.raw_os_error() {
        Some(ENOENT) => "enoent",
        Some(EACCES) => "eacces",
        _ => match err.kind() {
            io::ErrorKind::NotFound => "enoent",
            io::ErrorKind::PermissionDenied => "eacces",
            _ => "error",
        },
    }
}

/// 创建临时探测文件失败原因归类：无权限 / 只读文件系统 / 空间不足 / IO 错误 / 其它。
fn classify_create_err(err: &io::Error) -> &'static str {
    match err.raw_os_error() {
        Some(EACCES) => "eacces",
        Some(EROFS) => "erofs",
        Some(ENOSPC) => "enospc",
        Some(EIO) => "eio",
        _ => match err.kind() {
            io::ErrorKind::PermissionDenied => "eacces",
            io::ErrorKind::ReadOnlyFilesystem => "erofs",
            io::ErrorKind::StorageFull => "enospc",
            _ => "error",
        },
    }
}

/// 在目标目录内创建一个 O_EXCL 的临时文件（对齐 Go `os.CreateTemp`），
/// 文件名形如 `.seedark-write-check-{nanos}-{pid}-{attempt}`。
/// 返回文件句柄与临时文件路径，便于调用方清理。
fn create_temp_file(dir: &Path) -> io::Result<(fs::File, std::path::PathBuf)> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut pid = std::process::id();
    for attempt in 0..3 {
        let name = format!(".seedark-write-check-{nanos}-{pid}-{attempt}");
        let candidate = dir.join(&name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((file, candidate)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                pid = pid.wrapping_add(1);
                continue;
            }
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::Other,
        "无法在目录内创建临时探测文件",
    ))
}

/// 以当前进程身份（fnOS 上即应用运行用户）真实写入一次目录，
/// 判断下载目录是否被宿主授权给应用。只创建并立即删除一个临时文件，
/// 不改动目录里的任何已有内容。
pub fn probe_dir_writable(path: &str) -> DirProbeResult {
    let mut res = DirProbeResult {
        path: path.to_string(),
        exists: false,
        writable: false,
        reason: None,
    };

    let st = match fs::metadata(path) {
        Ok(st) => st,
        Err(err) => {
            res.reason = Some(classify_stat_err(&err).to_string());
            return res;
        }
    };

    if !st.is_dir() {
        res.exists = true;
        res.reason = Some("notdir".to_string());
        return res;
    }
    res.exists = true;

    let (file, name) = match create_temp_file(Path::new(path)) {
        Ok(file) => file,
        Err(err) => {
            res.reason = Some(classify_create_err(&err).to_string());
            return res;
        }
    };
    drop(file);
    // 临时文件清理失败不影响探测结论：文件已成功创建即说明可写。
    let _ = fs::remove_file(name);
    res.writable = true;
    res
}

/// fnOS 专属路由（GET /session/check-dir）：探测当前下载目录是否可写。
/// 通用平台不注册该路由。
async fn check_dir(Query(query): Query<HashMap<String, String>>) -> (StatusCode, Json<ApiResponse>) {
    let path = query
        .get("path")
        .map(|v| v.trim())
        .unwrap_or("")
        .to_string();
    if path.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse::error("缺少 path 参数")),
        );
    }
    (
        StatusCode::OK,
        Json(ApiResponse::ok(probe_dir_writable(&path))),
    )
}

/// 装配 fnOS 专属目录探测路由。
pub fn routes() -> Router {
    Router::new().route("/session/check-dir", get(check_dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writable_dir_probes_ok() {
        let dir = std::env::temp_dir().join(format!("seedark-dirprobe-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let got = probe_dir_writable(&dir.to_string_lossy());
        assert!(got.exists && got.writable && got.reason.is_none(), "{got:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_dir_reports_enoent() {
        let missing = std::env::temp_dir().join(format!(
            "seedark-dirprobe-missing-{}",
            std::process::id()
        ));
        let got = probe_dir_writable(&missing.to_string_lossy());
        assert!(!got.exists && !got.writable, "{got:?}");
        assert_eq!(got.reason.as_deref(), Some("enoent"));
    }

    #[test]
    fn regular_file_reports_notdir() {
        let dir = std::env::temp_dir().join(format!("seedark-dirprobe-file-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("file");
        fs::write(&file, b"x").unwrap();
        let got = probe_dir_writable(&file.to_string_lossy());
        assert!(got.exists && !got.writable, "{got:?}");
        assert_eq!(got.reason.as_deref(), Some("notdir"));
        let _ = fs::remove_dir_all(&dir);
    }
}
