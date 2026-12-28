//! PT 中心本地持久化：采样高水位、站点归属、保种契约、档案索引。
//!
//! 迁移自 Go `internal/pt/store.go`。三个 JSON 文件 + `vault/` 下的 `.torrent`，
//! 全部原子写、权限 0600（磁力可能带 passkey）。

use crate::pt::types::{Contract, SampleCoverage, VaultEntry, VaultFile};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 采样保留天数：略大于「近 30 天」窗口，留出跨月比对余量。
const SAMPLE_KEEP_DAYS: i64 = 45;
/// 逐次累加能容忍的最大采样间隔（秒）；超过它（服务停过、下载器重启过）不再补这一段。
const INC_MAX_GAP_SECONDS: i64 = 2 * 3600;

// ---------------------------------------------------------------------------
// 采样内部结构
// ---------------------------------------------------------------------------

/// 某一天里各 hash 的实测增量。存在即「算得出」，缺席即「不可比」。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SampleDelta {
    #[serde(rename = "up", default)]
    pub up: i64,
    #[serde(rename = "down", default)]
    pub down: i64,
    /// 当天是否有可比下载读数。老采样只记上传，此时 down 恒为 0 但没有意义。
    #[serde(rename = "downKnown", default)]
    pub down_known: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct SampleDay {
    #[serde(rename = "up", default)]
    up: HashMap<String, i64>,
    #[serde(rename = "down", default, skip_serializing_if = "Option::is_none")]
    down: Option<HashMap<String, i64>>,
    #[serde(rename = "inc", default, skip_serializing_if = "Option::is_none")]
    inc: Option<HashMap<String, SampleDelta>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Counter {
    #[serde(rename = "up", default)]
    up: i64,
    #[serde(rename = "down", default)]
    down: i64,
    #[serde(rename = "at", default)]
    at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct SampleFile {
    #[serde(rename = "days", default)]
    days: HashMap<String, SampleDay>,
    #[serde(rename = "hosts", default, skip_serializing_if = "Option::is_none")]
    hosts: Option<HashMap<String, String>>,
    #[serde(rename = "last", default, skip_serializing_if = "Option::is_none")]
    last: Option<HashMap<String, Counter>>,
    #[serde(rename = "lastAt", default)]
    last_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ContractFile {
    #[serde(rename = "items", default)]
    items: HashMap<String, Contract>,
    #[serde(rename = "updatedAt", default)]
    updated_at: i64,
}

/// 档案内部完整记录（含磁力与留档路径，不直接对外序列化）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VaultRecord {
    #[serde(flatten)]
    pub entry: VaultEntry,
    #[serde(rename = "magnet", default)]
    pub magnet: String,
    #[serde(rename = "torrentPath", default)]
    pub torrent_path: String,
    #[serde(rename = "files", default)]
    pub files: Vec<VaultFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct VaultFileStore {
    #[serde(rename = "records", default)]
    records: Vec<VaultRecord>,
    #[serde(rename = "updatedAt", default)]
    updated_at: i64,
}

// ---------------------------------------------------------------------------
// 今日增量
// ---------------------------------------------------------------------------

/// 今日相对「严格前一自然日」的上传增量。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TodayDelta {
    /// 实例键 -> 增量（仅含可信项）。
    #[serde(rename = "known", default)]
    pub known: HashMap<String, i64>,
    /// 实例键 -> 今日有读数但缺可比基线。
    #[serde(rename = "unknown", default)]
    pub unknown: HashMap<String, bool>,
    /// 实例键 -> 读数回退，不计入。
    #[serde(rename = "rollback", default)]
    pub rollback: HashMap<String, bool>,
    /// 按裸 infohash 聚合的兼容视图。
    #[serde(rename = "hashKnown", default)]
    pub hash_known: HashMap<String, i64>,
    #[serde(rename = "hashUnknown", default)]
    pub hash_unknown: HashMap<String, bool>,
    #[serde(rename = "hashRollback", default)]
    pub hash_rollback: HashMap<String, bool>,
    #[serde(rename = "total", default)]
    pub total: i64,
    #[serde(rename = "hasPrev", default)]
    pub has_prev: bool,
    #[serde(rename = "prevDay", default)]
    pub prev_day: String,
    #[serde(rename = "today", default)]
    pub today: String,
    /// 今日增量来自「采样时逐次累加」而不是与前一日高水位相减。
    #[serde(rename = "bySample", default)]
    pub by_sample: bool,
}

// ---------------------------------------------------------------------------
// 存储
// ---------------------------------------------------------------------------

/// PT 中心本地持久化句柄。
pub struct Store {
    mu: Mutex<Inner>,
    dir: PathBuf,
}

struct Inner {
    sample: SampleFile,
    vault: VaultFileStore,
    contracts: ContractFile,
    last_sample_save: i64,
}

impl Store {
    /// 创建 PT 数据目录（`dataDir/pt` 与 `vault/`），并尽力载入已有文件。
    pub fn new(data_dir: &str) -> Result<Self, String> {
        let dir = PathBuf::from(data_dir).join("pt");
        std::fs::create_dir_all(dir.join("vault")).map_err(|e| format!("创建 PT 数据目录失败: {e}"))?;

        let mut inner = Inner {
            sample: SampleFile::default(),
            vault: VaultFileStore::default(),
            contracts: ContractFile::default(),
            last_sample_save: 0,
        };
        load_sample(&dir, &mut inner);
        load_vault(&dir, &mut inner);
        load_contracts(&dir, &mut inner);
        Ok(Self {
            mu: Mutex::new(inner),
            dir,
        })
    }

    /// 写入 JSON（临时文件 + rename，0600）。
    fn write_json(&self, name: &str, v: &impl Serialize) -> Result<(), String> {
        let data = serde_json::to_vec(v).map_err(|e| e.to_string())?;
        let path = self.dir.join(name);
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, &data).map_err(|e| e.to_string())?;
        let _ = std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o600));
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 把当前快照写入今天的采样（高水位），并按保留窗口清理。
    /// 返回本轮上传高水位实际推进的种子数。
    pub fn record_sample(&self, now: i64, ups: &HashMap<String, i64>, downs: &HashMap<String, i64>) -> i32 {
        let mut inner = self.mu.lock();
        let today = day_key(now);
        let mut last = inner.sample.last.take().unwrap_or_default();
        let day = inner.sample.days.entry(today.clone()).or_default();
        let mut n: i32 = 0;
        for (hash, up) in ups {
            if hash.is_empty() {
                continue;
            }
            match day.up.get(hash) {
                Some(&prev) if *up <= prev => {}
                _ => {
                    day.up.insert(hash.clone(), *up);
                    n += 1;
                }
            }
        }

        // 逐次累加：把「距上次采样涨了多少」当场记进当天增量。
        if !ups.is_empty() {
            let inc = day.inc.get_or_insert_with(HashMap::new);
            for (hash, up) in ups {
                if hash.is_empty() {
                    continue;
                }
                let prev = match last.get(hash) {
                    Some(p) => p,
                    None => continue,
                };
                if *up < prev.up || now - prev.at > INC_MAX_GAP_SECONDS {
                    continue;
                }
                let d = inc.entry(hash.clone()).or_default();
                d.up += up - prev.up;
                if let Some(cur_down) = downs.get(hash) {
                    if *cur_down >= prev.down {
                        d.down += cur_down - prev.down;
                        d.down_known = true;
                    }
                }
            }
            for (hash, up) in ups {
                if hash.is_empty() {
                    continue;
                }
                let mut c = Counter { up: *up, down: 0, at: now };
                if let Some(&cur_down) = downs.get(hash) {
                    c.down = cur_down;
                }
                last.insert(hash.clone(), c);
            }
        }

        if !downs.is_empty() {
            let down_map = day.down.get_or_insert_with(HashMap::new);
            for (hash, d) in downs {
                if hash.is_empty() {
                    continue;
                }
                match down_map.get(hash) {
                    Some(&prev) if *d <= prev => {}
                    _ => {
                        down_map.insert(hash.clone(), *d);
                    }
                }
            }
        }
        inner.sample.last = Some(last);
        inner.sample.last_at = now;

        // 清理超出保留窗口的日期，并丢掉已无采样可依的站点归属。
        let cutoff = day_key(now - SAMPLE_KEEP_DAYS * 86400);
        inner.sample.days.retain(|k, _| k >= &cutoff);
        prune_hosts(&mut inner);
        prune_last(&mut inner, now);

        if now - inner.last_sample_save >= 240 {
            if self.write_json("samples.json", &inner.sample).is_err() {
                tracing::warn!("PT 采样落盘失败");
            } else {
                inner.last_sample_save = now;
            }
        }
        n
    }

    /// 记下「这颗种子属于哪个站」，只记一次（历史归属不随后续规则改名改变）。
    pub fn record_sites(&self, sites: &HashMap<String, String>) {
        if sites.is_empty() {
            return;
        }
        let mut inner = self.mu.lock();
        let hosts = inner.sample.hosts.get_or_insert_with(HashMap::new);
        let mut changed = false;
        for (hash, site) in sites {
            if hash.is_empty() || site.is_empty() || hosts.contains_key(hash) {
                continue;
            }
            hosts.insert(hash.clone(), site.clone());
            changed = true;
        }
        if !changed {
            return;
        }
        let now = now_unix();
        if now - inner.last_sample_save >= 240 {
            if self.write_json("samples.json", &inner.sample).is_err() {
                tracing::warn!("PT 站点归属落盘失败");
            } else {
                inner.last_sample_save = now;
            }
        }
    }

    /// 全部已记录的种子 -> 站点归属（副本，调用方只读）。
    pub fn hosts(&self) -> HashMap<String, String> {
        let inner = self.mu.lock();
        inner.sample.hosts.clone().unwrap_or_default()
    }

    /// 返回该 hash 在窗口内最早一天的上传高水位。ok=false 表示窗口内还没有采样。
    pub fn baseline30(&self, hash: &str, now: i64) -> (i64, Option<i64>, bool) {
        if hash.is_empty() {
            return (0, None, false);
        }
        let inner = self.mu.lock();
        let cutoff = day_key(now - 30 * 86400);
        let today = day_key(now);
        let mut best = String::new();
        for k in inner.sample.days.keys() {
            if k < &cutoff || k > &today {
                continue;
            }
            let has = inner.sample.days[k].up.contains_key(hash);
            if has && (best.is_empty() || k < &best) {
                best = k.clone();
            }
        }
        if best.is_empty() {
            return (0, None, false);
        }
        let v = inner.sample.days[&best].up.get(hash).copied().unwrap_or(0);
        let at = parse_day(&best);
        (v, at, true)
    }

    /// 窗口内全部实例键最早一天的上传高水位（批量版，单次加锁、一次扫描）。
    ///
    /// 与 [`Store::baseline30`] 同口径：保留每个键在窗口内最早出现那天的高水位；
    /// 键缺席时调用方按 `ok=false` 处理。台账行逐条查表，避免 5000 次加锁与逐日扫描。
    pub fn baseline30_map(&self, now: i64) -> HashMap<String, (i64, Option<i64>, bool)> {
        let inner = self.mu.lock();
        let cutoff = day_key(now - 30 * 86400);
        let today = day_key(now);
        let mut keys: Vec<&String> = inner
            .sample
            .days
            .keys()
            .filter(|k| k >= &&cutoff && k <= &&today)
            .collect();
        keys.sort();
        let mut out: HashMap<String, (i64, Option<i64>, bool)> = HashMap::new();
        for k in keys {
            let at = parse_day(k);
            for (hash, up) in &inner.sample.days[k].up {
                if hash.is_empty() {
                    continue;
                }
                // 日期升序，先到的就是最早一天，后续同日/更晚不覆盖。
                out.entry(hash.clone()).or_insert((*up, at, true));
            }
        }
        out
    }

    /// 强制落盘（服务退出或手动采样时调用）。
    pub fn flush(&self) {
        let inner = self.mu.lock();
        if self.write_json("samples.json", &inner.sample).is_err() {
            tracing::warn!("PT 采样落盘失败");
        } else {
            drop(inner);
            let mut inner = self.mu.lock();
            inner.last_sample_save = now_unix();
        }
    }

    // ---------- 保种契约 ----------

    pub fn contract_all(&self) -> HashMap<String, Contract> {
        self.mu.lock().contracts.items.clone()
    }

    pub fn contract_get(&self, hash: &str) -> Option<Contract> {
        self.mu.lock().contracts.items.get(hash).cloned()
    }

    pub fn contract_put(&self, c: Contract) -> Result<(), String> {
        let mut inner = self.mu.lock();
        inner.contracts.items.insert(c.hash.clone(), c);
        inner.contracts.updated_at = now_unix();
        self.write_json("contracts.json", &inner.contracts)
    }

    pub fn contract_delete(&self, hash: &str) -> (bool, Result<(), String>) {
        let mut inner = self.mu.lock();
        if !inner.contracts.items.contains_key(hash) {
            return (false, Ok(()));
        }
        inner.contracts.items.remove(hash);
        inner.contracts.updated_at = now_unix();
        let r = self.write_json("contracts.json", &inner.contracts);
        (r.is_ok(), r)
    }

    // ---------- 采样覆盖与活跃度 ----------

    /// 采样窗口覆盖情况。
    pub fn coverage(&self, now: i64) -> SampleCoverage {
        let inner = self.mu.lock();
        let cutoff = day_key(now - 30 * 86400);
        let today = day_key(now);
        let mut from = String::new();
        for k in inner.sample.days.keys() {
            if k < &cutoff || k > &today {
                continue;
            }
            if from.is_empty() || k < &from {
                from = k.clone();
            }
        }
        let mut days: i32 = 0;
        if !from.is_empty() {
            if let Some(at) = parse_day(&from) {
                days = ((now - at) / 86400) as i32;
            }
            if days > 30 {
                days = 30;
            }
        }
        SampleCoverage {
            days,
            from,
            to: today,
            last_sample: inner.sample.last_at,
            full: days >= 29,
        }
    }

    /// 窗口内每个 hash 最近一次上传增长发生在哪天，以及该 hash 是否在采样里出现过。
    pub fn last_increase_days(&self, now: i64) -> (HashMap<String, String>, HashMap<String, bool>) {
        let inner = self.mu.lock();
        let cutoff = day_key(now - 30 * 86400);
        let today = day_key(now);
        let mut keys: Vec<&String> = inner
            .sample
            .days
            .keys()
            .filter(|k| k >= &&cutoff && k <= &&today)
            .collect();
        keys.sort();

        let mut last: HashMap<String, String> = HashMap::new();
        let mut seen: HashMap<String, bool> = HashMap::new();
        let mut prev: HashMap<String, i64> = HashMap::new();
        for k in keys {
            let day = &inner.sample.days[k];
            for (hash, up) in &day.up {
                match seen.get(hash) {
                    None => {
                        seen.insert(hash.clone(), true);
                        prev.insert(hash.clone(), *up);
                    }
                    Some(_) => {
                        let old = prev.get(hash).copied().unwrap_or(0);
                        if *up > old {
                            last.insert(hash.clone(), k.clone());
                            prev.insert(hash.clone(), *up);
                        }
                    }
                }
            }
        }

        // 下游规则以裸 infohash 查询：多实例同 hash 取任一实例最近一次增长。
        let mut last_by_hash: HashMap<String, String> = HashMap::new();
        for (key, date) in last {
            let base = crate::pt::identity::sample_base_hash(&key);
            match last_by_hash.get(&base) {
                Some(old) if date <= *old => {}
                _ => {
                    last_by_hash.insert(base, date);
                }
            }
        }
        let mut seen_by_hash: HashMap<String, bool> = HashMap::new();
        for (key, ok) in seen {
            if ok {
                seen_by_hash.insert(crate::pt::identity::sample_base_hash(&key), true);
            }
        }
        (last_by_hash, seen_by_hash)
    }

    // ---------- 今日增量 ----------

    pub fn today_delta(&self, now: i64) -> TodayDelta {
        let inner = self.mu.lock();
        let today = day_key(now);
        let prev = day_key(now - 86400);
        let mut d = TodayDelta {
            today,
            prev_day: prev.clone(),
            ..Default::default()
        };
        let today_day = inner.sample.days.get(&d.today);
        let prev_day = inner.sample.days.get(&prev);
        d.has_prev = prev_day.is_some();
        let Some(today_day) = today_day else {
            return d;
        };

        // ① 采样时逐次累加出来的今日增量。
        if let Some(inc) = &today_day.inc {
            for (hash, inc) in inc {
                if hash.is_empty() {
                    continue;
                }
                d.known.insert(hash.clone(), inc.up);
                d.total += inc.up;
                d.by_sample = true;
            }
        }
        // ② 没有累加记录的老样本仍按前一日高水位差。
        for (hash, cur) in &today_day.up {
            if hash.is_empty() {
                continue;
            }
            if let Some(inc) = &today_day.inc {
                if inc.contains_key(hash) {
                    continue;
                }
            }
            let Some(prev_day) = prev_day else {
                d.unknown.insert(hash.clone(), true);
                continue;
            };
            let Some(&base) = prev_day.up.get(hash) else {
                d.unknown.insert(hash.clone(), true);
                continue;
            };
            if cur < &base {
                d.rollback.insert(hash.clone(), true);
                continue;
            }
            let delta = cur - base;
            d.known.insert(hash.clone(), delta);
            d.total += delta;
        }

        d.hash_known = crate::pt::identity::merge_today_by_hash(&d.known);
        d.hash_unknown = crate::pt::identity::merge_bool_by_hash(&d.unknown);
        d.hash_rollback = crate::pt::identity::merge_bool_by_hash(&d.rollback);
        d
    }

    // ---------- 按日增量 ----------

    /// 按 hash 摊开窗口内每天的实测增量。
    pub fn daily_deltas(&self, now: i64, days: i32) -> HashMap<String, HashMap<String, SampleDelta>> {
        self.daily_deltas_until(now, now, days)
    }

    /// 可指定结束日的版本。自定义日期区间时结束日可能早于今天，但存储仍按 now 保留窗口读。
    pub fn daily_deltas_until(&self, _now: i64, end: i64, days: i32) -> HashMap<String, HashMap<String, SampleDelta>> {
        let mut out: HashMap<String, HashMap<String, SampleDelta>> = HashMap::new();
        if days <= 0 {
            return out;
        }
        let inner = self.mu.lock();
        let today = day_key(end);
        let cutoff = day_key(end - (days as i64 - 1) * 86400);
        let mut keys: Vec<&String> = inner
            .sample
            .days
            .keys()
            .filter(|k| k >= &&cutoff && k <= &&today)
            .collect();
        keys.sort();

        for k in keys {
            let day = &inner.sample.days[k];
            // ① 优先用采样时逐次累加的增量。
            if let Some(inc) = &day.inc {
                for (hash, d) in inc {
                    if hash.is_empty() {
                        continue;
                    }
                    out.entry(hash.clone()).or_default().insert(k.clone(), d.clone());
                }
            }
            // ② 老数据仍按高水位差还原；已有 Inc 的 hash 跳过。
            let Some(at) = parse_day(k) else { continue };
            let prev_key = day_key(at - 86400);
            let Some(prev) = inner.sample.days.get(&prev_key) else { continue };
            for (hash, cur) in &day.up {
                if hash.is_empty() {
                    continue;
                }
                if let Some(inc) = &day.inc {
                    if inc.contains_key(hash) {
                        continue;
                    }
                }
                let Some(&base) = prev.up.get(hash) else { continue };
                if cur < &base {
                    continue;
                }
                let mut d = SampleDelta { up: cur - base, down: 0, down_known: false };
                if let Some(cur_down) = day.down.as_ref().and_then(|m| m.get(hash)) {
                    if let Some(&base_down) = prev.down.as_ref().and_then(|m| m.get(hash)) {
                        if cur_down >= &base_down {
                            d.down = cur_down - base_down;
                            d.down_known = true;
                        }
                    }
                }
                out.entry(hash.clone()).or_default().insert(k.clone(), d);
            }
        }
        out
    }

    // ---------- 档案 ----------

    /// 给已留档的记录补删除原因（策略自动删种用）。找不到记录返回 Ok。
    pub fn vault_set_reason(&self, hash: &str, reason: &str, note: &str) -> Result<(), String> {
        let mut inner = self.mu.lock();
        for rec in inner.vault.records.iter_mut() {
            if rec.entry.hash != hash {
                continue;
            }
            rec.entry.reason = reason.to_string();
            rec.entry.reason_note = note.to_string();
            return self.write_json("vault.json", &inner.vault);
        }
        Ok(())
    }

    pub fn vault_put(&self, rec: VaultRecord) -> Result<(), String> {
        let mut inner = self.mu.lock();
        if let Some(existing) = inner.vault.records.iter_mut().find(|r| r.entry.id == rec.entry.id) {
            let mut rec = rec;
            if rec.files.is_empty() && !existing.files.is_empty() {
                rec.files = existing.files.clone();
            }
            if rec.torrent_path.is_empty() && !existing.torrent_path.is_empty() {
                rec.torrent_path = existing.torrent_path.clone();
            }
            if rec.magnet.is_empty() && !existing.magnet.is_empty() {
                rec.magnet = existing.magnet.clone();
            }
            *existing = rec;
            inner.vault.updated_at = now_unix();
            return self.write_json("vault.json", &inner.vault);
        }
        inner.vault.records.push(rec);
        inner.vault.updated_at = now_unix();
        self.write_json("vault.json", &inner.vault)
    }

    pub fn vault_all(&self) -> Vec<VaultRecord> {
        self.mu.lock().vault.records.clone()
    }

    pub fn vault_find(&self, id: &str) -> Option<VaultRecord> {
        self.mu.lock().vault.records.iter().find(|r| r.entry.id == id).cloned()
    }

    pub fn vault_remove(&self, id: &str) -> bool {
        let mut inner = self.mu.lock();
        let Some(idx) = inner.vault.records.iter().position(|r| r.entry.id == id) else {
            return false;
        };
        let path = inner.vault.records[idx].torrent_path.clone();
        inner.vault.records.remove(idx);
        inner.vault.updated_at = now_unix();
        if self.write_json("vault.json", &inner.vault).is_err() {
            tracing::warn!("PT 档案索引落盘失败");
        }
        if !path.is_empty() {
            let _ = std::fs::remove_file(Path::new(&path));
        }
        true
    }

    /// 留档 `.torrent` 的预期路径。只接受规范化的 40/64 位 hex infohash。
    pub fn vault_torrent_path(&self, hash: &str) -> String {
        let h = safe_hash(hash);
        if h.len() != 40 && h.len() != 64 {
            return String::new();
        }
        if h != hash.trim().to_lowercase() {
            return String::new();
        }
        self.dir.join("vault").join(format!("{h}.torrent")).to_string_lossy().into_owned()
    }

    pub fn vault_stats(&self) -> (i32, i64) {
        let inner = self.mu.lock();
        let mut count: i32 = 0;
        let mut bytes: i64 = 0;
        for r in &inner.vault.records {
            count += 1;
            bytes += r.entry.size;
        }
        (count, bytes)
    }
}

