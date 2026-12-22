package api

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"math"
	"net/http"
	"strconv"
	"strings"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/driver"
	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/platform"
	"github.com/sushazhi/seedark/backend/internal/rpc"
)

// maxTorrentFileSize 种子文件大小上限（10MB），上传与「按路径读取」共用一个值
const maxTorrentFileSize = platform.MaxTorrentFileSize

// getIDParam 解析路径中的 :id
func getIDParam(c *gin.Context) (int64, bool) {
	id, err := strconv.ParseInt(c.Param("id"), 10, 64)
	if err != nil {
		respondError(c, http.StatusBadRequest, "无效的种子 ID")
		return 0, false
	}
	return id, true
}

// respondTorrentActionError 把种子写操作的上游错误映射为 HTTP 状态码：
// 「种子不存在」与单查 GET 对齐返回 404；其余上游故障仍走 502。
func respondTorrentActionError(c *gin.Context, err error) {
	msg := strings.ToLower(err.Error())
	if strings.Contains(msg, "不存在") || strings.Contains(msg, "not found") {
		respondError(c, http.StatusNotFound, err.Error())
		return
	}
	respondError(c, http.StatusBadGateway, err.Error())
}

// parseCSV 解析逗号分隔的字符串（multipart 表单中的标签字段）
func parseCSV(s string) []string {
	var out []string
	for _, part := range strings.Split(s, ",") {
		if v := strings.TrimSpace(part); v != "" {
			out = append(out, v)
		}
	}
	return out
}

// torrentSites 获取每个种子的 Tracker 站点（站点过滤维度）
func (h *Handler) torrentSites(c *gin.Context) {
	sites, err := h.rpc.GetTorrentSites(c.Request.Context())
	if err != nil {
		respondError(c, http.StatusInternalServerError, "获取站点列表失败: "+err.Error())
		return
	}
	respond(c, sites)
}

// replaceTracker 批量替换/追加所有匹配种子的 Tracker 地址
func (h *Handler) replaceTracker(c *gin.Context) {
	defer h.hub.Bump()
	var body struct {
		From   string `json:"from"`
		To     string `json:"to"`
		Append bool   `json:"append"`
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效")
		return
	}
	if body.From == "" || body.To == "" {
		respondError(c, http.StatusBadRequest, "查找地址与替换地址不能为空")
		return
	}
	affected, names, err := h.rpc.ReplaceTracker(c.Request.Context(), body.From, body.To, body.Append)
	if err != nil {
		respondError(c, http.StatusBadGateway, "替换 Tracker 失败: "+err.Error())
		return
	}
	respond(c, gin.H{"affected": affected, "names": names})
}

// listTorrents 获取种子列表
func (h *Handler) listTorrents(c *gin.Context) {
	torrents, err := h.rpc.GetTorrents(c.Request.Context())
	if err != nil {
		respondError(c, http.StatusBadGateway, "获取种子列表失败: "+err.Error())
		return
	}
	respond(c, torrents)
}

// getTorrent 获取单个种子详情（含文件/Peers/Trackers）
func (h *Handler) getTorrent(c *gin.Context) {
	id, ok := getIDParam(c)
	if !ok {
		return
	}
	t, err := h.rpc.GetTorrentDetail(c.Request.Context(), id)
	if err != nil {
		respondError(c, http.StatusNotFound, err.Error())
		return
	}
	respond(c, t)
}

// addTarget 解析本次添加的目标下载器。
// serverIndex 为空时使用当前活动连接（兼容旧客户端）；指定时直接落到该服务器的
// 后端实例，不改变当前活动连接。返回的 encode 函数把该后端返回的本地种子 ID
// 转成面板全局 ID：非活动服务器的种子按聚合约定编码，与列表里的 ID 保持一致。
func (h *Handler) addTarget(serverIndex *int) (driver.Backend, func(int64) int64, error) {
	if serverIndex == nil {
		// 聚合模式下活动服务器也必须用成员实例：qBittorrent 的种子 ID 与实例的
		// 内存映射绑定，用另一实例分配的 ID 去寻址会落空
		return h.rpc.ActiveBackend(), func(id int64) int64 { return id }, nil
	}
	st := h.state.Get()
	idx := *serverIndex
	if idx == h.activeServerIndexIn(st) {
		return h.rpc.ActiveBackend(), func(id int64) int64 { return id }, nil
	}
	b, err := h.memberBackendIn(idx, st)
	if err != nil {
		return nil, nil, err
	}
	return b, func(id int64) int64 { return rpc.EncodeID(idx, id) }, nil
}

// respondAddTargetError 把目标服务器解析失败转成明确的状态码与提示
func respondAddTargetError(c *gin.Context, err error) {
	status := http.StatusBadRequest
	if errors.Is(err, errServerNotFound) {
		status = http.StatusNotFound
	}
	respondError(c, status, err.Error())
}

// parseFormInt64 解析表单里的非负整数，空串或无效值按 0 处理
func parseFormInt64(raw string) int64 {
	v, err := strconv.ParseInt(strings.TrimSpace(raw), 10, 64)
	if err != nil || v < 0 {
		return 0
	}
	return v
}

