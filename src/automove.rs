//! 自动文件管理：已完成种子按规则移动到目标目录。
//!
//! 迁移自 Go `internal/automove/service.go`：规则按配置顺序命中第一条即返回，
//! 已处理标记去重、目录移动失败只记日志继续，同轮聚合为一条汇总通知，
//! 后台循环通过容量为 1 的信号量防止并发 Tick。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Result;
use tokio::sync::{Semaphore, SemaphorePermit};

use crate::models::{Torrent, Tracker};
use crate::notify;
use crate::rpc::Manager;
use crate::state::{self, AutoMoveRule, Store};

/// 排队中的 Tick 被取消（对应 Go `context.Canceled`）。
#[derive(Debug, thiserror::Error)]
#[error("context canceled")]
pub struct ErrCanceled;

/// 容量为 1 的 Tick 信号量：防止并发 Tick，并允许等待者响应取消。
struct TickSemaphore(Semaphore);

impl TickSemaphore {
    fn new() -> Self {
        Self(Semaphore::new(1))
    }

    /// 等待单个槽位，或在调用方取消时返回。取消的等待者不得占用持有者的槽位。
    async fn acquire(&self, cancel: &Arc<AtomicBool>) -> Result<SemaphorePermit<'_>> {
        tokio::select! {
            permit = self.0.acquire() => {
                if cancel.load(Ordering::Relaxed) {
                    return Err(ErrCanceled.into());
                }
                permit.map_err(anyhow::Error::from)
            }
            _ = cancel_wait(cancel) => Err(ErrCanceled.into()),
        }
    }
}

/// 同一轮里按规则聚合的移动结果，用于生成一条汇总通知。
#[derive(Debug, Default, Clone)]
pub struct MoveBatch {
    /// 规则名称。
    pub rule: String,
    /// 目标目录。
    pub target: String,
    /// 本轮被移动的种子名称。
    pub names: Vec<String>,
}

/// 自动文件管理服务。
pub struct Service {
    manager: Arc<Manager>,
    store: Arc<Store>,
    /// 防止并发 Tick，并允许等待者响应取消。
    sem: TickSemaphore,
    /// 通知中心（可为 None）。
    notifier: Option<Arc<notify::Service>>,
}

impl Service {
    /// 创建自动文件管理服务。
    pub fn new(manager: Arc<Manager>, store: Arc<Store>) -> Self {
        Self {
            manager,
            store,
            sem: TickSemaphore::new(),
            notifier: None,
        }
    }

    /// 注入通知中心（可为 None）。
    pub fn set_notifier(&mut self, notifier: Option<Arc<notify::Service>>) {
        self.notifier = notifier;
    }

    /// 后台循环：每 60s 执行一轮规则匹配。
    pub async fn run(&self, cancel: &Arc<AtomicBool>) {
        tracing::info!("自动文件管理服务已启动");
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        loop {
            if let Err(err) = self.tick_with(cancel).await {
                if !cancel.load(Ordering::Relaxed) {
                    tracing::warn!(err = %err, "自动文件管理：本轮执行失败");
                }
            }
            tokio::select! {
                _ = ticker.tick() => {}
                _ = cancel_wait(cancel) => return,
            }
        }
    }

    /// 执行一轮规则匹配（接口手动触发；无服务级取消信号）。
    pub async fn tick(&self) -> Result<()> {
        let cancel = Arc::new(AtomicBool::new(false));
        self.tick_with(&cancel).await
    }

