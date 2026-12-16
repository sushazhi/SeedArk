package state

import (
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"sync"
	"testing"
)

// 状态文件损坏不能让应用起不来：原文件改名留档，进程以默认状态继续
func TestLoadCorruptFileFallsBackToDefaults(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "sa-state.json")
	if err := os.WriteFile(path, []byte("{ 这不是 JSON"), 0o600); err != nil {
		t.Fatal(err)
	}

	s, err := Load(path)
	if err != nil {
		t.Fatalf("Load 不应因文件损坏返回错误: %v", err)
	}
	if got := s.Get(); len(got.Servers) != 0 || len(got.SeedPolicyRules) != 0 {
		t.Fatalf("应以默认状态启动，实际 servers=%d rules=%d", len(got.Servers), len(got.SeedPolicyRules))
	}
	if _, err := os.Stat(path + ".corrupt"); err != nil {
		t.Fatalf("损坏文件应改名留档: %v", err)
	}
	if _, err := os.Stat(path); err != nil {
		t.Fatalf("应写回一份新的默认状态文件: %v", err)
	}
}

// 上一次的留档不得被覆盖：再损坏时另存带时间戳的新档
func TestLoadCorruptFileKeepsPreviousBackup(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "sa-state.json")
	previous := filepath.Join(dir, "sa-state.json.corrupt")
	if err := os.WriteFile(previous, []byte("上一轮损坏的内容"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("broken"), 0o600); err != nil {
		t.Fatal(err)
	}

	if _, err := Load(path); err != nil {
		t.Fatalf("Load 不应返回错误: %v", err)
	}
	data, err := os.ReadFile(previous)
	if err != nil || string(data) != "上一轮损坏的内容" {
		t.Fatalf("旧留档被覆盖: err=%v content=%q", err, data)
	}
	matches, err := filepath.Glob(path + ".corrupt.*")
	if err != nil || len(matches) != 1 {
		t.Fatalf("应另存一份带时间戳的留档: matches=%v err=%v", matches, err)
	}
}

func TestUpdateKeepsMemoryUnchangedWhenSaveFails(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "state.json")
	store, err := Load(path)
	if err != nil {
		t.Fatal(err)
	}
	// 用目录占据目标文件名，使临时文件无法 Rename 到目标路径。
	if err := os.Remove(path); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(path, 0o700); err != nil {
		t.Fatal(err)
	}

	err = store.Update(func(st *State) {
		st.Servers = append(st.Servers, Server{Name: "should-not-commit"})
	})
	if err == nil {
		t.Fatal("期望持久化失败")
	}
	if got := store.Get(); len(got.Servers) != 0 {
		t.Fatalf("落盘失败后内存状态不应改变，实际 servers=%d", len(got.Servers))
	}
}

func TestUpdatePersistsBeforePublishingMemory(t *testing.T) {
	path := filepath.Join(t.TempDir(), "state.json")
	store, err := Load(path)
	if err != nil {
		t.Fatal(err)
	}
	if err := store.Update(func(st *State) {
		st.Servers = append(st.Servers, Server{Name: "persisted"})
	}); err != nil {
		t.Fatal(err)
	}
	reloaded, err := Load(path)
	if err != nil {
		t.Fatal(err)
	}
	if got := reloaded.Get(); len(got.Servers) != 1 || got.Servers[0].Name != "persisted" {
		t.Fatalf("重载状态不符合预期: %+v", got.Servers)
	}
}


// Get 必须返回独立副本，调用方修改嵌套 map/slice 不得污染 Store 内部状态。
func TestGetReturnsDeepCopy(t *testing.T) {
	path := filepath.Join(t.TempDir(), "state.json")
	store, err := Load(path)
	if err != nil {
		t.Fatal(err)
	}
	if err := store.Update(func(st *State) {
		st.Servers = append(st.Servers, Server{Name: "original"})
		st.ProcessedMoves["rule-a"] = "hash-a"
	}); err != nil {
		t.Fatal(err)
	}

	copy := store.Get()
	copy.Servers[0].Name = "mutated"
	copy.ProcessedMoves["rule-a"] = "mutated"
	copy.ProcessedMoves["new"] = "entry"

	got := store.Get()
	if got.Servers[0].Name != "original" {
		t.Fatalf("修改 Get 返回值污染了 Store: server=%q", got.Servers[0].Name)
	}
	if got.ProcessedMoves["rule-a"] != "hash-a" {
		t.Fatalf("修改嵌套 map 污染了 Store: value=%q", got.ProcessedMoves["rule-a"])
	}
	if _, ok := got.ProcessedMoves["new"]; ok {
		t.Fatal("Get 返回的 map 不应与 Store 内部共享")
	}
}

// 并发 Update 必须串行持久化，不能丢失成功提交的变更。
func TestConcurrentUpdatesArePersisted(t *testing.T) {
	path := filepath.Join(t.TempDir(), "state.json")
	store, err := Load(path)
	if err != nil {
		t.Fatal(err)
	}

	const workers = 24
	var wg sync.WaitGroup
	errCh := make(chan error, workers)
	for i := 0; i < workers; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			errCh <- store.Update(func(st *State) {
				st.Servers = append(st.Servers, Server{Name: fmt.Sprintf("server-%02d", i)})
			})
		}(i)
	}
	wg.Wait()
	close(errCh)
	for err := range errCh {
		if err != nil {
			t.Fatal(err)
		}
	}

	reloaded, err := Load(path)
	if err != nil {
		t.Fatal(err)
	}
	if got := len(reloaded.Get().Servers); got != workers {
		t.Fatalf("并发更新丢失：want=%d got=%d", workers, got)
	}
}

// 状态文件包含下载器凭据，Unix 文件权限必须限制为属主读写。
func TestStateFilePermissionsAreOwnerOnly(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("Windows 文件权限语义不同")
	}
	path := filepath.Join(t.TempDir(), "state.json")
	if _, err := Load(path); err != nil {
		t.Fatal(err)
	}
	info, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	if got := info.Mode().Perm(); got != 0o600 {
		t.Fatalf("状态文件权限应为 0600，实际为 %04o", got)
	}
}


// 备份路径必须通过排他创建预留；即使连续调用也不能分配同一个文件名。
func TestReserveCorruptBackupPathIsExclusive(t *testing.T) {
	path := filepath.Join(t.TempDir(), "sa-state.json")
	first, err := reserveCorruptBackupPath(path)
	if err != nil {
		t.Fatal(err)
	}
	second, err := reserveCorruptBackupPath(path)
	if err != nil {
		t.Fatal(err)
	}
	if first == second {
		t.Fatalf("重复预留返回相同路径：%q", first)
	}
	for _, candidate := range []string{first, second} {
		if _, err := os.Stat(candidate); err != nil {
			t.Fatalf("预留文件不存在 %q: %v", candidate, err)
		}
	}
}
