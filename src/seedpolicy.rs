//! 做种策略引擎（对应 Go `internal/seedpolicy`）。
//!
//! 按站点 / 标签 / 名称圈定规则，种子达到分享率 / 做种时长 / 上传量目标后，
//! 由保护栏（guard）做全局安全兜底，命中第一条规则即执行暂停、删除或删种清文件。
//!
//! 行为等价要点：
//! - 只处理已完成、本地无报错、tracker 至少有一次成功 announce 的种子；
//! - 规则阈值可继承所属站点的 SiteProfile（规则自身填了值则规则优先）；
//! - 保护栏关闭时只写预览记录，不落已处理标记；
//! - 动作白名单：未知动作绝不落入删除分支；
//! - 失败项不写已处理标记，留待下轮重试；
//! - 后台定时 tick 与「立即执行」接口通过信号量串行化；
//! - 已删除种子的已处理标记会在每轮评估后清理，避免状态文件无限膨胀。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Error as AnyError, Result as AnyResult};
use async_trait::async_trait;
use serde::Serialize;
use tokio::sync::{Semaphore, SemaphorePermit, watch};

use crate::models::{tracker, Torrent};
use crate::notify;
use crate::rpc;
use crate::state;

/// 执行记录 / 预览记录保留上限。
const LOG_LIMIT: usize = 200;
const GIB_BYTES: i64 = 1 << 30;

/// 排队中的执行被取消（对应 Go `context.Canceled`）。
#[derive(Debug, thiserror::Error)]
#[error("context canceled")]
pub struct ErrCanceled;

/// 删种前留档能力（由 `pt::Service` 实现）。
///
/// 用 trait 而不是直接依赖 PT 包：做种策略不必为「留档」把整个 PT 中心拖进来，
/// 单测也能塞假实现。
#[async_trait]
pub trait Archiver: Send + Sync + 'static {
    /// 记录删除原因。`reason` 为策略来源（如 "policy"），`note` 为规则名。
    async fn capture_reason(&self, id: i64, reason: &str, note: &str) -> AnyResult<()>;
}

/// 做种策略服务：按站点维度的分享率 / 做种时长目标，达标后暂停或删除种子。
pub struct Service {
    manager: Arc<rpc::Manager>,
    store: Arc<state::Store>,
    /// 删种前留档（可选）。做种策略是唯一会批量删种的地方，不留档就等于把
    /// 「删除后悔药」在损失最大的场景里关掉了。
    archiver: Option<Box<dyn Archiver>>,
    /// 通知中心（可选）。
    notifier: Option<Arc<notify::Service>>,
    /// 串行化一轮执行：后台定时 tick 与「立即执行」接口可能同时触发，
    /// 并发跑会让同一批种子被下发两次删除、已处理标记互相覆盖。
    tick_sem: Semaphore,
}

impl Service {
    /// 创建做种策略服务。
    pub fn new(manager: Arc<rpc::Manager>, store: Arc<state::Store>) -> Self {
        Self {
            manager,
            store,
            archiver: None,
            notifier: None,
            tick_sem: Semaphore::new(1),
        }
    }

    /// 注入留档能力（在 PT 服务建好之后调用；传 `None` 关闭留档）。
    pub fn set_archiver(&mut self, archiver: Option<Box<dyn Archiver>>) {
        self.archiver = archiver;
    }

    /// 注入通知中心（传 `None` 关闭通知）。
    pub fn set_notifier(&mut self, notifier: Option<Arc<notify::Service>>) {
        self.notifier = notifier;
    }

