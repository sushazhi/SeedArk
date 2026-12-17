package rpc

import (
	"context"
	"crypto/tls"
	"fmt"
	"log/slog"
	"net"
	"net/http"
	"net/url"
	"regexp"
	"strings"
	"sync"
	"time"

	trpc "github.com/hekmon/transmissionrpc/v3"
	"github.com/sushazhi/seedark/backend/internal/driver"
	"github.com/sushazhi/seedark/backend/internal/models"
)

// Client Transmission RPC 客户端封装（实现 driver.Backend）
type Client struct {
	tr         *trpc.Client
	url        string
	user       string
	pass       string
	httpClient *http.Client // 自建 HTTP 客户端（超时/TLS 下限），RawCall 与库共用
	sessionMu  sync.Mutex   // 保护 sessionID 的并发读写
	sessionID  string       // raw RPC 使用的会话 ID

	listMu     sync.Mutex // 保护列表缓存
	listCache  []*Torrent // 列表缓存（共享只读，调用方不得修改元素）
	listCached time.Time
	listFlight *torrentListFlight

	// 版本兼容层缓存（用法见 RPCVersionAtLeast）：
	// rpc-version 在服务器运行期间不变，首次查询后缓存，供新版本字段/方法做版本门卫
	compatMu   sync.Mutex
	rpcVersion int64
}

// torrentListFlight 合并同一客户端上重叠的列表刷新请求。
type torrentListFlight struct {
	done  chan struct{}
	list  []*Torrent
	err   error
	fetch func(context.Context) ([]*Torrent, error)
	force   bool
	waiters int // 由 listMu 保护，记录正在等待该 flight 的调用数
	next    *torrentListFlight // 当前刷新完成后需要执行的合并强制刷新
}

// listCacheTTL 列表缓存有效期。590+ 种子时 Transmission 全量响应约 5s，
// 缓存可让 REST 兜底轮询几乎瞬时返回，同时显著降低对 Transmission 的请求压力。
const listCacheTTL = 6 * time.Second

// New 创建 RPC 客户端
func New(transmissionURL, user, pass string) (*Client, error) {
	u, err := url.Parse(transmissionURL)
	if err != nil {
		return nil, fmt.Errorf("Transmission URL 无效: %w", err)
	}
	if u.Scheme != "http" && u.Scheme != "https" {
		return nil, fmt.Errorf("Transmission URL 协议必须是 http/https，当前为 %q", u.Scheme)
	}
	if user != "" {
		u.User = url.UserPassword(user, pass)
	}
	httpClient := newHTTPClient()
	tr, err := trpc.New(u, &trpc.Config{CustomClient: httpClient})
	if err != nil {
		return nil, fmt.Errorf("初始化 Transmission 客户端失败: %w", err)
	}
	return &Client{tr: tr, url: transmissionURL, user: user, pass: pass, httpClient: httpClient}, nil
}

// newHTTPClient 构造访问 Transmission RPC 的专用 HTTP 客户端。
// 不复用 http.DefaultClient / 库的缺省客户端：两者都没有整体超时与 TLS 版本下限，
// 上游挂起会拖住请求协程，明文降级到 TLS 1.0/1.1 也无从拒绝。
func newHTTPClient() *http.Client {
	return &http.Client{
		Timeout: 30 * time.Second,
		Transport: &http.Transport{
			Proxy: http.ProxyFromEnvironment,
			DialContext: (&net.Dialer{
				Timeout:   5 * time.Second,
				KeepAlive: 30 * time.Second,
			}).DialContext,
			TLSClientConfig:       &tls.Config{MinVersion: tls.VersionTLS12},
			MaxIdleConns:          16,
			MaxIdleConnsPerHost:   8,
			IdleConnTimeout:       90 * time.Second,
			TLSHandshakeTimeout:   10 * time.Second,
			ExpectContinueTimeout: 1 * time.Second,
		},
	}
}

// Kind 下载器类型
func (c *Client) Kind() driver.Kind { return driver.KindTransmission }

