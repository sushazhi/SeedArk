package api

import (
	"fmt"
	"net/http"
	"testing"
)

// 保存服务器时省略 user 应沿用旧用户名，与 pass 的 *string 语义对齐；
// 显式传空串才清空（回归报告 #13）。
func TestSaveServersPreservesUserWhenOmitted(t *testing.T) {
	f := newMemberFixture(t)
	f.engine.POST("/api/servers", f.handler.saveServers)

	// 先落一行带用户名与密码的服务器
	body := fmt.Sprintf(`{"servers":[{"name":"本地","type":"qbittorrent","url":%q,"user":"admin","pass":"pw123","enabled":true}]}`, f.mocks[0].URL)
	code, resp := f.doJSON(t, "POST", "/api/servers", body)
	if code != http.StatusOK {
		t.Fatalf("初始保存服务器失败: status=%d resp=%v", code, resp)
	}

	// 再次保存不带 user/pass：用户名与密码都应沿用旧值
	body = fmt.Sprintf(`{"servers":[{"name":"本地","type":"qbittorrent","url":%q,"enabled":true}]}`, f.mocks[0].URL)
	code, resp = f.doJSON(t, "POST", "/api/servers", body)
	if code != http.StatusOK {
		t.Fatalf("省略凭据保存服务器失败: status=%d resp=%v", code, resp)
	}
	saved := f.handler.state.Get().Servers
	if len(saved) != 1 {
		t.Fatalf("期望保存一行，实际 %+v", saved)
	}
	if saved[0].User != "admin" {
		t.Errorf("省略 user 时应沿用旧用户名，实际 %q", saved[0].User)
	}
	if saved[0].Pass != "pw123" {
		t.Errorf("省略 pass 时应沿用旧密码，实际 %q", saved[0].Pass)
	}

	// 显式传空串才清空用户名
	body = fmt.Sprintf(`{"servers":[{"name":"本地","type":"qbittorrent","url":%q,"user":"","enabled":true}]}`, f.mocks[0].URL)
	code, resp = f.doJSON(t, "POST", "/api/servers", body)
	if code != http.StatusOK {
		t.Fatalf("显式清空用户名保存失败: status=%d resp=%v", code, resp)
	}
	saved = f.handler.state.Get().Servers
	if len(saved) != 1 {
		t.Fatalf("期望保存一行，实际 %+v", saved)
	}
	if saved[0].User != "" {
		t.Errorf("显式空串应清空用户名，实际 %q", saved[0].User)
	}
}