// ---------------------------------------------------------------------------
// 载入辅助
// ---------------------------------------------------------------------------

fn load_sample(dir: &Path, inner: &mut Inner) {
    let raw = match std::fs::read(dir.join("samples.json")) {
        Ok(v) => v,
        Err(_) => return,
    };
    let f: SampleFile = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(err = %e, "PT 采样文件解析失败，已从空样本继续");
            return;
        }
    };
    let mut f = f;
    f.hosts.get_or_insert_with(HashMap::new);
    f.last.get_or_insert_with(HashMap::new);
    inner.sample = f;
}

fn load_vault(dir: &Path, inner: &mut Inner) {
    let raw = match std::fs::read(dir.join("vault.json")) {
        Ok(v) => v,
        Err(_) => return,
    };
    let f: VaultFileStore = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(err = %e, "PT 档案索引解析失败，已从空档案继续");
            return;
        }
    };
    inner.vault = f;
}

fn load_contracts(dir: &Path, inner: &mut Inner) {
    let raw = match std::fs::read(dir.join("contracts.json")) {
        Ok(v) => v,
        Err(_) => return,
    };
    let f: ContractFile = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(err = %e, "PT 保种契约文件解析失败，已从空契约继续");
            return;
        }
    };
    inner.contracts = f;
}

