//! 站点快照与考核目标的持久化。迁移自 Go `internal/pt/snapstore.go`。
//!
//! 保留策略：每站最多 `MAX_SNAPSHOTS_PER_SITE` 条、超过 `MAX_SNAPSHOT_DAYS` 天的丢弃。

use crate::pt::mpsource::validate_snapshot_full;
use crate::pt::types::{Exam, SiteSnapshot, SnapshotUpdate};
use crate::pt::PtError;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};

pub const MAX_SNAPSHOTS_PER_SITE: usize = 400;
pub const MAX_SNAPSHOT_DAYS: i64 = 180;

/// 快照来源。空串按手工处理（历史数据）。
pub const SNAPSHOT_SOURCE_MANUAL: &str = "manual";
pub const SNAPSHOT_SOURCE_AUTO: &str = "auto";

static SNAPSHOT_ID_SEQ: AtomicI64 = AtomicI64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct SnapshotFile {
    #[serde(rename = "items", default)]
    items: Vec<SiteSnapshot>,
    #[serde(rename = "exams", default)]
    exams: Vec<Exam>,
}

/// 快照/考核落盘句柄。
pub struct SnapStore {
    mu: Mutex<SnapshotFile>,
    dir: PathBuf,
}

impl SnapStore {
    pub fn new(dir: &str) -> Self {
        let dir = PathBuf::from(dir);
        let mut data = SnapshotFile::default();
        if let Ok(raw) = std::fs::read(dir.join("site-snapshots.json")) {
            if let Ok(f) = serde_json::from_slice::<SnapshotFile>(&raw) {
                data = f;
            }
        }
        if data.items.is_empty() {
            data.items = Vec::new();
        }
        if data.exams.is_empty() {
            data.exams = Vec::new();
        }
        let mut migrated = false;
        for (i, it) in data.items.iter_mut().enumerate() {
            if it.uploaded > 0 {
                it.has_uploaded = true;
            }
            if it.id.is_empty() {
                it.id = format!("legacy-{}-{}", it.at, i);
                migrated = true;
            }
        }
        let store = Self {
            mu: Mutex::new(data),
            dir,
        };
        if migrated {
            if let Err(e) = store.save() {
                tracing::warn!(err = %e, "PT 快照 ID 迁移落盘失败");
            }
        }
        store
    }

    fn save(&self) -> Result<(), String> {
        let data = self.mu.lock();
        Self::save_data(&self.dir, &data)
    }

