package mcpserver

import (
	"context"
	"errors"
	"fmt"
	"sort"
	"sync"
	"sync/atomic"
	"time"

	"github.com/sushazhi/seedark/backend/internal/rpc"
)

const maxBatchTasks = 100

type batchTask struct {
	ID        string
	Action    string
	IDs       []int64
	State     string
	Total     int
	Processed int
	Succeeded int
	CurrentID int64
	FailedIDs []int64
	LastError string
	CreatedAt time.Time
	UpdatedAt time.Time
	cancel    context.CancelFunc
}

type batchTaskExecutor func(context.Context, string, int64) error

// batchTaskManager keeps transient MCP tasks in memory; restarting SeedArk clears task history.
type batchTaskManager struct {
	mu      sync.RWMutex
	tasks   map[string]*batchTask
	nextID  atomic.Uint64
	execute batchTaskExecutor
	bump    func()
}

func newBatchTaskManager(manager *rpc.Manager, bump func()) *batchTaskManager {
	return newBatchTaskManagerWithExecutor(func(ctx context.Context, action string, id int64) error {
		switch action {
		case "verify":
			return manager.VerifyTorrents(ctx, []int64{id})
		case "reannounce":
			return manager.ReannounceTorrents(ctx, []int64{id})
		default:
			return fmt.Errorf("不支持的操作: %s", action)
		}
	}, bump)
}

func newBatchTaskManagerWithExecutor(execute batchTaskExecutor, bump func()) *batchTaskManager {
	return &batchTaskManager{tasks: make(map[string]*batchTask), execute: execute, bump: bump}
}

func (m *batchTaskManager) start(action string, ids []int64) (map[string]any, error) {
	if action != "verify" && action != "reannounce" {
		return nil, errors.New("后台批量任务仅支持 verify/reannounce")
	}
	if len(ids) == 0 || len(ids) > maxBatchTorrentIDs {
		return nil, fmt.Errorf("任务数量必须在 1-%d 之间", maxBatchTorrentIDs)
	}

	m.mu.Lock()
	defer m.mu.Unlock()
	if len(m.tasks) >= maxBatchTasks {
		terminal := make([]*batchTask, 0, len(m.tasks))
		for _, task := range m.tasks {
			switch task.State {
			case "completed", "partial", "failed", "cancelled":
				terminal = append(terminal, task)
			}
		}
		sort.Slice(terminal, func(i, j int) bool { return terminal[i].CreatedAt.Before(terminal[j].CreatedAt) })
		for _, task := range terminal {
			if len(m.tasks) < maxBatchTasks {
				break
			}
			delete(m.tasks, task.ID)
		}
		if len(m.tasks) >= maxBatchTasks {
			return nil, errors.New("后台任务数量已达上限，请等待现有任务完成")
		}
	}

	ctx, cancel := context.WithCancel(context.Background())
	now := time.Now()
	id := fmt.Sprintf("batch-%06d", m.nextID.Add(1))
	task := &batchTask{
		ID: id, Action: action, IDs: append([]int64(nil), ids...),
		State: "queued", Total: len(ids), CreatedAt: now, UpdatedAt: now, cancel: cancel,
	}
	m.tasks[id] = task
	go m.run(ctx, id)
	return taskView(task), nil
}

func (m *batchTaskManager) run(ctx context.Context, taskID string) {
	m.mu.Lock()
	task := m.tasks[taskID]
	if task == nil {
		m.mu.Unlock()
		return
	}
	task.State = "running"
	task.UpdatedAt = time.Now()
	action := task.Action
	ids := append([]int64(nil), task.IDs...)
	m.mu.Unlock()

	for _, id := range ids {
		if ctx.Err() != nil {
			break
		}
		m.mu.Lock()
		task = m.tasks[taskID]
		if task == nil {
			m.mu.Unlock()
			return
		}
		task.CurrentID = id
		task.UpdatedAt = time.Now()
		m.mu.Unlock()

		err := m.execute(ctx, action, id)
		m.mu.Lock()
		task = m.tasks[taskID]
		if task == nil {
			m.mu.Unlock()
			return
		}
		task.Processed++
		if err != nil {
			if ctx.Err() == nil {
				task.FailedIDs = append(task.FailedIDs, id)
				task.LastError = rpc.SanitizeClientMsg(err.Error())
			}
		} else {
			task.Succeeded++
		}
		task.UpdatedAt = time.Now()
		m.mu.Unlock()
	}

	m.mu.Lock()
	task = m.tasks[taskID]
	if task != nil {
		switch {
		case ctx.Err() != nil:
			task.State = "cancelled"
		case len(task.FailedIDs) == 0:
			task.State = "completed"
		case task.Succeeded > 0:
			task.State = "partial"
		default:
			task.State = "failed"
		}
		task.CurrentID = 0
		task.cancel = nil
		task.UpdatedAt = time.Now()
	}
	succeeded := task != nil && task.Succeeded > 0
	m.mu.Unlock()
	if succeeded && m.bump != nil {
		m.bump()
	}
}

func (m *batchTaskManager) get(id string) (map[string]any, error) {
	m.mu.RLock()
	task := m.tasks[id]
	if task == nil {
		m.mu.RUnlock()
		return nil, errors.New("任务不存在或已过期")
	}
	view := taskView(task)
	m.mu.RUnlock()
	return view, nil
}

func (m *batchTaskManager) cancelTask(id string) (map[string]any, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	task := m.tasks[id]
	if task == nil {
		return nil, errors.New("任务不存在或已过期")
	}
	if task.State != "queued" && task.State != "running" {
		return nil, errors.New("任务已结束，无需取消")
	}
	if task.cancel != nil {
		task.cancel()
	}
	task.State = "cancelling"
	task.UpdatedAt = time.Now()
	return taskView(task), nil
}

func taskView(task *batchTask) map[string]any {
	progress := 0.0
	if task.Total > 0 {
		progress = float64(task.Processed) / float64(task.Total) * 100
	}
	return map[string]any{
		"taskId": task.ID, "action": task.Action, "state": task.State,
		"total": task.Total, "processed": task.Processed, "succeeded": task.Succeeded,
		"failed": len(task.FailedIDs), "failedIDs": append([]int64(nil), task.FailedIDs...),
		"currentID": task.CurrentID, "progressPercent": progress,
		"lastError": task.LastError, "createdAt": task.CreatedAt, "updatedAt": task.UpdatedAt,
	}
}
