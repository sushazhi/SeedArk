package api

import (
	"fmt"
	"net/http"
	"strings"
	"testing"
)

func TestSaveServersAssignsUniqueIDsForDuplicateRows(t *testing.T) {
	f := newMemberFixture(t)
	f.engine.POST("/api/servers", f.handler.saveServers)
	st := f.handler.state.Get()
	if len(st.Servers) < 2 || st.Servers[0].ID == "" || st.Servers[1].ID == "" {
		t.Fatalf("测试前置：加载后服务器应有稳定 ID: %+v", st.Servers)
	}
	sharedID := st.Servers[0].ID
	body := fmt.Sprintf(`{"servers":[
		{"id":%q,"name":"本地","type":"qbittorrent","url":%q,"user":"","enabled":true},
		{"id":%q,"name":"另一行","type":"qbittorrent","url":%q,"user":"","enabled":true}
	]}`, sharedID, f.mocks[0].URL, sharedID, f.mocks[1].URL)
	code, resp := f.doJSON(t, "POST", "/api/servers", body)
	if code != http.StatusOK {
		t.Fatalf("保存服务器失败: %d %v", code, resp)
	}
	saved := f.handler.state.Get().Servers
	if len(saved) != 2 {
		t.Fatalf("期望保存两行，实际 %+v", saved)
	}
	if saved[0].ID != sharedID {
		t.Fatalf("第一行应保留原 ID，实际 %q", saved[0].ID)
	}
	if saved[1].ID == "" || saved[1].ID == saved[0].ID {
		t.Fatalf("重复 ID 的第二行必须生成新 ID，实际 %q vs %q", saved[0].ID, saved[1].ID)
	}

	// 两行都不带 ID 且连接参数完全一致：只能有一行认领旧服务器，另一行必须分到新 ID
	body = fmt.Sprintf(`{"servers":[
		{"name":"同名","type":"qbittorrent","url":%q,"user":"","enabled":true},
		{"name":"同名","type":"qbittorrent","url":%q,"user":"","enabled":true}
	]}`, f.mocks[1].URL, f.mocks[1].URL)
	code, resp = f.doJSON(t, "POST", "/api/servers", body)
	if code != http.StatusOK {
		t.Fatalf("保存无 ID 服务器失败: %d %v", code, resp)
	}
	saved = f.handler.state.Get().Servers
	if len(saved) != 2 {
		t.Fatalf("期望保存两行，实际 %+v", saved)
	}
	if saved[0].ID == "" || saved[1].ID == "" || saved[0].ID == saved[1].ID {
		t.Fatalf("相同连接参数的两行应获得互不相同的 ID: %+v", saved)
	}
	if strings.TrimSpace(saved[0].ID) == "" {
		t.Fatal("ID 不应为空")
	}
}
