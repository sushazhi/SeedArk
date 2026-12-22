package platform

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// repoFile 从测试运行目录向上查找仓库根目录，读取指定的仓库内文件。
// 兼容 go test 在包目录与仓库根目录两种执行位置。
func repoFile(t *testing.T, rel string) string {
	t.Helper()
	dir, err := os.Getwd()
	if err != nil {
		t.Fatalf("获取工作目录失败: %v", err)
	}
	for i := 0; i < 6; i++ {
		candidate := filepath.Join(dir, rel)
		if data, err := os.ReadFile(candidate); err == nil {
			return string(data)
		}
		parent := filepath.Dir(dir)
		if parent == dir {
			break
		}
		dir = parent
	}
	t.Fatalf("未找到仓库内文件: %s", rel)
	return ""
}

// TestCSPKeepsScriptSrcSelf 校验 CSP 脚本策略仍为同源，未为内联脚本放行 unsafe-inline。
func TestCSPKeepsScriptSrcSelf(t *testing.T) {
	policy := (SecurityPolicy{}).ContentSecurityPolicy("example.com")
	var scriptSrc string
	for _, directive := range strings.Split(policy, ";") {
		fields := strings.Fields(strings.TrimSpace(directive))
		if len(fields) > 0 && fields[0] == "script-src" {
			scriptSrc = strings.TrimSpace(directive)
			break
		}
	}
	if scriptSrc == "" {
		t.Fatalf("CSP 缺少 script-src 指令: %s", policy)
	}
	if !strings.Contains(scriptSrc, "'self'") {
		t.Fatalf("script-src 应保留 'self': %s", scriptSrc)
	}
	if strings.Contains(scriptSrc, "'unsafe-inline'") {
		t.Fatalf("script-src 不应放行 unsafe-inline: %s", scriptSrc)
	}
}

// TestFrontendIndexHasNoInlineScript 校验自愈脚本以同源外部静态资源引入，
// 不会被 script-src 'self' 拦截（缺陷 #21）。
func TestFrontendIndexHasNoInlineScript(t *testing.T) {
	html := repoFile(t, filepath.Join("frontend", "index.html"))
	if !strings.Contains(html, `src="./heal-cache.js"`) {
		t.Fatal("index.html 应通过外部静态脚本引入缓存自愈脚本")
	}
	if strings.Contains(html, "<script>") {
		t.Fatal("index.html 不应包含内联脚本")
	}
}
