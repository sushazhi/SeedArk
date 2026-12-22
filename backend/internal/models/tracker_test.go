package models

import "testing"

func TestTrackerUnreachable(t *testing.T) {
	cases := []struct {
		name     string
		stats    []TrackerStat
		want     bool
		wantText string
	}{
		{
			name: "全员失败且尝试过",
			stats: []TrackerStat{
				{Host: "a.example", Announce: "https://a.example/announce", LastAnnounceSucceeded: false, LastAnnounceTime: 100, LastAnnounceResult: "Could not connect to tracker"},
			},
			want:     true,
			wantText: "Could not connect to tracker",
		},
		{
			name: "取最近失败 tracker 的文案",
			stats: []TrackerStat{
				{Host: "a.example", Announce: "https://a.example/announce", LastAnnounceTime: 100, LastAnnounceResult: "Tracker did not respond"},
				{Host: "b.example", Announce: "https://b.example/announce", LastAnnounceTime: 200, LastAnnounceResult: "Could not connect to tracker"},
			},
			want:     true,
			wantText: "Could not connect to tracker",
		},
		{
			name: "备用 tracker 成功不算不可达",
			stats: []TrackerStat{
				{Host: "a.example", Announce: "https://a.example/announce", LastAnnounceTime: 100, LastAnnounceResult: "Could not connect to tracker"},
				{Host: "backup.example", Announce: "https://backup.example/announce", IsBackup: true, LastAnnounceSucceeded: true, LastAnnounceTime: 50},
			},
			want:     true,
			wantText: "Could not connect to tracker",
		},
		{
			name: "主 tracker 成功不算不可达",
			stats: []TrackerStat{
				{Host: "a.example", Announce: "https://a.example/announce", LastAnnounceSucceeded: true, LastAnnounceTime: 100},
				{Host: "b.example", Announce: "https://b.example/announce", LastAnnounceTime: 200, LastAnnounceResult: "Could not connect to tracker"},
			},
			want: false,
		},
		{
			name: "从未尝试过不算不可达",
			stats: []TrackerStat{
				{Host: "a.example", Announce: "https://a.example/announce", LastAnnounceTime: 0},
			},
			want: false,
		},
		{
			name: "只有备用 tracker 失败不算不可达",
			stats: []TrackerStat{
				{Host: "backup.example", Announce: "https://backup.example/announce", IsBackup: true, LastAnnounceTime: 100, LastAnnounceResult: "x"},
			},
			want: false,
		},
		{
			name: "伪 tracker 不参与判定",
			stats: []TrackerStat{
				{Host: "", Announce: "** [DHT] **", LastAnnounceSucceeded: false, LastAnnounceTime: 0},
				{Host: "a.example", Announce: "https://a.example/announce", LastAnnounceTime: 100, LastAnnounceResult: "Could not connect to tracker"},
			},
			want:     true,
			wantText: "Could not connect to tracker",
		},
		{
			name: "缺少原文时用兜底文案",
			stats: []TrackerStat{
				{Host: "a.example", Announce: "https://a.example/announce", LastAnnounceTime: 100},
			},
			want:     true,
			wantText: DefaultTrackerErrorResult,
		},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			got, text := TrackerUnreachable(c.stats)
			if got != c.want {
				t.Fatalf("TrackerUnreachable() = %v, 期望 %v", got, c.want)
			}
			if got && text != c.wantText {
				t.Fatalf("文案 = %q, 期望 %q", text, c.wantText)
			}
		})
	}
}

func TestActiveError(t *testing.T) {
	cases := []struct {
		name string
		t    Torrent
		want bool
	}{
		{"运行中 tracker 错误算活动错误", Torrent{Status: 6, Error: TrackerErrorCode}, true},
		{"运行中本地错误算活动错误", Torrent{Status: 4, Error: 3}, true},
		{"暂停中 tracker 错误不算活动错误", Torrent{Status: 0, Error: TrackerErrorCode}, false},
		{"暂停中 tracker 警告不算活动错误", Torrent{Status: 0, Error: 1}, false},
		{"暂停中本地错误仍算活动错误", Torrent{Status: 0, Error: 3}, true},
		{"无错误不算活动错误", Torrent{Status: 6, Error: 0}, false},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			if got := ActiveError(&c.t); got != c.want {
				t.Fatalf("ActiveError() = %v, 期望 %v", got, c.want)
			}
		})
	}
}