// ---------------------------------------------------------------------------
// 时间 / 归一化辅助
// ---------------------------------------------------------------------------

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

fn day_key(t: i64) -> String {
    crate::pt::farm::day_key(t)
}

fn parse_day(key: &str) -> Option<i64> {
    chrono::NaiveDate::parse_from_str(key, "%Y-%m-%d")
        .ok()
        .and_then(|d| {
            chrono::TimeZone::from_local_datetime(
                &chrono::Local,
                &d.and_hms_opt(0, 0, 0).unwrap(),
            )
            .single()
            .map(|dt| dt.timestamp())
        })
}

fn prune_hosts(inner: &mut Inner) {
    let Some(hosts) = inner.sample.hosts.as_mut() else { return };
    if hosts.is_empty() {
        return;
    }
    let mut alive: HashMap<String, bool> = HashMap::new();
    for day in inner.sample.days.values() {
        for hash in day.up.keys() {
            alive.insert(hash.clone(), true);
        }
    }
    hosts.retain(|h, _| alive.contains_key(h));
}

fn prune_last(inner: &mut Inner, now: i64) {
    let Some(last) = inner.sample.last.as_mut() else { return };
    if last.is_empty() {
        return;
    }
    let cutoff = now - 2 * INC_MAX_GAP_SECONDS;
    last.retain(|_, c| c.at >= cutoff);
}

/// 把 infohash 收敛成安全文件名：只保留 hex 字符。
fn safe_hash(hash: &str) -> String {
    hash.trim().to_lowercase().chars().filter(|c| c.is_ascii_hexdigit()).collect()
}

/// 档案按删除时间倒序。
pub fn sort_records_newest(recs: &mut [VaultRecord]) {
    recs.sort_by(|a, b| b.entry.deleted_at.cmp(&a.entry.deleted_at));
}