// parseOptionalFormFloat 解析可选小数：留空表示未指定（nil）
func parseOptionalFormFloat(raw string) (*float64, error) {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return nil, nil
	}
	v, err := strconv.ParseFloat(raw, 64)
	if err != nil {
		return nil, err
	}
	return &v, nil
}

// parseOptionalFormInt 解析可选整数：留空表示未指定（nil）
func parseOptionalFormInt(raw string) (*int64, error) {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return nil, nil
	}
	v, err := strconv.ParseInt(raw, 10, 64)
	if err != nil {
		return nil, err
	}
	return &v, nil
}

// normalizeContentLayout 把前端传入的内容布局归一成 qBittorrent Web API 的枚举值。
// 空串表示不指定（沿用客户端默认）；非法值由调用方拒绝。
func normalizeContentLayout(v string) (string, bool) {
	switch strings.ToLower(strings.TrimSpace(v)) {
	case "":
		return "", true
	case "original":
		return "Original", true
	case "subfolder":
		return "Subfolder", true
	case "nosubfolder":
		return "NoSubfolder", true
	default:
		return "", false
	}
}

// normalizeStopCondition 把前端传入的停止条件归一成 qBittorrent Web API 的枚举值
func normalizeStopCondition(v string) (string, bool) {
	switch strings.ToLower(strings.TrimSpace(v)) {
	case "":
		return "", true
	case "none":
		return "None", true
	case "metadatareceived":
		return "MetadataReceived", true
	case "fileschecked":
		return "FilesChecked", true
	default:
		return "", false
	}
}

// addOptionsInput 添加种子的选项入参（multipart 与 JSON 两种入口统一转换到它）
type addOptionsInput struct {
	Sequential               bool
	FirstLastPiece           bool
	SkipHashCheck            bool
	ContentLayout            string
	Category                 string
	Rename                   string
	AutoTMM                  bool
	DownloadPath             string
	StopCondition            string
	AddToTopOfQueue          bool
	Forced                   bool
	DownloadLimit            int64
	UploadLimit              int64
	RatioLimit               *float64
	SeedingTimeLimit         *int64
	InactiveSeedingTimeLimit *int64
}

// buildAddOptions 校验并组装添加种子选项。这些选项目前仅 qBittorrent 消费，
// 其他下载器由驱动忽略；这里仍做格式校验，避免把明显非法的值传下去。
func buildAddOptions(in addOptionsInput) (driver.AddTorrentOptions, error) {
	layout, ok := normalizeContentLayout(in.ContentLayout)
	if !ok {
		return driver.AddTorrentOptions{}, errors.New("无效的内容布局")
	}
	stopCond, ok := normalizeStopCondition(in.StopCondition)
	if !ok {
		return driver.AddTorrentOptions{}, errors.New("无效的停止条件")
	}
	// 1 KiB/s 上限取 10 GiB/s 级别的宽裕值，防止 KiB→bytes 换算溢出
	const maxLimitKiB = int64(10_000_000)
	if in.DownloadLimit < 0 || in.UploadLimit < 0 {
		return driver.AddTorrentOptions{}, errors.New("限速不能为负数")
	}
	if in.DownloadLimit > maxLimitKiB || in.UploadLimit > maxLimitKiB {
		return driver.AddTorrentOptions{}, errors.New("限速值过大")
	}
	// 分享限制：-1 禁用、-2 跟随全局，其余须为非负数
	if in.RatioLimit != nil && (math.IsNaN(*in.RatioLimit) || math.IsInf(*in.RatioLimit, 0) || *in.RatioLimit < -2) {
		return driver.AddTorrentOptions{}, errors.New("无效的分享率上限")
	}
	if in.SeedingTimeLimit != nil && *in.SeedingTimeLimit < -2 {
		return driver.AddTorrentOptions{}, errors.New("无效的做种时间上限")
	}
	if in.InactiveSeedingTimeLimit != nil && *in.InactiveSeedingTimeLimit < -2 {
		return driver.AddTorrentOptions{}, errors.New("无效的闲置做种时间上限")
	}
	return driver.AddTorrentOptions{
		SequentialDownload:       in.Sequential,
		FirstLastPiecePrio:       in.FirstLastPiece,
		SkipHashCheck:            in.SkipHashCheck,
		ContentLayout:            layout,
		DownloadLimit:            in.DownloadLimit,
		UploadLimit:              in.UploadLimit,
		Category:                 strings.TrimSpace(in.Category),
		Rename:                   strings.TrimSpace(in.Rename),
		AutoTMM:                  in.AutoTMM,
		DownloadPath:             strings.TrimSpace(in.DownloadPath),
		StopCondition:            stopCond,
		AddToTopOfQueue:          in.AddToTopOfQueue,
		Forced:                   in.Forced,
		RatioLimit:               in.RatioLimit,
		SeedingTimeLimit:         in.SeedingTimeLimit,
		InactiveSeedingTimeLimit: in.InactiveSeedingTimeLimit,
	}, nil
}

