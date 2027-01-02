package rpc

import (
	"context"
	"errors"

	"github.com/sushazhi/seedark/backend/internal/driver"
	"github.com/sushazhi/seedark/backend/internal/models"
)

// ErrNotConfigured 表示尚未配置任何下载器连接。
var ErrNotConfigured = errors.New("尚未配置下载器")

// dormantBackend 未配置连接时的占位后端。
//
// 全新安装不再默认连接本机 9091 的 Transmission：启动后等用户通过「发现本机下载器」
// 弹窗确认添加，或在设置里手动保存连接，再由 Reconfigure 换成真实驱动。
// 首屏只读接口返回空结果（不报连接错误 / 不发断线通知），连通性检测与所有写操作
// 返回 ErrNotConfigured。
type dormantBackend struct {
	kind driver.Kind
}

// newDormantBackend 构造占位后端；kind 由调用方归一化后传入。
func newDormantBackend(kind driver.Kind) driver.Backend {
	return dormantBackend{kind: kind}
}

func (d dormantBackend) Kind() driver.Kind { return d.kind }

func (dormantBackend) Capabilities() driver.Capabilities { return driver.Capabilities{} }

func (dormantBackend) Ping(context.Context) (string, error) { return "", ErrNotConfigured }

func (dormantBackend) GetTorrents(context.Context) ([]*models.Torrent, error) {
	return []*models.Torrent{}, nil
}

func (dormantBackend) GetTorrentsFresh(context.Context) ([]*models.Torrent, error) {
	return []*models.Torrent{}, nil
}

func (dormantBackend) GetTorrentDetail(context.Context, int64) (*models.Torrent, error) {
	return nil, ErrNotConfigured
}

func (dormantBackend) GetTorrentSites(context.Context) (map[int64][]string, error) {
	return map[int64][]string{}, nil
}

func (dormantBackend) AddTorrentByFile(context.Context, []byte, string, bool, []string, *int64, []int64, []int64, ...driver.AddTorrentOptions) (int64, error) {
	return 0, ErrNotConfigured
}

func (dormantBackend) AddTorrentByURL(context.Context, string, string, bool, []string, *int64, ...driver.AddTorrentOptions) (int64, error) {
	return 0, ErrNotConfigured
}

func (dormantBackend) StartTorrents(context.Context, []int64) error { return ErrNotConfigured }

func (dormantBackend) StartTorrentsNow(context.Context, []int64) error { return ErrNotConfigured }

func (dormantBackend) StopTorrents(context.Context, []int64) error { return ErrNotConfigured }

func (dormantBackend) VerifyTorrents(context.Context, []int64) error { return ErrNotConfigured }

func (dormantBackend) ReannounceTorrents(context.Context, []int64) error { return ErrNotConfigured }

func (dormantBackend) RemoveTorrents(context.Context, []int64, bool) error { return ErrNotConfigured }

func (dormantBackend) SetTorrent(context.Context, []int64, driver.TorrentPatch) error {
	return ErrNotConfigured
}

func (dormantBackend) SetTorrentFlags(context.Context, []int64, driver.TorrentFlagPatch) error {
	return ErrNotConfigured
}

func (dormantBackend) SetTorrentLocation(context.Context, int64, string, bool) error {
	return ErrNotConfigured
}

func (dormantBackend) QueueMove(context.Context, []int64, string) error { return ErrNotConfigured }

func (dormantBackend) RenameFile(context.Context, int64, string, string) error {
	return ErrNotConfigured
}

func (dormantBackend) ReplaceTracker(context.Context, string, string, bool) (int64, []string, error) {
	return 0, nil, ErrNotConfigured
}

// GetSession 返回空会话（nil），让界面按「未连接」处理而不是弹错误提示。
func (dormantBackend) GetSession(context.Context) (*models.Session, error) { return nil, nil }

func (dormantBackend) SetSession(context.Context, driver.SessionPatch) error {
	return ErrNotConfigured
}

func (dormantBackend) SettingsSchema(context.Context) []driver.SettingsSection { return nil }

func (dormantBackend) GetSessionStats(context.Context) (*models.SessionStats, error) {
	return &models.SessionStats{}, nil
}

func (dormantBackend) TestPort(context.Context) (bool, error) { return false, ErrNotConfigured }

func (dormantBackend) UpdateBlocklist(context.Context) (int64, error) { return 0, ErrNotConfigured }

func (dormantBackend) GetFreeSpace(context.Context, string) (int64, int64, error) {
	return 0, 0, ErrNotConfigured
}

func (dormantBackend) GetSessionGroups(context.Context) ([]models.BandwidthGroup, error) {
	return []models.BandwidthGroup{}, nil
}

func (dormantBackend) SetSessionGroup(context.Context, string, map[string]any) error {
	return ErrNotConfigured
}

func (dormantBackend) SystemCommand(context.Context, string) error { return ErrNotConfigured }