    /// 后台循环：每 60 秒评估一轮，直到收到关闭信号。
    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) {
        tracing::info!("做种策略服务已启动");
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            if let Err(err) = self.tick_with(Some(&mut shutdown)).await {
                if !shutdown.has_changed().unwrap_or(false) {
                    tracing::warn!(err = %err, "做种策略：本轮执行失败");
                }
            }
            tokio::select! {
                _ = shutdown.changed() => return,
                _ = tick.tick() => {}
            }
        }
    }

    /// 执行一轮策略评估（接口手动触发；无服务级取消信号）。
    /// 列表接口已带 trackerStats，站点判定无需逐种拉详情。
    pub async fn tick(&self) -> AnyResult<Result> {
        self.tick_with(None).await
    }

    /// 执行一轮策略评估；排队等待可响应服务退出（对齐 Go `acquireTick(ctx)`）。
    async fn tick_with(&self, cancel: Option<&mut watch::Receiver<bool>>) -> AnyResult<Result> {
        let _permit = self.acquire_tick(cancel).await?;
        let (plan, torrents) = self.plan().await?;
        let mut result = Result {
            matched: plan.len() as i32,
            ..Default::default()
        };
        // 只取一次状态快照，供保护栏判断与预览落盘复用，避免对同一份状态多次 JSON 深拷贝。
        let st = self.store.get();
        // 预览路径不写状态，清理已删除种子的已处理标记只能在这里做。
        if !self.prune_processed(&st, torrents.as_slice()) {
            result.persist_failed = true;
        }
        if plan.is_empty() {
            return Ok(result);
        }
        if !st.seed_policy_guard.enforce {
            result.previewed = plan.len() as i32;
            if !self.persist_preview(&plan, &st) {
                result.persist_failed = true;
            }
            return Ok(result);
        }
        self.execute(&plan, &mut result).await;
        Ok(result)
    }

    /// 只读评估：返回当前已达标且尚未被策略处理的种子，不执行动作、不落盘。
    /// 返回值第二项为保护栏开关（`true` 时执行 [`Service::tick`] 会真正动作），
    /// 供调用方一并展示。
    pub async fn preview(&self) -> AnyResult<(Vec<PlanEntry>, bool)> {
        let (plan, _) = self.plan().await?;
        let entries = plan
            .iter()
            .map(|it| PlanEntry {
                torrent_id: it.torrent.id,
                torrent_name: it.torrent.name.clone(),
                hash: it.torrent.hash_string.clone(),
                site: it.site.clone(),
                rule: it.rule.name.clone(),
                action: it.rule.action.clone(),
                reason: it.reason.clone(),
            })
            .collect();
        let enforce = self.store.get().seed_policy_guard.enforce;
        Ok((entries, enforce))
    }

    /// 等待单轮执行槽；等待期间可响应服务退出。
    async fn acquire_tick(
        &self,
        cancel: Option<&mut watch::Receiver<bool>>,
    ) -> AnyResult<SemaphorePermit<'_>> {
        match cancel {
            Some(rx) => tokio::select! {
                permit = self.tick_sem.acquire() => permit.map_err(anyhow::Error::from),
                _ = rx.changed() => Err(ErrCanceled.into()),
            },
            None => {
                let permit = match self.tick_sem.try_acquire() {
                    Ok(p) => p,
                    Err(_) => self.tick_sem.acquire().await?,
                };
                Ok(permit)
            }
        }
    }

    /// 计算当前已达标且未处理的种子清单（不执行、不落盘）。
    /// 同时返回本轮拉到的全量种子列表，供 [`Self::prune_processed`] 清理失效标记用。
    async fn plan(&self) -> AnyResult<(Vec<PlanItem>, Arc<Vec<Torrent>>)> {
        let st = self.store.get();
        let rules: Vec<state::SeedPolicyRule> = enabled_rules(&st.seed_policy_rules);
        if rules.is_empty() {
            return Ok((Vec::new(), Arc::new(Vec::new())));
        }
        // 动作按 ID 批量下发，必须用最新列表：缓存里已被用户删掉的种子会让整批 RPC 失败。
        let torrents = match self.manager.get_torrents_fresh().await {
            Ok(t) => t,
            Err(err) => {
                tracing::warn!(err = %err, "做种策略：获取种子列表失败");
                return Err(err);
            }
        };
        // 站点规则用中文名选站（与侧边栏 / 自动文件管理同一口径），但列表接口只带
        // trackerStats 主机名，站点名在详情的 trackers 里；这里复用同一份站点映射一次
        // RPC 取全量，失败则退回仅按主机名匹配。
        let mut site_names: HashMap<i64, Vec<String>> = HashMap::new();
        if needs_sites(&st, &rules) {
            match self.manager.get_torrent_sites().await {
                Ok(m) => site_names = m,
                Err(err) => tracing::warn!(
                    err = %err,
                    "做种策略：获取站点列表失败，本轮仅按 tracker 主机名匹配"
                ),
            }
        }
        let mut plan = Vec::new();
        for t in torrents.as_slice() {
            let Some(mut item) = evaluate(&st, &rules, t, &site_names) else {
                continue;
            };
            if st
                .processed_policy
                .contains_key(&state::policy_key(&item.rule.id, &t.hash_string))
            {
                continue;
            }
            // 命中项的种子以本轮拉到的对象为准（evaluate 内部已 clone 过一份）。
            item.torrent = t.clone();
            plan.push(item);
        }
        Ok((plan, torrents))
    }

    /// 清理已不存在种子的已处理标记。
    ///
    /// 标记只对仍存在的种子有意义：种子被删除后标记再无读者，不清会在状态文件里
    /// 随增删无限堆积（每次落盘都要重写全表）。暂停类种子的标记仍在 live 集合中，
    /// 不受影响。列表为空（异常态）时不清理，避免把全部标记一次性抹掉。
    /// 返回 `false` 表示清理结果未能落盘（标记继续堆积，不影响判定正确性）。
    fn prune_processed(&self, st: &state::State, torrents: &[Torrent]) -> bool {
        // 聚合拉取对失败的成员只记日志后跳过（aggregate_torrents 仍返回 err==nil），
        // 这轮的 live 集合是不全的：按它清理会把那台的标记当成「种子已删」抹掉。
        if !self.manager.aggregate_errors().is_empty() {
            return true;
        }
        let mut live: HashSet<String> = HashSet::new();
        for t in torrents {
            if !t.hash_string.is_empty() {
                live.insert(t.hash_string.clone());
            }
        }
        if live.is_empty() {
            return true;
        }
        let mut stale = false;
        for k in st.processed_policy.keys() {
            let (h, ok) = state::policy_key_hash(k);
            if ok && !live.contains(&h) {
                stale = true;
                break;
            }
        }
        if !stale {
            return true;
        }
        let mut removed = 0;
        let persisted = self.store.persist_update(
            |st2| {
                removed = state::prune_hash_map(&mut st2.processed_policy, &live, |k| {
                    state::policy_key_hash(k)
                });
            },
            "做种策略：已删除种子的标记清理未能写入状态文件",
        );
        if removed > 0 {
            tracing::info!(count = removed, "做种策略：清理已删除种子的已处理标记");
        }
        persisted
    }

    /// 按规则分组批量下发动作；失败项不落已处理标记，留待下轮重试。
    async fn execute(&self, plan: &[PlanItem], result: &mut Result) {
        let mut by_rule: HashMap<String, Vec<&PlanItem>> = HashMap::new();
        for it in plan {
            by_rule.entry(it.rule.id.clone()).or_default().push(it);
        }
        for items in by_rule.values() {
            let rule = &items[0].rule;
            let ids: Vec<i64> = items.iter().map(|it| it.torrent.id).collect();
            // 动作白名单：未知取值绝不落入删除分支。手改状态文件或历史遗留的
            // 笔误动作（曾按「非 pause 即删除」处理）会因此变成删种事故。
            let action_err: Option<AnyError> = match rule.action.as_str() {
                state::POLICY_ACTION_PAUSE => self.manager.stop_torrents(ids).await.err(),
                state::POLICY_ACTION_DELETE => {
                    self.archive(items, rule).await;
                    self.manager.remove_torrents(ids, false).await.err()
                }
                state::POLICY_ACTION_DELETE_DATA => {
                    self.archive(items, rule).await;
                    self.manager.remove_torrents(ids, true).await.err()
                }
                _ => {
                    result.failed += items.len() as i32;
                    tracing::warn!(
                        rule = %rule.name,
                        action = %rule.action,
                        "做种策略：规则动作无法识别，本轮跳过"
                    );
                    continue;
                }
            };
            if let Some(err) = action_err {
                result.failed += items.len() as i32;
                tracing::warn!(
                    rule = %rule.name,
                    action = %rule.action,
                    err = %err,
                    "做种策略：动作失败"
                );
                continue;
            }
            if rule.action == state::POLICY_ACTION_PAUSE {
                result.paused += items.len() as i32;
            } else {
                result.deleted += items.len() as i32;
            }
            if !self.record(items, false) {
                result.persist_failed = true;
            }
            self.notify(rule, items.len());
        }
        if result.paused + result.deleted > 0 {
            tracing::info!(
                paused = result.paused,
                deleted = result.deleted,
                "做种策略执行完成"
            );
        }
    }

    /// 删种前逐颗留档，原因记为 policy + 规则名。
    /// 失败只记日志、不阻断删除：这与手动删种的既定策略一致（留档是保险，
    /// 不是删除的前置条件），而且在这里硬失败会让「该删的没删」把策略卡死。
    async fn archive(&self, items: &[&PlanItem], rule: &state::SeedPolicyRule) {
        let Some(archiver) = &self.archiver else {
            return;
        };
        for it in items {
            if let Err(err) = archiver
                .capture_reason(it.torrent.id, "policy", &rule.name)
                .await
            {
                tracing::warn!(
                    rule = %rule.name,
                    torrent = %it.torrent.name,
                    err = %err,
                    "做种策略：留档失败（继续删除）"
                );
            }
        }
    }

    /// 写入已处理标记与执行记录。返回 `false` 表示落盘失败：
    /// 标记丢失会让重启后的下一轮把已处置的种子当成未处理，重复执行动作。
    fn record(&self, items: &[&PlanItem], dry_run: bool) -> bool {
        if items.is_empty() {
            return true;
        }
        let now = state::now_unix();
        let mut logs: Vec<state::SeedPolicyLog> = Vec::with_capacity(items.len());
        for it in items {
            logs.push(state::SeedPolicyLog {
                time: now,
                rule: it.rule.name.clone(),
                torrent: it.torrent.name.clone(),
                site: it.site.clone(),
                action: it.rule.action.clone(),
                reason: it.reason.clone(),
                dry_run,
            });
            // 命令行部署看不到界面，删除 / 暂停必须能从 journal 里追溯原因。
            tracing::info!(
                rule = %it.rule.name,
                action = %it.rule.action,
                torrent = %it.torrent.name,
                site = %it.site,
                reason = reason_text(&it.reason),
                dry_run = dry_run,
                "做种策略"
            );
        }
        self.store.persist_update(
            |st| {
                for it in items {
                    st.processed_policy.insert(
                        state::policy_key(&it.rule.id, &it.torrent.hash_string),
                        now.to_string(),
                    );
                }
                st.seed_policy_logs =
                    append_logs(std::mem::take(&mut st.seed_policy_logs), logs, dry_run);
            },
            "做种策略：已处理标记与执行记录未能写入状态文件，重启后可能重复执行动作",
        )
    }

    /// 预览只刷新待办清单，不落已处理标记。
    /// 未开启自动执行时每分钟都会评估一轮，清单未变则不写盘。
    /// `st` 为调用方已取的状态快照，复用其 `seed_policy_logs` 避免再次深拷贝。
    /// 返回 `false` 表示待办清单未能落盘。
    fn persist_preview(&self, plan: &[PlanItem], st: &state::State) -> bool {
        let now = state::now_unix();
        let mut logs: Vec<state::SeedPolicyLog> = Vec::with_capacity(plan.len());
        for it in plan {
            logs.push(state::SeedPolicyLog {
                time: now,
                rule: it.rule.name.clone(),
                torrent: it.torrent.name.clone(),
                site: it.site.clone(),
                action: it.rule.action.clone(),
                reason: it.reason.clone(),
                dry_run: true,
            });
        }
        if preview_equal(&st.seed_policy_logs, &logs) {
            return true;
        }
        self.store.persist_update(
            |st| {
                st.seed_policy_logs =
                    append_logs(std::mem::take(&mut st.seed_policy_logs), logs, true);
            },
            "做种策略：待办清单未能写入状态文件",
        )
    }

    /// 按规则分组下发后的通知（可选）。
    fn notify(&self, rule: &state::SeedPolicyRule, count: usize) {
        let Some(notifier) = &self.notifier else {
            return;
        };
        let (level, action_label) = match rule.action.as_str() {
            state::POLICY_ACTION_DELETE => (notify::LEVEL_WARNING, "删除"),
            state::POLICY_ACTION_DELETE_DATA => (notify::LEVEL_WARNING, "删除并清理文件"),
            _ => (notify::LEVEL_INFO, "暂停"),
        };
        let mut params = HashMap::new();
        params.insert("rule".to_string(), rule.name.clone());
        params.insert("action".to_string(), rule.action.clone());
        params.insert("count".to_string(), count.to_string());
        notifier.add(notify::Notification {
            level: level.to_string(),
            category: notify::CATEGORY_POLICY.to_string(),
            event: Some("policy.executed".to_string()),
            title: "做种策略已执行".to_string(),
            message: format!("规则「{}」已{} {} 个种子", rule.name, action_label, count),
            params: Some(params),
            ..Default::default()
        });
    }
}