// addTorrent 添加种子（multipart 文件上传 或 JSON url/magnet）
func (h *Handler) addTorrent(c *gin.Context) {
	defer h.hub.Bump()
	ctx := c.Request.Context()

	// 方式一：multipart 文件上传
	if fileHeader, err := c.FormFile("file"); err == nil {
		if fileHeader.Size > maxTorrentFileSize {
			respondErrorCode(c, http.StatusBadRequest, models.ErrCodeTorrentTooLarge, "种子文件过大（上限 10MB）")
			return
		}
		f, err := fileHeader.Open()
		if err != nil {
			respondError(c, http.StatusInternalServerError, "读取上传文件失败: "+err.Error())
			return
		}
		defer f.Close()
		data, err := io.ReadAll(io.LimitReader(f, maxTorrentFileSize))
		if err != nil {
			respondError(c, http.StatusInternalServerError, "读取上传文件失败: "+err.Error())
			return
		}
		downloadDir := c.PostForm("downloadDir")
		paused := c.PostForm("paused") == "true"
		verify := c.PostForm("verify") == "true"
		labels := parseCSV(c.PostForm("labels"))
		var priority *int64
		if v, err := strconv.ParseInt(c.PostForm("bandwidthPriority"), 10, 64); err == nil {
			priority = &v
		}
		ratioLimit, rerr := parseOptionalFormFloat(c.PostForm("ratioLimit"))
		seedingLimit, serr := parseOptionalFormInt(c.PostForm("seedingTimeLimit"))
		inactiveLimit, ierr := parseOptionalFormInt(c.PostForm("inactiveSeedingTimeLimit"))
		if rerr != nil || serr != nil || ierr != nil {
			respondError(c, http.StatusBadRequest, "无效的分享限制")
			return
		}
		addOpts, oerr := buildAddOptions(addOptionsInput{
			Sequential:               c.PostForm("sequential") == "true",
			FirstLastPiece:           c.PostForm("firstLastPiece") == "true",
			SkipHashCheck:            c.PostForm("skipHashCheck") == "true",
			ContentLayout:            c.PostForm("contentLayout"),
			Category:                 c.PostForm("category"),
			Rename:                   c.PostForm("rename"),
			AutoTMM:                  c.PostForm("autoTMM") == "true",
			DownloadPath:             c.PostForm("downloadPath"),
			StopCondition:            c.PostForm("stopCondition"),
			AddToTopOfQueue:          c.PostForm("addToTopOfQueue") == "true",
			Forced:                   c.PostForm("forced") == "true",
			DownloadLimit:            parseFormInt64(c.PostForm("downloadLimit")),
			UploadLimit:              parseFormInt64(c.PostForm("uploadLimit")),
			RatioLimit:               ratioLimit,
			SeedingTimeLimit:         seedingLimit,
			InactiveSeedingTimeLimit: inactiveLimit,
		})
		if oerr != nil {
			respondError(c, http.StatusBadRequest, oerr.Error())
			return
		}
		// 文件选择：JSON 数组索引（不传=全部下载）
		var filesWanted, filesUnwanted []int64
		if raw := c.PostForm("filesWanted"); raw != "" {
			_ = json.Unmarshal([]byte(raw), &filesWanted)
		}
		if raw := c.PostForm("filesUnwanted"); raw != "" {
			_ = json.Unmarshal([]byte(raw), &filesUnwanted)
		}
		var serverIndex *int
		if raw := strings.TrimSpace(c.PostForm("serverIndex")); raw != "" {
			v, err := strconv.Atoi(raw)
			if err != nil {
				respondError(c, http.StatusBadRequest, "无效的服务器索引")
				return
			}
			serverIndex = &v
		}
		target, encodeID, terr := h.addTarget(serverIndex)
		if terr != nil {
			respondAddTargetError(c, terr)
			return
		}
		id, err := target.AddTorrentByFile(ctx, data, downloadDir, paused, labels, priority, filesWanted, filesUnwanted, addOpts)
		if err != nil {
			respondError(c, http.StatusBadGateway, "添加种子失败: "+err.Error())
			return
		}
		if verify {
			if err := target.VerifyTorrents(ctx, []int64{id}); err != nil {
				respondError(c, http.StatusBadGateway, "校验种子失败: "+err.Error())
				return
			}
		}
		respond(c, gin.H{"id": encodeID(id)})
		return
	}

	// 方式二：JSON 提供 URL / 磁力链接 / NAS 路径（飞牛文件选择器选中路径）
	var body struct {
		URL               string   `json:"url"`
		Magnet            string   `json:"magnet"`
		Path              string   `json:"path"`
		DownloadDir       string   `json:"downloadDir"`
		Paused            bool     `json:"paused"`
		Verify            bool     `json:"verify"`
		Labels            []string `json:"labels"`
		BandwidthPriority *int64   `json:"bandwidthPriority"`
		ServerIndex       *int     `json:"serverIndex"`
		// qBittorrent 专属添加选项（能力见 Capabilities.Add*）
		Sequential               bool     `json:"sequential"`
		FirstLastPiece           bool     `json:"firstLastPiece"`
		SkipHashCheck            bool     `json:"skipHashCheck"`
		ContentLayout            string   `json:"contentLayout"`
		Category                 string   `json:"category"`
		Rename                   string   `json:"rename"`
		AutoTMM                  bool     `json:"autoTMM"`
		DownloadPath             string   `json:"downloadPath"`
		StopCondition            string   `json:"stopCondition"`
		AddToTopOfQueue          bool     `json:"addToTopOfQueue"`
		Forced                   bool     `json:"forced"`
		DownloadLimit            int64    `json:"downloadLimit"`
		UploadLimit              int64    `json:"uploadLimit"`
		RatioLimit               *float64 `json:"ratioLimit"`
		SeedingTimeLimit         *int64   `json:"seedingTimeLimit"`
		InactiveSeedingTimeLimit *int64   `json:"inactiveSeedingTimeLimit"`
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效，需要 multipart 文件或 JSON {url|magnet|path}")
		return
	}
	addOpts, oerr := buildAddOptions(addOptionsInput{
		Sequential:               body.Sequential,
		FirstLastPiece:           body.FirstLastPiece,
		SkipHashCheck:            body.SkipHashCheck,
		ContentLayout:            body.ContentLayout,
		Category:                 body.Category,
		Rename:                   body.Rename,
		AutoTMM:                  body.AutoTMM,
		DownloadPath:             body.DownloadPath,
		StopCondition:            body.StopCondition,
		AddToTopOfQueue:          body.AddToTopOfQueue,
		Forced:                   body.Forced,
		DownloadLimit:            body.DownloadLimit,
		UploadLimit:              body.UploadLimit,
		RatioLimit:               body.RatioLimit,
		SeedingTimeLimit:         body.SeedingTimeLimit,
		InactiveSeedingTimeLimit: body.InactiveSeedingTimeLimit,
	})
	if oerr != nil {
		respondError(c, http.StatusBadRequest, oerr.Error())
		return
	}
	target, encodeID, terr := h.addTarget(body.ServerIndex)
	if terr != nil {
		respondAddTargetError(c, terr)
		return
	}
	if body.Path != "" {
		// 从 NAS 路径读取 .torrent 内容添加（飞牛文件选择器返回语义化路径）
		data, err := h.readTorrentFile(body.Path)
		if err != nil {
			slog.Warn("按路径添加种子被拒", "path", body.Path, "err", err)
			if errors.Is(err, platform.ErrFileTooLarge) {
				respondErrorCode(c, http.StatusBadRequest, models.ErrCodeTorrentTooLarge, "种子文件过大（上限 10MB）")
				return
			}
			respondErrorCode(c, http.StatusForbidden, models.ErrCodePathNotAllowed, "种子路径不可用")
			return
		}
		id, err := target.AddTorrentByFile(ctx, data, body.DownloadDir, body.Paused, body.Labels, body.BandwidthPriority, nil, nil, addOpts)
		if err != nil {
			respondError(c, http.StatusBadGateway, "添加种子失败: "+err.Error())
			return
		}
		if body.Verify {
			if err := target.VerifyTorrents(ctx, []int64{id}); err != nil {
				respondError(c, http.StatusBadGateway, "校验种子失败: "+err.Error())
				return
			}
		}
		respond(c, gin.H{"id": encodeID(id)})
		return
	}
	link := strings.TrimSpace(body.URL)
	if link == "" {
		link = strings.TrimSpace(body.Magnet)
	}
	if link == "" {
		respondError(c, http.StatusBadRequest, "缺少 URL、磁力链接或种子路径")
		return
	}
	if !validTorrentLink(link) {
		respondError(c, http.StatusBadRequest, "URL 仅支持 http(s) 链接或磁力链接")
		return
	}
	id, err := target.AddTorrentByURL(ctx, link, body.DownloadDir, body.Paused, body.Labels, body.BandwidthPriority, addOpts)
	if err != nil {
		respondError(c, http.StatusBadGateway, "添加种子失败: "+err.Error())
		return
	}
	// id == 0：qBittorrent 已接受 HTTP 链接但种子还在异步获取/入列，本次跳过校验
	if body.Verify && id > 0 {
		if err := target.VerifyTorrents(ctx, []int64{id}); err != nil {
			respondError(c, http.StatusBadGateway, "校验种子失败: "+err.Error())
			return
		}
	}
	if id <= 0 {
		respond(c, gin.H{"id": 0, "pending": true})
		return
	}
	respond(c, gin.H{"id": encodeID(id)})
}

