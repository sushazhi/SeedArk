package api

import "testing"

// 内容布局归一化：前端小写令牌 → qBittorrent Web API 枚举值
func TestBuildAddOptionsNormalizesEnumValues(t *testing.T) {
	layouts := map[string]string{
		"":            "",
		"original":    "Original",
		"subfolder":   "Subfolder",
		"noSubfolder": "NoSubfolder",
	}
	for in, want := range layouts {
		opts, err := buildAddOptions(addOptionsInput{
			Sequential: true, SkipHashCheck: true,
			ContentLayout: in, DownloadLimit: 100, UploadLimit: 200,
		})
		if err != nil {
			t.Fatalf("buildAddOptions(%q): %v", in, err)
		}
		if opts.ContentLayout != want {
			t.Errorf("contentLayout(%q) = %q, 期望 %q", in, opts.ContentLayout, want)
		}
		if !opts.SequentialDownload || opts.FirstLastPiecePrio || !opts.SkipHashCheck {
			t.Errorf("布尔选项透传错误: %+v", opts)
		}
		if opts.DownloadLimit != 100 || opts.UploadLimit != 200 {
			t.Errorf("限速透传错误: %+v", opts)
		}
	}

	conds := map[string]string{
		"":                  "",
		"none":              "None",
		"metadataReceived":  "MetadataReceived",
		"filesChecked":      "FilesChecked",
		"fileschecked":      "FilesChecked", // 大小写不敏感
	}
	for in, want := range conds {
		opts, err := buildAddOptions(addOptionsInput{StopCondition: in})
		if err != nil {
			t.Fatalf("buildAddOptions(stop=%q): %v", in, err)
		}
		if opts.StopCondition != want {
			t.Errorf("stopCondition(%q) = %q, 期望 %q", in, opts.StopCondition, want)
		}
	}
}

// 其余字段原样透传，字符串两端空白被裁掉
func TestBuildAddOptionsPassesThroughFields(t *testing.T) {
	ratio := 1.5
	seedTime := int64(60)
	inactive := int64(-1)
	opts, err := buildAddOptions(addOptionsInput{
		Category:                 " movies ",
		Rename:                   " new-name ",
		AutoTMM:                  true,
		DownloadPath:             " /tmp/incomplete ",
		AddToTopOfQueue:          true,
		Forced:                   true,
		RatioLimit:               &ratio,
		SeedingTimeLimit:         &seedTime,
		InactiveSeedingTimeLimit: &inactive,
	})
	if err != nil {
		t.Fatalf("buildAddOptions: %v", err)
	}
	if opts.Category != "movies" || opts.Rename != "new-name" || opts.DownloadPath != "/tmp/incomplete" {
		t.Errorf("字符串字段处理错误: %+v", opts)
	}
	if !opts.AutoTMM || !opts.AddToTopOfQueue || !opts.Forced {
		t.Errorf("布尔字段透传错误: %+v", opts)
	}
	if opts.RatioLimit == nil || *opts.RatioLimit != 1.5 ||
		opts.SeedingTimeLimit == nil || *opts.SeedingTimeLimit != 60 ||
		opts.InactiveSeedingTimeLimit == nil || *opts.InactiveSeedingTimeLimit != -1 {
		t.Errorf("分享限制透传错误: %+v", opts)
	}
}

func TestBuildAddOptionsRejectsInvalidValues(t *testing.T) {
	neg := -3.0
	cases := []addOptionsInput{
		{ContentLayout: "bogus"},
		{StopCondition: "bogus"},
		{DownloadLimit: -1},
		{UploadLimit: 20_000_000},
		{RatioLimit: &neg},
		{SeedingTimeLimit: func() *int64 { v := int64(-3); return &v }()},
		{InactiveSeedingTimeLimit: func() *int64 { v := int64(-3); return &v }()},
	}
	for i, in := range cases {
		if _, err := buildAddOptions(in); err == nil {
			t.Errorf("case %d 应报错: %+v", i, in)
		}
	}
}