/// 一轮执行的统计，供「立即执行」接口回显。
#[derive(Debug, Default, Clone, Serialize)]
pub struct Result {
    pub matched: i32,
    pub paused: i32,
    pub deleted: i32,
    pub previewed: i32,
    pub failed: i32,
    /// 已处理标记未能写入磁盘（重启后可能重复执行动作）。
    #[serde(rename = "persistFailed")]
    pub persist_failed: bool,
}

/// 一条达标计划的对外只读快照（MCP 报告 / 预览接口用）。
#[derive(Debug, Default, Clone, Serialize)]
pub struct PlanEntry {
    #[serde(rename = "torrentId")]
    pub torrent_id: i64,
    #[serde(rename = "torrentName")]
    pub torrent_name: String,
    pub hash: String,
    pub site: String,
    pub rule: String,
    pub action: String,
    pub reason: Vec<state::SeedPolicyReasonPart>,
}

/// 一条已达标且通过保护栏的种子及其待执行动作（内部类型）。
struct PlanItem {
    torrent: Torrent,
    rule: state::SeedPolicyRule,
    site: String,
    reason: Vec<state::SeedPolicyReasonPart>,
}

/// 筛选启用状态的规则。
fn enabled_rules(all: &[state::SeedPolicyRule]) -> Vec<state::SeedPolicyRule> {
    all.iter().filter(|r| r.enabled).cloned().collect()
}