// validTorrentLink 校验 URL/磁力链接的 scheme（实现见 rpc.ValidTorrentLink，
// 与 MCP 的 add_torrent 共用同一份判定，避免只在一侧校验留下绕过通道）。
func validTorrentLink(link string) bool {
	return rpc.ValidTorrentLink(link)
}

// validSeedIdleLimit 校验做种空闲上限（分钟）：int64 分钟 × 60e9 纳秒（time.Minute）
// 对异常大值会环绕成负数 Duration 传给 Transmission
func validSeedIdleLimit(limit *int64) bool {
	return limit == nil || (*limit >= 0 && *limit <= 1_000_000)
}

// readTorrentFile 按宿主机路径读取种子内容（如 fnOS 文件选择器返回的路径）。
// 是否允许读取、允许哪些目录由宿主平台的 FileAccess 策略决定：
// 通用部署按 TORRENT_PATH_ROOTS 白名单限制，避免该接口沦为任意文件读取入口。
// 白名单与体积上限的实现在 platform.ReadFileCapped，与 MCP 入口共用
func (h *Handler) readTorrentFile(path string) ([]byte, error) {
	return platform.ReadFileCapped(h.plat.FileAccess(), path, maxTorrentFileSize)
}

// addTorrentBatch 批量添加多个URL/磁力链接。
// 单项失败不中断整批，而是收集到 failed 一并返回：前端一次调用即可拿到成败明细，
// 无需在批量接口失败后逐条重试——那样会把已成功添加的链接重复插入。
func (h *Handler) addTorrentBatch(c *gin.Context) {
	defer h.hub.Bump()
	ctx := c.Request.Context()
	var body struct {
		URLs                     []string `json:"urls"`
		DownloadDir              string   `json:"downloadDir"`
		Paused                   bool     `json:"paused"`
		Verify                   bool     `json:"verify"`
		Labels                   []string `json:"labels"`
		BandwidthPriority        *int64   `json:"bandwidthPriority"`
		ServerIndex              *int     `json:"serverIndex"`
		Sequential               bool     `json:"sequential"`
		FirstLastPiece           bool     `json:"firstLastPiece"`
		SkipHashCheck            bool     `json:"skipHashCheck"`
		ContentLayout            string   `json:"contentLayout"`
		Category                 string   `json:"category"`
		Rename                   string   `json:"rename"`
		AutoTMM                  bool     `json:"autoTMM"`
		DownloadPath             string   `json:"downloadPath"`
		StopCondition            string   `json:"stopCondition"`
		AddToTopOfQueue          bool     `json:"addToTopOfQueue"`
		Forced                   bool     `json:"forced"`
		DownloadLimit            int64    `json:"downloadLimit"`
		UploadLimit              int64    `json:"uploadLimit"`
		RatioLimit               *float64 `json:"ratioLimit"`
		SeedingTimeLimit         *int64   `json:"seedingTimeLimit"`
		InactiveSeedingTimeLimit *int64   `json:"inactiveSeedingTimeLimit"`
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效")
		return
	}
	if len(body.URLs) == 0 {
		respondError(c, http.StatusBadRequest, "urls 不能为空")
		return
	}
	addOpts, oerr := buildAddOptions(addOptionsInput{
		Sequential:               body.Sequential,
		FirstLastPiece:           body.FirstLastPiece,
		SkipHashCheck:            body.SkipHashCheck,
		ContentLayout:            body.ContentLayout,
		Category:                 body.Category,
		Rename:                   body.Rename,
		AutoTMM:                  body.AutoTMM,
		DownloadPath:             body.DownloadPath,
		StopCondition:            body.StopCondition,
		AddToTopOfQueue:          body.AddToTopOfQueue,
		Forced:                   body.Forced,
		DownloadLimit:            body.DownloadLimit,
		UploadLimit:              body.UploadLimit,
		RatioLimit:               body.RatioLimit,
		SeedingTimeLimit:         body.SeedingTimeLimit,
		InactiveSeedingTimeLimit: body.InactiveSeedingTimeLimit,
	})
	if oerr != nil {
		respondError(c, http.StatusBadRequest, oerr.Error())
		return
	}
	target, encodeID, terr := h.addTarget(body.ServerIndex)
	if terr != nil {
		respondAddTargetError(c, terr)
		return
	}
	type batchFailure struct {
		URL   string `json:"url"`
		Error string `json:"error"`
	}
	ids := make([]int64, 0, len(body.URLs))
	localIDs := make([]int64, 0, len(body.URLs))
	pending := 0
	var failed []batchFailure
	for _, raw := range body.URLs {
		url := strings.TrimSpace(raw)
		if !validTorrentLink(url) {
			failed = append(failed, batchFailure{URL: url, Error: "仅支持 http(s) 链接或磁力链接"})
			continue
		}
		id, err := target.AddTorrentByURL(ctx, url, body.DownloadDir, body.Paused, body.Labels, body.BandwidthPriority, addOpts)
		if err != nil {
			failed = append(failed, batchFailure{URL: url, Error: rpc.SanitizeClientMsg(err.Error())})
			continue
		}
		if id <= 0 {
			// 已提交但种子尚未出现在列表（qB 异步下载 HTTP 种子），计入成功
			pending++
			continue
		}
		localIDs = append(localIDs, id)
		ids = append(ids, encodeID(id))
	}
	if body.Verify && len(localIDs) > 0 {
		if err := target.VerifyTorrents(ctx, localIDs); err != nil {
			respondError(c, http.StatusBadGateway, "校验种子失败: "+err.Error())
			return
		}
	}
	out := gin.H{"ids": ids, "failed": failed}
	if pending > 0 {
		out["pending"] = pending
	}
	if len(failed) > 0 {
		out["warning"] = strconv.Itoa(len(failed)) + " 个链接添加失败"
	}
	respond(c, out)
}