// Capabilities Transmission 能力自述。
// 队列排序与带宽组取决于服务端版本与配置（group-get 需 4.x），
// 这里按「Transmission 全支持」声明：真实缺失时由具体接口返回的错误兜底。
func (c *Client) Capabilities() driver.Capabilities {
	return driver.Capabilities{
		BandwidthGroups:    true,
		Blocklist:          true,
		FreeSpace:          true,
		PortTest:           true,
		SequentialDownload: true,
		QueueMove:          true,
		RenameFile:         true,
		SystemCommand:      true,
		AltSpeedSchedule:   true,
		TrackerReplace:     true,
		PieceBitmap:        true,
		IncompleteDir:      true,
		ScriptHooks:        true,
		GlobalSeedRatio:    true,
		QueueStalled:       true,
		PeerLimit:          true,
		PerTorrentLimits:   true,
		// honorsSessionLimits 是 Transmission 原生语义（分组限速引擎依赖它）
		HonorsSessionLimits: true,
		FileHandling:        true,
		UtpToggle:           true,
	}
}

// SettingsSchema Transmission 的设置界面沿用既有通用会话表单
// （session-* 字段与界面一一对应且数量不多），不提供字段自述；
// 返回 nil 即表示前端回退到通用表单。
func (c *Client) SettingsSchema() []driver.SettingsSection { return nil }

// Ping 检测连接是否可用并返回版本信息
func (c *Client) Ping(ctx context.Context) (version string, err error) {
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	sess, err := c.tr.SessionArgumentsGetAll(ctx)
	if err != nil {
		return "", err
	}
	if sess.Version != nil {
		return *sess.Version, nil
	}
	return "", fmt.Errorf("会话无版本信息")
}

// 列表接口需要的字段（使用 hekmon 库的 json tag）。
// 刻意排除 files/peers/trackers/pieces 等重字段，590+ 种子全量拉取时能显著提速。
var listTorrentFields = []string{
	"id", "name", "hashString", "creator", "totalSize", "sizeWhenDone", "percentDone",
	"status", "rateDownload", "rateUpload", "eta", "uploadedEver", "downloadedEver",
	"uploadRatio", "secondsSeeding", "error", "errorString", "labels", "queuePosition",
	"peersConnected", "peersSendingToUs", "peersGettingFromUs", "downloadDir",
	"addedDate", "dateCreated", "doneDate", "activityDate", "isFinished", "isStalled",
	"isPrivate", "magnetLink", "file-count", "haveValid", "haveUnchecked",
	"leftUntilDone", "comment", "peer-limit", "seedIdleLimit", "seedIdleMode",
	"seedRatioLimit", "seedRatioMode", "bandwidthPriority", "downloadLimited",
	"downloadLimit", "uploadLimited", "uploadLimit", "honorsSessionLimits",
	"trackerStats",
}

// GetTorrents 获取种子列表（仅列表展示字段，不含详情字段）。
// 结果带 TTL 缓存，供 WebSocket 轮询与 REST 兜底共享，减少对 Transmission 的重复全量请求。
func (c *Client) GetTorrents(ctx context.Context) ([]*Torrent, error) {
	return c.getTorrents(ctx, false)
}

// GetTorrentsFresh 忽略 TTL 缓存强制拉取。
// 写操作（添加/删除/改属性）之后的刷新必须走这里，否则会把变更前缓存的旧列表
// 当作最新结果广播出去，界面最长 6 秒都看不到刚才的变更。
func (c *Client) GetTorrentsFresh(ctx context.Context) ([]*Torrent, error) {
	return c.getTorrents(ctx, true)
}

func (c *Client) getTorrents(ctx context.Context, force bool) ([]*Torrent, error) {
	return c.getTorrentsWithFetch(ctx, force, c.fetchTorrentList)
}

// getTorrentsWithFetch 把并发协调与实际 RPC 分开，便于测试取消和强制刷新时序。
func (c *Client) getTorrentsWithFetch(
	ctx context.Context,
	force bool,
	fetch func(context.Context) ([]*Torrent, error),
) ([]*Torrent, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}

	c.listMu.Lock()
	if !force && c.listCache != nil && time.Since(c.listCached) < listCacheTTL {
		out := c.listCache
		c.listMu.Unlock()
		return out, nil
	}

	if flight := c.listFlight; flight != nil {
		target := flight
		if force && !flight.force {
			// 普通刷新可能早于写操作；Fresh 必须排在它之后执行。
			// 多个调用共享同一个 next，避免旧刷新结束后逐个补发 RPC。
			if flight.next == nil {
				flight.next = &torrentListFlight{
					done:  make(chan struct{}),
					fetch: fetch,
					force: true,
				}
			}
			target = flight.next
		}
		target.waiters++
		c.listMu.Unlock()

		select {
		case <-ctx.Done():
			c.listMu.Lock()
			target.waiters--
			c.listMu.Unlock()
			return nil, ctx.Err()
		case <-target.done:
			c.listMu.Lock()
			target.waiters--
			c.listMu.Unlock()
			return target.list, target.err
		}
	}

	flight := &torrentListFlight{
		done:  make(chan struct{}),
		fetch: fetch,
		force: force,
	}
	c.listFlight = flight
	c.listMu.Unlock()

	c.runTorrentListFlight(flight)
	select {
	case <-ctx.Done():
		return nil, ctx.Err()
	case <-flight.done:
		return flight.list, flight.err
	}
}

