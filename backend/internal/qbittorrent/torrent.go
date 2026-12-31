package qbittorrent

import (
	"context"
	"crypto/sha1"
	"encoding/base32"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"regexp"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/sushazhi/seedark/backend/internal/driver"
	"github.com/sushazhi/seedark/backend/internal/models"
)

// torrentInfo /api/v2/torrents/info 的单条记录（Web API v2，qBittorrent 5.x）
type torrentInfo struct {
	AddedOn                  int64   `json:"added_on"`
	AmountLeft               int64   `json:"amount_left"`
	AutoTMM                  bool    `json:"auto_tmm"`
	Availability             float64 `json:"availability"`
	Category                 string  `json:"category"`
	Comment                  string  `json:"comment"`
	Completed                int64   `json:"completed"`
	CompletionOn             int64   `json:"completion_on"`
	ContentPath              string  `json:"content_path"`
	CreatedBy                string  `json:"created_by"`
	DlLimit                  int64   `json:"dl_limit"`
	DlSpeed                  int64   `json:"dlspeed"`
	DownloadPath             string  `json:"download_path"`
	Downloaded               int64   `json:"downloaded"`
	DownloadedSession        int64   `json:"downloaded_session"`
	ETA                      int64   `json:"eta"`
	FirstLastPiecePrio       bool    `json:"f_l_piece_prio"`
	ForceStart               bool    `json:"force_start"`
	Hash                     string  `json:"hash"`
	HasMetadata              bool    `json:"has_metadata"`
	InactiveSeedingTimeLimit int64   `json:"inactive_seeding_time_limit"`
	InfohashV1               string  `json:"infohash_v1"`
	InfohashV2               string  `json:"infohash_v2"`
	LastActivity             int64   `json:"last_activity"`
	MagnetURI                string  `json:"magnet_uri"`
	MaxInactiveSeedingTime   int64   `json:"max_inactive_seeding_time"`
	MaxRatio                 float64 `json:"max_ratio"`
	MaxSeedingTime           int64   `json:"max_seeding_time"`
	Name                     string  `json:"name"`
	NumComplete              int64   `json:"num_complete"`
	NumIncomplete            int64   `json:"num_incomplete"`
	NumLeechs                int64   `json:"num_leechs"`
	NumSeeds                 int64   `json:"num_seeds"`
	Private                  bool    `json:"private"`
	Priority                 int64   `json:"priority"`
	Progress                 float64 `json:"progress"`
	Ratio                    float64 `json:"ratio"`
	RatioLimit               float64 `json:"ratio_limit"`
	Reannounce               int64   `json:"reannounce"`
	SavePath                 string  `json:"save_path"`
	SeedingTime              int64   `json:"seeding_time"`
	SeedingTimeLimit         int64   `json:"seeding_time_limit"`
	SeenComplete             int64   `json:"seen_complete"`
	SequentialDownload       bool    `json:"seq_dl"`
	ShareLimitAction         string  `json:"share_limit_action"`
	ShareLimitsMode          string  `json:"share_limits_mode"`
	Size                     int64   `json:"size"`
	State                    string  `json:"state"`
	SuperSeeding             bool    `json:"super_seeding"`
	Tags                     string  `json:"tags"`
	TimeActive               int64   `json:"time_active"`
	TotalSize                int64   `json:"total_size"`
	Tracker                  string  `json:"tracker"`
	TrackersCount            int64   `json:"trackers_count"`
	UpLimit                  int64   `json:"up_limit"`
	Uploaded                 int64   `json:"uploaded"`
	UploadedSession          int64   `json:"uploaded_session"`
	UpSpeed                  int64   `json:"upspeed"`
}

// torrentProperties /api/v2/torrents/properties
type torrentProperties struct {
	AdditionDate       int64   `json:"addition_date"`
	Comment            string  `json:"comment"`
	CompletionDate     int64   `json:"completion_date"`
	CreatedBy          string  `json:"created_by"`
	CreationDate       int64   `json:"creation_date"`
	DlLimit            int64   `json:"dl_limit"`
	DlSpeed            int64   `json:"dl_speed"`
	DownloadPath       string  `json:"download_path"`
	IsPrivate          bool    `json:"is_private"`
	LastSeen           int64   `json:"last_seen"`
	Name               string  `json:"name"`
	NbConnections      int64   `json:"nb_connections"`
	NbConnectionsLimit int64   `json:"nb_connections_limit"`
	Peers              int64   `json:"peers"`
	PeersTotal         int64   `json:"peers_total"`
	PieceSize          int64   `json:"piece_size"`
	PiecesHave         int64   `json:"pieces_have"`
	PiecesNum          int64   `json:"pieces_num"`
	Reannounce         int64   `json:"reannounce"`
	SavePath           string  `json:"save_path"`
	SeedingTime        int64   `json:"seeding_time"`
	Seeds              int64   `json:"seeds"`
	SeedsTotal         int64   `json:"seeds_total"`
	ShareRatio         float64 `json:"share_ratio"`
	TimeElapsed        int64   `json:"time_elapsed"`
	TotalDownloaded    int64   `json:"total_downloaded"`
	TotalSize          int64   `json:"total_size"`
	TotalUploaded      int64   `json:"total_uploaded"`
	TotalWasted        int64   `json:"total_wasted"`
	UpLimit            int64   `json:"up_limit"`
	UpSpeed            int64   `json:"up_speed"`
}

// torrentFile /api/v2/torrents/files
type torrentFile struct {
	Availability float64 `json:"availability"`
	Index        int64   `json:"index"`
	IsSeed       bool    `json:"is_seed"`
	Name         string  `json:"name"`
	PieceRange   []int64 `json:"piece_range"`
	Priority     int64   `json:"priority"`
	Progress     float64 `json:"progress"`
	Size         int64   `json:"size"`
}

// torrentTracker /api/v2/torrents/trackers
type torrentTracker struct {
	URL           string `json:"url"`
	Status        int64  `json:"status"`
	Tier          int64  `json:"tier"`
	NumPeers      int64  `json:"num_peers"`
	NumSeeds      int64  `json:"num_seeds"`
	NumLeechers   int64  `json:"num_leeches"`
	NumDownloaded int64  `json:"num_downloaded"`
	Message       string `json:"msg"`
}

// torrentPeer /api/v2/torrents/peers
type torrentPeer struct {
	IP          string  `json:"ip"`
	Port        int64   `json:"port"`
	Client      string  `json:"client"`
	Connection  string  `json:"connection"`
	Country     string  `json:"country"`
	CountryCode string  `json:"country_code"`
	Flags       string  `json:"flags"`
	FlagsDesc   string  `json:"flags_desc"`
	Progress    float64 `json:"progress"`
	DlSpeed     int64   `json:"dl_speed"`
	UpSpeed     int64   `json:"up_speed"`
	Downloaded  int64   `json:"downloaded"`
	Uploaded    int64   `json:"uploaded"`
	Relevance   float64 `json:"relevance"`
}

// ---- 列表 / 详情 ----

// GetTorrents 获取种子列表（带短 TTL 缓存，避免每次轮询都打满 qBittorrent）
func (c *Client) GetTorrents(ctx context.Context) ([]*models.Torrent, error) {
	return c.getTorrents(ctx, false)
}

// GetTorrentsFresh 强制拉取最新列表
func (c *Client) GetTorrentsFresh(ctx context.Context) ([]*models.Torrent, error) {
	return c.getTorrents(ctx, true)
}

// listCacheTTL 列表缓存有效期。与 Transmission 侧保持同一量级，
// 让 WebSocket 轮询与 REST 兜底共享一份结果。
const listCacheTTL = 6 * time.Second

func (c *Client) getTorrents(ctx context.Context, force bool) ([]*models.Torrent, error) {
	return c.getTorrentsWithFetch(ctx, force, c.fetchTorrentList)
}

