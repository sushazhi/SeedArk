package config

import (
	"os"
	"path/filepath"
	"testing"
)

// 全新安装（无配置、无环境变量）不应自带下载器地址，避免一启动就自动连上本机
// 默认端口的 Transmission；由界面手动添加或确认自动检测结果后再建立连接。
func TestLoadDefaultsWithoutDownloaderURL(t *testing.T) {
	dir := t.TempDir()
	oldwd, err := os.Getwd()
	if err != nil {
		t.Fatalf("获取工作目录失败: %v", err)
	}
	if err := os.Chdir(dir); err != nil {
		t.Fatalf("切换临时目录失败: %v", err)
	}
	t.Cleanup(func() { _ = os.Chdir(oldwd) })

	for _, k := range []string{"SA_TYPE", "SA_URL", "SA_USER", "SA_PASS", "SA_DATA_DIR"} {
		if old, ok := os.LookupEnv(k); ok {
			t.Cleanup(func() { _ = os.Setenv(k, old) })
		} else {
			t.Cleanup(func() { _ = os.Unsetenv(k) })
		}
		if err := os.Unsetenv(k); err != nil {
			t.Fatalf("清理环境变量 %s 失败: %v", k, err)
		}
	}
	t.Setenv("HOME", dir)
	t.Setenv("USERPROFILE", dir)

	cfg, err := Load()
	if err != nil {
		t.Fatalf("加载默认配置失败: %v", err)
	}
	if cfg.TransmissionURL != "" {
		t.Fatalf("默认不应配置下载器地址，实际 %q", cfg.TransmissionURL)
	}
	if cfg.TransmissionType != "transmission" {
		t.Fatalf("默认下载器类型应为 transmission，实际 %q", cfg.TransmissionType)
	}

	// 数据目录中的 .env.local 显式写入地址后应生效（界面添加服务器后的恢复路径）
	envPath := filepath.Join(cfg.DataDir, ".env.local")
	if err := os.MkdirAll(cfg.DataDir, 0o700); err != nil {
		t.Fatalf("创建数据目录失败: %v", err)
	}
	if err := os.WriteFile(envPath, []byte("SA_TYPE=transmission\nSA_URL=http://127.0.0.1:9091/transmission/rpc\n"), 0o600); err != nil {
		t.Fatalf("写入 .env.local 失败: %v", err)
	}
	cfg, err = Load()
	if err != nil {
		t.Fatalf("加载显式配置失败: %v", err)
	}
	if cfg.TransmissionURL != "http://127.0.0.1:9091/transmission/rpc" {
		t.Fatalf("显式配置的地址未生效，实际 %q", cfg.TransmissionURL)
	}
}