// runTorrentListFlight 执行共享刷新，并在完成后启动已合并排队的 Fresh 请求。
func (c *Client) runTorrentListFlight(flight *torrentListFlight) {
	go func() {
		// 刷新属于 Client 的共享工作，不绑定 leader 的 HTTP/WS 请求生命周期。
		// 所有调用者均可独立取消等待；实际 RPC 仍有硬性 10 秒上限。
		requestCtx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		list, err := flight.fetch(requestCtx)
		cancel()

		c.listMu.Lock()
		flight.list = list
		flight.err = err
		if err == nil {
			c.listCache = list
			c.listCached = time.Now()
		}
		next := flight.next
		if c.listFlight == flight {
			c.listFlight = next
		}
		close(flight.done)
		c.listMu.Unlock()

		if next != nil {
			c.runTorrentListFlight(next)
		}
	}()
}

// fetchTorrentList 执行一次 Transmission 列表 RPC 及增强字段合并。
func (c *Client) fetchTorrentList(ctx context.Context) ([]*Torrent, error) {
	torrents, err := c.tr.TorrentGet(ctx, listTorrentFields, nil)
	if err != nil {
		return nil, err
	}
	mapped := mapTorrents(torrents)
	// 合并库未实现的字段（groups 带宽组）。失败不阻塞列表：字段属于增强信息
	if raw, rawErr := c.GetTorrentRawFields(ctx, nil); rawErr == nil {
		for _, t := range mapped {
			if m, ok := raw[t.ID]; ok {
				applyRawTorrent(t, m)
			}
		}
	} else {
		slog.Debug("合并带宽组字段失败", "err", rawErr)
	}
	return mapped, nil
}

// applyRawTorrent 将 raw RPC 取回的库外字段合并进 Torrent
func applyRawTorrent(t *Torrent, m map[string]any) {
	if v, ok := m["sequentialDownload"].(bool); ok {
		t.SequentialDownload = v
	}
	if arr, ok := m["groups"].([]any); ok {
		groups := make([]string, 0, len(arr))
		for _, g := range arr {
			if s, ok := g.(string); ok {
				groups = append(groups, s)
			}
		}
		t.Groups = groups
	}
}

// GetTorrentDetail 获取单个种子详情（含文件/Peers/Trackers）
func (c *Client) GetTorrentDetail(ctx context.Context, id int64) (*Torrent, error) {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	torrents, err := c.tr.TorrentGetAllFor(ctx, []int64{id})
	if err != nil {
		return nil, err
	}
	if len(torrents) == 0 {
		return nil, fmt.Errorf("种子 %d 不存在", id)
	}
	t := mapTorrent(torrents[0], true)
	// 合并库未实现的字段（sequentialDownload / groups）
	if raw, err := c.GetTorrentRawFields(ctx, []int64{id}); err == nil {
		if m, ok := raw[id]; ok {
			applyRawTorrent(t, m)
		}
	}
	// 合并块位图（pieces / pieceCount / pieceSize）
	if raw, err := c.GetTorrentPieces(ctx, []int64{id}); err == nil {
		if m, ok := raw[id]; ok {
			if v, ok := m["pieces"].(string); ok {
				t.Pieces = v
			}
			if v, ok := m["pieceCount"].(float64); ok {
				t.PieceCount = int64(v)
			}
			if v, ok := m["pieceSize"].(float64); ok {
				t.PieceSize = int64(v)
			}
		}
	}
	return t, nil
}

