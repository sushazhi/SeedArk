package api

import (
	"strconv"

	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/notify"
)

// trackerAlertStaleS 与前端 useTrackerHealth 的失败记忆陈旧阈值一致（90 秒）：
// 轮询中断期间 tracker 可能已恢复并再次失败，超过该时长未确认的旧记忆不能沿用。
const trackerAlertStaleS int64 = 90

// trackerAlertEpisode 一个 tracker 主机当前这场连续故障的状态。
type trackerAlertEpisode struct {
	since    int64 // 本轮连续故障起点（epoch 秒）
	seenAt   int64 // 最近一次确认该主机仍故障的观察时刻
	notified bool  // 本轮故障是否已发过通知
}

// detectTrackerAlerts 按主机聚合 tracker 健康度，对「整站不可达（持续 ≥10 分钟）」
// 与「被站点拒绝」各发一条通知。同一场故障只发一条，恢复后再次故障才会重新提醒；
// 逐种子的 tracker 级错误不再走 torrent.error，避免一个站挂掉时按种子数量刷屏。
func (h *Hub) detectTrackerAlerts(torrents []*models.Torrent, now int64) {
	if h.notify == nil || len(torrents) == 0 {
		return
	}
	health := models.AggregateTrackerHealth(torrents, now)
	var pending []notify.Notification

	h.trackerAlertMu.Lock()
	if h.trackerAlerts == nil {
		h.trackerAlerts = make(map[string]*trackerAlertEpisode)
	}
	active := make(map[string]struct{}, len(health))
	for _, hh := range health {
		// 从没宣告过的备用域/暂停种子不计故障（聚合口径里归为 ok）
		if hh.Announced == 0 {
			continue
		}
		rejected := hh.Rejected > 0 && hh.Rejected == hh.Announced
		allFailing := hh.Failing == hh.Announced
		if !allFailing && !rejected {
			continue
		}
		active[hh.Host] = struct{}{}
		// 故障起点：可信宣告时间与记忆中首次观察时刻取更早者。
		// qBittorrent 不返回真实宣告时间（ReliableSince=0），只能从首次观察起计时，
		// 与前端横幅口径一致，不会按旧活动时间把刚发生的失败判成持续数小时。
		candidate := now
		if hh.ReliableSince > 0 && hh.ReliableSince <= now {
			candidate = hh.ReliableSince
		}
		ep := h.trackerAlerts[hh.Host]
		if ep == nil || now-ep.seenAt > trackerAlertStaleS {
			ep = &trackerAlertEpisode{since: candidate}
			h.trackerAlerts[hh.Host] = ep
		} else if candidate < ep.since {
			ep.since = candidate
		}
		ep.seenAt = now
		if ep.notified {
			continue
		}
		state := ""
		switch {
		case rejected:
			state = "rejected"
		case allFailing && now-ep.since >= models.TrackerDownAfter:
			state = "down"
		}
		if state == "" {
			continue
		}
		ep.notified = true
		pending = append(pending, trackerAlertNotification(hh, state, now-ep.since))
	}
	// 已恢复或不再有种子使用的主机清掉记录，下一场故障重新提醒
	for host := range h.trackerAlerts {
		if _, ok := active[host]; !ok {
			delete(h.trackerAlerts, host)
		}
	}
	h.trackerAlertMu.Unlock()

	for _, n := range pending {
		h.notify.Add(n)
	}
}

// trackerAlertNotification 构造一条按主机聚合的 tracker 故障通知。
func trackerAlertNotification(hh models.TrackerHostHealth, state string, elapsed int64) notify.Notification {
	count := strconv.Itoa(hh.Torrents)
	if state == "rejected" {
		result := hh.Result
		if result == "" {
			result = "Tracker rejected this client"
		}
		return notify.Notification{
			Level:    notify.LevelWarning,
			Category: notify.CategoryTorrent,
			Event:    "tracker.rejected",
			Title:    "Tracker 拒绝本客户端",
			Message:  "「" + hh.Host + "」拒绝本客户端：" + result + "（影响 " + count + " 个种子）",
			Params:   map[string]string{"host": hh.Host, "count": count, "result": result},
		}
	}
	minutes := elapsed / 60
	if minutes < 1 {
		minutes = 1
	}
	mins := strconv.FormatInt(minutes, 10)
	return notify.Notification{
		Level:    notify.LevelWarning,
		Category: notify.CategoryTorrent,
		Event:    "tracker.down",
		Title:    "Tracker 无法连接",
		Message:  "「" + hh.Host + "」已持续 " + mins + " 分钟无法连接，影响 " + count + " 个种子",
		Params:   map[string]string{"host": hh.Host, "count": count, "minutes": mins},
	}
}