/// 依次套用保护栏与规则（按配置顺序命中第一条），返回待执行动作及达标依据。
fn evaluate(
    st: &state::State,
    rules: &[state::SeedPolicyRule],
    t: &Torrent,
    site_names: &HashMap<i64, Vec<String>>,
) -> Option<PlanItem> {
    // 只处理下载完成的种子，否则会把做种目标误伤成下载中断。
    if !t.is_finished {
        return None;
    }
    // 本地报错（多为文件缺失）时任何动作都可能放大损失；暂停中的 tracker 级错误不算活动错误。
    if tracker::active_error(t) {
        return None;
    }
    // announce 全部失败时站点侧并未记账，本地分享率不代表真实贡献。
    if tracker_unreachable(t) {
        return None;
    }
    let guard = &st.seed_policy_guard;
    if guard.min_seed_hours > 0.0 && (t.seconds_seeding as f64) / 3600.0 < guard.min_seed_hours {
        return None;
    }
    let names = site_names.get(&t.id).cloned().unwrap_or_default();
    let sites = site_keys(t, &names);
    if matches_any(opt_slice(&guard.exclude_sites), &sites)
        || matches_any(opt_slice(&guard.exclude_labels), &t.labels)
    {
        return None;
    }
    for r in rules {
        // 站点要求（SiteProfile）是「这个站要求保多少天 / 多少分享率」的唯一出处。
        // 规则自身填了阈值的字段以规则为准（标签 / 名称级覆盖），留 0 的字段在开启
        // InheritSite 时取站点值——这样不必在两处各配一遍，日历与策略也不会互相矛盾。
        let eff = effective_rule(r, &st.site_profiles, &sites);
        if let Some(reason) = reached(&eff, t) {
            if matches_rule_scope(r, t, &sites) {
                return Some(PlanItem {
                    torrent: t.clone(),
                    rule: eff,
                    site: primary_site(t),
                    reason,
                });
            }
        }
    }
    None
}

/// 把站点要求继承进规则（返回副本，不改动持久化配置）。
/// 未开启 InheritSite、或该种子不属于任何已配置站点时原样返回。
fn effective_rule(
    r: &state::SeedPolicyRule,
    profiles: &[state::SiteProfile],
    sites: &[String],
) -> state::SeedPolicyRule {
    if !r.inherit_site {
        return r.clone();
    }
    let Some(p) = profile_for(profiles, sites) else {
        return r.clone();
    };
    let mut er = r.clone();
    if er.min_ratio <= 0.0 && p.min_ratio > 0.0 {
        er.min_ratio = p.min_ratio;
    }
    if er.min_seed_days <= 0.0 && p.min_seed_days > 0.0 {
        er.min_seed_days = p.min_seed_days;
    }
    // SiteProfile 没有「最少上传量」这一项，min_upload_gb 只能由规则自己给。
    er
}

/// 取该种子所属站点对应的站点要求。
/// 匹配走 [`state::match_site_profile`]（与保种台同一个函数），命中多个取第一个。
fn profile_for(
    profiles: &[state::SiteProfile],
    sites: &[String],
) -> Option<state::SiteProfile> {
    for s in sites {
        let (p, ok) = state::match_site_profile(profiles, s);
        if ok {
            return Some(p);
        }
    }
    None
}

/// 判断种子是否落在规则的站点 / 标签 / 名称范围内。
fn matches_rule_scope(r: &state::SeedPolicyRule, t: &Torrent, sites: &[String]) -> bool {
    if !r.name_match.is_empty()
        && !t.name.to_lowercase().contains(&r.name_match.to_lowercase())
    {
        return false;
    }
    let labels = opt_slice(&r.labels);
    if !labels.is_empty() && !matches_any(labels, &t.labels) {
        return false;
    }
    let rule_sites = opt_slice(&r.sites);
    if !rule_sites.is_empty() && !matches_any(rule_sites, sites) {
        return false;
    }
    true
}

