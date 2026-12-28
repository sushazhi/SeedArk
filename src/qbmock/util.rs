//! 通用小工具：参数拆分、标签合并、限速/偏好读取、磁力解析、bencode 哈希。
//!
//! 与 Go 原版 `internal/qbmock` 的同名函数行为对齐。

use chrono::Utc;
use rand::rngs::StdRng;
use rand::{Rng as RandRng, SeedableRng};
use serde_json::Value;

/// 模拟数据用的随机源。无需密码学强度（假 hash、抖动速率），
/// 单独取时间种子以便多次启动看到不同布局。
pub struct Rng {
    inner: StdRng,
}

impl Rng {
    pub fn new() -> Self {
        Self {
            inner: StdRng::from_entropy(),
        }
    }

    /// 等价 Go `rand.Intn(n)`：返回 [0, n)。
    pub fn intn(&mut self, n: i64) -> i64 {
        if n <= 1 {
            return 0;
        }
        RandRng::gen_range(&mut self.inner, 0..n)
    }

    /// 等价 Go `rand.Int63n(n)`：返回 [0, n)。
    pub fn i63n(&mut self, n: i64) -> i64 {
        if n <= 1 {
            return 0;
        }
        RandRng::gen_range(&mut self.inner, 0..n)
    }

    /// 等价 Go `rand.Float64()`：返回 [0, 1)。
    pub fn f64(&mut self) -> f64 {
        RandRng::gen(&mut self.inner)
    }

    /// 别名，保持与调用处一致。
    pub fn f66(&mut self) -> f64 {
        self.f64()
    }
}

impl Default for Rng {
    fn default() -> Self {
        Self::new()
    }
}

// ---- 分隔参数 ----

/// 竖线分隔参数（hashes / removeTrackers urls / filePrio id），结果小写。
pub fn split_pipes<S: AsRef<str>>(s: S) -> Vec<String> {
    let s = s.as_ref();
    if s.is_empty() {
        return Vec::new();
    }
    s.split('|')
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty())
        .collect()
}