// startTorrent 启动单个种子
func (h *Handler) startTorrent(c *gin.Context) {
	defer h.hub.Bump()
	id, ok := getIDParam(c)
	if !ok {
		return
	}
	if err := h.rpc.StartTorrents(c.Request.Context(), []int64{id}); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"id": id})
}

// startNowTorrent 强制立即开始单个种子
func (h *Handler) startNowTorrent(c *gin.Context) {
	defer h.hub.Bump()
	id, ok := getIDParam(c)
	if !ok {
		return
	}
	if err := h.rpc.StartTorrentsNow(c.Request.Context(), []int64{id}); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"id": id})
}

// stopTorrent 暂停单个种子
func (h *Handler) stopTorrent(c *gin.Context) {
	defer h.hub.Bump()
	id, ok := getIDParam(c)
	if !ok {
		return
	}
	if err := h.rpc.StopTorrents(c.Request.Context(), []int64{id}); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"id": id})
}

// verifyTorrent 校验单个种子
func (h *Handler) verifyTorrent(c *gin.Context) {
	defer h.hub.Bump()
	id, ok := getIDParam(c)
	if !ok {
		return
	}
	if err := h.rpc.VerifyTorrents(c.Request.Context(), []int64{id}); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"id": id})
}

// reannounceTorrent 重新宣告 Tracker
func (h *Handler) reannounceTorrent(c *gin.Context) {
	defer h.hub.Bump()
	id, ok := getIDParam(c)
	if !ok {
		return
	}
	if err := h.rpc.ReannounceTorrents(c.Request.Context(), []int64{id}); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"id": id})
}