/// 判断达标条件：已配置的条件需全部满足，并返回结构化达标依据。
fn reached(r: &state::SeedPolicyRule, t: &Torrent) -> Option<Vec<state::SeedPolicyReasonPart>> {
    if r.min_ratio <= 0.0 && r.min_seed_days <= 0.0 && r.min_upload_gb <= 0.0 {
        return None;
    }
    let mut parts: Vec<state::SeedPolicyReasonPart> = Vec::new();
    if r.min_ratio > 0.0 {
        if t.upload_ratio < r.min_ratio {
            return None;
        }
        parts.push(state::SeedPolicyReasonPart {
            kind: "ratio".to_string(),
            actual: t.upload_ratio,
            target: r.min_ratio,
        });
    }
    if r.min_seed_days > 0.0 {
        let days = t.seconds_seeding as f64 / 86400.0;
        if days < r.min_seed_days {
            return None;
        }
        parts.push(state::SeedPolicyReasonPart {
            kind: "days".to_string(),
            actual: days,
            target: r.min_seed_days,
        });
    }
    if r.min_upload_gb > 0.0 {
        let up_gb = t.uploaded_ever as f64 / GIB_BYTES as f64;
        if up_gb < r.min_upload_gb {
            return None;
        }
        parts.push(state::SeedPolicyReasonPart {
            kind: "upload".to_string(),
            actual: up_gb,
            target: r.min_upload_gb,
        });
    }
    Some(parts)
}

/// 服务端日志用的可读文本；界面侧由前端按语言自行渲染。
fn reason_text(parts: &[state::SeedPolicyReasonPart]) -> String {
    let mut out: Vec<String> = Vec::with_capacity(parts.len());
    for p in parts {
        match p.kind.as_str() {
            "days" => out.push(format!("做种 {:.1}d≥{:.1}d", p.actual, p.target)),
            "upload" => out.push(format!("上传 {:.1}GB≥{:.1}GB", p.actual, p.target)),
            _ => out.push(format!("分享率 {:.2}≥{:.2}", p.actual, p.target)),
        }
    }
    out.join("，")
}

/// 比对待办清单是否变化，忽略写入时间。
fn preview_equal(old: &[state::SeedPolicyLog], added: &[state::SeedPolicyLog]) -> bool {
    let cur: Vec<&state::SeedPolicyLog> = old.iter().filter(|l| l.dry_run).collect();
    if cur.len() != added.len() {
        return false;
    }
    for (a, b) in cur.iter().zip(added.iter()) {
        if !same_log(a, b) {
            return false;
        }
    }
    true
}

/// 比较两条记录（Reason 为切片，结构体不能再直接用 ==）。
fn same_log(a: &state::SeedPolicyLog, b: &state::SeedPolicyLog) -> bool {
    if a.rule != b.rule
        || a.torrent != b.torrent
        || a.site != b.site
        || a.action != b.action
        || a.dry_run != b.dry_run
    {
        return false;
    }
    if a.reason.len() != b.reason.len() {
        return false;
    }
    for (x, y) in a.reason.iter().zip(b.reason.iter()) {
        if x.kind != y.kind || x.actual != y.actual || x.target != y.target {
            return false;
        }
    }
    true
}

/// 新记录置于头部并截断；预览记录只保留最新一批，避免每分钟重复刷屏。
fn append_logs(
    old: Vec<state::SeedPolicyLog>,
    added: Vec<state::SeedPolicyLog>,
    replace_preview: bool,
) -> Vec<state::SeedPolicyLog> {
    let kept: Vec<state::SeedPolicyLog> = old
        .into_iter()
        .filter(|l| !replace_preview || !l.dry_run)
        .collect();
    let mut out: Vec<state::SeedPolicyLog> = Vec::with_capacity(added.len() + kept.len());
    out.extend(added);
    out.extend(kept);
    if out.len() > LOG_LIMIT {
        out.truncate(LOG_LIMIT);
    }
    out
}

/// 返回种子用于规则匹配的 tracker 标识（中文站点名、主机名与 announce 地址）。
/// 站点名与侧边栏站点分组、自动文件管理同一口径，规则里选中文站点名即可命中；
/// 兼容旧配置：填主机名或简称（双向子串）依然生效。
fn site_keys(t: &Torrent, site_names: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    let mut add = |v: &str| {
        if v.is_empty() {
            return;
        }
        if seen.insert(v.to_string()) {
            out.push(v.to_string());
        }
    };
    if let Some(stats) = &t.tracker_stats {
        for ts in stats {
            add(&ts.host);
            add(&ts.announce);
        }
    }
    for name in site_names {
        add(name);
    }
    out
}

/// 规则或保护栏按站点收窄时，才值得多花一次 RPC 拉站点名映射。
fn opt_slice(v: &Option<Vec<String>>) -> &[String] {
    v.as_deref().unwrap_or(&[])
}

fn needs_sites(st: &state::State, rules: &[state::SeedPolicyRule]) -> bool {
    if !opt_slice(&st.seed_policy_guard.exclude_sites).is_empty() {
        return true;
    }
    rules.iter().any(|r| !opt_slice(&r.sites).is_empty())
}

/// 取主 tracker 主机名，仅用于执行记录展示。
fn primary_site(t: &Torrent) -> String {
    if let Some(stats) = &t.tracker_stats {
        for ts in stats {
            if !ts.is_backup && !ts.host.is_empty() {
                return ts.host.clone();
            }
        }
        if let Some(first) = stats.first() {
            return first.host.clone();
        }
    }
    String::new()
}

