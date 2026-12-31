package state

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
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


// 连续归档损坏状态时必须保留每一份原件，不能覆盖已有备份。
func TestArchiveCorruptStateFileKeepsEveryBackup(t *testing.T) {
	path := filepath.Join(t.TempDir(), "sa-state.json")
	if err := os.WriteFile(path, []byte("first broken state"), 0o600); err != nil {
		t.Fatal(err)
	}
	first, err := archiveCorruptStateFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("second broken state"), 0o600); err != nil {
		t.Fatal(err)
	}
	second, err := archiveCorruptStateFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if first == second {
		t.Fatalf("重复归档返回相同路径：%q", first)
	}
	for name, want := range map[string]string{first: "first broken state", second: "second broken state"} {
		got, err := os.ReadFile(name)
		if err != nil || string(got) != want {
			t.Fatalf("备份内容不符 %q: got=%q err=%v want=%q", name, got, err, want)
		}
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("成功归档后原路径应被移除，stat err=%v", err)
	}
}


// v3 以前的状态文件缺少新增映射字段；加载时必须补齐，且旧 move 动作安全降级。
func TestLoadLegacyStateNormalizesNewFields(t *testing.T) {
	path := filepath.Join(t.TempDir(), "legacy.json")
	legacy := `{"servers":[{"name":"legacy","url":"http://127.0.0.1:9091"}],"seedPolicyRules":[{"id":"old-rule","action":"move"}]}`
	if err := os.WriteFile(path, []byte(legacy), 0o600); err != nil {
		t.Fatal(err)
	}
	store, err := Load(path)
	if err != nil {
		t.Fatal(err)
	}
	got := store.Get()
	if len(got.Servers) != 1 || got.Servers[0].Name != "legacy" {
		t.Fatalf("旧下载器配置未保留：%+v", got.Servers)
	}
	if len(got.SeedPolicyRules) != 1 || got.SeedPolicyRules[0].Action != PolicyActionPause {
		t.Fatalf("旧 move 动作未安全降级：%+v", got.SeedPolicyRules)
	}
	if got.ProcessedMoves == nil || got.ProcessedPolicy == nil || got.SpeedPolicyApplied == nil {
		t.Fatal("旧状态缺少的 map 字段应被 normalize 补齐")
	}
	if got.SpeedPolicyRules == nil || got.SiteProfiles == nil {
		t.Fatal("旧状态缺少的 slice 字段应被 normalize 补齐")
	}
}