    /// 执行一轮规则匹配；排队等待与在途 RPC 都响应服务级取消（对齐 Go `Tick(ctx)`）。
    async fn tick_with(&self, cancel: &Arc<AtomicBool>) -> Result<()> {
        let _permit = self.sem.acquire(cancel).await?;

        let st = self.store.get();
        let has_enabled = st.auto_move_rules.iter().any(|r| r.enabled);
        if !has_enabled {
            return Ok(());
        }
        let has_sites = st
            .auto_move_rules
            .iter()
            .any(|r| {
                r.enabled
                    && r.sites
                        .as_ref()
                        .map(|sites| !sites.is_empty())
                        .unwrap_or(false)
            });

        let torrents = self.manager.get_torrents().await?;
        if cancel.load(Ordering::Relaxed) {
            return Err(ErrCanceled.into());
        }
        self.prune_processed(&st, torrents.as_slice());

        let mut moved = 0;
        let mut batches: Vec<MoveBatch> = Vec::new();
        for t in torrents.as_slice() {
            if cancel.load(Ordering::Relaxed) {
                return Err(ErrCanceled.into());
            }
            if !t.is_finished {
                continue;
            }
            if st.processed_moves.contains_key(&t.hash_string) {
                continue;
            }
            // 浅拷贝，避免修改 Trackers 污染 GetTorrents 的共享缓存。
            let mut tt = t.clone();
            // 站点规则需要 Trackers 信息（列表接口不返回，按需拉取详情）。
            // 对齐 Go `len(Trackers) == 0`：缺失与空数组都触发详情拉取。
            if has_sites && fetch_detail(&tt.trackers) {
                if let Ok(detail) = self.manager.get_torrent_detail(tt.id).await {
                    tt.trackers = detail.trackers;
                }
            }
            let rule = match find_rule(&st, &tt) {
                Some(rule) => rule,
                None => continue,
            };
            if tt.download_dir == rule.target_dir {
                // 已在目标目录，直接标记避免重复扫描。
                self.store.persist_update(
                    |st2| {
                        st2.processed_moves
                            .insert(tt.hash_string.clone(), state::now_unix().to_string());
                    },
                    "自动文件管理：已处理标记未能写入状态文件，重启后会重新扫描该种子",
                );
                continue;
            }
            if let Err(err) = self
                .manager
                .set_torrent_location(tt.id, rule.target_dir.clone(), true)
                .await
            {
                tracing::warn!(
                    torrent = %tt.name,
                    to = %rule.target_dir,
                    err = %err,
                    "自动文件管理：移动失败"
                );
                continue;
            }
            self.store.persist_update(
                |st2| {
                    st2.processed_moves
                        .insert(tt.hash_string.clone(), state::now_unix().to_string());
                },
                "自动文件管理：已移动标记未能写入状态文件，重启后会重新扫描该种子",
            );
            moved += 1;

            let matched = batches
                .iter_mut()
                .find(|b| b.rule == rule.name && b.target == rule.target_dir);
            match matched {
                Some(b) => b.names.push(tt.name.clone()),
                None => batches.push(MoveBatch {
                    rule: rule.name.clone(),
                    target: rule.target_dir.clone(),
                    names: vec![tt.name.clone()],
                }),
            }
            tracing::info!(
                torrent = %tt.name,
                to = %rule.target_dir,
                rule = %rule.name,
                "自动文件管理：已移动"
            );
        }
        if moved > 0 {
            tracing::info!(moved = moved, "自动文件管理完成");
        }

        if let Some(notifier) = &self.notifier {
            for b in &batches {
                notifier.add(notify::Notification {
                    level: notify::LEVEL_SUCCESS.to_string(),
                    category: notify::CATEGORY_AUTO_MOVE.to_string(),
                    event: Some("automove.moved".to_string()),
                    title: "自动文件管理：已移动文件".to_string(),
                    message: format!(
                        "规则「{}」已将 {} 个种子移动到 {}",
                        b.rule,
                        b.names.len(),
                        b.target
                    ),
                    params: Some(HashMap::from([
                        ("rule".to_string(), b.rule.clone()),
                        ("target".to_string(), b.target.clone()),
                        ("count".to_string(), b.names.len().to_string()),
                        ("names".to_string(), b.names.join("、")),
                    ])),
                    ..Default::default()
                });
            }
        }
        Ok(())
    }

    /// 清理已不存在种子的已处理标记。
    ///
    /// 标记丢失是安全的：已完成移动的种子下轮会走「已在目标目录」分支被重新标记，
    /// 不会发生二次搬移；而不清理则标记会随种子的增删在状态文件里无限堆积。
    /// 列表为空（异常态）时跳过，避免把全部标记一次性抹掉。
    fn prune_processed(&self, st: &crate::state::State, torrents: &[Torrent]) {
        // 聚合拉取对失败的成员只记日志后跳过（GetTorrents 仍返回 err==nil），
        // 这轮的 live 集合是不全的：按它清理会把那台的移动标记当成「种子已删」抹掉，
        // 而标记没了下轮就会按规则再搬一次。
        if !self.manager.aggregate_errors().is_empty() {
            return;
        }
        let mut live: HashSet<String> = HashSet::with_capacity(torrents.len());
        for t in torrents {
            if !t.hash_string.is_empty() {
                live.insert(t.hash_string.clone());
            }
        }
        if live.is_empty() {
            return;
        }
        let stale = st.processed_moves.keys().any(|k| !live.contains(k));
        if !stale {
            return;
        }
        let mut removed = 0;
        self.store.persist_update(
            |st2| {
                removed = state::prune_hash_map(&mut st2.processed_moves, &live, |k| {
                    (k.to_string(), true)
                });
            },
            "自动文件管理：标记清理未能写入状态文件，标记会在状态文件里继续堆积",
        );
        if removed > 0 {
            tracing::info!(count = removed, "自动文件管理：清理已删除种子的标记");
        }
    }
}