// AddTorrentByFile 通过文件内容添加种子（filesWanted/filesUnwanted 为文件索引，空=全部下载）
func (c *Client) AddTorrentByFile(ctx context.Context, data []byte, downloadDir string, paused bool, labels []string, priority *int64, filesWanted, filesUnwanted []int64) (int64, error) {
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()

	args := map[string]any{
		"metainfo": base64Encode(data),
		"paused":   paused,
	}
	if downloadDir != "" {
		args["download-dir"] = downloadDir
	}
	if priority != nil {
		args["bandwidthPriority"] = *priority
	}
	if len(filesWanted) > 0 {
		args["files-wanted"] = filesWanted
	}
	if len(filesUnwanted) > 0 {
		args["files-unwanted"] = filesUnwanted
	}
	return c.addTorrent(ctx, args, labels)
}

// AddTorrentByURL 通过 URL/磁力链接添加种子。
// 使用原始 RPC 是为了兼容 Transmission 4.0.2 的重复添加响应：该版本返回
// result="duplicate torrent"，hekmon/transmissionrpc v3.0.0 会在解析 torrent-duplicate
// 之前把它当成 RPC 失败。对于已存在的种子，这里应返回原种子的 ID。
func (c *Client) AddTorrentByURL(ctx context.Context, link, downloadDir string, paused bool, labels []string, priority *int64) (int64, error) {
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()

	args := map[string]any{
		"filename": link,
		"paused":   paused,
	}
	if downloadDir != "" {
		args["download-dir"] = downloadDir
	}
	if priority != nil {
		args["bandwidthPriority"] = *priority
	}
	return c.addTorrent(ctx, args, labels)
}

// addTorrent 兼容不同 Transmission RPC 版本的添加响应与 labels 参数。
// torrent-add 的 labels 直到 RPC 17（Transmission 4.0）才支持；RPC 16
// 已支持 torrent-set labels，因此旧版本在添加成功后补设标签。
func (c *Client) addTorrent(ctx context.Context, args map[string]any, labels []string) (int64, error) {
	setLabelsAfterAdd := false
	setLabelsSupported := false
	if len(labels) > 0 {
		addSupportsLabels, versionErr := c.RPCVersionAtLeast(ctx, 17)
		if versionErr != nil {
			// 标签是附加属性，版本探测失败不能阻断种子本身的添加。
			slog.Warn("Transmission：无法确认 torrent-add labels 支持情况，跳过标签", "err", versionErr)
		} else if addSupportsLabels {
			args["labels"] = labels
			setLabelsSupported = true // RPC 17 同时具备 RPC 16 的 torrent-set labels
		} else {
			setSupportsLabels, setVersionErr := c.RPCVersionAtLeast(ctx, 16)
			if setVersionErr != nil {
				slog.Warn("Transmission：无法确认 torrent-set labels 支持情况，跳过标签", "err", setVersionErr)
			} else if setSupportsLabels {
				setLabelsSupported = true
				setLabelsAfterAdd = true
			} else {
				slog.Warn("Transmission：当前 RPC 版本不支持种子标签，仍继续添加")
			}
		}
	}

	out, result, err := c.rawCall(ctx, "torrent-add", args)
	if err != nil {
		return 0, err
	}
	if result != "success" && result != "duplicate torrent" {
		return 0, fmt.Errorf("Transmission RPC 错误: %s", result)
	}

	// 正常添加返回 torrent-added，4.0.2 重复添加则返回 torrent-duplicate。
	// success 响应也兼容地接受 duplicate 字段，以覆盖少数代理层的响应改写。
	keys := []string{"torrent-added", "torrent-duplicate"}
	if result == "duplicate torrent" {
		keys = []string{"torrent-duplicate", "torrent-added"}
	}
	var torrent map[string]any
	for _, key := range keys {
		if item, ok := out[key].(map[string]any); ok {
			torrent = item
			break
		}
	}
	if torrent == nil {
		return 0, fmt.Errorf("Transmission 添加响应缺少 torrent-added/torrent-duplicate")
	}
	rawID, ok := torrent["id"].(float64)
	if !ok || rawID <= 0 || rawID >= 9.22e18 || rawID != float64(int64(rawID)) {
		return 0, fmt.Errorf("Transmission 添加响应包含无效种子 ID")
	}
	id := int64(rawID)

	// 一些版本返回重复种子时不会应用 torrent-add 附带的标签；若明确支持
	// torrent-set labels，则对已存在的种子补设一次，保持用户选择的一致性。
	if result == "duplicate torrent" && setLabelsSupported {
		setLabelsAfterAdd = true
	}
	if setLabelsAfterAdd {
		_, setResult, setErr := c.rawCall(ctx, "torrent-set", map[string]any{
			"ids":    []int64{id},
			"labels": labels,
		})
		if setErr != nil {
			// 种子本身已成功添加；标签失败只记录告警，避免前端误判失败后重试造成重复操作。
			slog.Warn("Transmission：种子已添加，但补设标签失败", "torrentID", id, "err", setErr)
		} else if setResult != "success" {
			slog.Warn("Transmission：种子已添加，但补设标签失败", "torrentID", id, "result", setResult)
		}
	}
	return id, nil
}

