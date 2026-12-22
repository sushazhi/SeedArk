package models

import "testing"

func TestAggregateTrackerHealthReliableSince(t *testing.T) {
	const now = int64(1_700_000_000)
	failing := func(at int64, estimated bool) *Torrent {
		return &Torrent{
			ID: 1, ActivityDate: now,
			TrackerStats: []TrackerStat{{
				Host: "t.example", Announce: "https://t.example/announce", AnnounceState: 3,
				LastAnnounceResult: "Timeout", LastAnnounceTime: at, LastAnnounceTimeEstimated: estimated,
			}},
		}
	}

	// 真实宣告时间：既用于展示 Since，也作为可信故障起点 ReliableSince
	got := AggregateTrackerHealth([]*Torrent{failing(now-120, false)}, now)
	if len(got) != 1 || got[0].State != "issues" || got[0].Since != now-120 || got[0].ReliableSince != now-120 {
		t.Fatalf("真实宣告时间应同时作为 Since 与 ReliableSince，得到 %+v", got)
	}

	// 估算时间（qBittorrent）：Since 保持原有展示口径，但 ReliableSince 必须为 0，
	// 调用方不能拿它判断「已持续多久」
	got = AggregateTrackerHealth([]*Torrent{failing(now-7200, true)}, now)
	if len(got) != 1 || got[0].Since != now-7200 {
		t.Fatalf("估算时间仍按原口径给出 Since，得到 %+v", got)
	}
	if got[0].ReliableSince != 0 {
		t.Fatalf("估算时间不应作为可信故障起点，得到 ReliableSince=%d", got[0].ReliableSince)
	}
}
