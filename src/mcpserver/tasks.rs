//! 后台批量校验 / 重宣告任务（迁移自 Go `internal/mcpserver/tasks.go`）。
//!
//! 任务只保存在当前进程内，重启 SeedArk 即清空历史。任务可轮询状态、可取消。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use parking_lot::RwLock;
use serde_json::{json, Value};

use crate::rpc;

/// 单次批量操作允许的最大种子 ID 数。
pub const MAX_BATCH_TORRENT_IDS: usize = 100;
/// 内存中同时保留的后台任务上限。
const MAX_BATCH_TASKS: usize = 100;

struct BatchTask {
    id: String,
    action: String,
    ids: Vec<i64>,
    state: String,
    total: i32,
    processed: i32,
    succeeded: i32,
    current_id: i64,
    failed_ids: Vec<i64>,
    last_error: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    cancel: Option<Arc<AtomicBool>>,
}

/// 可轮询、可取消的后台批量任务管理器。
pub struct BatchTaskManager {
    tasks: Arc<RwLock<HashMap<String, BatchTask>>>,
    next_id: AtomicU64,
    manager: Arc<rpc::Manager>,
    bump: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl BatchTaskManager {
    pub fn new(
        manager: Arc<rpc::Manager>,
        bump: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        Self {
            tasks: Arc::new(RwLock::new(HashMap::new())),
            next_id: AtomicU64::new(0),
            manager,
            bump,
        }
    }

    /// 启动一个后台批量任务。返回任务视图；不支持的操作 / 空或超量 ID 报错。
    pub async fn start(&self, action: &str, ids: &[i64]) -> Result<Value, String> {
        if action != "verify" && action != "reannounce" {
            return Err("后台批量任务仅支持 verify/reannounce".to_string());
        }
        if ids.is_empty() || ids.len() > MAX_BATCH_TORRENT_IDS {
            return Err(format!(
                "任务数量必须在 1-{} 之间",
                MAX_BATCH_TORRENT_IDS
            ));
        }

        let mut tasks = self.tasks.write();
        if tasks.len() >= MAX_BATCH_TASKS {
            // 容量已满：按创建时间最早清理终态任务，腾出位置。
            let mut terminal: Vec<(String, DateTime<Utc>)> = tasks
                .iter()
                .filter(|(_, t)| {
                    matches!(
                        t.state.as_str(),
                        "completed" | "partial" | "failed" | "cancelled"
                    )
                })
                .map(|(id, t)| (id.clone(), t.created_at))
                .collect();
            terminal.sort_by_key(|(_, at)| *at);
            for (id, _) in terminal {
                if tasks.len() < MAX_BATCH_TASKS {
                    break;
                }
                tasks.remove(&id);
            }
            if tasks.len() >= MAX_BATCH_TASKS {
                return Err("后台任务数量已达上限，请等待现有任务完成".to_string());
            }
        }

        let now = Utc::now();
        let seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        let id = format!("batch-{seq:06}");
        let cancel = Arc::new(AtomicBool::new(false));
        tasks.insert(
            id.clone(),
            BatchTask {
                id: id.clone(),
                action: action.to_string(),
                ids: ids.to_vec(),
                state: "queued".to_string(),
                total: ids.len() as i32,
                processed: 0,
                succeeded: 0,
                current_id: 0,
                failed_ids: Vec::new(),
                last_error: String::new(),
                created_at: now,
                updated_at: now,
                cancel: Some(cancel.clone()),
            },
        );
        drop(tasks);

        let manager = self.manager.clone();
        let tasks = self.tasks.clone();
        let bump = self.bump.clone();
        let id_for_task = id.clone();
        tokio::spawn(async move {
            run(&manager, &tasks, &cancel, &id_for_task, bump.as_deref()).await;
        });

        let tasks = self.tasks.read();
        Ok(task_view(tasks.get(&id).expect("task inserted")))
    }

    /// 查询任务状态；不存在或已过期报错。
    pub fn get(&self, id: &str) -> Result<Value, String> {
        let tasks = self.tasks.read();
        let task = tasks.get(id).ok_or_else(|| "任务不存在或已过期".to_string())?;
        Ok(task_view(task))
    }

    /// 取消尚未完成的任务；已结束的任务报错。
    pub fn cancel(&self, id: &str) -> Result<Value, String> {
        let mut tasks = self.tasks.write();
        let task = tasks.get_mut(id).ok_or_else(|| "任务不存在或已过期".to_string())?;
        if task.state != "queued" && task.state != "running" {
            return Err("任务已结束，无需取消".to_string());
        }
        if let Some(cancel) = &task.cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        task.state = "cancelling".to_string();
        task.updated_at = Utc::now();
        Ok(task_view(task))
    }
}

/// 逐条执行任务；失败计入失败列表，取消时中断后续条目。
async fn run(
    manager: &Arc<rpc::Manager>,
    tasks: &Arc<RwLock<HashMap<String, BatchTask>>>,
    cancel: &Arc<AtomicBool>,
    id: &str,
    bump: Option<&(dyn Fn() + Send + Sync)>,
) {
    let cancelled = || cancel.load(Ordering::Relaxed);
    let (action, ids) = {
        let mut guard = tasks.write();
        let Some(task) = guard.get_mut(id) else { return };
        task.state = "running".to_string();
        task.updated_at = Utc::now();
        (task.action.clone(), task.ids.clone())
    };

    for &tid in &ids {
        if cancelled() {
            break;
        }
        {
            let mut guard = tasks.write();
            let Some(task) = guard.get_mut(id) else { return };
            task.current_id = tid;
            task.updated_at = Utc::now();
        }

        let result = execute(manager, &action, tid).await;

        {
            let mut guard = tasks.write();
            let Some(task) = guard.get_mut(id) else { return };
            task.processed += 1;
            match result {
                Ok(()) => task.succeeded += 1,
                Err(err) => {
                    if !cancelled() {
                        task.failed_ids.push(tid);
                        task.last_error = err;
                    }
                }
            }
            task.updated_at = Utc::now();
        }
    }

    let succeeded_any;
    {
        let mut guard = tasks.write();
        let Some(task) = guard.get_mut(id) else { return };
        match () {
            _ if cancelled() => task.state = "cancelled".to_string(),
            _ if task.failed_ids.is_empty() => task.state = "completed".to_string(),
            _ if task.succeeded > 0 => task.state = "partial".to_string(),
            _ => task.state = "failed".to_string(),
        }
        task.current_id = 0;
        task.cancel = None;
        task.updated_at = Utc::now();
        succeeded_any = task.succeeded > 0;
    }
    if succeeded_any {
        if let Some(bump) = bump {
            bump();
        }
    }
}

async fn execute(
    manager: &Arc<rpc::Manager>,
    action: &str,
    id: i64,
) -> Result<(), String> {
    match action {
        "verify" => manager
            .verify_torrents(vec![id])
            .await
            .map_err(|e| super::errors::sanitize_manager_err(&e)),
        "reannounce" => manager
            .reannounce_torrents(vec![id])
            .await
            .map_err(|e| super::errors::sanitize_manager_err(&e)),
        other => Err(format!("不支持的操作: {other}")),
    }
}

fn task_view(task: &BatchTask) -> Value {
    let progress = if task.total > 0 {
        task.processed as f64 / task.total as f64 * 100.0
    } else {
        0.0
    };
    json!({
        "taskId": task.id,
        "action": task.action,
        "state": task.state,
        "total": task.total,
        "processed": task.processed,
        "succeeded": task.succeeded,
        "failed": task.failed_ids.len(),
        "failedIDs": task.failed_ids,
        "currentID": task.current_id,
        "progressPercent": progress,
        "lastError": task.last_error,
        "createdAt": task.created_at,
        "updatedAt": task.updated_at,
    })
}