// StartTorrents 开始下载（空切片表示全部）
func (c *Client) StartTorrents(ctx context.Context, ids []int64) error {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return c.tr.TorrentStartIDs(ctx, ids)
}

// StopTorrents 暂停下载
func (c *Client) StopTorrents(ctx context.Context, ids []int64) error {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return c.tr.TorrentStopIDs(ctx, ids)
}

// StartTorrentsNow 强制立即开始（忽略队列限制）
func (c *Client) StartTorrentsNow(ctx context.Context, ids []int64) error {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return c.tr.TorrentStartNowIDs(ctx, ids)
}

// GetSessionStats 获取会话统计（累计/当前）
func (c *Client) GetSessionStats(ctx context.Context) (*models.SessionStats, error) {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	stats, err := c.tr.SessionStats(ctx)
	if err != nil {
		return nil, err
	}
	return &models.SessionStats{
		ActiveTorrentCount: stats.ActiveTorrentCount,
		DownloadSpeed:      stats.DownloadSpeed,
		PausedTorrentCount: stats.PausedTorrentCount,
		TorrentCount:       stats.TorrentCount,
		UploadSpeed:        stats.UploadSpeed,
		Cumulative: models.SessionStatsDetails{
			DownloadedBytes: stats.CumulativeStats.DownloadedBytes,
			FilesAdded:      stats.CumulativeStats.FilesAdded,
			SecondsActive:   stats.CumulativeStats.SecondsActive,
			SessionCount:    stats.CumulativeStats.SessionCount,
			UploadedBytes:   stats.CumulativeStats.UploadedBytes,
		},
		Current: models.SessionStatsDetails{
			DownloadedBytes: stats.CurrentStats.DownloadedBytes,
			FilesAdded:      stats.CurrentStats.FilesAdded,
			SecondsActive:   stats.CurrentStats.SecondsActive,
			SessionCount:    stats.CurrentStats.SessionCount,
			UploadedBytes:   stats.CurrentStats.UploadedBytes,
		},
	}, nil
}

// VerifyTorrents 校验种子
func (c *Client) VerifyTorrents(ctx context.Context, ids []int64) error {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return c.tr.TorrentVerifyIDs(ctx, ids)
}

// ReannounceTorrents 重新宣告 Tracker
func (c *Client) ReannounceTorrents(ctx context.Context, ids []int64) error {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return c.tr.TorrentReannounceIDs(ctx, ids)
}

// RemoveTorrents 删除种子（可同时删除本地数据）
func (c *Client) RemoveTorrents(ctx context.Context, ids []int64, deleteData bool) error {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return c.tr.TorrentRemove(ctx, trpc.TorrentRemovePayload{
		IDs:             ids,
		DeleteLocalData: deleteData,
	})
}

