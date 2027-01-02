package config

import (
	"os"
	"path/filepath"
	"testing"
)

// 切到干净临时目录并隔离环境变量，避免读到宿主机上的 config.yaml / .env。
func setupConfigTestDir(t *testing.T) {
	t.Helper()
	dir := t.TempDir()
	oldwd, err := os.Getwd()
	if err != nil {
		t.Fatalf("获取工作目录失败: %v", err)
	}
	if err := os.Chdir(dir); err != nil {
		t.Fatalf("切换临时目录失败: %v", err)
	}
	t.Cleanup(func() { _ = os.Chdir(oldwd) })
	t.Setenv("HOME", dir)
	t.Setenv("USERPROFILE", dir)
	t.Setenv("SA_DATA_DIR", "")
}

// 打包渠道通过 FEEDBACK_LINKS 注入反馈入口：合法项保留并补齐英文名，非法/重复项丢弃。
func TestLoadFeedbackLinksFromEnv(t *testing.T) {
	setupConfigTestDir(t)
	t.Setenv("FEEDBACK_LINKS", `[
		{"label":"应用仓库","labelEn":"App repo","url":"https://github.com/owner/repo/issues"},
		{"label":"缺英文","url":"http://example.com/issues"},
		{"label":"坏协议","url":"javascript:alert(1)"},
		{"label":"","labelEn":"","url":"https://example.com/empty"},
		{"label":"重复","url":"https://github.com/owner/repo/issues"}
	]`)

	cfg, err := Load()
	if err != nil {
		t.Fatalf("加载配置失败: %v", err)
	}
	if len(cfg.FeedbackLinks) != 2 {
		t.Fatalf("应保留 2 条合法反馈入口，实际 %+v", cfg.FeedbackLinks)
	}
	if got := cfg.FeedbackLinks[0]; got.Label != "应用仓库" || got.LabelEn != "App repo" || got.URL != "https://github.com/owner/repo/issues" {
		t.Fatalf("第一条解析异常: %+v", got)
	}
	if got := cfg.FeedbackLinks[1]; got.LabelEn != "缺英文" {
		t.Fatalf("英文名称缺省应回退中文，实际 %+v", got)
	}
}

// 未注入时为空（关于页只显示 UI 仓库）；格式错误的环境变量只忽略、不让启动失败。
func TestLoadFeedbackLinksEmptyAndInvalid(t *testing.T) {
	setupConfigTestDir(t)
	t.Setenv("FEEDBACK_LINKS", "")
	cfg, err := Load()
	if err != nil {
		t.Fatalf("加载配置失败: %v", err)
	}
	if len(cfg.FeedbackLinks) != 0 {
		t.Fatalf("未注入时不应有反馈入口，实际 %+v", cfg.FeedbackLinks)
	}

	t.Setenv("FEEDBACK_LINKS", "not-json")
	cfg, err = Load()
	if err != nil {
		t.Fatalf("非法 FEEDBACK_LINKS 不应阻断启动: %v", err)
	}
	if len(cfg.FeedbackLinks) != 0 {
		t.Fatalf("非法 FEEDBACK_LINKS 应被忽略，实际 %+v", cfg.FeedbackLinks)
	}
}

// 支持在 config.yaml 中配置 feedback_links。
func TestLoadFeedbackLinksFromYAML(t *testing.T) {
	setupConfigTestDir(t)
	t.Setenv("FEEDBACK_LINKS", "")
	// 显式 unset 才能走到 yaml 分支
	if err := os.Unsetenv("FEEDBACK_LINKS"); err != nil {
		t.Fatalf("清理环境变量失败: %v", err)
	}
	yaml := "feedback_links:\n" +
		"  - label: \"应用仓库\"\n" +
		"    labelEn: \"App repo\"\n" +
		"    url: \"https://github.com/owner/repo/issues\"\n"
	if err := os.WriteFile(filepath.Join(".", "config.yaml"), []byte(yaml), 0o600); err != nil {
		t.Fatalf("写入 config.yaml 失败: %v", err)
	}

	cfg, err := Load()
	if err != nil {
		t.Fatalf("加载配置失败: %v", err)
	}
	if len(cfg.FeedbackLinks) != 1 || cfg.FeedbackLinks[0].URL != "https://github.com/owner/repo/issues" {
		t.Fatalf("config.yaml 的 feedback_links 未生效: %+v", cfg.FeedbackLinks)
	}
}
