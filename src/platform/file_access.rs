//! 「按路径添加种子」「后端建种」的读取策略实现。迁移自 Go `internal/platform/file.go`。

use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;

use crate::platform::FileAccess;

/// 「按路径添加种子」的 .torrent 体积上限（10MB）。
/// 与 REST 上传分支共用同一个值：同一类文件走哪个入口不该有不同上限。
pub const MAX_TORRENT_FILE_SIZE: i64 = 10 << 20;

/// 目标文件超出调用方给定的大小上限
#[derive(Debug, thiserror::Error, Clone, Copy, PartialEq, Eq)]
#[error("文件超过大小上限")]
pub struct ErrFileTooLarge;

/// 文件访问策略实现
pub struct FileAccessImpl {
    enabled: bool,
    prefixes: Vec<String>,
}

/// 构造文件访问策略。
/// enabled=false 时一律拒绝；prefixes 非空时仅允许这些前缀下的文件（含前缀自身）。
pub fn new_file_access(enabled: bool, prefixes: Vec<String>) -> Box<dyn FileAccess> {
    Box::new(FileAccessImpl { enabled, prefixes })
}

impl FileAccess for FileAccessImpl {
    fn enabled(&self) -> bool {
        self.enabled
    }

    fn allow_read(&self, path: &str) -> Result<String, anyhow::Error> {
        let (resolved, meta) = self.resolve(path)?;
        // 只允许普通文件：设备文件（/dev/...）与 fifo 都不应成为读取目标
        if !meta.is_file() {
            anyhow::bail!("种子路径必须是普通文件");
        }
        Ok(resolved)
    }

    fn allow_read_dir(&self, path: &str) -> Result<String, anyhow::Error> {
        let (resolved, meta) = self.resolve(path)?;
        if !meta.is_dir() {
            anyhow::bail!("路径必须是目录");
        }
        Ok(resolved)
    }
}

impl FileAccessImpl {
    /// 公共校验：启用开关、非法字符、路径穿越、符号链接解析、白名单比对
    fn resolve(&self, path: &str) -> Result<(String, std::fs::Metadata), anyhow::Error> {
        if !self.enabled {
            anyhow::bail!("当前部署未启用「按路径读取文件」，请改用文件上传或链接");
        }
        if path.trim().is_empty() {
            anyhow::bail!("路径为空");
        }
        if path.contains('\0') {
            anyhow::bail!("路径含非法字符");
        }
        let clean = clean_path(path);
        // 路径穿越：Clean 之后仍以 .. 开头（如 ../../etc/passwd）
        if clean == ".." || clean.starts_with("../") {
            anyhow::bail!("路径不允许越权访问上级目录");
        }
        // Clean 不解析符号链接：允许目录下放一枚指向 /etc 的软链即可绕过前缀比对，
        // 因此必须先拿到真实路径再判定，并且后续只读这个真实路径。
        let resolved = std::fs::canonicalize(&clean)
            .map_err(|e| anyhow::anyhow!("路径的符号链接无法解析: {e}"))?;
        let resolved_s = resolved.to_string_lossy().into_owned();
        let meta = std::fs::metadata(&resolved).map_err(|e| anyhow::anyhow!("路径不可用: {e}"))?;

        if self.prefixes.is_empty() {
            return Ok((resolved_s, meta));
        }
        for prefix in &self.prefixes {
            // 前缀自身也可能是软链接（宿主常见 /vol -> /mnt/vol），两侧都按真实路径比对
            let p_clean = clean_path(prefix);
            let p = match std::fs::canonicalize(&p_clean) {
                Ok(p) => p,
                Err(_) => continue,
            };
            let p_s = p.to_string_lossy().into_owned();
            if resolved_s == p_s || resolved_s.starts_with(&format!("{p_s}/")) {
                return Ok((resolved_s, meta));
            }
        }
        anyhow::bail!(
            "路径不在允许范围内（仅允许：{}）",
            self.prefixes.join("、")
        );
    }
}

/// 打开白名单内的普通文件，并在同一文件描述符上固定读取目标。
/// 调用方必须使用返回的文件句柄，不得重新按路径打开，否则会重新引入路径替换竞态。
pub fn open_read_file(
    fa: &dyn FileAccess,
    path: &str,
) -> Result<File, anyhow::Error> {
    let target = fa.allow_read(path)?;
    let file = File::open(&target)?;
    let opened = file.metadata()?;
    if !opened.is_file() {
        anyhow::bail!("种子路径必须是普通文件");
    }

    // 复核路径仍在白名单内，并确认它仍指向已打开的文件。
    let verified = fa.allow_read(&target)?;
    let verified_meta = std::fs::metadata(&verified)?;
    if opened.dev() != verified_meta.dev() || opened.ino() != verified_meta.ino() {
        anyhow::bail!("种子文件在校验期间发生变化，请重试");
    }
    Ok(file)
}

/// 走白名单校验后读取文件，并限制体积。
/// 「按路径添加种子」的 REST 与 MCP 两个入口共用，避免白名单与体积两份口径各自演化。
pub fn read_file_capped(
    fa: &dyn FileAccess,
    path: &str,
    max_size: i64,
) -> Result<Vec<u8>, anyhow::Error> {
    if max_size < 0 {
        return Err(ErrFileTooLarge.into());
    }
    let file = open_read_file(fa, path)?;
    let opened = file.metadata()?;
    if opened.len() > max_size as u64 {
        return Err(ErrFileTooLarge.into());
    }

    // Stat 之后文件仍可能增长；多读一个字节即可在不突破上限的前提下识别超限。
    let limit = if max_size < i64::MAX { max_size + 1 } else { max_size };
    let mut buf = Vec::new();
    let mut reader = file.take(limit as u64);
    reader.read_to_end(&mut buf)?;
    if buf.len() as i64 > max_size {
        return Err(ErrFileTooLarge.into());
    }
    Ok(buf)
}

/// Go `filepath.Clean` 的词汇级等价实现（仅 Linux 路径分隔符）。
fn clean_path(p: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for part in p.split('/') {
        match part {
            "" | "." => continue,
            ".." => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    let mut s = out.join("/");
    if p.starts_with('/') {
        s = format!("/{s}");
    }
    if s.is_empty() {
        s = ".".to_string();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_path_basic() {
        assert_eq!(clean_path("/vol1/1000/./photo"), "/vol1/1000/photo");
        assert_eq!(clean_path("/vol1/a/../b"), "/vol1/b");
        assert_eq!(clean_path("a/b/../c"), "a/c");
    }

    #[test]
    fn rejects_symlink_outside_prefix() {
        let root = std::env::temp_dir().join(format!("seedark_fa_{}", std::process::id()));
        let allowed = root.join("allowed");
        let outside = root.join("outside");
        std::fs::create_dir_all(&allowed).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let target = outside.join("secret.torrent");
        std::fs::write(&target, b"secret").unwrap();
        let link = allowed.join("escape.torrent");
        #[cfg(unix)]
        {
            if std::os::unix::fs::symlink(&target, &link).is_err() {
                return; // 符号链接不可用则跳过
            }
        }
        let fa = new_file_access(true, vec![allowed.to_string_lossy().into_owned()]);
        assert!(fa.allow_read(link.to_str().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