// SetTorrent 修改种子属性（patch 为下载器无关的字段集，单位 KB/s）
func (c *Client) SetTorrent(ctx context.Context, ids []int64, patch driver.TorrentPatch) error {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	payload := trpc.TorrentSetPayload{
		IDs:                 ids,
		Labels:              patch.Labels,
		TrackerList:         patch.TrackerList,
		BandwidthPriority:   patch.BandwidthPriority,
		DownloadLimited:     patch.DownloadLimited,
		DownloadLimit:       patch.DownloadLimit,
		UploadLimited:       patch.UploadLimited,
		UploadLimit:         patch.UploadLimit,
		HonorsSessionLimits: patch.HonorsSessionLimits,
		PeerLimit:           patch.PeerLimit,
		SeedRatioLimit:      patch.SeedRatioLimit,
		QueuePosition:       patch.QueuePosition,
		FilesWanted:         patch.FilesWanted,
		FilesUnwanted:       patch.FilesUnwanted,
		PriorityHigh:        patch.PriorityHigh,
		PriorityLow:         patch.PriorityLow,
		PriorityNormal:      patch.PriorityNormal,
		SeedIdleMode:        patch.SeedIdleMode,
	}
	if patch.SeedIdleLimitMin != nil {
		d := time.Duration(*patch.SeedIdleLimitMin) * time.Minute
		payload.SeedIdleLimit = &d
	}
	if patch.SeedRatioMode != nil {
		srm := trpc.SeedRatioMode(*patch.SeedRatioMode)
		payload.SeedRatioMode = &srm
	}
	return c.tr.TorrentSet(ctx, payload)
}

// SetTorrentFlags 设置顺序下载 / 带宽组（Transmission RPC 库未封装，走 raw 通道）。
// 两者都是 Transmission 4.x 才有的字段，旧版本返回 unrecognized，
// 由调用方（API 层）按告警降级处理。
func (c *Client) SetTorrentFlags(ctx context.Context, ids []int64, flags driver.TorrentFlagPatch) error {
	if flags.Empty() {
		return nil
	}
	raw := map[string]any{}
	if flags.SequentialDownload != nil {
		raw["sequentialDownload"] = *flags.SequentialDownload
	}
	if flags.Groups != nil {
		raw["groups"] = flags.Groups
	}
	return c.SetTorrentRawFields(ctx, ids, raw)
}

// SetTorrentLocation 移动种子下载位置
func (c *Client) SetTorrentLocation(ctx context.Context, id int64, location string, move bool) error {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return c.tr.TorrentSetLocation(ctx, id, location, move)
}

// QueueMove 移动队列位置（direction: top/up/down/bottom）
func (c *Client) QueueMove(ctx context.Context, ids []int64, direction string) error {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	switch direction {
	case "top":
		return c.tr.QueueMoveTop(ctx, ids)
	case "up":
		return c.tr.QueueMoveUp(ctx, ids)
	case "down":
		return c.tr.QueueMoveDown(ctx, ids)
	case "bottom":
		return c.tr.QueueMoveBottom(ctx, ids)
	default:
		return fmt.Errorf("无效的队列方向: %s", direction)
	}
}

// GetTorrentSites 获取每个种子关联的 Tracker 站点（用于站点维度过滤）。
// 只请求 id + trackers 两个字段：TorrentGetAll 会把全部种子的 files/peers/pieces
// 一并序列化，590 个种子时 transmission 端耗时约 9s（真机实测 2026-09），
// 首屏打开时该接口与列表并发，会把应用打开拖到秒级。
func (c *Client) GetTorrentSites(ctx context.Context) (map[int64][]string, error) {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	torrents, err := c.tr.TorrentGet(ctx, []string{"id", "trackers"}, nil)
	if err != nil {
		return nil, err
	}
	result := make(map[int64][]string)
	for _, t := range torrents {
		if t.ID == nil {
			continue
		}
		seen := make(map[string]struct{})
		var sites []string
		for _, tracker := range t.Trackers {
			name := tracker.SiteName
			if name == "" {
				name = tracker.Announce
			}
			if name == "" {
				continue
			}
			if _, ok := seen[name]; ok {
				continue
			}
			seen[name] = struct{}{}
			sites = append(sites, name)
		}
		if len(sites) > 0 {
			result[*t.ID] = sites
		}
	}
	return result, nil
}