/// 是否需要拉取详情补 Trackers：缺失（`None`）与空数组（`Some([])`）都触发，
/// 对齐 Go `len(Trackers) == 0`。
fn fetch_detail(trackers: &Option<Vec<Tracker>>) -> bool {
    trackers.as_ref().map_or(true, |v| v.is_empty())
}

/// 规则按配置顺序匹配，命中第一条即返回。
fn find_rule<'a>(st: &'a crate::state::State, t: &Torrent) -> Option<&'a AutoMoveRule> {
    for r in &st.auto_move_rules {
        if !r.enabled || r.target_dir.is_empty() {
            continue;
        }
        if match_rule(r, t) {
            return Some(r);
        }
    }
    None
}

fn match_rule(r: &AutoMoveRule, t: &Torrent) -> bool {
    // 名称包含（大小写不敏感）。
    if !r.name_match.is_empty()
        && !t.name.to_lowercase().contains(&r.name_match.to_lowercase())
    {
        return false;
    }
    // 标签（任选其一）：小写化、双向子串，与 seedpolicy 的 matchesAny 口径一致。
    let labels = r.labels.as_deref().unwrap_or(&[]);
    if !labels.is_empty() && !matches_any(labels, &t.labels) {
        return false;
    }
    // 站点（任选其一）：站点名与 announce 主机名互为候选。
    let sites = r.sites.as_deref().unwrap_or(&[]);
    if !sites.is_empty() && !matches_any(sites, &tracker_hosts(t.trackers.as_deref().unwrap_or(&[]))) {
        return false;
    }
    true
}

/// tracker 候选集：汇总 tracker 的站点名与主机名。
/// 空值不放入候选集：双向子串匹配时空串会被任意规则命中。
fn tracker_hosts(trackers: &[Tracker]) -> Vec<String> {
    let mut out = Vec::with_capacity(trackers.len() * 2);
    for tr in trackers {
        let name = if tr.site_name.is_empty() {
            host_of(&tr.announce)
        } else {
            tr.site_name.clone()
        };
        if !name.is_empty() {
            out.push(name);
        }
        let host = host_of(&tr.announce);
        if !host.is_empty() {
            out.push(host);
        }
    }
    out
}

/// 双向子串匹配：规则里写简称（如 m-team）也能命中完整标签 / tracker 主机名，
/// 与 seedpolicy 的 matchesAny 保持同一口径。
fn matches_any(needles: &[String], haystack: &[String]) -> bool {
    for n in needles {
        let nn = n.trim().to_lowercase();
        if nn.is_empty() {
            continue;
        }
        for h in haystack {
            let hh = h.to_lowercase();
            if hh.is_empty() {
                continue;
            }
            if nn == hh || hh.contains(&nn) || nn.contains(&hh) {
                return true;
            }
        }
    }
    false
}

/// 提取 announce 地址的主机名（如 trackers.m-team.cc）。
fn host_of(u: &str) -> String {
    let mut u = u.strip_prefix("https://").unwrap_or(u);
    u = u.strip_prefix("http://").unwrap_or(u);
    u = u.strip_prefix("udp://").unwrap_or(u);
    u = u.strip_prefix("wss://").unwrap_or(u);
    u = u.strip_prefix("ws://").unwrap_or(u);
    if let Some(idx) = u.find('/') {
        u = &u[..idx];
    }
    if let Some(idx) = u.find(':') {
        u = &u[..idx];
    }
    u.to_string()
}