/// 换行分隔参数（addTrackers urls / add 的多条 links）。
pub fn split_lines<S: AsRef<str>>(s: S) -> Vec<String> {
    let s = s.as_ref();
    if s.is_empty() {
        return Vec::new();
    }
    s.split('\n')
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// 逗号分隔参数（tags 等），保留大小写。
pub fn split_list<S: AsRef<str>>(s: S) -> Vec<String> {
    let s = s.as_ref();
    if s.is_empty() {
        return Vec::new();
    }
    s.split(',')
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

pub fn merge_tags(cur: Vec<String>, add: Vec<String>) -> Vec<String> {
    let mut seen: std::collections::HashSet<String> = cur.iter().cloned().collect();
    let mut out = cur;
    for t in add {
        if !seen.contains(&t) {
            out.push(t.clone());
            seen.insert(t);
        }
    }
    out
}

pub fn drop_tags(cur: Vec<String>, rm: Vec<String>) -> Vec<String> {
    let rm_set: std::collections::HashSet<String> = rm.iter().cloned().collect();
    cur.into_iter().filter(|t| !rm_set.contains(t)).collect()
}

// ---- 数值/状态小工具 ----

pub fn clamp01(v: f64) -> f64 {
    if v < 0.0 {
        0.0
    } else if v > 1.0 {
        1.0
    } else {
        v
    }
}

pub fn clamp_float(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

/// 停止态命名（5.x stopped* / 4.x paused*）。
pub fn is_stopped_state_name(state: &str) -> bool {
    matches!(state, "stoppedDL" | "stoppedUP" | "pausedDL" | "pausedUP")
}

/// 限速参数：0 表示取消限速（官方语义），-1 全局。解析失败回 -1。
pub fn parse_limit<S: AsRef<str>>(s: S) -> i64 {
    s.as_ref().parse::<i64>().unwrap_or(-1)
}

/// 分享率上限参数（-1 不限 / -2 全局），缺省 fallback。
pub fn parse_limit_f<S: AsRef<str>>(s: S, fallback: f64) -> f64 {
    s.as_ref().parse::<f64>().unwrap_or(fallback)
}

/// 读取 prefs 中的数值（setPreferences 写入的是 float64）。
pub fn pref_int64(prefs: &serde_json::Map<String, Value>, key: &str) -> i64 {
    match prefs.get(key) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or_else(|| {
            n.as_f64().map(|f| f as i64).unwrap_or(0)
        }),
        _ => 0,
    }
}

pub fn pref_bool(prefs: &serde_json::Map<String, Value>, key: &str) -> bool {
    matches!(prefs.get(key), Some(Value::Bool(true)))
}

/// 当前 unix 秒。
pub fn now_unix() -> i64 {
    Utc::now().timestamp()
}

// ---- 随机 / 哈希 ----

/// 生成随机 SID（16 字节十六进制）。
pub fn rand_token() -> String {
    let mut b = [0u8; 16];
    use rand::RngCore;
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

/// 生成 40 位十六进制伪 infohash。
pub fn rand_hex(rng: &mut Rng) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    (0..40)
        .map(|_| DIGITS[rng.intn(16) as usize] as char)
        .collect()
}

/// 在基准速率上下 ±30% 抖动（与 trmock 同口径）。
pub fn jitter(rng: &mut Rng, base: i64) -> i64 {
    if base <= 0 {
        return 0;
    }
    (base as f64 * (0.7 + rng.f64() * 0.6)) as i64
}

/// 标准 SHA-1 摘要十六进制。
pub fn sha1_hex(data: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    let digest = Sha1::digest(data);
    hex::encode(digest)
}

/// 用 sha1 前 40 位十六进制模拟 infohash（mock 无需真实 bencode 解析）。
pub fn content_hash(data: &[u8]) -> String {
    sha1_hex(data)
}

// ---- 磁力链接解析 ----

/// 从磁力链接提取 btih，模拟 libtorrent 将 Base32 BTIH 转为十六进制。
pub fn magnet_hash(link: &str) -> String {
    let Ok(url) = url::Url::parse(link) else {
        return String::new();
    };
    if url.scheme() != "magnet" {
        return String::new();
    }
    for (key, value) in url.query_pairs() {
        if !key.eq_ignore_ascii_case("xt") {
            continue;
        }
        let xt = value.as_ref();
        let lower = xt.to_lowercase();
        let Some(rest) = lower.strip_prefix("urn:btih:") else {
            continue;
        };
        let h = rest.trim();
        if h.len() == 40 && hex::decode(h).is_ok() {
            return h.to_lowercase();
        }
        if h.len() == 32 {
            if let Some(decoded) = base32_decode(&h.to_uppercase()) {
                if decoded.len() == 20 {
                    return hex::encode(decoded);
                }
            }
        }
    }
    String::new()
}

/// 磁力链接的 dn 参数（展示名）。
pub fn magnet_name(link: &str) -> String {
    let Ok(url) = url::Url::parse(link) else {
        return String::new();
    };
    url.query_pairs()
        .find(|(k, _)| k.eq_ignore_ascii_case("dn"))
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

/// RFC 4648 Base32（无填充）解码；非法字符返回 None。
fn base32_decode(input: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut bits: u32 = 0;
    let mut bit_count: u32 = 0;
    let mut out = Vec::with_capacity(input.len() * 5 / 8);
    for c in input.chars() {
        let v = ALPHABET.iter().position(|&a| a == c as u8)?;
        bits = (bits << 5) | v as u32;
        bit_count += 5;
        if bit_count >= 8 {
            bit_count -= 8;
            out.push((bits >> bit_count) as u8);
        }
    }
    Some(out)
}

// ---- 极简 bencode 遍历（仅用于提取顶层 info 字典原始字节）----

/// 计算 .torrent 顶层 info 字典原始字节的 SHA-1（v1 infohash）；
/// 非合法 bencode / 缺少 info 返回空串。
pub fn torrent_file_hash(data: &[u8]) -> String {
    let Some((start, end)) = bencode_dict_value(data, "info") else {
        return String::new();
    };
    sha1_hex(&data[start..end])
}

fn bencode_dict_value(b: &[u8], want: &str) -> Option<(usize, usize)> {
    if b.is_empty() || b[0] != b'd' {
        return None;
    }
    let mut i = 1;
    while i < b.len() && b[i] != b'e' {
        let (key, next) = bencode_bytes(b, i)?;
        i = next;
        let end = bencode_skip(b, i)?;
        if key == want.as_bytes() {
            return Some((i, end));
        }
        i = end;
    }
    None
}

fn bencode_skip(b: &[u8], i: usize) -> Option<usize> {
    if i >= b.len() {
        return None;
    }
    match b[i] {
        b'i' => {
            let mut j = i + 1;
            if j < b.len() && b[j] == b'-' {
                j += 1;
            }
            let digits = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j == digits || j >= b.len() || b[j] != b'e' {
                return None;
            }
            Some(j + 1)
        }
        b'd' | b'l' => {
            let mut inner = i + 1;
            while inner < b.len() && b[inner] != b'e' {
                if b[i] == b'd' {
                    inner = bencode_skip(b, inner)?;
                }
                inner = bencode_skip(b, inner)?;
            }
            if inner >= b.len() {
                return None;
            }
            Some(inner + 1)
        }
        c if c.is_ascii_digit() => {
            let (_, next) = bencode_bytes(b, i)?;
            Some(next)
        }
        _ => None,
    }
}

fn bencode_bytes(b: &[u8], i: usize) -> Option<(&[u8], usize)> {
    let mut j = i;
    while j < b.len() && b[j].is_ascii_digit() {
        j += 1;
    }
    if j == i || j >= b.len() || b[j] != b':' {
        return None;
    }
    let n: usize = std::str::from_utf8(&b[i..j]).ok()?.parse().ok()?;
    if j + 1 + n > b.len() {
        return None;
    }
    Some((&b[j + 1..j + 1 + n], j + 1 + n))
}