/// 所有非备用 tracker 都没有成功 announce 过（判定口径与详情面板一致：
/// 有过 announce 时间但未成功即视为失败），此时站点侧很可能没记录到上传贡献。
/// 判定复用与驱动层推导种子级错误一致的口径。
fn tracker_unreachable(t: &Torrent) -> bool {
    let Some(stats) = &t.tracker_stats else {
        return false;
    };
    tracker::tracker_unreachable(stats).0
}

/// 双向子串匹配：规则里写站点简称（如 m-team）也能命中完整 tracker 主机名。
fn matches_any(needles: &[String], haystack: &[String]) -> bool {
    for n in needles {
        let nn = n.trim().to_lowercase();
        if nn.is_empty() {
            continue;
        }
        for h in haystack {
            let hh = h.to_lowercase();
            if nn == hh || hh.contains(&nn) || nn.contains(&hh) {
                return true;
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// 单元测试（移植自 Go internal/seedpolicy）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TrackerStat;
    use crate::state::{
        POLICY_ACTION_DELETE, POLICY_ACTION_DELETE_DATA, POLICY_ACTION_PAUSE,
    };

    fn ok_tracker(host: &str) -> TrackerStat {
        TrackerStat {
            host: host.to_string(),
            announce: format!("https://{host}/announce"),
            last_announce_succeeded: true,
            last_announce_time: 1700000000,
            ..Default::default()
        }
    }

    fn broken_tracker(host: &str) -> TrackerStat {
        TrackerStat {
            host: host.to_string(),
            announce: format!("https://{host}/announce"),
            last_announce_time: 1700000000,
            ..Default::default()
        }
    }

    fn seeding_torrent(tracker_stats: Vec<TrackerStat>) -> Torrent {
        Torrent {
            id: 7,
            name: "Some.Show.S01.2160p".to_string(),
            hash_string: "hash1".to_string(),
            is_finished: true,
            upload_ratio: 6.0,
            seconds_seeding: 40 * 24 * 3600,
            uploaded_ever: 80 * (1i64 << 30),
            tracker_stats: Some(tracker_stats),
            ..Default::default()
        }
    }

    fn ratio_rule(action: &str, min_ratio: f64, min_days: f64) -> state::SeedPolicyRule {
        state::SeedPolicyRule {
            id: "r1".to_string(),
            name: "规则一".to_string(),
            enabled: true,
            min_ratio,
            min_seed_days: min_days,
            action: action.to_string(),
            ..Default::default()
        }
    }

    fn eval_with(
        guard: state::SeedPolicyGuard,
        rules: &[state::SeedPolicyRule],
        t: &Torrent,
        names: &HashMap<i64, Vec<String>>,
    ) -> Option<PlanItem> {
        let st = state::State {
            seed_policy_guard: guard,
            ..Default::default()
        };
        evaluate(&st, rules, t, names)
    }

    #[test]
    fn evaluate_hits_when_reached() {
        let item = eval_with(
            state::SeedPolicyGuard::default(),
            &[ratio_rule(POLICY_ACTION_PAUSE, 5.0, 30.0)],
            &seeding_torrent(vec![ok_tracker("kp.m-team.cc")]),
            &HashMap::new(),
        )
        .expect("分享率 6.0 ≥ 5.0 且做种 40d ≥ 30d，应命中");
        assert_eq!(item.rule.action, POLICY_ACTION_PAUSE);
        assert_eq!(item.site, "kp.m-team.cc");
        assert!(!item.reason.is_empty());
    }

    #[test]
    fn evaluate_requires_every_configured_condition() {
        let mut seed = seeding_torrent(vec![ok_tracker("kp.m-team.cc")]);
        seed.seconds_seeding = 10 * 24 * 3600;
        assert!(eval_with(
            state::SeedPolicyGuard::default(),
            &[ratio_rule(POLICY_ACTION_DELETE, 5.0, 30.0)],
            &seed,
            &HashMap::new(),
        )
        .is_none());
    }

    #[test]
    fn evaluate_skips_unsafe_torrents() {
        let cases: Vec<(&str, Box<dyn Fn(&mut Torrent)>, bool)> = vec![
            ("未完成", Box::new(|t| t.is_finished = false), false),
            ("本地报错", Box::new(|t| t.error = 5), false),
            (
                "活动中的 tracker 错误",
                Box::new(|t| {
                    t.status = 6;
                    t.error = 2;
                }),
                false,
            ),
            (
                "暂停中的 tracker 错误（陈旧状态不阻塞）",
                Box::new(|t| {
                    t.status = 0;
                    t.error = 2;
                }),
                true,
            ),
            (
                "tracker 全挂",
                Box::new(|t| t.tracker_stats = Some(vec![broken_tracker("kp.m-team.cc")])),
                false,
            ),
            (
                "备用 tracker 失败不阻塞",
                Box::new(|t| {
                    t.tracker_stats = Some(vec![
                        ok_tracker("kp.m-team.cc"),
                        TrackerStat {
                            host: "backup.example.com".to_string(),
                            is_backup: true,
                            ..Default::default()
                        },
                    ])
                }),
                true,
            ),
        ];
        for (name, mutate, should_hit) in cases {
            let mut seed = seeding_torrent(vec![ok_tracker("kp.m-team.cc")]);
            mutate(&mut seed);
            let ok = eval_with(
                state::SeedPolicyGuard::default(),
                &[ratio_rule(POLICY_ACTION_DELETE, 5.0, 30.0)],
                &seed,
                &HashMap::new(),
            )
            .is_some();
            assert_eq!(ok, should_hit, "{name}：期望命中={should_hit}，实际命中={ok}");
        }
    }

    #[test]
    fn guard_blocks_actions() {
        let rules = vec![ratio_rule(POLICY_ACTION_DELETE, 5.0, 0.0)];

        // 最低做种时长
        let mut seed = seeding_torrent(vec![ok_tracker("kp.m-team.cc")]);
        seed.seconds_seeding = 3600;
        assert!(eval_with(
            state::SeedPolicyGuard {
                min_seed_hours: 72.0,
                ..Default::default()
            },
            &rules,
            &seed,
            &HashMap::new(),
        )
        .is_none());

        // 排除站点（按简称匹配也应命中排除）
        assert!(eval_with(
            state::SeedPolicyGuard {
                exclude_sites: Some(vec!["m-team".to_string()]),
                ..Default::default()
            },
            &rules,
            &seeding_torrent(vec![ok_tracker("kp.m-team.cc")]),
            &HashMap::new(),
        )
        .is_none());

        // 排除标签
        let mut seed = seeding_torrent(vec![ok_tracker("kp.m-team.cc")]);
        seed.labels = vec!["永久保种".to_string()];
        assert!(eval_with(
            state::SeedPolicyGuard {
                exclude_labels: Some(vec!["永久保种".to_string()]),
                ..Default::default()
            },
            &rules,
            &seed,
            &HashMap::new(),
        )
        .is_none());
    }

    #[test]
    fn rule_scope_matches_site_and_label() {
        let mut rule = ratio_rule(POLICY_ACTION_PAUSE, 5.0, 0.0);
        rule.sites = Some(vec!["ptsbao".to_string()]);
        rule.labels = Some(vec!["HD".to_string()]);
        assert!(eval_with(
            state::SeedPolicyGuard::default(),
            &[rule],
            &seeding_torrent(vec![ok_tracker("kp.m-team.cc")]),
            &HashMap::new(),
        )
        .is_none());

        let mut seed = seeding_torrent(vec![ok_tracker("track.btschool.org")]);
        seed.labels = vec!["HD".to_string()];
        let rule2 = ratio_rule(POLICY_ACTION_PAUSE, 5.0, 0.0);
        let mut rule2 = rule2;
        rule2.labels = Some(vec!["HD".to_string()]);
        assert!(eval_with(
            state::SeedPolicyGuard::default(),
            &[rule2],
            &seed,
            &HashMap::new(),
        )
        .is_some());
    }

    #[test]
    fn rule_scope_matches_chinese_site_name() {
        let mut rule = ratio_rule(POLICY_ACTION_PAUSE, 5.0, 0.0);
        rule.sites = Some(vec!["馒头站".to_string()]);
        // 未传站点映射时只有主机名 / announce，中文站点名匹配不上。
        assert!(eval_with(
            state::SeedPolicyGuard::default(),
            &[rule.clone()],
            &seeding_torrent(vec![ok_tracker("kp.m-team.cc")]),
            &HashMap::new(),
        )
        .is_none());

        let mut names = HashMap::new();
        names.insert(7, vec!["馒头站".to_string(), "另一站".to_string()]);
        assert!(eval_with(
            state::SeedPolicyGuard::default(),
            &[rule.clone()],
            &seeding_torrent(vec![ok_tracker("kp.m-team.cc")]),
            &names,
        )
        .is_some());

        // 保护栏的排除站点同样吃这份映射。
        let guard = state::SeedPolicyGuard {
            exclude_sites: Some(vec!["馒头站".to_string()]),
            ..Default::default()
        };
        assert!(eval_with(
            guard,
            &[ratio_rule(POLICY_ACTION_PAUSE, 5.0, 0.0)],
            &seeding_torrent(vec![ok_tracker("kp.m-team.cc")]),
            &names,
        )
        .is_none());
    }

    #[test]
    fn first_matching_rule_wins() {
        let mut loose = ratio_rule(POLICY_ACTION_DELETE_DATA, 2.0, 0.0);
        loose.id = "loose".to_string();
        loose.name = "宽松".to_string();
        let mut strict = ratio_rule(POLICY_ACTION_PAUSE, 5.0, 0.0);
        strict.id = "strict".to_string();
        strict.name = "严格".to_string();
        let item = eval_with(
            state::SeedPolicyGuard::default(),
            &[loose, strict],
            &seeding_torrent(vec![ok_tracker("kp.m-team.cc")]),
            &HashMap::new(),
        )
        .expect("应命中第一条规则");
        assert_eq!(item.rule.id, "loose");
    }

    #[test]
    fn rule_without_condition_never_hits() {
        let rule = ratio_rule(POLICY_ACTION_DELETE, 0.0, 0.0);
        assert!(reached(&rule, &seeding_torrent(vec![ok_tracker("x")])).is_none());
    }

    #[test]
    fn preview_equal_ignores_time() {
        let preview_of = |ts: i64, actual: f64| -> Vec<state::SeedPolicyLog> {
            vec![state::SeedPolicyLog {
                time: ts,
                rule: "规则一".to_string(),
                torrent: "A".to_string(),
                site: "kp.m-team.cc".to_string(),
                action: POLICY_ACTION_PAUSE.to_string(),
                dry_run: true,
                reason: vec![state::SeedPolicyReasonPart {
                    kind: "ratio".to_string(),
                    actual,
                    target: 5.0,
                }],
            }]
        };
        assert!(preview_equal(&preview_of(100, 6.0), &preview_of(200, 6.0)));
        let mut added = preview_of(200, 6.0);
        added.push(state::SeedPolicyLog {
            torrent: "B".to_string(),
            dry_run: true,
            ..Default::default()
        });
        assert!(!preview_equal(&preview_of(100, 6.0), &added));
        assert!(!preview_equal(&preview_of(100, 6.0), &preview_of(100, 7.0)));
        let history = vec![state::SeedPolicyLog {
            torrent: "A".to_string(),
            action: POLICY_ACTION_PAUSE.to_string(),
            ..Default::default()
        }];
        assert!(!preview_equal(&history, &preview_of(100, 6.0)));
    }

    #[test]
    fn append_logs_replaces_preview_only() {
        let old = vec![state::SeedPolicyLog {
            torrent: "历史执行".to_string(),
            action: POLICY_ACTION_PAUSE.to_string(),
            ..Default::default()
        }];
        let preview1 = vec![state::SeedPolicyLog {
            torrent: "预览A".to_string(),
            dry_run: true,
            ..Default::default()
        }];
        let after_preview = append_logs(old, preview1, true);
        assert_eq!(after_preview.len(), 2);
        assert_eq!(after_preview[1].torrent, "历史执行");

        let after_preview2 = append_logs(
            after_preview,
            vec![state::SeedPolicyLog {
                torrent: "预览B".to_string(),
                dry_run: true,
                ..Default::default()
            }],
            true,
        );
        assert!(after_preview2.iter().all(|l| l.torrent != "预览A"));

        let executed = append_logs(
            after_preview2.clone(),
            vec![state::SeedPolicyLog {
                torrent: "真执行".to_string(),
                action: POLICY_ACTION_DELETE.to_string(),
                ..Default::default()
            }],
            false,
        );
        assert_eq!(executed[0].torrent, "真执行");
        assert_eq!(executed.len(), after_preview2.len() + 1);
    }

    #[test]
    fn append_logs_trims() {
        let old: Vec<state::SeedPolicyLog> = (0..LOG_LIMIT)
            .map(|_| state::SeedPolicyLog {
                torrent: "x".to_string(),
                ..Default::default()
            })
            .collect();
        let out = append_logs(
            old,
            vec![state::SeedPolicyLog {
                torrent: "new".to_string(),
                ..Default::default()
            }],
            false,
        );
        assert_eq!(out.len(), LOG_LIMIT);
        assert_eq!(out[0].torrent, "new");
    }

    #[test]
    fn effective_rule_inherits_site_profile() {
        let profiles = vec![state::SiteProfile {
            name: "M-Team".to_string(),
            r#match: "m-team".to_string(),
            min_seed_days: 7.0,
            min_ratio: 2.5,
            enabled: true,
            ..Default::default()
        }];
        let sites = vec!["tracker.m-team.io".to_string()];

        // ① 规则自身不填阈值 + 开启继承 → 全部取站点值。
        let rule = state::SeedPolicyRule {
            inherit_site: true,
            action: "pause".to_string(),
            ..Default::default()
        };
        let er = effective_rule(&rule, &profiles, &sites);
        assert_eq!(er.min_seed_days, 7.0);
        assert_eq!(er.min_ratio, 2.5);
        // 不得改动持久化配置（effective_rule 返回副本）。
        assert_eq!(rule.min_seed_days, 0.0);
        assert_eq!(rule.min_ratio, 0.0);

        // ② 规则自身填了值 → 规则优先，未填的字段仍继承。
        let rule2 = state::SeedPolicyRule {
            inherit_site: true,
            min_ratio: 1.0,
            ..Default::default()
        };
        let er2 = effective_rule(&rule2, &profiles, &sites);
        assert_eq!(er2.min_ratio, 1.0);
        assert_eq!(er2.min_seed_days, 7.0);

        // ③ 未开启继承 → 变化前行为（0 就是「该条件不参与判断」）。
        let rule3 = state::SeedPolicyRule::default();
        let got = effective_rule(&rule3, &profiles, &sites);
        assert_eq!(got.min_seed_days, 0.0);
        assert_eq!(got.min_ratio, 0.0);

        // ④ 站点匹配不上 → 不继承。
        let rule4 = state::SeedPolicyRule {
            inherit_site: true,
            ..Default::default()
        };
        let got = effective_rule(&rule4, &profiles, &["other.example.org".to_string()]);
        assert_eq!(got.min_seed_days, 0.0);

        // ⑤ 停用的站点规则不参与（与 match_site_profile 一致）。
        let off = vec![state::SiteProfile {
            name: "Off".to_string(),
            r#match: "m-team".to_string(),
            min_seed_days: 9.0,
            enabled: false,
            ..Default::default()
        }];
        let got = effective_rule(&rule4, &off, &sites);
        assert_eq!(got.min_seed_days, 0.0);
    }

    #[test]
    fn match_site_profile_prefers_longest_match() {
        let profiles = vec![
            state::SiteProfile {
                name: "team".to_string(),
                r#match: "team".to_string(),
                min_seed_days: 1.0,
                enabled: true,
                ..Default::default()
            },
            state::SiteProfile {
                name: "M-Team".to_string(),
                r#match: "m-team".to_string(),
                min_seed_days: 7.0,
                enabled: true,
                ..Default::default()
            },
        ];
        let (p, ok) = state::match_site_profile(&profiles, "tracker.m-team.io");
        assert!(ok);
        assert_eq!(p.name, "M-Team");
    }

    #[test]
    fn matches_any_bidirectional_substring() {
        assert!(matches_any(&["m-team".to_string()], &["kp.m-team.cc".to_string()]));
        assert!(matches_any(&["kp.m-team.cc".to_string()], &["m-team".to_string()]));
        assert!(!matches_any(&["m-teambition".to_string()], &["kp.m-team.cc".to_string()]));
        assert!(!matches_any(&["  ".to_string()], &["x".to_string()]));
    }
}
