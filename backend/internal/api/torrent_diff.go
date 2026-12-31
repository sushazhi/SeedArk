package api

import (
	"slices"

	"github.com/sushazhi/seedark/backend/internal/models"
)

// sameTorrent 判断两颗种子对前端广播的内容是否完全一致。
//
// Hub 每轮用 GetTorrentsFresh 拉取，返回的整张列表都是新分配的对象，
// 指针相等永不成立；因此增量判定必须按内容比较。逐字段比较比 json.Marshal
// 后再比字节便宜一个数量级，且不产生堆分配，适合秒级轮询。
//
// 覆盖范围由 TestSameTorrentCoversAllFields 用反射兜底：models.Torrent
// 新增字段而这里漏了比较时，该测试会失败。
func sameTorrent(a, b *models.Torrent) bool {
	if a == b {
		return true
	}
	if a == nil || b == nil {
		return false
	}
	if a.ID != b.ID || a.Name != b.Name || a.HashString != b.HashString ||
		a.Creator != b.Creator || a.TotalSize != b.TotalSize || a.SizeWhenDone != b.SizeWhenDone ||
		a.PercentDone != b.PercentDone || a.Status != b.Status ||
		a.RateDownload != b.RateDownload || a.RateUpload != b.RateUpload || a.ETA != b.ETA ||
		a.UploadedEver != b.UploadedEver || a.DownloadedEver != b.DownloadedEver ||
		a.UploadRatio != b.UploadRatio || a.SecondsSeeding != b.SecondsSeeding ||
		a.Error != b.Error || a.ErrorString != b.ErrorString ||
		a.QueuePosition != b.QueuePosition || a.PeersConnected != b.PeersConnected ||
		a.PeersSendingToUs != b.PeersSendingToUs || a.PeersGettingFromUs != b.PeersGettingFromUs ||
		a.DownloadDir != b.DownloadDir || a.AddedDate != b.AddedDate || a.DateCreated != b.DateCreated ||
		a.ContentPath != b.ContentPath || a.DoneDate != b.DoneDate || a.ActivityDate != b.ActivityDate ||
		a.IsFinished != b.IsFinished || a.IsStalled != b.IsStalled || a.IsPrivate != b.IsPrivate ||
		a.MagnetLink != b.MagnetLink || a.FileCount != b.FileCount ||
		a.HaveValid != b.HaveValid || a.HaveUnchecked != b.HaveUnchecked || a.LeftUntilDone != b.LeftUntilDone ||
		a.Comment != b.Comment || a.PeerLimit != b.PeerLimit ||
		a.SeedIdleLimit != b.SeedIdleLimit || a.SeedIdleMode != b.SeedIdleMode ||
		a.SeedRatioLimit != b.SeedRatioLimit || a.SeedRatioMode != b.SeedRatioMode ||
		a.BandwidthPriority != b.BandwidthPriority ||
		a.DownloadLimited != b.DownloadLimited || a.DownloadLimit != b.DownloadLimit ||
		a.UploadLimited != b.UploadLimited || a.UploadLimit != b.UploadLimit ||
		a.HonorsSessionLimits != b.HonorsSessionLimits ||
		a.ServerKey != b.ServerKey || a.ServerName != b.ServerName || a.Kind != b.Kind ||
		a.SequentialDownload != b.SequentialDownload ||
		a.Pieces != b.Pieces || a.PieceCount != b.PieceCount || a.PieceSize != b.PieceSize {
		return false
	}
	if (a.ServerIndex == nil) != (b.ServerIndex == nil) {
		return false
	}
	if a.ServerIndex != nil && *a.ServerIndex != *b.ServerIndex {
		return false
	}
	// Labels 不带 omitempty：nil 序列化为 null、空切片为 []，两者字节不同，必须区分。
	if (a.Labels == nil) != (b.Labels == nil) {
		return false
	}
	return slices.Equal(a.Labels, b.Labels) &&
		slices.Equal(a.Groups, b.Groups) &&
		slices.Equal(a.TrackerStats, b.TrackerStats) &&
		slices.Equal(a.Files, b.Files) &&
		slices.Equal(a.FileStats, b.FileStats) &&
		slices.Equal(a.Trackers, b.Trackers) &&
		slices.Equal(a.Peers, b.Peers)
}