// renameTorrent 重命名种子文件或目录
func (h *Handler) renameTorrent(c *gin.Context) {
	defer h.hub.Bump()
	id, ok := getIDParam(c)
	if !ok {
		return
	}
	var body struct {
		Path string `json:"path"`
		Name string `json:"name"`
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效")
		return
	}
	if body.Name == "" {
		respondError(c, http.StatusBadRequest, "缺少新的名称")
		return
	}
	if err := h.rpc.RenameFile(c.Request.Context(), id, body.Path, body.Name); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"id": id})
}

// moveTorrent 移动种子下载位置
func (h *Handler) moveTorrent(c *gin.Context) {
	defer h.hub.Bump()
	id, ok := getIDParam(c)
	if !ok {
		return
	}
	var body struct {
		Location string `json:"location"`
		Move     *bool  `json:"move"`
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效")
		return
	}
	location := strings.TrimSpace(body.Location)
	if location == "" {
		respondError(c, http.StatusBadRequest, "缺少 location")
		return
	}
	move := true
	if body.Move != nil {
		move = *body.Move
	}
	if err := h.rpc.SetTorrentLocation(c.Request.Context(), id, location, move); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"id": id})
}

// queueMove 调整队列位置
func (h *Handler) queueMove(c *gin.Context) {
	defer h.hub.Bump()
	id, ok := getIDParam(c)
	if !ok {
		return
	}
	var body struct {
		Direction string `json:"direction"`
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效")
		return
	}
	if err := h.rpc.QueueMove(c.Request.Context(), []int64{id}, body.Direction); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"id": id})
}

// torrentUpdateBody 种子属性修改请求体（单条/批量共用）
type torrentUpdateBody struct {
	Location            *string   `json:"location"`
	Move                *bool     `json:"move"`
	SequentialDownload  *bool     `json:"sequentialDownload"`
	Groups              *[]string `json:"groups"`
	Labels              []string  `json:"labels"`
	BandwidthPriority   *int64    `json:"bandwidthPriority"`
	TrackerList         []string  `json:"trackerList"`
	DownloadLimit       *int64    `json:"downloadLimit"`
	DownloadLimited     *bool     `json:"downloadLimited"`
	UploadLimit         *int64    `json:"uploadLimit"`
	UploadLimited       *bool     `json:"uploadLimited"`
	HonorsSessionLimits *bool     `json:"honorsSessionLimits"`
	PeerLimit           *int64    `json:"peerLimit"`
	SeedRatioLimit      *float64  `json:"seedRatioLimit"`
	SeedRatioMode       *int64    `json:"seedRatioMode"`
	QueuePosition       *int64    `json:"queuePosition"`
	FilesWanted         []int64   `json:"filesWanted"`
	FilesUnwanted       []int64   `json:"filesUnwanted"`
	PriorityHigh        []int64   `json:"priorityHigh"`
	PriorityLow         []int64   `json:"priorityLow"`
	PriorityNormal      []int64   `json:"priorityNormal"`
	SeedIdleMode        *int64    `json:"seedIdleMode"`
	SeedIdleLimit       *int64    `json:"seedIdleLimit"`
}

