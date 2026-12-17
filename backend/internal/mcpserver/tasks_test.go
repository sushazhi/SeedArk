package mcpserver

import (
	"context"
	"errors"
	"reflect"
	"testing"
	"time"
)

func waitForBatchTask(t *testing.T, manager *batchTaskManager, id string, want ...string) map[string]any {
	t.Helper()
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		view, err := manager.get(id)
		if err != nil {
			t.Fatal(err)
		}
		state, _ := view["state"].(string)
		for _, candidate := range want {
			if state == candidate {
				return view
			}
		}
		time.Sleep(10 * time.Millisecond)
	}
	view, _ := manager.get(id)
	t.Fatalf("任务未进入预期状态 %v，当前：%#v", want, view)
	return nil
}

func TestBatchTaskProgress(t *testing.T) {
	manager := newBatchTaskManagerWithExecutor(func(context.Context, string, int64) error {
		return nil
	}, nil)
	started, err := manager.start("verify", []int64{1, 2, 3})
	if err != nil {
		t.Fatal(err)
	}
	id := started["taskId"].(string)
	view := waitForBatchTask(t, manager, id, "completed")
	if view["processed"] != 3 || view["succeeded"] != 3 || view["progressPercent"] != float64(100) {
		t.Fatalf("任务进度汇总错误：%#v", view)
	}
}

func TestBatchTaskPartialFailure(t *testing.T) {
	manager := newBatchTaskManagerWithExecutor(func(_ context.Context, _ string, id int64) error {
		if id == 2 {
			return errors.New("tracker unavailable")
		}
		return nil
	}, nil)
	started, err := manager.start("reannounce", []int64{1, 2, 3})
	if err != nil {
		t.Fatal(err)
	}
	view := waitForBatchTask(t, manager, started["taskId"].(string), "partial")
	failed, ok := view["failedIDs"].([]int64)
	if !ok || !reflect.DeepEqual(failed, []int64{2}) || view["succeeded"] != 2 {
		t.Fatalf("部分失败结果错误：%#v", view)
	}
	if view["lastError"] == "" {
		t.Fatal("应保留脱敏后的最近错误")
	}
}

func TestBatchTaskCancellation(t *testing.T) {
	startedExecution := make(chan struct{})
	manager := newBatchTaskManagerWithExecutor(func(ctx context.Context, _ string, _ int64) error {
		close(startedExecution)
		<-ctx.Done()
		return ctx.Err()
	}, nil)
	started, err := manager.start("verify", []int64{9, 10})
	if err != nil {
		t.Fatal(err)
	}
	id := started["taskId"].(string)
	<-startedExecution
	if _, err := manager.cancelTask(id); err != nil {
		t.Fatal(err)
	}
	view := waitForBatchTask(t, manager, id, "cancelled")
	if view["state"] != "cancelled" || view["processed"] != 1 {
		t.Fatalf("取消结果错误：%#v", view)
	}
}