// ReplaceTracker 在所有种子中批量替换/追加 Tracker 地址（含匹配的 URL 替换为新地址或追加），
// 返回受影响的种子数及种子名称列表（供前端预览）。
// 只请求替换所需字段，理由同 GetTorrentSites（TorrentGetAll 全字段在大量种子时极慢）。
func (c *Client) ReplaceTracker(ctx context.Context, from, to string, appendMode bool) (int64, []string, error) {
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	torrents, err := c.tr.TorrentGet(ctx, []string{"id", "name", "trackers"}, nil)
	if err != nil {
		return 0, nil, err
	}
	// from 支持正则表达式（功能文档约定），非法正则回退为子串匹配
	re, reErr := regexp.Compile(from)
	var affected int64
	var names []string
	for _, t := range torrents {
		if t.ID == nil || len(t.Trackers) == 0 {
			continue
		}
		matched := false
		var urls []string
		seen := make(map[string]struct{})
		for _, tracker := range t.Trackers {
			u := tracker.Announce
			if u == "" {
				continue
			}
			isMatch := false
			if reErr != nil {
				isMatch = strings.Contains(u, from)
			} else if re.MatchString(u) {
				isMatch = true
			}
			if isMatch {
				matched = true
				if appendMode {
					// 追加模式：保留原地址，目标地址若不存在则追加到末尾
					if u == to {
						if _, ok := seen[u]; ok {
							continue
						}
						seen[u] = struct{}{}
						urls = append(urls, u)
						continue
					}
					if _, ok := seen[u]; !ok {
						seen[u] = struct{}{}
						urls = append(urls, u)
					}
					if _, ok := seen[to]; !ok {
						seen[to] = struct{}{}
						urls = append(urls, to)
					}
					continue
				}
				u = to
			}
			if u == "" {
				continue
			}
			if _, ok := seen[u]; ok {
				continue
			}
			seen[u] = struct{}{}
			urls = append(urls, u)
		}
		if matched && len(urls) > 0 {
			if err := c.tr.TorrentSet(ctx, trpc.TorrentSetPayload{IDs: []int64{*t.ID}, TrackerList: urls}); err != nil {
				return affected, names, err
			}
			affected++
			name := ""
			if t.Name != nil {
				name = *t.Name
			}
			names = append(names, name)
		}
	}
	return affected, names, nil
}

// RenameFile 重命名种子文件或目录
func (c *Client) RenameFile(ctx context.Context, id int64, path, name string) error {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return c.tr.TorrentRenamePath(ctx, id, path, name)
}

// TestPort 测试监听端口是否开放
func (c *Client) TestPort(ctx context.Context) (bool, error) {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return c.tr.PortTest(ctx)
}

// UpdateBlocklist 更新 Blocklist 规则
func (c *Client) UpdateBlocklist(ctx context.Context) (int64, error) {
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	return c.tr.BlocklistUpdate(ctx)
}

// GetSession 获取会话配置
func (c *Client) GetSession(ctx context.Context) (*Session, error) {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	sess, err := c.tr.SessionArgumentsGetAll(ctx)
	if err != nil {
		return nil, err
	}
	out := mapSession(sess)
	c.cacheRPCVersion(out.RPCVersion)
	return out, nil
}

// ---- 版本兼容层 ----
//
// Transmission 的 RPC 协议长期稳定（rpc-version 14~18 字段只增不改），
// 这里仅提供最小适配设施，未来 Transmission 5.x / rpc-version 19+ 出现
// 行为差异时按两种模式扩展：
//
//  1. 版本门卫：新字段/新语义先用 RPCVersionAtLeast 判定再走新路径，
//     旧版本保持现状——与本文件既有字段映射逻辑共存，不动老代码：
//
//	if ok, err := c.RPCVersionAtLeast(ctx, 19); err == nil && ok {
//	    // 走新版本独有的参数/方法
//	}
//
//  2. 库封装缺口：transmissionrpc 库尚未封装的新方法/新字段，
//     用 RawCall 直接透传原始 RPC（见 raw.go），拿到 JSON 后自行解析；
//     配合 session-get 已返回的 rpc-version 决定字段取舍。

// cacheRPCVersion 缓存会话中拿到的 rpc-version
func (c *Client) cacheRPCVersion(v int64) {
	if v <= 0 {
		return
	}
	c.compatMu.Lock()
	c.rpcVersion = v
	c.compatMu.Unlock()
}

// RPCVersionAtLeast 报告远端 rpc-version 是否 >= v。
// 未获取过会话时惰性查询一次（rpc-version 运行期不变，查询后缓存）。
// 查询失败返回错误——调用方应保持旧行为，不要把通信故障当成版本过旧。
func (c *Client) RPCVersionAtLeast(ctx context.Context, v int64) (bool, error) {
	c.compatMu.Lock()
	known := c.rpcVersion
	c.compatMu.Unlock()
	if known <= 0 {
		sess, err := c.GetSession(ctx)
		if err != nil {
			return false, err
		}
		known = sess.RPCVersion
	}
	return known >= v, nil
}