// 如果状态文件在 Load 读取损坏内容后被外部修复/替换，归档不得把新文件覆盖成默认状态。
func TestArchiveCorruptStateFileRejectsConcurrentReplacement(t *testing.T) {
	path := filepath.Join(t.TempDir(), "sa-state.json")
	original := []byte("{broken json")
	repaired := []byte(`{"servers":[]}`)
	if err := os.WriteFile(path, original, 0o600); err != nil {
		t.Fatal(err)
	}
	// 模拟 Load 读到损坏内容后，外部进程先修复了文件。
	if err := os.WriteFile(path, repaired, 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := archiveCorruptStateFile(path, original); err == nil {
		t.Fatal("文件内容已变化时应拒绝归档")
	}
	got, err := os.ReadFile(path)
	if err != nil || string(got) != string(repaired) {
		t.Fatalf("外部修复后的文件必须保留，got=%q err=%v", got, err)
	}
	matches, err := filepath.Glob(path + ".corrupt*")
	if err != nil || len(matches) != 0 {
		t.Fatalf("拒绝归档后不应留下不完整备份：matches=%v err=%v", matches, err)
	}
}


// 旧状态中的服务器没有 ID 时，Load 必须生成并立即持久化，重启后身份保持不变。
func TestLoadMigratesAndPersistsServerIDs(t *testing.T) {
	path := filepath.Join(t.TempDir(), "state.json")
	legacy := `{"servers":[{"name":"one","type":"transmission","url":"http://one","user":"u","pass":"p","enabled":true},{"name":"two","type":"qbittorrent","url":"http://two","user":"u","pass":"p","enabled":true}]}`
	if err := os.WriteFile(path, []byte(legacy), 0o600); err != nil {
		t.Fatal(err)
	}
	store, err := Load(path)
	if err != nil { t.Fatal(err) }
	first := store.Get().Servers
	if len(first) != 2 || first[0].ID == "" || first[1].ID == "" || first[0].ID == first[1].ID {
		t.Fatalf("迁移后服务器 ID 无效: %+v", first)
	}
	reloaded, err := Load(path)
	if err != nil { t.Fatal(err) }
	second := reloaded.Get().Servers
	if second[0].ID != first[0].ID || second[1].ID != first[1].ID {
		t.Fatalf("服务器 ID 未持久化: first=%+v second=%+v", first, second)
	}
}

// 重复 ID 不允许造成两个下载器共享同一身份。
func TestNormalizeReplacesDuplicateServerIDs(t *testing.T) {
	st := State{Servers: []Server{{ID: "duplicate"}, {ID: "duplicate"}}}
	if !st.normalize() { t.Fatal("重复 ID 应触发迁移") }
	if st.Servers[0].ID == "" || st.Servers[1].ID == "" || st.Servers[0].ID == st.Servers[1].ID {
		t.Fatalf("重复 ID 未修复: %+v", st.Servers)
	}
}

// clone 必须把所有带引用语义的字段（切片、嵌套切片、map、指针）都复制一遍：
// 漏掉任何一处，调用方修改 Get() 返回值就会污染 Store 内部状态。
// 逐项修改副本里的每个嵌套元素，再确认原对象完全未受影响。
func TestCloneDoesNotShareNestedData(t *testing.T) {
	serverIdx := 1
	orig := &State{
		Servers:          []Server{{ID: "s1", Name: "orig"}},
		AutoMoveRules:    []AutoMoveRule{{ID: "m1", Sites: []string{"s"}, Labels: []string{"l"}}},
		SeedPolicyRules:  []SeedPolicyRule{{ID: "r1", Sites: []string{"s"}, Labels: []string{"l"}}},
		SeedPolicyGuard:  SeedPolicyGuard{ExcludeSites: []string{"s"}, ExcludeLabels: []string{"l"}},
		SeedPolicyLogs:   []SeedPolicyLog{{Rule: "r1", Reason: []SeedPolicyReasonPart{{Kind: "ratio"}}}},
		SpeedPolicyRules: []SpeedPolicyRule{{ID: "sp1", Sites: []string{"s"}, Labels: []string{"l"}}},
		SiteProfiles: []SiteProfile{{
			ID:       "p1",
			Name:     "profile",
			Trackers: []string{"tracker.example"},
			Levels: []SiteLevel{{
				Name:         "L1",
				Alternatives: []SiteLevel{{Name: "alt"}},
			}},
		}},
		SpeedPolicyApplied: map[int64]SpeedApplied{1: {Down: 10, ServerIndex: &serverIdx}},
		ProcessedMoves:     map[string]string{"k": "v"},
		ProcessedPolicy:    map[string]string{"k": "v"},
	}

	cp := orig.clone()

	cp.Servers[0].Name = "mutated"
	cp.AutoMoveRules[0].Sites[0] = "mutated"
	cp.AutoMoveRules[0].Labels[0] = "mutated"
	cp.SeedPolicyRules[0].Sites[0] = "mutated"
	cp.SeedPolicyRules[0].Labels[0] = "mutated"
	cp.SeedPolicyGuard.ExcludeSites[0] = "mutated"
	cp.SeedPolicyGuard.ExcludeLabels[0] = "mutated"
	cp.SeedPolicyLogs[0].Reason[0].Kind = "mutated"
	cp.SpeedPolicyRules[0].Sites[0] = "mutated"
	cp.SpeedPolicyRules[0].Labels[0] = "mutated"
	cp.SiteProfiles[0].Trackers[0] = "mutated"
	cp.SiteProfiles[0].Levels[0].Name = "mutated"
	cp.SiteProfiles[0].Levels[0].Alternatives[0].Name = "mutated"
	applied := cp.SpeedPolicyApplied[1]
	*applied.ServerIndex = 99
	applied.Down = 99
	cp.SpeedPolicyApplied[1] = applied
	cp.ProcessedMoves["k"] = "mutated"
	cp.ProcessedMoves["new"] = "x"
	cp.ProcessedPolicy["k"] = "mutated"
	cp.ProcessedPolicy["new"] = "x"

	if orig.Servers[0].Name != "orig" ||
		orig.AutoMoveRules[0].Sites[0] != "s" || orig.AutoMoveRules[0].Labels[0] != "l" ||
		orig.SeedPolicyRules[0].Sites[0] != "s" || orig.SeedPolicyRules[0].Labels[0] != "l" ||
		orig.SeedPolicyGuard.ExcludeSites[0] != "s" || orig.SeedPolicyGuard.ExcludeLabels[0] != "l" ||
		orig.SeedPolicyLogs[0].Reason[0].Kind != "ratio" ||
		orig.SpeedPolicyRules[0].Sites[0] != "s" || orig.SpeedPolicyRules[0].Labels[0] != "l" ||
		orig.SiteProfiles[0].Trackers[0] != "tracker.example" ||
		orig.SiteProfiles[0].Levels[0].Name != "L1" || orig.SiteProfiles[0].Levels[0].Alternatives[0].Name != "alt" {
		t.Fatal("修改副本污染了原状态的切片字段")
	}
	if orig.SpeedPolicyApplied[1].Down != 10 || *orig.SpeedPolicyApplied[1].ServerIndex != 1 {
		t.Fatal("修改副本污染了原状态的 map 或指针字段")
	}
	if orig.ProcessedMoves["k"] != "v" || len(orig.ProcessedMoves) != 1 ||
		orig.ProcessedPolicy["k"] != "v" || len(orig.ProcessedPolicy) != 1 {
		t.Fatal("修改副本污染了原状态的 map 字段")
	}
}

// clone 不得与源共享任何可变引用（切片底层数组、map、指针目标）。
// 递归比较两份对象图，不依赖手写字段清单：State 或其嵌套结构以后新增引用类型字段、
// 而 clone 忘了复制时，这条测试会直接失败。
func TestCloneSharesNoMutableReferences(t *testing.T) {
	idx := 1
	orig := &State{
		Servers:            []Server{{ID: "s1", Name: "orig"}},
		AutoMoveRules:      []AutoMoveRule{{ID: "m1", Sites: []string{"s"}, Labels: []string{"l"}}},
		SeedPolicyRules:    []SeedPolicyRule{{ID: "r1", Sites: []string{"s"}, Labels: []string{"l"}}},
		SeedPolicyGuard:    SeedPolicyGuard{ExcludeSites: []string{"s"}, ExcludeLabels: []string{"l"}},
		SeedPolicyLogs:     []SeedPolicyLog{{Rule: "r1", Reason: []SeedPolicyReasonPart{{Kind: "ratio"}}}},
		SpeedPolicyRules:   []SpeedPolicyRule{{ID: "sp1", Sites: []string{"s"}, Labels: []string{"l"}}},
		SiteProfiles:       []SiteProfile{{ID: "p1", Name: "profile", Trackers: []string{"tracker.example"}, Levels: []SiteLevel{{Name: "L1", Alternatives: []SiteLevel{{Name: "alt"}}}}}},
		SpeedPolicyApplied: map[int64]SpeedApplied{1: {Down: 10, ServerIndex: &idx}},
		ProcessedMoves:     map[string]string{"k": "v"},
		ProcessedPolicy:    map[string]string{"k": "v"},
	}
	cp := orig.clone()
	if err := noSharedMutable(reflect.ValueOf(orig), reflect.ValueOf(cp), "State"); err != nil {
		t.Fatal(err)
	}
}

// noSharedMutable 递归检查克隆与源对象之间没有共享的可变引用。
func noSharedMutable(a, b reflect.Value, path string) error {
	if !a.IsValid() || !b.IsValid() || a.Type() != b.Type() {
		return nil
	}
	switch a.Kind() {
	case reflect.Pointer:
		if a.IsNil() || b.IsNil() {
			if a.IsNil() != b.IsNil() {
				return fmt.Errorf("%s: 指针 nil 状态不一致", path)
			}
			return nil
		}
		if a.Pointer() == b.Pointer() {
			return fmt.Errorf("%s: 克隆与原对象共享指针目标", path)
		}
		return noSharedMutable(a.Elem(), b.Elem(), path+".*")
	case reflect.Interface:
		if a.IsNil() || b.IsNil() {
			return nil
		}
		return noSharedMutable(a.Elem(), b.Elem(), path)
	case reflect.Slice:
		if a.IsNil() || b.IsNil() {
			return nil
		}
		if a.Len() > 0 && b.Len() > 0 && a.Index(0).Addr().Pointer() == b.Index(0).Addr().Pointer() {
			return fmt.Errorf("%s: 克隆与原对象共享切片底层数组", path)
		}
		for i := 0; i < a.Len() && i < b.Len(); i++ {
			if err := noSharedMutable(a.Index(i), b.Index(i), fmt.Sprintf("%s[%d]", path, i)); err != nil {
				return err
			}
		}
	case reflect.Map:
		if a.IsNil() || b.IsNil() {
			return nil
		}
		if a.UnsafePointer() == b.UnsafePointer() {
			return fmt.Errorf("%s: 克隆与原对象共享 map", path)
		}
		iter := a.MapRange()
		for iter.Next() {
			bv := b.MapIndex(iter.Key())
			if !bv.IsValid() {
				continue
			}
			if err := noSharedMutable(iter.Value(), bv, fmt.Sprintf("%s[%v]", path, iter.Key().Interface())); err != nil {
				return err
			}
		}
	case reflect.Struct:
		for i := 0; i < a.NumField(); i++ {
			if err := noSharedMutable(a.Field(i), b.Field(i), path+"."+a.Type().Field(i).Name); err != nil {
				return err
			}
		}
	}
	return nil
}

// clone 出来的副本与 JSON 往返结果在可序列化内容上必须一致（未变化的字段原样保留）。
func TestClonePreservesSerializableContent(t *testing.T) {
	orig := &State{
		Servers:          []Server{{ID: "s1", Name: "one", URL: "http://x", Enabled: true}},
		AutoMoveRules:    []AutoMoveRule{{ID: "m1", Sites: []string{"a"}, TargetDir: "/d"}},
		SeedPolicyRules:  []SeedPolicyRule{{ID: "r1", Action: PolicyActionPause, MinRatio: 1.5}},
		SeedPolicyGuard:  SeedPolicyGuard{Enforce: true, ExcludeSites: []string{"x"}},
		SeedPolicyLogs:   []SeedPolicyLog{{Rule: "r1", Reason: []SeedPolicyReasonPart{{Kind: "ratio", Actual: 2, Target: 1}}}},
		SpeedPolicyRules: []SpeedPolicyRule{{ID: "sp1", DownLimit: 100, Sites: []string{"a"}}},
		SiteProfiles:     []SiteProfile{{ID: "p1", Trackers: []string{"t"}, Levels: []SiteLevel{{Name: "L1", Alternatives: []SiteLevel{{Name: "alt"}}}}}},
		SpeedPolicyApplied: map[int64]SpeedApplied{7: {Down: 5, Honors: true, ServerKey: "k", LocalID: 7}},
		ProcessedMoves:     map[string]string{"a": "1"},
		ProcessedPolicy:    map[string]string{"b": "2"},
	}
	orig.normalize()
	want, err := json.Marshal(orig)
	if err != nil {
		t.Fatal(err)
	}
	got, err := json.Marshal(orig.clone())
	if err != nil {
		t.Fatal(err)
	}
	if string(want) != string(got) {
		t.Fatalf("clone 改变了状态内容:\nwant=%s\ngot=%s", want, got)
	}
}