// buildTorrentSetPayload 将请求体转换为下载器无关的修改请求
func buildTorrentSetPayload(body *torrentUpdateBody) driver.TorrentPatch {
	payload := driver.TorrentPatch{
		Labels:              body.Labels,
		BandwidthPriority:   body.BandwidthPriority,
		TrackerList:         body.TrackerList,
		DownloadLimit:       body.DownloadLimit,
		DownloadLimited:     body.DownloadLimited,
		UploadLimit:         body.UploadLimit,
		UploadLimited:       body.UploadLimited,
		HonorsSessionLimits: body.HonorsSessionLimits,
		PeerLimit:           body.PeerLimit,
		SeedRatioLimit:      body.SeedRatioLimit,
		QueuePosition:       body.QueuePosition,
		FilesWanted:         body.FilesWanted,
		FilesUnwanted:       body.FilesUnwanted,
		PriorityHigh:        body.PriorityHigh,
		PriorityLow:         body.PriorityLow,
		PriorityNormal:      body.PriorityNormal,
		SeedIdleMode:        body.SeedIdleMode,
	}
	if body.SeedIdleLimit != nil {
		payload.SeedIdleLimitMin = body.SeedIdleLimit
	}
	if body.SeedRatioMode != nil {
		payload.SeedRatioMode = body.SeedRatioMode
	}
	return payload
}

// applyRawFields 应用语义通用、但 Transmission RPC 库未封装的开关
// （sequentialDownload / groups）。qBittorrent 驱动会把 groups 映射为分类。
func (h *Handler) applyRawFields(ctx context.Context, ids []int64, body *torrentUpdateBody) error {
	flags := driver.TorrentFlagPatch{
		SequentialDownload: body.SequentialDownload,
	}
	if body.Groups != nil {
		groups := *body.Groups
		flags.Groups = groups
	}
	if flags.Empty() {
		return nil
	}
	err := h.rpc.SetTorrentFlags(ctx, ids, flags)
	if err != nil {
		// 顺序下载 / 带宽组为 Transmission 4.x 字段，旧版本不识别：告警降级而非整体失败
		msg := strings.ToLower(err.Error())
		if strings.Contains(msg, "unrecognized") || strings.Contains(msg, "unknown key") || errors.Is(err, driver.ErrUnsupported) {
			slog.Warn("当前下载器不支持的种子字段已跳过", "err", err)
			return nil
		}
		return err
	}
	return nil
}

// updateTorrent 修改单个种子属性（路径/标签/优先级/Tracker/限速等）
func (h *Handler) updateTorrent(c *gin.Context) {
	defer h.hub.Bump()
	id, ok := getIDParam(c)
	if !ok {
		return
	}
	var body torrentUpdateBody
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效: "+err.Error())
		return
	}
	if !validSeedIdleLimit(body.SeedIdleLimit) {
		respondError(c, http.StatusBadRequest, "做种空闲上限超出合理范围（0-1000000 分钟）")
		return
	}
	// 若同时提供 location 且未单独走 move 接口，则移动位置。
	// 空白目录与 /move 接口一致判为 400，不把空路径透传给下载器。
	if body.Location != nil {
		location := strings.TrimSpace(*body.Location)
		if location == "" {
			respondError(c, http.StatusBadRequest, "缺少 location")
			return
		}
		move := true
		if body.Move != nil {
			move = *body.Move
		}
		if err := h.rpc.SetTorrentLocation(c.Request.Context(), id, location, move); err != nil {
			respondTorrentActionError(c, err)
			return
		}
	}
	if err := h.rpc.SetTorrent(c.Request.Context(), []int64{id}, buildTorrentSetPayload(&body)); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	if err := h.applyRawFields(c.Request.Context(), []int64{id}, &body); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"id": id})
}

// updateTorrents 批量修改种子属性
func (h *Handler) updateTorrents(c *gin.Context) {
	defer h.hub.Bump()
	var body struct {
		IDs []int64 `json:"ids"`
		torrentUpdateBody
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效: "+err.Error())
		return
	}
	if len(body.IDs) == 0 {
		respondError(c, http.StatusBadRequest, "缺少 ids")
		return
	}
	if !validSeedIdleLimit(body.SeedIdleLimit) {
		respondError(c, http.StatusBadRequest, "做种空闲上限超出合理范围（0-1000000 分钟）")
		return
	}
	if body.Location != nil {
		location := strings.TrimSpace(*body.Location)
		if location == "" {
			respondError(c, http.StatusBadRequest, "缺少 location")
			return
		}
		move := true
		if body.Move != nil {
			move = *body.Move
		}
		for _, id := range body.IDs {
			if err := h.rpc.SetTorrentLocation(c.Request.Context(), id, location, move); err != nil {
				respondTorrentActionError(c, err)
				return
			}
		}
	}
	if err := h.rpc.SetTorrent(c.Request.Context(), body.IDs, buildTorrentSetPayload(&body.torrentUpdateBody)); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	if err := h.applyRawFields(c.Request.Context(), body.IDs, &body.torrentUpdateBody); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"ids": body.IDs})
}