// SetSession 更新会话配置（patch 为下载器无关的字段集，限速单位 KB/s）
func (c *Client) SetSession(ctx context.Context, patch driver.SessionPatch) error {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	fields := trpc.SessionArguments{
		DownloadDir:                      patch.DownloadDir,
		SpeedLimitDown:                   patch.SpeedLimitDown,
		SpeedLimitDownEnabled:            patch.SpeedLimitDownOn,
		SpeedLimitUp:                     patch.SpeedLimitUp,
		SpeedLimitUpEnabled:              patch.SpeedLimitUpOn,
		AltSpeedDown:                     patch.AltSpeedDown,
		AltSpeedUp:                       patch.AltSpeedUp,
		AltSpeedEnabled:                  patch.AltSpeedEnabled,
		StartAddedTorrents:               patch.StartAdded,
		PeerLimitGlobal:                  patch.PeerLimitGlobal,
		PeerLimitPerTorrent:              patch.PeerLimitPerTorrent,
		PEXEnabled:                       patch.PEXEnabled,
		DHTEnabled:                       patch.DHTEnabled,
		LPDEnabled:                       patch.LPDEnabled,
		UTPEnabled:                       patch.UTPEnabled,
		SeedRatioLimit:                   patch.SeedRatioLimit,
		SeedRatioLimited:                 patch.SeedRatioLimited,
		DownloadQueueEnabled:             patch.DownloadQueueEnabled,
		DownloadQueueSize:                patch.DownloadQueueSize,
		SeedQueueEnabled:                 patch.SeedQueueEnabled,
		SeedQueueSize:                    patch.SeedQueueSize,
		QueueStalledEnabled:              patch.QueueStalledEnabled,
		QueueStalledMinutes:              patch.QueueStalledMinutes,
		BlocklistEnabled:                 patch.BlocklistEnabled,
		BlocklistURL:                     patch.BlocklistURL,
		PortForwardingEnabled:            patch.PortForwardingEnabled,
		IncompleteDir:                    patch.IncompleteDir,
		IncompleteDirEnabled:             patch.IncompleteDirEnabled,
		CacheSizeMB:                      patch.CacheSizeMB,
		AltSpeedTimeEnabled:              patch.AltSpeedTimeEnabled,
		AltSpeedTimeBegin:                patch.AltSpeedTimeBegin,
		AltSpeedTimeEnd:                  patch.AltSpeedTimeEnd,
		AltSpeedTimeDay:                  patch.AltSpeedTimeDay,
		ScriptTorrentAddedEnabled:        patch.ScriptTorrentAddedEnabled,
		ScriptTorrentAddedFilename:       patch.ScriptTorrentAddedFilename,
		ScriptTorrentDoneEnabled:         patch.ScriptTorrentDoneEnabled,
		ScriptTorrentDoneFilename:        patch.ScriptTorrentDoneFilename,
		ScriptTorrentDoneSeedingEnabled:  patch.ScriptTorrentDoneSeedingEnabled,
		ScriptTorrentDoneSeedingFilename: patch.ScriptTorrentDoneSeedingFilename,
		DefaultTrackers:                  patch.DefaultTrackers,
		RenamePartialFiles:               patch.RenamePartialFiles,
		TrashOriginalTorrentFiles:        patch.TrashOriginalTorrentFiles,
		IdleSeedingLimitEnabled:          patch.IdleSeedingLimitEnabled,
		IdleSeedingLimit:                 patch.IdleSeedingLimit,
		PeerPort:                         patch.PeerPort,
		PeerPortRandomOnStart:            patch.PeerPortRandomOnStart,
	}
	if patch.Encryption != nil {
		enc := trpc.Encryption(*patch.Encryption)
		fields.Encryption = &enc
	}
	return c.tr.SessionArgumentsSet(ctx, fields)
}

// GetFreeSpace 查询目录可用空间与总容量
func (c *Client) GetFreeSpace(ctx context.Context, path string) (freeSpace, totalSize int64, err error) {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	free, total, err := c.tr.FreeSpace(ctx, path)
	if err != nil {
		return 0, 0, err
	}
	// cunits 以 bit 存储（ImportInByte 为字节*8），需转回字节，与 mapper 的 toBits 保持一致
	return int64(free) / 8, int64(total) / 8, nil
}
