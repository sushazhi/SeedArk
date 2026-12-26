package models

import "strings"

// TrackerErrorCode 种子级 Error 中「tracker 错误」的取值。
// 与 Transmission RPC 的 error=2（tracker error）保持同一语义；
// 前端状态筛选、侧栏错误分布与错误通知都按 models.ActiveError 判定。
const TrackerErrorCode int64 = 2

// IsTrackerLevelError 是否 tracker 级错误码：1=tracker 警告，2=tracker 连接失败
// （Transmission RPC 枚举，qBittorrent 驱动回填也使用 2）。本地硬错误（3，如
// 文件缺失）不属于此类。
func IsTrackerLevelError(code int64) bool { return code == 1 || code == TrackerErrorCode }

// TrackerActive 该种子当前是否会发起 tracker 宣告。
// 暂停/停止（Status == 0）的种子不再宣告，tracker 列表里保留的只是暂停前（含
// Transmission 停止时的 stopped 收尾宣告）的最后结果，属于陈旧状态，不能计入
// tracker 健康度、告警通知与 MCP 诊断；与 ActiveError 对暂停种子的口径保持一致。
func TrackerActive(t *Torrent) bool {
	return t != nil && t.Status != 0
}

// ActiveError 种子当前是否存在需要展示与告警的活动错误。
// 暂停/停止（Status == 0）的种子不再 announce，tracker 级错误只是暂停前残留的
// 陈旧状态：继续算错误会让暂停种子永久标红，恢复做种后重新由 tracker 状态推导。
// 本地硬错误（文件缺失等）暂停后仍是真问题，继续算活动错误。
func ActiveError(t *Torrent) bool {
	if t == nil || t.Error <= 0 {
		return false
	}
	return !(t.Status == 0 && IsTrackerLevelError(t.Error))
}

// DefaultTrackerErrorResult 下载器没给出具体 tracker 失败文案时的兜底原文，
// 与 Transmission 的「无法连接 tracker」一致，前端按该文案做本地化映射。
const DefaultTrackerErrorResult = "Could not connect to tracker"

// TrackerUnreachable 按统一口径判定种子是否「tracker 不可达」：
// 所有非备用 tracker 都没有成功 announce 过，且至少一个尝试过（LastAnnounceTime > 0）。
// 命中时同时返回最近一个失败 tracker 的原始结果文案（缺少文案时用兜底文案）。
//
// Transmission 只在 tracker 级暴露连接失败（种子级 error 仍为 0），qBittorrent 的
// tracker 失败状态也只体现在 /torrents/trackers；驱动映射与做种策略保护栏共用本函数，
// 避免多处口径漂移。
func TrackerUnreachable(stats []TrackerStat) (bool, string) {
	attempted := false
	var latest int64 = -1
	result := ""
	for _, ts := range stats {
		if ts.IsBackup {
			continue
		}
		// qBittorrent 会在 tracker 列表里附带 ** [DHT] ** 等伪 tracker，不参与判定
		if strings.HasPrefix(ts.Announce, "**") {
			continue
		}
		if ts.LastAnnounceSucceeded {
			return false, ""
		}
		if ts.LastAnnounceTime > 0 {
			attempted = true
			if ts.LastAnnounceResult != "" && ts.LastAnnounceTime > latest {
				latest = ts.LastAnnounceTime
				result = ts.LastAnnounceResult
			}
		}
	}
	if !attempted {
		return false, ""
	}
	if result == "" {
		result = DefaultTrackerErrorResult
	}
	return true, result
}