// getTorrentsWithFetch 合并重叠刷新。Fresh 调用（force=true）不能复用任何已开始的刷新，
// 否则写操作后的确认会读到写操作前的列表；它只能排到当前刷新之后执行。
// 缓存已被写操作作废（epoch 变化）时，普通调用同样不能复用写前开始的刷新。
func (c *Client) getTorrentsWithFetch(ctx context.Context, force bool, fetch func(context.Context) ([]*models.Torrent, error)) ([]*models.Torrent, error) {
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
		joinable := !force && flight.epoch == c.listEpoch
		var target *torrentListFlight
		if joinable {
			target = flight
		} else {
			if flight.next == nil {
				flight.next = &torrentListFlight{done: make(chan struct{}), fetch: fetch, force: true, epoch: c.listEpoch}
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
	flight := &torrentListFlight{done: make(chan struct{}), fetch: fetch, force: force, epoch: c.listEpoch}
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

// runTorrentListFlight 将共享 RPC 与调用方生命周期解耦，并串行执行排队中的后续刷新。
func (c *Client) runTorrentListFlight(flight *torrentListFlight) {
	go func() {
		requestCtx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
		list, err := flight.fetch(requestCtx)
		cancel()
		c.listMu.Lock()
		flight.list, flight.err = list, err
		// 只有本次读取所属的缓存代数仍有效（期间没有写操作作废缓存），结果才能回写缓存。
		if err == nil && flight.epoch == c.listEpoch {
			c.listCache = list
			c.listCached = time.Now()
		}
		next := flight.next
		if c.listFlight == flight {
			c.listFlight = next
			if next != nil {
				next.epoch = c.listEpoch
			}
		}
		close(flight.done)
		c.listMu.Unlock()
		if next != nil {
			c.runTorrentListFlight(next)
		}
	}()
}

func (c *Client) fetchTorrentList(ctx context.Context) ([]*models.Torrent, error) {
	var raw []torrentInfo
	if err := c.get(ctx, "torrents/info", nil, &raw); err != nil {
		return nil, err
	}
	out := c.mapTorrents(raw)
	// /torrents/info 不带 tracker 状态，但种子级错误（错误筛选 / 错误分布 / 错误通知）
	// 需要知道 tracker 是否全部失败。这里补一次带缓存的批量 tracker 拉取。
	hashes := make([]string, 0, len(raw))
	for _, t := range raw {
		if t.Hash != "" {
			hashes = append(hashes, t.Hash)
		}
	}
	trackers := c.loadTrackers(ctx, hashes)
	for _, t := range out {
		if list, ok := trackers[t.HashString]; ok && len(list) > 0 {
			applyTrackers(t, list)
		}
	}
	return out, nil
}

// GetTorrentDetail 获取单个种子详情（文件 / Peers / Tracker / 块位图）
func (c *Client) GetTorrentDetail(ctx context.Context, id int64) (*models.Torrent, error) {
	hash := c.HashFor(id)
	if hash == "" {
		return nil, fmt.Errorf("种子 %d 不存在", id)
	}
	ctx, cancel := context.WithTimeout(ctx, 20*time.Second)
	defer cancel()

	var raw []torrentInfo
	params := url.Values{"hashes": {hash}}
	if err := c.get(ctx, "torrents/info", params, &raw); err != nil {
		return nil, err
	}
	if len(raw) == 0 {
		return nil, fmt.Errorf("种子 %d 不存在", id)
	}
	t := c.mapTorrent(raw[0])

	var props torrentProperties
	if err := c.get(ctx, "torrents/properties", url.Values{"hash": {hash}}, &props); err == nil {
		applyProperties(t, props)
	} else {
		slog.Debug("qBittorrent 读取种子属性失败", "err", err)
	}

	var files []torrentFile
	if err := c.get(ctx, "torrents/files", url.Values{"hash": {hash}}, &files); err == nil {
		applyFiles(t, files)
	}

	var trackers []torrentTracker
	if err := c.get(ctx, "torrents/trackers", url.Values{"hash": {hash}}, &trackers); err == nil {
		applyTrackers(t, trackers)
	}

	var peerResp struct {
		Peers map[string]torrentPeer `json:"peers"`
	}
	if err := c.get(ctx, "torrents/peers", url.Values{"hash": {hash}}, &peerResp); err == nil {
		applyPeers(t, peerResp.Peers)
	}

	// 块位图：pieceStates 返回每块状态（0 未下载 / 1 下载中 / 2 已下载），
	// 编码成与 Transmission pieces 一致的 base64 位图供前端渲染。
	var states []int
	if err := c.get(ctx, "torrents/pieceStates", url.Values{"hash": {hash}}, &states); err == nil {
		t.Pieces = encodePieces(states)
		t.PieceCount = int64(len(states))
		if props.PieceSize > 0 {
			t.PieceSize = props.PieceSize
		}
	}
	return t, nil
}

// ---- 站点（Tracker 维度） ----

// GetTorrentSites 每个种子关联的 Tracker 站点。
// qBittorrent 的 /torrents/info 不返回 tracker 列表，必须逐种子查 /torrents/trackers；
// 并发拉取并缓存，避免站点分组每次都打几百个请求。
func (c *Client) GetTorrentSites(ctx context.Context) (map[int64][]string, error) {
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	hashes, err := c.allHashes(ctx)
	if err != nil {
		return nil, err
	}
	trackers, err := c.trackerMap(ctx, hashes)
	if err != nil {
		return nil, err
	}
	out := make(map[int64][]string, len(trackers))
	for hash, urls := range trackers {
		sites := siteNames(urls)
		if len(sites) > 0 {
			out[c.IDFor(hash)] = sites
		}
	}
	return out, nil
}

// allHashes 当前全部种子的 hash
func (c *Client) allHashes(ctx context.Context) ([]string, error) {
	var raw []torrentInfo
	if err := c.get(ctx, "torrents/info", nil, &raw); err != nil {
		return nil, err
	}
	hashes := make([]string, 0, len(raw))
	for _, t := range raw {
		if t.Hash != "" {
			hashes = append(hashes, t.Hash)
		}
	}
	c.syncIDList(hashes)
	return hashes, nil
}

// trackerCacheEntry 单个种子的 Tracker 列表缓存：同时记录拉取时刻，
// 列表轮询命中缓存时不再请求 /torrents/trackers。
type trackerCacheEntry struct {
	list      []torrentTracker
	fetchedAt time.Time
}

// trackerCacheTTL Tracker 状态缓存时长。qBittorrent 的 /torrents/trackers 只接受
// 单个 hash，必须缓存，否则秒级列表轮询会对每个种子反复发起请求。
const trackerCacheTTL = 60 * time.Second

// loadTrackers 返回 hashes 对应的 Tracker 列表（含状态），并刷新缓存中缺失或过期的条目。
// 单个种子请求失败时保留旧缓存（若有），不阻断种子列表；同时按 hashes 剪枝已删除的种子。
func (c *Client) loadTrackers(ctx context.Context, hashes []string) map[string][]torrentTracker {
	now := time.Now()
	c.trackerMu.Lock()
	if c.trackers == nil {
		c.trackers = map[string]trackerCacheEntry{}
	}
	current := make(map[string]struct{}, len(hashes))
	pending := make([]string, 0)
	for _, h := range hashes {
		if h == "" {
			continue
		}
		current[h] = struct{}{}
		entry, ok := c.trackers[h]
		if !ok || now.Sub(entry.fetchedAt) >= trackerCacheTTL {
			pending = append(pending, h)
		}
	}
	// 按当前清单剪枝：已被删除的种子的站点记录必须一并清掉，
	// 否则界面上的站点分组会一直挂着早就删掉的种子。
	// （hashes 由调用方传入完整清单，见 fetchTorrentList / GetTorrentSites / ReplaceTracker）
	for k := range c.trackers {
		if _, ok := current[k]; !ok {
			delete(c.trackers, k)
		}
	}
	c.trackerMu.Unlock()

	if len(pending) > 0 {
		const concurrency = 8
		sem := make(chan struct{}, concurrency)
		var wg sync.WaitGroup
		for _, h := range pending {
			if ctx.Err() != nil {
				break
			}
			wg.Add(1)
			sem <- struct{}{}
			go func(hash string) {
				defer wg.Done()
				defer func() { <-sem }()
				var list []torrentTracker
				if err := c.get(ctx, "torrents/trackers", url.Values{"hash": {hash}}, &list); err != nil {
					slog.Debug("qBittorrent 读取 Tracker 列表失败", "hash", hash, "err", err)
					return
				}
				c.trackerMu.Lock()
				c.trackers[hash] = trackerCacheEntry{list: list, fetchedAt: time.Now()}
				c.trackerMu.Unlock()
			}(h)
		}
		wg.Wait()
	}

	out := make(map[string][]torrentTracker, len(hashes))
	c.trackerMu.RLock()
	for _, h := range hashes {
		if entry, ok := c.trackers[h]; ok {
			out[h] = entry.list
		}
	}
	c.trackerMu.RUnlock()
	return out
}

// dropTrackerCache 作废全部（或指定种子的）Tracker 缓存，下次列表刷新重新拉取
func (c *Client) dropTrackerCache(hashes ...string) {
	c.trackerMu.Lock()
	defer c.trackerMu.Unlock()
	if len(hashes) == 0 {
		c.trackers = map[string]trackerCacheEntry{}
		return
	}
	for _, h := range hashes {
		delete(c.trackers, h)
	}
}

// trackerMap 并发拉取多个种子的 tracker URL 列表（带缓存）
func (c *Client) trackerMap(ctx context.Context, hashes []string) (map[string][]string, error) {
	snap := c.loadTrackers(ctx, hashes)
	out := make(map[string][]string, len(snap))
	for hash, list := range snap {
		urls := make([]string, 0, len(list))
		for _, tr := range list {
			if tr.URL != "" {
				urls = append(urls, tr.URL)
			}
		}
		out[hash] = urls
	}
	return out, nil
}

// ---- 添加 ----

// firstAddOptions 取调用方传入的首个添加选项；未传时返回零值
func firstAddOptions(opts []driver.AddTorrentOptions) driver.AddTorrentOptions {
	if len(opts) > 0 {
		return opts[0]
	}
	return driver.AddTorrentOptions{}
}

// applyAddOptions 把添加对话框的选项写入 torrents/add 表单字段（对齐 VueTorrent）。
// 空值/0 值不下发，保持客户端默认行为；限速按 qB 约定由 KiB/s 换算为 bytes/s。
func (c *Client) applyAddOptions(ctx context.Context, fields map[string]string, o driver.AddTorrentOptions) map[string]string {
	if o.SequentialDownload {
		fields["sequentialDownload"] = "true"
	}
	if o.FirstLastPiecePrio {
		fields["firstLastPiecePrio"] = "true"
	}
	if o.SkipHashCheck {
		// WebAPI 2.16+（qBittorrent 5.3）把 skip_checking 改名为 seedMode
		if ok, err := c.webAPIAtLeast(ctx, 2, 16); err == nil && ok {
			fields["seedMode"] = "true"
		} else {
			fields["skip_checking"] = "true"
		}
	}
	if o.ContentLayout != "" {
		fields["contentLayout"] = o.ContentLayout
	}
	if o.DownloadLimit > 0 {
		fields["dlLimit"] = strconv.FormatInt(o.DownloadLimit*1024, 10)
	}
	if o.UploadLimit > 0 {
		fields["upLimit"] = strconv.FormatInt(o.UploadLimit*1024, 10)
	}
	if o.Category != "" {
		fields["category"] = o.Category
	}
	if o.Rename != "" {
		fields["rename"] = o.Rename
	}
	if o.DownloadPath != "" {
		fields["downloadPath"] = o.DownloadPath
		fields["useDownloadPath"] = "true"
	}
	if o.StopCondition != "" {
		fields["stopCondition"] = o.StopCondition
	}
	if o.AddToTopOfQueue {
		fields["addToTopOfQueue"] = "true"
	}
	if o.Forced {
		fields["forced"] = "true"
	}
	if o.RatioLimit != nil {
		fields["ratioLimit"] = strconv.FormatFloat(*o.RatioLimit, 'f', -1, 64)
	}
	if o.SeedingTimeLimit != nil {
		fields["seedingTimeLimit"] = strconv.FormatInt(*o.SeedingTimeLimit, 10)
	}
	if o.InactiveSeedingTimeLimit != nil {
		fields["inactiveSeedingTimeLimit"] = strconv.FormatInt(*o.InactiveSeedingTimeLimit, 10)
	}
	return fields
}

// AddTorrentByFile 以 .torrent 文件内容添加
func (c *Client) AddTorrentByFile(ctx context.Context, data []byte, downloadDir string, paused bool, labels []string, priority *int64, filesWanted, filesUnwanted []int64, opts ...driver.AddTorrentOptions) (int64, error) {
	ctx, cancel := context.WithTimeout(ctx, 60*time.Second)
	defer cancel()
	fields := map[string]string{
		"paused":  boolStr(paused),
		"stopped": boolStr(paused), // Web API 2.11+ 新增 stopped，与 paused 同时下发兼容新旧版本
	}
	addOpts := firstAddOptions(opts)
	if addOpts.AutoTMM {
		// 自动种子管理下保存路径由下载器按分类/全局规则决定，不下发 savepath
		fields["autoTMM"] = "true"
	} else if downloadDir != "" {
		fields["savepath"] = downloadDir
		fields["autoTMM"] = "false"
	}
	if len(labels) > 0 {
		// 分类在面板里以标签形式呈现，这里只下发真正的 tag
		fields["tags"] = strings.Join(labels, ",")
	}
	c.applyAddOptions(ctx, fields, addOpts)
	resp, err := c.postMultipart(ctx, "torrents/add", fields, map[string][]byte{"torrents": data})
	if err != nil {
		return 0, err
	}
	if err := checkLegacyAddFailure(resp); err != nil {
		return 0, err
	}
	// Web API 2.15+（qBittorrent 5.2）返回 JSON 带 added_torrent_ids；
	// 旧版本只回 "Ok."，此时用文件内容自行算出 infohash 定位刚添加的种子
	reportedHash := addedHash(resp)
	hash := reportedHash
	if hash == "" {
		hash = infoHashFromTorrent(data)
	}
	if hash == "" {
		return 0, fmt.Errorf("添加成功但未返回种子标识")
	}
	if reportedHash != "" {
		// 5.3 的种子入列是异步的：响应带 added_torrent_ids 只代表已受理，
		// 真正添加失败时种子不会出现在列表里，必须确认后再报成功。
		matched, waitErr := c.waitForTorrentByHashes(ctx, reportedHash)
		if waitErr != nil {
			return 0, waitErr
		}
		if matched == nil {
			return 0, fmt.Errorf("qBittorrent 提示已受理，但种子未出现在下载器列表中（可能被 qBittorrent 拒绝或添加失败）")
		}
		if matched.Hash != "" {
			hash = matched.Hash
		}
		c.invalidate()
	}
	// 文件勾选：torrents/add 没有文件选择参数（Transmission 那边是 add 原生的
	// files_wanted/files_unwanted），只能在添加完成后立刻按索引改优先级
	if err := c.applyFileSelection(ctx, hash, filesWanted, filesUnwanted); err != nil {
		return 0, err
	}
	c.syncIDs([]string{hash})
	return c.IDFor(hash), nil
}

// applyFileSelection 落文件勾选：unwanted 置 0（不下载），wanted 置 1（正常）。
// 两边都显式下发，好让「全部重选」与「只勾几个」走同一条路径。
func (c *Client) applyFileSelection(ctx context.Context, hash string, wanted, unwanted []int64) error {
	if len(unwanted) > 0 {
		if err := c.setFilePriority(ctx, hash, unwanted, 0); err != nil {
			return fmt.Errorf("种子已添加，但设置文件勾选失败: %w", err)
		}
	}
	if len(wanted) > 0 {
		if err := c.setFilePriority(ctx, hash, wanted, 1); err != nil {
			return fmt.Errorf("种子已添加，但设置文件勾选失败: %w", err)
		}
	}
	return nil
}

// AddTorrentByURL 以 http(s) 链接 / 磁力链接添加。
// HTTP(S) 链接由面板先下载 .torrent 再以文件形式提交：qBittorrent 5.3 对 URL
// 添加只回 202 pending，后台异步下载种子文件失败（超时、鉴权被拒、内容不是
// torrent、重定向降级被拒）时不会通知调用方，旧实现只能一律当成功，造成
// 「提示成功但实际没添加」。先下载把失败原因直接返回，成功率也由文件添加确认。
// 磁力链接则提交后轮询列表，确认真正入列才算成功。
func (c *Client) AddTorrentByURL(ctx context.Context, link, downloadDir string, paused bool, labels []string, priority *int64, opts ...driver.AddTorrentOptions) (int64, error) {
	ctx, cancel := context.WithTimeout(ctx, 60*time.Second)
	defer cancel()
	addOpts := firstAddOptions(opts)

	isMagnet := isMagnetLink(link)
	if !isMagnet {
		data, err := downloadTorrentURL(ctx, link)
		if err != nil {
			return 0, err
		}
		return c.AddTorrentByFile(ctx, data, downloadDir, paused, labels, priority, nil, nil, addOpts)
	}
	magnetHash := hashFromMagnet(link)

	var previousHashes map[string]struct{}
	if magnetHash == "" {
		before, err := c.GetTorrentsFresh(ctx)
		if err != nil {
			return 0, fmt.Errorf("添加种子前读取现有列表失败: %w", err)
		}
		previousHashes = make(map[string]struct{}, len(before))
		for _, torrent := range before {
			if torrent != nil && torrent.HashString != "" {
				previousHashes[torrent.HashString] = struct{}{}
			}
		}
	} else {
		// 提交前确认 qBittorrent 里还没有同一颗种子：重复提交时部分版本仍会
		// 回成功（异步重复检测/合并 Tracker），不能当成新增。
		before, err := c.fetchTorrentInfos(ctx)
		if err != nil {
			return 0, fmt.Errorf("添加磁力链接前读取现有列表失败: %w", err)
		}
		if existing := findTorrentInfoByHash(before, magnetHash); existing != nil {
			return 0, fmt.Errorf("qBittorrent 添加失败：%w（该磁力链接对应的种子已在列表中）", errAlreadyExists)
		}
	}

	form := url.Values{
		"urls":    {link},
		"paused":  {boolStr(paused)},
		"stopped": {boolStr(paused)},
	}
	if addOpts.AutoTMM {
		form.Set("autoTMM", "true")
	} else if downloadDir != "" {
		form.Set("savepath", downloadDir)
		form.Set("autoTMM", "false")
	}
	if len(labels) > 0 {
		form.Set("tags", strings.Join(labels, ","))
	}
	extra := c.applyAddOptions(ctx, map[string]string{}, addOpts)
	for k, v := range extra {
		form.Set(k, v)
	}
	resp, err := c.raw(ctx, "POST", c.base+"/api/v2/torrents/add", formReader(form),
		"application/x-www-form-urlencoded", true)
	if err != nil {
		return 0, err
	}
	if err := checkLegacyAddFailure(resp); err != nil {
		return 0, err
	}
	report, reportErr := parseAddReport(resp)
	if reportErr != nil {
		return 0, reportErr
	}
	// 请求已被 qBittorrent 受理：作废旧列表缓存，后续确认必须看到真实入列结果
	c.invalidate()

	if magnetHash != "" {
		candidates := []string{magnetHash}
		if report != nil {
			candidates = append(candidates, report.AddedIDs...)
		}
		matched, waitErr := c.waitForTorrentByHashes(ctx, candidates...)
		if waitErr != nil {
			return 0, waitErr
		}
		if matched == nil {
			return 0, fmt.Errorf("qBittorrent 提示已受理，但种子未出现在下载器列表中（可能被 qBittorrent 拒绝或添加失败）")
		}
		hash := matched.Hash
		if hash == "" {
			hash = matched.InfohashV1
		}
		if hash == "" {
			hash = matched.InfohashV2
		}
		if hash == "" {
			hash = magnetHash
		}
		c.syncIDs([]string{hash})
		return c.IDFor(hash), nil
	}
	// 无法从磁力链接解析出 infohash 的异常格式：qBittorrent 若能受理会很快
	// 出现在列表里，按提交前后的列表差集找回；找不到就明确报错，不报 pending 成功。
	var added []*models.Torrent
	for i := 0; i < httpAddPollAttempts; i++ {
		if i > 0 {
			select {
			case <-ctx.Done():
				return 0, fmt.Errorf("等待 qBittorrent 确认磁力链接入列超时: %w", ctx.Err())
			case <-time.After(httpAddPollInterval):
			}
		}
		after, err := c.GetTorrentsFresh(ctx)
		if err != nil {
			continue
		}
		added = newTorrentsSince(previousHashes, after)
		if len(added) > 0 {
			break
		}
	}
	if len(added) == 1 {
		return added[0].ID, nil
	}
	return 0, fmt.Errorf("qBittorrent 提示已受理，但磁力链接对应的种子未出现在下载器列表中")
}

// httpAddPollInterval / httpAddPollAttempts：提交后轮询列表确认种子入列的
// 间隔与次数（合计约 9 秒，含在 60 秒添加超时内）。
var (
	httpAddPollInterval = 300 * time.Millisecond
	httpAddPollAttempts = 30
)

const (
	// torrentDownloadTimeout 面板代下载 .torrent 的超时时间。
	// qBittorrent 自己下载时连接远程站点约 30 秒超时，这里保持同量级。
	torrentDownloadTimeout = 30 * time.Second
	// maxTorrentDownloadSize 允许下载的 .torrent 最大体积，防止链接指向大文件/流
	maxTorrentDownloadSize = 20 << 20
)

// downloadTorrentURL 由面板后端下载 HTTP(S) .torrent 文件内容。
// 校验 HTTP 状态、体积上限与 bencode 结构，保证不是把登录页 HTML、
// 错误页或超大响应体误当种子文件塞给 qBittorrent。
func downloadTorrentURL(ctx context.Context, rawURL string) ([]byte, error) {
	reqCtx, cancel := context.WithTimeout(ctx, torrentDownloadTimeout)
	defer cancel()
	req, err := http.NewRequestWithContext(reqCtx, http.MethodGet, rawURL, nil)
	if err != nil {
		return nil, fmt.Errorf("种子链接无效: %w", err)
	}
	req.Header.Set("User-Agent", "SeedArk")
	req.Header.Set("Accept", "application/x-bittorrent, application/octet-stream, */*")

	resp, err := http.DefaultClient.Do(req) // 不携带任何站点 Cookie，避免把凭据发到第三方
	if err != nil {
		return nil, fmt.Errorf("下载种子文件失败: %w", err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("下载种子文件失败: 站点返回 HTTP %d", resp.StatusCode)
	}
	data, err := io.ReadAll(io.LimitReader(resp.Body, maxTorrentDownloadSize+1))
	if err != nil {
		return nil, fmt.Errorf("下载种子文件失败: %w", err)
	}
	if len(data) > maxTorrentDownloadSize {
		return nil, fmt.Errorf("下载种子文件失败: 文件超过 %d MB", maxTorrentDownloadSize>>20)
	}
	if infoHashFromTorrent(data) == "" {
		return nil, fmt.Errorf("下载种子文件失败: 站点返回的不是有效的 .torrent 文件（可能需要登录、链接已过期或返回了网页）")
	}
	return data, nil
}

// newTorrentsSince 返回 after 中不在 previous 里的种子（按 hash 比对）
func newTorrentsSince(previous map[string]struct{}, after []*models.Torrent) []*models.Torrent {
	var added []*models.Torrent
	for _, torrent := range after {
		if torrent == nil || torrent.HashString == "" {
			continue
		}
		if _, existed := previous[torrent.HashString]; !existed {
			added = append(added, torrent)
		}
	}
	return added
}

// isMagnetLink 判断链接是否为磁力链接（scheme 不区分大小写）
func isMagnetLink(link string) bool {
	return strings.HasPrefix(strings.ToLower(strings.TrimSpace(link)), "magnet:")
}

// fetchTorrentInfos 绕过列表缓存直接读取 qBittorrent 原始种子记录，
// 用于添加后的落地确认（需要 infohash_v1/v2 字段识别混合种子）。
func (c *Client) fetchTorrentInfos(ctx context.Context) ([]torrentInfo, error) {
	var raw []torrentInfo
	if err := c.get(ctx, "torrents/info", nil, &raw); err != nil {
		return nil, err
	}
	return raw, nil
}

// torrentInfoMatchesHash 判断一条记录是否对应给定 infohash。
// 混合种子的 TorrentID（hash 字段）是 v2 hash，而磁力链接常只带 v1 BTIH，
// 因此 hash / infohash_v1 / infohash_v2 任一匹配都算同一颗种子。
func torrentInfoMatchesHash(t torrentInfo, hash string) bool {
	hash = strings.ToLower(strings.TrimSpace(hash))
	if hash == "" {
		return false
	}
	for _, candidate := range []string{t.Hash, t.InfohashV1, t.InfohashV2} {
		if candidate != "" && strings.EqualFold(candidate, hash) {
			return true
		}
	}
	return false
}

func findTorrentInfoByHash(list []torrentInfo, hashes ...string) *torrentInfo {
	for i := range list {
		for _, h := range hashes {
			if torrentInfoMatchesHash(list[i], h) {
				return &list[i]
			}
		}
	}
	return nil
}

// waitForTorrentByHashes 轮询 qBittorrent 列表直到出现匹配种子。
// 返回 (nil, nil) 表示整个等待窗口内都没出现——调用方应按添加失败处理，
// 不能把 qBittorrent 的异步受理响应当成已添加。
func (c *Client) waitForTorrentByHashes(ctx context.Context, hashes ...string) (*torrentInfo, error) {
	for i := 0; i < httpAddPollAttempts; i++ {
		if i > 0 {
			select {
			case <-ctx.Done():
				return nil, fmt.Errorf("等待 qBittorrent 确认磁力链接入列超时: %w", ctx.Err())
			case <-time.After(httpAddPollInterval):
			}
		}
		infos, err := c.fetchTorrentInfos(ctx)
		if err != nil {
			if ctx.Err() != nil {
				return nil, fmt.Errorf("等待 qBittorrent 确认磁力链接入列超时: %w", ctx.Err())
			}
			continue
		}
		if matched := findTorrentInfoByHash(infos, hashes...); matched != nil {
			return matched, nil
		}
	}
	return nil, nil
}

// checkLegacyAddFailure handles the plain-text response used by older qBittorrent
// Web API versions. A HTTP 200 response containing "Fails." is not a successful
// add; in particular, magnet hashes must not be treated as proof that the server
// accepted the request.
func checkLegacyAddFailure(resp []byte) error {
	if strings.EqualFold(strings.TrimSpace(string(resp)), "Fails.") {
		return fmt.Errorf("qBittorrent 添加失败：服务器返回 Fails.（种子可能已存在，或链接/文件无效）")
	}
	return nil
}

// torrentAddReport Web API 2.15（qBittorrent 5.2）的 torrents/add JSON 响应：
// 成功 / 等待元数据 / 失败的计数与 added_torrent_ids（hash 列表）一同返回；
// 4.x 只回 "Ok." 文本，走不到这条解析。
type torrentAddReport struct {
	AddedIDs   []string `json:"added_torrent_ids"`
	SuccessCnt int      `json:"success_count"`
	PendingCnt int      `json:"pending_count"`
	FailureCnt int      `json:"failure_count"`
}

// addedHash 解析 5.2+ 的添加响应，返回首个 hash
func addedHash(resp []byte) string {
	r, _ := parseAddReport(resp)
	if r != nil && len(r.AddedIDs) > 0 {
		return strings.ToLower(strings.TrimSpace(r.AddedIDs[0]))
	}
	return ""
}

// parseAddReport 解析添加结果；非 JSON（旧版本 "Ok."）返回 (nil, nil)
func parseAddReport(resp []byte) (*torrentAddReport, error) {
	if len(resp) == 0 || !looksJSON(resp) {
		return nil, nil
	}
	var out torrentAddReport
	if err := json.Unmarshal(resp, &out); err != nil {
		return nil, nil
	}
	if len(out.AddedIDs) == 0 && out.FailureCnt > 0 {
		return &out, fmt.Errorf("qBittorrent 报告添加失败（success=%d pending=%d failure=%d）",
			out.SuccessCnt, out.PendingCnt, out.FailureCnt)
	}
	if len(out.AddedIDs) == 0 && out.SuccessCnt == 0 && out.PendingCnt == 0 {
		return &out, fmt.Errorf("qBittorrent 未确认种子添加成功（success=%d pending=%d failure=%d）",
			out.SuccessCnt, out.PendingCnt, out.FailureCnt)
	}
	return &out, nil
}

// hashFromMagnet 从磁力链接提取 qBittorrent 所需的 infohash。
// BTIH v1 同时允许 40 位十六进制和 32 位 Base32；后者在很多客户端复制的
// magnet 链接中很常见。纯 v2 magnet 使用 btmh multihash：1220 + 64 位 SHA-256。
func hashFromMagnet(link string) string {
	u, err := url.Parse(strings.TrimSpace(link))
	if err != nil || !strings.EqualFold(u.Scheme, "magnet") {
		return ""
	}

	var xtValues []string
	for key, values := range u.Query() {
		if strings.EqualFold(key, "xt") {
			xtValues = append(xtValues, values...)
		}
	}

	// 混合 v1/v2 magnet 可能同时提供 BTIH 与 BTMH。优先 BTIH：
	// qBittorrent 的兼容 hash 字段对混合种子沿用 v1 infohash，顺序必须确定。
	for _, prefix := range []string{"urn:btih:", "urn:btmh:"} {
		for _, raw := range xtValues {
			xt := strings.TrimSpace(raw)
			if !strings.HasPrefix(strings.ToLower(xt), prefix) {
				continue
			}
			encoded := strings.TrimSpace(xt[len(prefix):])
			if prefix == "urn:btih:" {
				switch len(encoded) {
				case 40, 64:
					if _, err := hex.DecodeString(encoded); err == nil {
						return strings.ToLower(encoded)
					}
				case 32:
					decoded, err := base32.StdEncoding.WithPadding(base32.NoPadding).DecodeString(strings.ToUpper(encoded))
					if err == nil && len(decoded) == 20 {
						return hex.EncodeToString(decoded)
					}
				}
				continue
			}

			// multihash 0x12 0x20 表示 SHA-256，后续恰好 32 字节。
			if len(encoded) == 68 && strings.EqualFold(encoded[:4], "1220") {
				if decoded, err := hex.DecodeString(encoded[4:]); err == nil && len(decoded) == 32 {
					return strings.ToLower(encoded[4:])
				}
			}
		}
	}
	return ""
}

// ---- 基本操作 ----
// 端点版本差异统一走 compat.go 的回退链：新版本端点在前，旧版本在后，
// 未来端点再改名时只需把新名字插入链头。

// StartTorrents 开始种子。Web API 2.11+（qBittorrent 5.0）用 torrents/start，
// 4.x 没有该端点（404）时回退到经典的 torrents/resume。
func (c *Client) StartTorrents(ctx context.Context, ids []int64) error {
	hashes, err := c.requireHashes(ids)
	if err != nil {
		return err
	}
	return c.postFallback(ctx, url.Values{"hashes": {hashes}},
		"torrents/start", "torrents/resume")
}

// StartTorrentsNow 强制开始（忽略队列限制）
func (c *Client) StartTorrentsNow(ctx context.Context, ids []int64) error {
	hashes, err := c.requireHashes(ids)
	if err != nil {
		return err
	}
	return c.post(ctx, "torrents/setForceStart", url.Values{"hashes": {hashes}, "value": {"true"}})
}

// StopTorrents 暂停种子。5.0 改名为 torrents/stop（pause 标记废弃），
// 4.x 只有 torrents/pause：404 时回退，同一套面板同时管理新旧版本。
func (c *Client) StopTorrents(ctx context.Context, ids []int64) error {
	hashes, err := c.requireHashes(ids)
	if err != nil {
		return err
	}
	return c.postFallback(ctx, url.Values{"hashes": {hashes}},
		"torrents/stop", "torrents/pause")
}

// VerifyTorrents 重新校验本地数据
func (c *Client) VerifyTorrents(ctx context.Context, ids []int64) error {
	hashes, err := c.requireHashes(ids)
	if err != nil {
		return err
	}
	return c.post(ctx, "torrents/recheck", url.Values{"hashes": {hashes}})
}

// ReannounceTorrents 重新宣告 Tracker
func (c *Client) ReannounceTorrents(ctx context.Context, ids []int64) error {
	hashes, err := c.requireHashes(ids)
	if err != nil {
		return err
	}
	return c.post(ctx, "torrents/reannounce", url.Values{"hashes": {hashes}})
}

// RemoveTorrents 删除种子（deleteData 同时删除本地文件）
func (c *Client) RemoveTorrents(ctx context.Context, ids []int64, deleteData bool) error {
	hashes, err := c.requireHashes(ids)
	if err != nil {
		return err
	}
	c.invalidate()
	return c.post(ctx, "torrents/delete", url.Values{
		"hashes":      {hashes},
		"deleteFiles": {boolStr(deleteData)},
	})
}

// invalidate 写操作后作废列表缓存，保证下次拉取拿到最新状态。
// Tracker 缓存按条目 TTL 刷新，并在替换 Tracker 列表时由调用方显式作废，
// 普通属性修改不必重拉全量 Tracker。
func (c *Client) invalidate() {
	c.listMu.Lock()
	c.listCache = nil
	c.listEpoch++
	c.listMu.Unlock()
}

// ---- 属性修改 ----

// SetTorrent 修改种子属性（限速单位 KB/s → qBittorrent bytes/s）
func (c *Client) SetTorrent(ctx context.Context, ids []int64, patch driver.TorrentPatch) error {
	if len(ids) == 0 {
		return fmt.Errorf("缺少种子 ID")
	}
	hashes, err := c.requireHashes(ids)
	if err != nil {
		return err
	}
	if patch.Labels != nil {
		// 标签整体覆盖：5.1+ 有 setTags 一步到位，旧版本退化为先清后加
		tags := c.stripCategories(ids[0], patch.Labels)
		if err := c.setTags(ctx, hashes, strings.Join(tags, ",")); err != nil {
			return err
		}
	}
	if patch.DownloadLimited != nil || patch.DownloadLimit != nil {
		limit := resolveLimit(patch.DownloadLimit, patch.DownloadLimited)
		if err := c.post(ctx, "torrents/setDownloadLimit", url.Values{
			"hashes": {hashes}, "limit": {strconv.FormatInt(limit, 10)}}); err != nil {
			return err
		}
	}
	if patch.UploadLimited != nil || patch.UploadLimit != nil {
		limit := resolveLimit(patch.UploadLimit, patch.UploadLimited)
		if err := c.post(ctx, "torrents/setUploadLimit", url.Values{
			"hashes": {hashes}, "limit": {strconv.FormatInt(limit, 10)}}); err != nil {
			return err
		}
	}
	// 分享率 / 做种时长：qBittorrent 用 -1 表示「无限制」，-2 表示「跟随全局」。
	// 面板的 seedRatioMode：0 跟随全局 / 1 单种覆盖 / 2 不限。
	//
	// 注意 case 1 与 case 2 不能都落到 -1：面板的「不限」是 -1、但「单种覆盖」
	// 必须用用户填的具体数值（下面 SeedRatioLimit 分支会覆盖它），若这里先把
	// case 1 也写成 -1，一旦前端没带 limit 就会静默变成「不限」——用户以为设了
	// 目标，实际永不停止做种。
	//
	// torrents/setShareLimits 是整体覆盖接口，且各版本要求的必填参数在收紧：
	//   - 4.6.x：hashes + ratioLimit + seedingTimeLimit + inactiveSeedingTimeLimit
	//   - 5.2.x：额外必填 shareLimitAction
	//   - 5.3.x：额外必填 shareLimitsMode（MatchAny / MatchAll）
	// 因此无论只改哪一项，都要先读回完整的现有设置，未修改的字段原样带回；
	// 读不回时宁可失败，也不能用默认值覆盖掉用户已有的做种目标。
	if patch.SeedRatioLimit != nil || patch.SeedRatioMode != nil ||
		patch.SeedIdleLimitMin != nil || patch.SeedIdleMode != nil {
		cur, ok := c.currentShareLimits(ctx, hashes)
		if !ok {
			return fmt.Errorf("qBittorrent 读取分享率设置失败，无法在保留现有设置的前提下修改做种限制")
		}
		ratio, seeding, idle := cur.Ratio, cur.Seeding, cur.Inactive
		if patch.SeedRatioLimit != nil || patch.SeedRatioMode != nil {
			ratio = -2
			seeding = -2
			if patch.SeedRatioMode != nil && *patch.SeedRatioMode == 2 {
				ratio = -1
				seeding = -1
			}
			if patch.SeedRatioLimit != nil && *patch.SeedRatioLimit > 0 {
				ratio = *patch.SeedRatioLimit
				// 单种覆盖：时长仍跟随全局（QB 没有单种时长独立入口时保持 -2）
				if patch.SeedRatioMode != nil && *patch.SeedRatioMode == 2 {
					seeding = -1
				}
			}
		}
		if patch.SeedIdleLimitMin != nil || patch.SeedIdleMode != nil {
			idle = -2
			if patch.SeedIdleLimitMin != nil && *patch.SeedIdleLimitMin > 0 {
				idle = *patch.SeedIdleLimitMin
			} else if patch.SeedIdleMode != nil && *patch.SeedIdleMode == 2 {
				idle = -1
			}
		}
		if err := c.post(ctx, "torrents/setShareLimits", url.Values{
			"hashes":                   {hashes},
			"ratioLimit":               {strconv.FormatFloat(ratio, 'f', 2, 64)},
			"seedingTimeLimit":         {strconv.FormatInt(seeding, 10)},
			"inactiveSeedingTimeLimit": {strconv.FormatInt(idle, 10)},
			"shareLimitAction":         {cur.Action},
			"shareLimitsMode":          {cur.Mode},
		}); err != nil {
			return fmt.Errorf("qBittorrent 设置分享率/做种上限失败: %w", err)
		}
	}
	if patch.QueuePosition != nil {
		// qBittorrent 没有「直接设置队列位置」的 API，只能相对移动，
		// 这里退化为置顶以保持与 Transmission 语义最接近的行为
		if err := c.post(ctx, "torrents/topPrio", url.Values{"hashes": {hashes}}); err != nil {
			return err
		}
	}
	if len(patch.FilesWanted) > 0 || len(patch.FilesUnwanted) > 0 {
		hash := c.HashFor(ids[0])
		if hash != "" {
			if len(patch.FilesWanted) > 0 {
				if err := c.setFilePriority(ctx, hash, patch.FilesWanted, 1); err != nil {
					return err
				}
			}
			if len(patch.FilesUnwanted) > 0 {
				if err := c.setFilePriority(ctx, hash, patch.FilesUnwanted, 0); err != nil {
					return err
				}
			}
		}
	}
	// qBittorrent 的文件优先级：0=不下载 / 1=普通 / 2=低 / 6=高 / 7=最大，
	// 没有「低于正常」这一档：0 已被 filesUnwanted 占用（语义是不下载，而非慢下），
	// 所以 low 退化为 1。高优先级必须下发 6（与 mapFilePriority 回读对齐：6/7 判为高），
	// 原先写成 2 会把用户选的「高」经一轮往返变成「低」。
	if len(patch.PriorityHigh) > 0 {
		hash := c.HashFor(ids[0])
		if hash != "" {
			if err := c.setFilePriority(ctx, hash, patch.PriorityHigh, 6); err != nil {
				return err
			}
		}
	}
	if len(patch.PriorityNormal) > 0 {
		hash := c.HashFor(ids[0])
		if hash != "" {
			if err := c.setFilePriority(ctx, hash, patch.PriorityNormal, 1); err != nil {
				return err
			}
		}
	}
	if len(patch.PriorityLow) > 0 {
		hash := c.HashFor(ids[0])
		if hash != "" {
			if err := c.setFilePriority(ctx, hash, patch.PriorityLow, 1); err != nil {
				return err
			}
		}
	}
	if len(patch.TrackerList) > 0 {
		// 整体覆盖 tracker 列表：先删旧的，再按 tier 顺序追加
		hash := c.HashFor(ids[0])
		if hash != "" {
			if err := c.replaceTrackerList(ctx, hash, patch.TrackerList); err != nil {
				return err
			}
			c.dropTrackerCache(hash)
		}
	}
	// 以下字段 qBittorrent 无对应能力：单种连接数、带宽优先级、跟随全局限速
	// 忽略而非报错，避免面板每次改属性都弹失败
	if patch.BandwidthPriority != nil || patch.PeerLimit != nil || patch.HonorsSessionLimits != nil {
		slog.Debug("qBittorrent 忽略不支持的种子字段",
			"bandwidthPriority", patch.BandwidthPriority != nil,
			"peerLimit", patch.PeerLimit != nil)
	}
	c.invalidate()
	return nil
}

// resolveLimit 计算要下发的限速（bytes/s）：关闭限速或未给值时传 0
func resolveLimit(limit *int64, enabled *bool) int64 {
	if enabled != nil && !*enabled {
		return 0
	}
	if limit == nil {
		return 0
	}
	if *limit <= 0 {
		return 0
	}
	return *limit * 1024
}

// setTags 整体覆盖标签（优先 5.1+ 的 setTags，旧版本回退 addTags/removeTags）
func (c *Client) setTags(ctx context.Context, hashes, tags string) error {
	// postKnown 带 404 记忆：旧版本上后续写标签不再重复浪费一次 404 往返
	if err := c.postKnown(ctx, "torrents/setTags", url.Values{"hashes": {hashes}, "tags": {tags}}); err == nil {
		return nil
	} else if !errors.Is(err, errEndpointMissing) {
		return err
	}
	// 旧版本没有 setTags：先算出差集，再增删
	want := splitTags(tags)
	for _, h := range strings.Split(hashes, "|") {
		if h == "" {
			continue
		}
		var list []torrentInfo
		if err := c.get(ctx, "torrents/info", url.Values{"hashes": {h}}, &list); err != nil || len(list) == 0 {
			continue
		}
		have := splitTags(list[0].Tags)
		var add, remove []string
		for _, t := range want {
			if !contains(have, t) {
				add = append(add, t)
			}
		}
		for _, t := range have {
			if !contains(want, t) {
				remove = append(remove, t)
			}
		}
		if len(remove) > 0 {
			_ = c.post(ctx, "torrents/removeTags", url.Values{"hashes": {h}, "tags": {strings.Join(remove, ",")}})
		}
		if len(add) > 0 {
			_ = c.post(ctx, "torrents/addTags", url.Values{"hashes": {h}, "tags": {strings.Join(add, ",")}})
		}
	}
	return nil
}

// stripCategories 从待写入的标签里剔除「其实是分类」的项
func (c *Client) stripCategories(id int64, labels []string) []string {
	hash := c.HashFor(id)
	cat := ""
	if hash != "" {
		cat = c.CategoryOf(hash)
	}
	if cat == "" {
		return labels
	}
	out := make([]string, 0, len(labels))
	for _, l := range labels {
		if l == cat {
			continue
		}
		out = append(out, l)
	}
	return out
}

// setFilePriority 设置文件优先级（0 不下载 / 1 普通 / 2 低 / 6 高 / 7 最大）
func (c *Client) setFilePriority(ctx context.Context, hash string, ids []int64, priority int64) error {
	parts := make([]string, 0, len(ids))
	for _, id := range ids {
		parts = append(parts, strconv.FormatInt(id, 10))
	}
	return c.post(ctx, "torrents/filePrio", url.Values{
		"hash":     {hash},
		"id":       {strings.Join(parts, "|")},
		"priority": {strconv.FormatInt(priority, 10)},
	})
}

// replaceTrackerList 用给定列表整体替换种子 Tracker
func (c *Client) replaceTrackerList(ctx context.Context, hash string, urls []string) error {
	var list []torrentTracker
	if err := c.get(ctx, "torrents/trackers", url.Values{"hash": {hash}}, &list); err == nil {
		old := make([]string, 0, len(list))
		for _, tr := range list {
			if tr.URL != "" {
				old = append(old, tr.URL)
			}
		}
		if len(old) > 0 {
			_ = c.post(ctx, "torrents/removeTrackers", url.Values{"hash": {hash}, "urls": {strings.Join(old, "|")}})
		}
	}
	if len(urls) == 0 {
		return nil
	}
	return c.post(ctx, "torrents/addTrackers", url.Values{"hash": {hash}, "urls": {strings.Join(urls, "\n")}})
}

// SetTorrentFlags 顺序下载 / 分类（面板的「分组」在 qBittorrent 里对应分类，单值）
func (c *Client) SetTorrentFlags(ctx context.Context, ids []int64, flags driver.TorrentFlagPatch) error {
	if flags.Empty() {
		return nil
	}
	hashes, err := c.requireHashes(ids)
	if err != nil {
		return err
	}
	if flags.SequentialDownload != nil {
		if err := c.setSequentialDownload(ctx, hashes, *flags.SequentialDownload); err != nil {
			return err
		}
	}
	if flags.Groups != nil {
		category := ""
		if len(flags.Groups) > 0 {
			category = flags.Groups[0]
		}
		if category != "" {
			if err := c.post(ctx, "torrents/createCategory", url.Values{"category": {category}}); err != nil {
				slog.Debug("qBittorrent 创建分类失败（可能已存在）", "err", err)
			}
		}
		if err := c.post(ctx, "torrents/setCategory", url.Values{"hashes": {hashes}, "category": {category}}); err != nil {
			return err
		}
	}
	c.invalidate()
	return nil
}

// setSequentialDownload 把顺序下载设置为目标值。
// Web API 只有 toggle 接口（无参数版 set），直接调用等于「按当前状态取反」：
// 设 true 会把本已开启的种子关掉。先读当前状态、只对不一致的种子切换。
func (c *Client) setSequentialDownload(ctx context.Context, hashes string, want bool) error {
	var list []struct {
		Hash       string `json:"hash"`
		Sequential bool   `json:"seq_dl"`
	}
	if err := c.get(ctx, "torrents/info", url.Values{"hashes": {hashes}}, &list); err != nil {
		return err
	}
	diff := make([]string, 0, len(list))
	for _, t := range list {
		if t.Sequential != want {
			diff = append(diff, t.Hash)
		}
	}
	if len(diff) == 0 {
		return nil
	}
	return c.post(ctx, "torrents/toggleSequentialDownload", url.Values{"hashes": {strings.Join(diff, "|")}})
}

// SetTorrentLocation 迁移存储位置（qBittorrent 总是实际搬移文件）
func (c *Client) SetTorrentLocation(ctx context.Context, id int64, location string, move bool) error {
	hash := c.HashFor(id)
	if hash == "" {
		return fmt.Errorf("种子 %d 不存在", id)
	}
	if !move {
		// qBittorrent 没有「仅改指向」的能力，明确告知而不是静默搬移
		return fmt.Errorf("qBittorrent 不支持仅修改指向，请勾选「同时移动文件」")
	}
	c.invalidate()
	return c.post(ctx, "torrents/setLocation", url.Values{"hashes": {hash}, "location": {location}})
}

// QueueMove 队列排序（需 qBittorrent 开启队列管理）
func (c *Client) QueueMove(ctx context.Context, ids []int64, direction string) error {
	hashes, err := c.requireHashes(ids)
	if err != nil {
		return err
	}
	endpoint := ""
	switch direction {
	case "top":
		endpoint = "torrents/topPrio"
	case "bottom":
		endpoint = "torrents/bottomPrio"
	case "up":
		endpoint = "torrents/increasePrio"
	case "down":
		endpoint = "torrents/decreasePrio"
	default:
		return fmt.Errorf("无效的队列方向: %s", direction)
	}
	if err := c.post(ctx, endpoint, url.Values{"hashes": {hashes}}); err != nil {
		return fmt.Errorf("队列调整失败（qBittorrent 需开启「队列管理」）: %w", err)
	}
	return nil
}

// shareLimitsState 种子当前的分享率/做种上限原始设置。
// share_limit_action 从 5.2 起出现在 torrents/info；share_limits_mode 从 5.3 起出现，
// 旧版本响应里没有对应字段，回退为 Default（由 qBittorrent 忽略或取全局默认）。
type shareLimitsState struct {
	Ratio    float64
	Seeding  int64
	Inactive int64
	Action   string
	Mode     string
}

// currentShareLimits 读回种子的当前分享率 / 做种时长限制（原始值而非生效值）。
// qBittorrent 的 setShareLimits 是整体覆盖，改一个字段必须把其余字段原值带回，
// 否则会把用户已有的设置抹掉。ok=false 表示没读到，调用方不能拿默认值顶上。
func (c *Client) currentShareLimits(ctx context.Context, hashes string) (shareLimitsState, bool) {
	var raw []torrentInfo
	if err := c.get(ctx, "torrents/info", url.Values{"hashes": {hashes}}, &raw); err != nil || len(raw) == 0 {
		return shareLimitsState{}, false
	}
	info := raw[0]
	state := shareLimitsState{
		Ratio:    info.RatioLimit,
		Seeding:  info.SeedingTimeLimit,
		Inactive: info.InactiveSeedingTimeLimit,
		Action:   strings.TrimSpace(info.ShareLimitAction),
		Mode:     strings.TrimSpace(info.ShareLimitsMode),
	}
	if state.Action == "" {
		state.Action = "Default"
	}
	if state.Mode == "" {
		state.Mode = "Default"
	}
	return state, true
}

// RenameFile 重命名种子内文件 / 目录。
//
// 与 Transmission 的差异：Transmission 的 TorrentRenamePath 支持把 path 传成
// 种子自己的名字来重命名顶层目录，qBittorrent 的 renameFile / renameFolder 只认
// 种子内的相对路径，传种子名必然 404。界面上的「重命名」传的正是种子名，所以
// 这里要把顶层重命名翻译成：枚举该种子的顶层条目，逐个改名。
func (c *Client) RenameFile(ctx context.Context, id int64, path, name string) error {
	hash := c.HashFor(id)
	if hash == "" {
		return fmt.Errorf("种子 %d 不存在", id)
	}
	if name == "" {
		return fmt.Errorf("缺少新的名称")
	}
	// 顶层重命名：path 为空或等于种子名（Transmission 语义）时，改为逐个顶层条目改名
	if path == "" || c.torrentName(ctx, hash) == path {
		return c.renameTopLevel(ctx, hash, path, name)
	}
	err := c.post(ctx, "torrents/renameFile", url.Values{
		"hash": {hash}, "oldPath": {path}, "newPath": {name}})
	if err != nil {
		if err2 := c.post(ctx, "torrents/renameFolder", url.Values{
			"hash": {hash}, "oldPath": {path}, "newPath": {name}}); err2 == nil {
			c.invalidate()
			return nil
		}
		return err
	}
	c.invalidate()
	return nil
}

// torrentName 读取种子的显示名称（顶层重命名需要它来判断 path 是不是种子名）
func (c *Client) torrentName(ctx context.Context, hash string) string {
	var raw []torrentInfo
	if err := c.get(ctx, "torrents/info", url.Values{"hashes": {hash}}, &raw); err != nil || len(raw) == 0 {
		return ""
	}
	return raw[0].Name
}

// renameTopLevel 重命名种子的顶层条目。
//
// 单文件种子：文件名就是顶层，直接改文件名。
// 多文件种子：所有文件共享同一个顶层目录，改目录名即可（QB 会连带移动文件）。
// 混合 / 无目录前缀的种子：退化为逐个顶层前缀改名。
func (c *Client) renameTopLevel(ctx context.Context, hash, oldName, newName string) error {
	var files []torrentFile
	if err := c.get(ctx, "torrents/files", url.Values{"hash": {hash}}, &files); err != nil {
		return fmt.Errorf("读取种子文件列表失败: %w", err)
	}
	if len(files) == 0 {
		return fmt.Errorf("种子内没有文件，无法重命名")
	}
	plan, err := planTopLevelRename(files, oldName, newName)
	if err != nil {
		return err
	}
	var firstErr error
	for _, step := range plan {
		endpoint := "torrents/renameFile"
		if step.Folder {
			endpoint = "torrents/renameFolder"
		}
		if err := c.post(ctx, endpoint, url.Values{
			"hash": {hash}, "oldPath": {step.Old}, "newPath": {step.New}}); err != nil && firstErr == nil {
			firstErr = err
		}
	}
	if firstErr != nil {
		return fmt.Errorf("重命名失败: %w", firstErr)
	}
	c.invalidate()
	return nil
}

// renameStep 一次改名动作：Old → New，Folder 决定走 renameFolder 还是 renameFile
type renameStep struct {
	Old    string
	New    string
	Folder bool
}

// planTopLevelRename 把「重命名种子顶层」翻译成具体的改名步骤。
//
// 与 Transmission 的差异：Transmission 的 TorrentRenamePath 接受种子自己的名字
// 作为 path 来重命名顶层，qBittorrent 只认种子内的相对路径。界面「重命名」传进来
// 的正是种子名，所以必须在这里翻译，否则请求必然 404。
//
// 规则：
//   - 多文件且只有一个顶层目录（名字等于 oldName）→ 只改这一层目录
//   - 单文件种子 → 改那一个文件名
//   - 多个顶层条目 → 只改名字等于 oldName 的那一个，其余不动（避免把无关条目也改名）
func planTopLevelRename(files []torrentFile, oldName, newName string) ([]renameStep, error) {
	prefixes := make([]string, 0, 4)
	seen := make(map[string]bool, 4)
	hasBareTopLevel := false
	for _, f := range files {
		if f.Name == "" {
			continue
		}
		top := f.Name
		if i := strings.IndexByte(f.Name, '/'); i >= 0 {
			top = f.Name[:i]
		} else {
			hasBareTopLevel = true
		}
		if top == "" || seen[top] {
			continue
		}
		seen[top] = true
		prefixes = append(prefixes, top)
	}
	if len(prefixes) == 0 {
		return nil, fmt.Errorf("未能解析种子顶层名称")
	}

	// 多文件且只有一个顶层目录、名字正好是旧名：只改这一层目录名
	if !hasBareTopLevel && len(prefixes) == 1 && prefixes[0] == oldName {
		return []renameStep{{Old: prefixes[0], New: newName, Folder: true}}, nil
	}

	steps := make([]renameStep, 0, len(prefixes))
	if len(prefixes) > 1 {
		// 多个顶层条目：只改名字等于 oldName 的那一个
		for _, top := range prefixes {
			if top == oldName {
				steps = append(steps, renameStep{Old: top, New: newName, Folder: !hasBareTopLevel})
			}
		}
		if len(steps) == 0 {
			return nil, fmt.Errorf("种子内未找到「%s」（可能已被重命名或属于另一形态）", oldName)
		}
		return steps, nil
	}

	// 单个顶层条目：就是整个种子的名字
	return []renameStep{{Old: prefixes[0], New: newName, Folder: !hasBareTopLevel}}, nil
}

// ReplaceTracker 批量替换 / 追加 Tracker
func (c *Client) ReplaceTracker(ctx context.Context, from, to string, appendMode bool) (int64, []string, error) {
	ctx, cancel := context.WithTimeout(ctx, 60*time.Second)
	defer cancel()
	hashes, err := c.allHashes(ctx)
	if err != nil {
		return 0, nil, err
	}
	trackers, err := c.trackerMap(ctx, hashes)
	if err != nil {
		return 0, nil, err
	}
	re, reErr := regexp.Compile(from)
	var affected int64
	var names []string
	for _, hash := range hashes {
		urls := trackers[hash]
		if len(urls) == 0 {
			continue
		}
		matched := false
		var next []string
		seen := map[string]bool{}
		for _, u := range urls {
			hit := false
			if reErr != nil {
				hit = strings.Contains(u, from)
			} else {
				hit = re.MatchString(u)
			}
			if hit {
				matched = true
				if !appendMode {
					if seen[to] {
						continue
					}
					seen[to] = true
					next = append(next, to)
					continue
				}
			}
			if seen[u] {
				continue
			}
			seen[u] = true
			next = append(next, u)
		}
		if appendMode && matched && !seen[to] {
			next = append(next, to)
		}
		if !matched {
			continue
		}
		if err := c.replaceTrackerList(ctx, hash, next); err != nil {
			return affected, names, err
		}
		affected++
		var list []torrentInfo
		if err := c.get(ctx, "torrents/info", url.Values{"hashes": {hash}}, &list); err == nil && len(list) > 0 {
			names = append(names, list[0].Name)
		}
	}
	c.dropTrackerCache()
	c.invalidate()
	return affected, names, nil
}

// ---- 工具 ----

func boolStr(b bool) string {
	if b {
		return "true"
	}
	return "false"
}

func splitTags(s string) []string {
	var out []string
	for _, part := range strings.Split(s, ",") {
		if v := strings.TrimSpace(part); v != "" {
			out = append(out, v)
		}
	}
	return out
}

func contains(list []string, s string) bool {
	for _, v := range list {
		if v == s {
			return true
		}
	}
	return false
}

// infoHashFromTorrent 从 .torrent 内容计算 v1 infohash（info 字典原始字节的 SHA-1）。
// 旧版 qBittorrent 的 /torrents/add 不回传 hash，靠它定位刚添加的种子。
func infoHashFromTorrent(data []byte) string {
	start, end, ok := bencDictValue(data, "info")
	if !ok {
		return ""
	}
	sum := sha1.Sum(data[start:end])
	return fmt.Sprintf("%x", sum)
}

// bencDictValue 在顶层字典里按键取出对应值的字节区间 [start,end)。
//
// 必须按长度前缀逐 token 走。此前数 d/l/e 深度的写法把 announce URL、"length"
// 这类键名里的字母也当成结构符，会在第一个 'e' 处提前收束，算出一个不属于任何
// 种子的 infohash——调用方拿它去校验/删除，操作就发到了错误的种子上。
func bencDictValue(b []byte, want string) (int, int, bool) {
	if len(b) == 0 || b[0] != 'd' {
		return 0, 0, false
	}
	i := 1
	for i < len(b) && b[i] != 'e' {
		key, next, ok := bencBytes(b, i)
		if !ok {
			return 0, 0, false
		}
		i = next
		end, ok := bencSkip(b, i)
		if !ok {
			return 0, 0, false
		}
		if string(key) == want {
			return i, end, true
		}
		i = end
	}
	return 0, 0, false
}

// bencSkip 返回 b[i] 处那个值的结束位置（不含）；格式非法时 ok=false
func bencSkip(b []byte, i int) (int, bool) {
	if i >= len(b) {
		return 0, false
	}
	switch c := b[i]; {
	case c == 'i': // 整数 i<digits>e（允许负号，bencode 规范含 i-1e）
		j := i + 1
		if j < len(b) && b[j] == '-' {
			j++
		}
		digits := j
		for j < len(b) && b[j] >= '0' && b[j] <= '9' {
			j++
		}
		if j == digits || j >= len(b) || b[j] != 'e' {
			return 0, false
		}
		return j + 1, true
	case c == 'd' || c == 'l': // 字典（键值成对）/ 列表（值序列），以 e 收尾
		inner := i + 1
		for inner < len(b) && b[inner] != 'e' {
			if c == 'd' {
				next, ok := bencSkip(b, inner) // 键本身也是字符串
				if !ok {
					return 0, false
				}
				inner = next
			}
			next, ok := bencSkip(b, inner)
			if !ok {
				return 0, false
			}
			inner = next
		}
		if inner >= len(b) {
			return 0, false
		}
		return inner + 1, true
	case c >= '0' && c <= '9': // 长度前缀字符串
		_, next, ok := bencBytes(b, i)
		if !ok {
			return 0, false
		}
		return next, true
	}
	return 0, false
}

// bencBytes 读一个长度前缀字符串，返回内容与结束位置
func bencBytes(b []byte, i int) ([]byte, int, bool) {
	j := i
	for j < len(b) && b[j] >= '0' && b[j] <= '9' {
		j++
	}
	if j == i || j >= len(b) || b[j] != ':' {
		return nil, 0, false
	}
	n, err := strconv.Atoi(string(b[i:j]))
	if err != nil || n < 0 || j+1+n > len(b) {
		return nil, 0, false
	}
	return b[j+1 : j+1+n], j + 1 + n, true
}