    /// 写盘（调用方已持有锁，或直接传入数据快照）。
    fn save_data(dir: &std::path::Path, data: &SnapshotFile) -> Result<(), String> {
        let raw = serde_json::to_vec(data).map_err(|e| e.to_string())?;
        let path = dir.join("site-snapshots.json");
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, &raw).map_err(|e| e.to_string())?;
        let _ = std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o600));
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn new_snapshot_id(at: i64) -> String {
        let seq = SNAPSHOT_ID_SEQ.fetch_add(1, Ordering::Relaxed);
        format!("snap-{at}-{seq}")
    }

    /// 执行保留策略；调用方必须持锁。
    fn trim_locked(data: &mut SnapshotFile, now: i64) {
        let cutoff = now - MAX_SNAPSHOT_DAYS * 86400;
        let kept: Vec<SiteSnapshot> = data.items.drain(..).filter(|it| it.at >= cutoff).collect();

        let mut by_site: HashMap<String, Vec<SiteSnapshot>> = HashMap::new();
        for it in kept {
            by_site.entry(it.site.clone()).or_default().push(it);
        }
        let mut out: Vec<SiteSnapshot> = Vec::new();
        for list in by_site.values_mut() {
            list.sort_by_key(|it| it.at);
            if list.len() > MAX_SNAPSHOTS_PER_SITE {
                let start = list.len() - MAX_SNAPSHOTS_PER_SITE;
                list.drain(..start);
            }
            out.append(list);
        }
        out.sort_by(|a, b| match b.at.cmp(&a.at) {
            std::cmp::Ordering::Equal => b.id.cmp(&a.id),
            other => other,
        });
        data.items = out;
    }

    /// 登记一条快照，并按保留策略裁剪。写盘失败必须向上返回。
    pub fn add(&self, mut snap: SiteSnapshot) -> Result<SiteSnapshot, String> {
        let mut data = self.mu.lock();
        if snap.at <= 0 {
            snap.at = now_unix();
        }
        if snap.uploaded > 0 {
            snap.has_uploaded = true;
        }
        if snap.id.is_empty() {
            snap.id = Self::new_snapshot_id(snap.at);
        }
        let before: Vec<SiteSnapshot> = data.items.clone();
        data.items.push(snap.clone());
        Self::trim_locked(&mut data, now_unix());
        if let Err(e) = Self::save_data(&self.dir, &data) {
            data.items = before;
            return Err(e);
        }
        Ok(snap)
    }

    /// 以 ID 定位并合并更新一条快照，保留原 ID。
    ///
    /// `upd` 中 `None` 的字段沿用旧值；Source/SourceAt/Domain 是数据源采集元数据，
    /// 手工编辑不覆盖，合并时原样保留。合并结果先过校验，再落盘；写盘失败回滚内存。
    pub fn update(&self, id: &str, upd: &SnapshotUpdate) -> (SiteSnapshot, bool, Result<(), PtError>) {
        let mut data = self.mu.lock();
        let Some(idx) = data.items.iter().position(|it| it.id == id) else {
            return (SiteSnapshot::default(), false, Ok(()));
        };
        let old = data.items[idx].clone();
        let mut merged = old.clone();

        if let Some(v) = &upd.site {
            merged.site = v.clone();
        }
        if let Some(v) = upd.at {
            merged.at = v;
        }
        if let Some(v) = upd.uploaded {
            merged.uploaded = v;
        }
        if let Some(v) = upd.has_uploaded {
            merged.has_uploaded = v;
        }
        if let Some(v) = upd.downloaded {
            merged.downloaded = v;
        }
        if let Some(v) = upd.ratio {
            merged.ratio = v;
        }
        if let Some(v) = upd.bonus {
            merged.bonus = v;
        }
        if let Some(v) = upd.seed_bonus {
            merged.seed_bonus = v;
        }
        if let Some(v) = &upd.level_name {
            merged.level_name = v.clone();
        }
        if let Some(v) = upd.seeding_count {
            merged.seeding_count = v;
        }
        if let Some(v) = upd.seeding_size {
            merged.seeding_size = v;
        }
        if let Some(v) = upd.hnr_unsatisfied {
            merged.hnr_unsatisfied = v;
        }
        if let Some(v) = upd.hnr_pre_warning {
            merged.hnr_pre_warning = v;
        }
        if let Some(v) = upd.last_access_at {
            merged.last_access_at = v;
        }
        if let Some(v) = &upd.note {
            merged.note = v.clone();
        }

        if merged.uploaded > 0 {
            merged.has_uploaded = true;
        }
        if let Err(e) = validate_snapshot_full(&merged, now_unix()) {
            return (old, true, Err(PtError::BadRequest(e)));
        }
        merged.id = id.to_string();
        let old_items = data.items.clone();
        data.items[idx] = merged.clone();
        Self::trim_locked(&mut data, now_unix());
        if let Err(e) = Self::save_data(&self.dir, &data) {
            data.items = old_items;
            return (old, true, Err(PtError::Save(e)));
        }
        (merged, true, Ok(()))
    }

    /// 删除指定 ID。
    pub fn delete_one(&self, id: &str) -> (bool, Result<(), String>) {
        let mut data = self.mu.lock();
        let Some(idx) = data.items.iter().position(|it| it.id == id) else {
            return (false, Ok(()));
        };
        let old_items = data.items.clone();
        data.items.remove(idx);
        if let Err(e) = Self::save_data(&self.dir, &data) {
            data.items = old_items;
            return (true, Err(e));
        }
        (true, Ok(()))
    }

    /// 批量导入，整批一次落盘。
    pub fn add_many(&self, items: Vec<SiteSnapshot>) -> Result<usize, String> {
        let now = now_unix();
        let mut data = self.mu.lock();
        let old_items = data.items.clone();
        let mut items = items;
        for it in items.iter_mut() {
            if it.at <= 0 {
                it.at = now;
            }
            if it.uploaded > 0 {
                it.has_uploaded = true;
            }
            if it.id.is_empty() {
                it.id = Self::new_snapshot_id(it.at);
            }
            data.items.push(it.clone());
        }
        Self::trim_locked(&mut data, now);
        if let Err(e) = Self::save_data(&self.dir, &data) {
            data.items = old_items;
            return Err(e);
        }
        Ok(items.len())
    }

    pub fn all(&self) -> Vec<SiteSnapshot> {
        self.mu.lock().items.clone()
    }

    /// 每站最新一条。
    pub fn latest(&self) -> HashMap<String, SiteSnapshot> {
        let mut out: HashMap<String, SiteSnapshot> = HashMap::new();
        for it in self.mu.lock().items.iter() {
            match out.get(&it.site) {
                Some(cur) if it.at <= cur.at => {}
                _ => {
                    out.insert(it.site.clone(), it.clone());
                }
            }
        }
        out
    }

    pub fn delete_site(&self, site: &str) -> (bool, Result<(), String>) {
        let mut data = self.mu.lock();
        let old_items = data.items.clone();
        let mut hit = false;
        data.items.retain(|it| {
            if it.site == site {
                hit = true;
                false
            } else {
                true
            }
        });
        if !hit {
            return (false, Ok(()));
        }
        if let Err(e) = Self::save_data(&self.dir, &data) {
            data.items = old_items;
            return (true, Err(e));
        }
        (true, Ok(()))
    }

    /// 删除满足条件的所有快照，返回删除条数。
    pub fn delete_where(&self, mut mat: impl FnMut(&SiteSnapshot) -> bool) -> (usize, Result<(), String>) {
        let mut data = self.mu.lock();
        let old_items = data.items.clone();
        let mut removed = 0;
        data.items.retain(|it| {
            if mat(it) {
                removed += 1;
                false
            } else {
                true
            }
        });
        if removed == 0 {
            return (0, Ok(()));
        }
        if let Err(e) = Self::save_data(&self.dir, &data) {
            data.items = old_items;
            return (0, Err(e));
        }
        (removed, Ok(()))
    }

    pub fn exams(&self) -> Vec<Exam> {
        self.mu.lock().exams.clone()
    }

    pub fn put_exam(&self, e: Exam) -> (Exam, Result<(), String>) {
        let mut data = self.mu.lock();
        if let Some(idx) = data.exams.iter().position(|x| x.site == e.site) {
            let old = data.exams[idx].clone();
            data.exams[idx] = e.clone();
            if let Err(err) = Self::save_data(&self.dir, &data) {
                data.exams[idx] = old;
                return (e, Err(err));
            }
            return (e, Ok(()));
        }
        let old_exams = data.exams.clone();
        data.exams.push(e.clone());
        if let Err(err) = Self::save_data(&self.dir, &data) {
            data.exams = old_exams;
            return (e, Err(err));
        }
        (e, Ok(()))
    }

    pub fn delete_exam(&self, site: &str) -> (bool, Result<(), String>) {
        let mut data = self.mu.lock();
        let old_exams = data.exams.clone();
        let mut hit = false;
        data.exams.retain(|e| {
            if e.site == site {
                hit = true;
                false
            } else {
                true
            }
        });
        if !hit {
            return (false, Ok(()));
        }
        if let Err(e) = Self::save_data(&self.dir, &data) {
            data.exams = old_exams;
            return (true, Err(e));
        }
        (true, Ok(()))
    }
}

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("seedark-snap-{tag}-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn snap_store_add_update_delete_roundtrip() {
        let dir = tmp_dir("crud");
        let store = SnapStore::new(dir.to_str().unwrap());
        let saved = store
            .add(SiteSnapshot { site: "SiteA".into(), uploaded: 100, ..Default::default() })
            .expect("add 不应死锁或失败");
        assert!(!saved.id.is_empty());
        assert!(saved.has_uploaded);
        let (upd, ok, err) = store.update(
            &saved.id,
            &SnapshotUpdate {
                site: Some("SiteA".into()),
                uploaded: Some(200),
                ..Default::default()
            },
        );
        assert!(ok && err.is_ok());
        assert_eq!(upd.uploaded, 200);
        assert_eq!(store.all().len(), 1);
        let (del, err) = store.delete_one(&saved.id);
        assert!(del && err.is_ok());
        assert!(store.all().is_empty());
        let (_, err) = store.put_exam(Exam { site: "SiteA".into(), name: "E".into(), ..Default::default() });
        assert!(err.is_ok());
        assert_eq!(store.exams().len(), 1);
        // 重新加载应仍能读到考核
        let store2 = SnapStore::new(dir.to_str().unwrap());
        assert_eq!(store2.exams().len(), 1);
    }

    /// 只带 site/uploaded/bonus 的编辑，不得抹掉 source/sourceAt/domain 及附属计数/等级/备注等旧值。
    #[test]
    fn update_merges_unprovided_fields() {
        let dir = tmp_dir("merge");
        let store = SnapStore::new(dir.to_str().unwrap());
        let now = chrono::Utc::now().timestamp();
        let old = store
            .add(SiteSnapshot {
                site: "kp.m-team.io".into(),
                domain: "kp.m-team.io".into(),
                at: now - 3600,
                source: SNAPSHOT_SOURCE_AUTO.to_string(),
                source_at: now - 7200,
                uploaded: 1_000_000_000,
                downloaded: 200_000_000,
                ratio: 5.0,
                bonus: 120.0,
                seed_bonus: 88.5,
                level_name: "Power User".into(),
                seeding_count: 12,
                seeding_size: 9_000_000_000,
                hnr_unsatisfied: 2,
                hnr_pre_warning: 1,
                last_access_at: now - 1800,
                note: "MoviePilot 自动采集".into(),
                ..Default::default()
            })
            .unwrap();

        let upd = SnapshotUpdate {
            site: Some("open-mirror.net".into()),
            uploaded: Some(1_000_000_000),
            bonus: Some(120.0),
            ..Default::default()
        };
        let (updated, ok, err) = store.update(&old.id, &upd);
        assert!(ok && err.is_ok());
        assert_eq!(updated.site, "open-mirror.net");
        assert_eq!(updated.uploaded, 1_000_000_000);
        assert_eq!(updated.bonus, 120.0);
        // 未提供的元数据与附属字段必须沿用旧值，不能被空值/0 抹掉。
        assert_eq!(updated.source, old.source);
        assert_eq!(updated.source_at, old.source_at);
        assert_eq!(updated.domain, old.domain);
        assert_eq!(updated.seed_bonus, old.seed_bonus);
        assert_eq!(updated.level_name, old.level_name);
        assert_eq!(updated.hnr_unsatisfied, old.hnr_unsatisfied);
        assert_eq!(updated.hnr_pre_warning, old.hnr_pre_warning);
        assert_eq!(updated.seeding_count, old.seeding_count);
        assert_eq!(updated.seeding_size, old.seeding_size);
        assert_eq!(updated.note, old.note);
        assert_eq!(updated.downloaded, old.downloaded);
        assert_eq!(updated.ratio, old.ratio);
        assert_eq!(updated.last_access_at, old.last_access_at);

        // 合并结果必须持久化，重新读取后旧值仍在。
        let got = store.all();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].source, old.source);
        assert_eq!(got[0].domain, old.domain);
        assert_eq!(got[0].seed_bonus, old.seed_bonus);
    }

    /// 显式提交 0 / 空串属于明确覆盖，不得因为「零值」又被旧值顶回去。
    #[test]
    fn update_explicit_zero_overrides() {
        let dir = tmp_dir("zero");
        let store = SnapStore::new(dir.to_str().unwrap());
        let now = chrono::Utc::now().timestamp();
        let old = store
            .add(SiteSnapshot {
                site: "kp.m-team.io".into(),
                at: now - 3600,
                bonus: 120.0,
                seed_bonus: 88.5,
                level_name: "Power User".into(),
                note: "采集备注".into(),
                ..Default::default()
            })
            .unwrap();

        let upd = SnapshotUpdate {
            seed_bonus: Some(0.0),
            level_name: Some(String::new()),
            note: Some(String::new()),
            ..Default::default()
        };
        let (updated, ok, err) = store.update(&old.id, &upd);
        assert!(ok && err.is_ok());
        assert_eq!(updated.seed_bonus, 0.0);
        assert_eq!(updated.level_name, "");
        assert_eq!(updated.note, "");
        // 未提供的 Bonus 仍沿用旧值。
        assert_eq!(updated.bonus, old.bonus);
    }

    /// 编辑不存在的快照：store 层返回 `ok=false`，由服务层转 404。
    #[test]
    fn update_not_found_is_missing() {
        let dir = tmp_dir("missing");
        let store = SnapStore::new(dir.to_str().unwrap());
        let upd = SnapshotUpdate { site: Some("x".into()), ..Default::default() };
        let (_, ok, err) = store.update("nope", &upd);
        assert!(!ok);
        assert!(err.is_ok());
    }
}