// moveTorrents 批量移动种子下载位置
func (h *Handler) moveTorrents(c *gin.Context) {
	defer h.hub.Bump()
	var body struct {
		IDs      []int64 `json:"ids"`
		Location string  `json:"location"`
		Move     *bool   `json:"move"`
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效")
		return
	}
	if len(body.IDs) == 0 {
		respondError(c, http.StatusBadRequest, "缺少 ids")
		return
	}
	location := strings.TrimSpace(body.Location)
	if location == "" {
		respondError(c, http.StatusBadRequest, "缺少 location")
		return
	}
	move := true
	if body.Move != nil {
		move = *body.Move
	}
	for _, id := range body.IDs {
		if err := h.rpc.SetTorrentLocation(c.Request.Context(), id, location, move); err != nil {
			respondTorrentActionError(c, err)
			return
		}
	}
	respond(c, gin.H{"ids": body.IDs})
}

// deleteTorrent 删除单个种子（query: deleteData=true 同时删除本地数据）
func (h *Handler) deleteTorrent(c *gin.Context) {
	defer h.hub.Bump()
	id, ok := getIDParam(c)
	if !ok {
		return
	}
	deleteData := c.Query("deleteData") == "true"
	// 删除前先留档（元数据 + 磁力）；失败只记日志，不阻断删除
	if h.ptSvc != nil {
		if err := h.ptSvc.Capture(c.Request.Context(), id); err != nil {
			slog.Warn("PT 档案留档失败", "id", id, "err", err)
		}
	}
	if err := h.rpc.RemoveTorrents(c.Request.Context(), []int64{id}, deleteData); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"id": id})
}

// parseIDsBody 解析批量操作的 ids 请求体
func parseIDsBody(c *gin.Context) ([]int64, bool) {
	var body struct {
		IDs []int64 `json:"ids"`
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效: "+err.Error())
		return nil, false
	}
	if len(body.IDs) == 0 {
		respondError(c, http.StatusBadRequest, "缺少 ids")
		return nil, false
	}
	return body.IDs, true
}

// startTorrents 批量启动
func (h *Handler) startTorrents(c *gin.Context) {
	defer h.hub.Bump()
	ids, ok := parseIDsBody(c)
	if !ok {
		return
	}
	if err := h.rpc.StartTorrents(c.Request.Context(), ids); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"ids": ids})
}

// startNowTorrents 批量强制立即开始
func (h *Handler) startNowTorrents(c *gin.Context) {
	defer h.hub.Bump()
	ids, ok := parseIDsBody(c)
	if !ok {
		return
	}
	if err := h.rpc.StartTorrentsNow(c.Request.Context(), ids); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"ids": ids})
}

// stopTorrents 批量暂停
func (h *Handler) stopTorrents(c *gin.Context) {
	defer h.hub.Bump()
	ids, ok := parseIDsBody(c)
	if !ok {
		return
	}
	if err := h.rpc.StopTorrents(c.Request.Context(), ids); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"ids": ids})
}

// deleteTorrents 批量删除（可同时删除本地数据）
func (h *Handler) deleteTorrents(c *gin.Context) {
	defer h.hub.Bump()
	var body struct {
		IDs        []int64 `json:"ids"`
		DeleteData bool    `json:"deleteData"`
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效: "+err.Error())
		return
	}
	if len(body.IDs) == 0 {
		respondError(c, http.StatusBadRequest, "缺少 ids")
		return
	}
	// 批量删除前逐颗留档。大批量时限制在 200 颗，避免一次请求拖太久；
	// 留档失败只记日志，绝不阻断删除本身。
	if h.ptSvc != nil {
		limit := len(body.IDs)
		if limit > 200 {
			limit = 200
		}
		for _, id := range body.IDs[:limit] {
			if err := h.ptSvc.Capture(c.Request.Context(), id); err != nil {
				slog.Warn("PT 档案留档失败", "id", id, "err", err)
			}
		}
	}
	if err := h.rpc.RemoveTorrents(c.Request.Context(), body.IDs, body.DeleteData); err != nil {
		respondTorrentActionError(c, err)
		return
	}
	respond(c, gin.H{"ids": body.IDs})
}

// startAllTorrents 批量启动所有种子（传入空 ids 表示全部）
func (h *Handler) startAllTorrents(c *gin.Context) {
	defer h.hub.Bump()
	if err := h.rpc.StartTorrents(c.Request.Context(), []int64{}); err != nil {
		respondError(c, http.StatusBadGateway, "启动失败: "+err.Error())
		return
	}
	respond(c, gin.H{})
}

// pauseAllTorrents 批量暂停所有种子（传入空 ids 表示全部）
func (h *Handler) pauseAllTorrents(c *gin.Context) {
	defer h.hub.Bump()
	if err := h.rpc.StopTorrents(c.Request.Context(), []int64{}); err != nil {
		respondError(c, http.StatusBadGateway, "暂停失败: "+err.Error())
		return
	}
	respond(c, gin.H{})
}

// reannounceAllTorrents 对所有种子重新宣告 Tracker
func (h *Handler) reannounceAllTorrents(c *gin.Context) {
	defer h.hub.Bump()
	if err := h.rpc.ReannounceTorrents(c.Request.Context(), []int64{}); err != nil {
		respondError(c, http.StatusBadGateway, "重新宣告失败: "+err.Error())
		return
	}
	respond(c, gin.H{})
}