/// 轮询取消标志：取消置位后尽快唤醒等待方。
async fn cancel_wait(cancel: &Arc<AtomicBool>) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn acquire_returns_when_canceled_while_waiting() {
        let sem = Arc::new(TickSemaphore::new());
        // 模拟另一轮 Tick 持有槽位。
        let _holder = sem.0.acquire().await.unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let sem2 = sem.clone();
        let c2 = cancel.clone();
        let task = tokio::spawn(async move { sem2.acquire(&c2).await.map(|_| ()) });
        cancel.store(true, Ordering::Relaxed);

        let err = task.await.unwrap().unwrap_err();
        assert!(err.downcast_ref::<ErrCanceled>().is_some());
        // 持有者仍占着唯一的槽位：被取消的等待者既没占用也没释放它。
        assert_eq!(sem.0.available_permits(), 0);
    }

    #[tokio::test]
    async fn acquire_releases_slot() {
        let sem = TickSemaphore::new();
        let permit = sem.acquire(&Arc::new(AtomicBool::new(false))).await.unwrap();
        assert_eq!(sem.0.available_permits(), 0);
        drop(permit);
        assert_eq!(sem.0.available_permits(), 1);
    }

    #[test]
    fn fetch_detail_missing_or_empty() {
        // 缺失与空数组都要拉详情；已有 tracker 则不拉。
        assert!(fetch_detail(&None));
        assert!(fetch_detail(&Some(vec![])));
        let one = vec![Tracker {
            announce: "http://x/announce".into(),
            id: 1,
            scrape: String::new(),
            site_name: String::new(),
            tier: 0,
        }];
        assert!(!fetch_detail(&Some(one)));
    }

    fn am_torrent(labels: Vec<String>, trackers: Vec<Tracker>) -> Torrent {
        Torrent {
            name: "x".into(),
            labels,
            trackers: Some(trackers),
            ..Default::default()
        }
    }

    fn am_rule(labels: Vec<&str>, sites: Vec<&str>) -> AutoMoveRule {
        AutoMoveRule {
            enabled: true,
            target_dir: "/v".into(),
            labels: Some(labels.iter().map(|s| s.to_string()).collect()),
            sites: Some(sites.iter().map(|s| s.to_string()).collect()),
            ..Default::default()
        }
    }

    #[test]
    fn match_rule_labels_case_insensitive() {
        // 标签大小写不同也应命中。
        let rule = am_rule(vec!["Video"], vec![]);
        let t = am_torrent(vec!["video".into()], vec![]);
        assert!(match_rule(&rule, &t));
    }

    #[test]
    fn match_rule_labels_no_match() {
        let rule = am_rule(vec!["video"], vec![]);
        let t = am_torrent(vec!["movie".into()], vec![]);
        assert!(!match_rule(&rule, &t));
    }

    #[test]
    fn match_rule_sites_bidirectional_substring() {
        // 站点简称通过双向子串命中完整 tracker 主机名。
        let rule = am_rule(vec![], vec!["m-team"]);
        let t = am_torrent(
            vec![],
            vec![Tracker {
                site_name: "trackers.m-team.cc".into(),
                ..Default::default()
            }],
        );
        assert!(match_rule(&rule, &t));
    }

    #[test]
    fn match_rule_site_from_announce_host() {
        // 站点名缺失时从 announce 地址提取主机名参与匹配。
        let rule = am_rule(vec![], vec!["m-team.cc"]);
        let t = am_torrent(
            vec![],
            vec![Tracker {
                announce: "https://trackers.m-team.cc/announce".into(),
                ..Default::default()
            }],
        );
        assert!(match_rule(&rule, &t));
    }

    #[test]
    fn match_rule_site_no_match() {
        let rule = am_rule(vec![], vec!["unknown-site"]);
        let t = am_torrent(
            vec![],
            vec![Tracker {
                site_name: "trackers.m-team.cc".into(),
                ..Default::default()
            }],
        );
        assert!(!match_rule(&rule, &t));
    }

    #[test]
    fn match_rule_empty_tracker_does_not_match_site() {
        // 空 tracker 候选不应被子串匹配误命中。
        let rule = am_rule(vec![], vec!["m-team"]);
        let t = am_torrent(vec![], vec![Tracker::default()]);
        assert!(!match_rule(&rule, &t));
    }

    #[test]
    fn match_rule_blank_labels_do_not_match() {
        // 纯空白标签不构成有效条件，规则不应因此命中任意种子。
        let rule = am_rule(vec!["  "], vec![]);
        let t = am_torrent(vec!["movie".into()], vec![]);
        assert!(!match_rule(&rule, &t));
    }
}
