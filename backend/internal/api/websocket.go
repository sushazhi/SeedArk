package api

import (
	"bytes"
	"context"
	"encoding/json"
	"log/slog"
	"net/http"
	"strconv"
	"sync"
	"sync/atomic"
	"time"

	"github.com/gin-gonic/gin"
	"github.com/gorilla/websocket"
	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/notify"
	"github.com/sushazhi/seedark/backend/internal/platform"
	"github.com/sushazhi/seedark/backend/internal/rpc"
)

const (
	writeWait     = 10 * time.Second
	pongWait      = 60 * time.Second
	pingPeriod    = 30 * time.Second
	maxSendBuffer = 256

	// backgroundPollInterval 无在线页面时的后台轮询间隔。
	// 通知（下载完成、任务出错、下载器断连/恢复、Tracker 故障）由后端轮询检测生成，
	// 不能因为没有页面打开就停止轮询；无人在线时适当降频，避免对下载器持续高频请求。
	backgroundPollInterval = 15 * time.Second
)

var upgrader = websocket.Upgrader{
	ReadBufferSize:  1024,
	WriteBufferSize: 4096,
	// Origin 校验统一在 HandleWS 中按宿主平台策略执行：
	// upgrader 是包级变量，拿不到平台实例，故此处先放行。
	CheckOrigin: func(r *http.Request) bool { return true },
}

// wsClient 单个 WebSocket 客户端
type wsClient struct {
	conn *websocket.Conn
	send chan []byte
}

// Hub WebSocket 广播中心
type Hub struct {
	rpc          *rpc.Manager
	plat         platform.Platform
	notify       *notify.Service
	pollInterval atomic.Int64 // 纳秒，支持运行期热调整
	connFailing  atomic.Bool  // 下载器连接是否处于失败状态（用于只在状态切换时通知）

	// tracker 故障通知：按主机记录当前这场连续故障（见 tracker_alerts.go）
	trackerAlertMu sync.Mutex
	trackerAlerts  map[string]*trackerAlertEpisode

	mu          sync.RWMutex
	curTorrents []*models.Torrent         // 最近一轮种子快照（新客户端接入时全量补发）
	prevByID    map[int64][]byte          // 上一轮每个种子的 JSON 字节，作为增量 diff 的基准
	prevModels  map[int64]*models.Torrent // 上一轮只读对象；指针未变时复用 JSON
	clients     map[*wsClient]struct{}
	clientCount atomic.Int64
	register    chan *wsClient
	unregister  chan *wsClient
	broadcast   chan []byte
	// bump 唤醒拉取协程（容量 1，多次 Bump 合并为一次补拉）
	bump chan struct{}
	ctx  context.Context
	wg   sync.WaitGroup
}

// NewHub 创建 Hub（plat 提供 WebSocket 握手的同源判定策略）
func NewHub(manager *rpc.Manager, interval time.Duration, plat platform.Platform) *Hub {
	h := &Hub{
		rpc:        manager,
		plat:       plat,
		clients:    make(map[*wsClient]struct{}),
		register:   make(chan *wsClient),
		unregister: make(chan *wsClient),
		broadcast:  make(chan []byte, 16),
		bump:       make(chan struct{}, 1),
		ctx:        context.Background(),
	}
	h.pollInterval.Store(interval.Nanoseconds())
	return h
}

// SetNotifier 注入通知服务（需在 Start 之前调用）
func (h *Hub) SetNotifier(n *notify.Service) { h.notify = n }

// BroadcastNotify 通知新增时向所有已连接客户端广播轻量事件：
// 前端收到后立即刷新角标并弹出桌面通知，不依赖会被后台节流的定时轮询。
// 广播队列满时直接丢弃，前端仍有定时轮询兜底。
func (h *Hub) BroadcastNotify(n notify.Notification) {
	data, err := json.Marshal(map[string]any{
		"type":      "notify",
		"data":      n,
		"timestamp": time.Now().UnixMilli(),
	})
	if err != nil {
		return
	}
	select {
	case h.broadcast <- data:
	default:
	}
}

// Wait 等待 Hub 的广播与轮询循环退出。应在 Start 后调用。
func (h *Hub) Wait() { h.wg.Wait() }

// getPollInterval 获取当前轮询间隔
func (h *Hub) getPollInterval() time.Duration {
	return time.Duration(h.pollInterval.Load())
}

// SetPollInterval 运行期调整轮询间隔
func (h *Hub) SetPollInterval(interval time.Duration) {
	if interval < 500*time.Millisecond {
		interval = 500 * time.Millisecond
	}
	h.pollInterval.Store(interval.Nanoseconds())
	h.Signal()
}

// Start 启动广播与唯一的拉取协程（串行拉取，避免并发请求互相覆盖）
func (h *Hub) Start(ctx context.Context) {
	h.ctx = ctx
	h.wg.Add(2)
	go func() {
		defer h.wg.Done()
		h.run(ctx)
	}()
	go func() {
		defer h.wg.Done()
		h.pollLoop(ctx)
	}()
}

func (h *Hub) run(ctx context.Context) {
	for {
		select {
		case <-ctx.Done():
			for client := range h.clients {
				delete(h.clients, client)
				close(client.send)
				_ = client.conn.Close()
				h.clientCount.Add(-1)
			}
			return
		case client := <-h.register:
			h.clients[client] = struct{}{}
			// 首个客户端接入时立即刷新一次数据，不必等下一个后台轮询周期
			if h.clientCount.Add(1) == 1 {
				h.Bump()
			}
			// 新连接立即推送当前全量快照（增量 diff 只对已持有全量的客户端有意义）
			h.mu.RLock()
			cur := h.curTorrents
			h.mu.RUnlock()
			if cur != nil {
				if data, err := marshalFullEnvelope(cur); err == nil {
					select {
					case client.send <- data:
					default:
					}
				}
			}
		case client := <-h.unregister:
			if _, ok := h.clients[client]; ok {
				delete(h.clients, client)
				close(client.send)
				h.clientCount.Add(-1)
			}
		case data := <-h.broadcast:
			for client := range h.clients {
				select {
				case client.send <- data:
				default:
					// 发送缓冲区满，判定客户端过慢，断开。
					// 计数必须在这里一起减掉：该 client 已从 map 移除，随后它的写协程
					// 走到 unregister 分支会被「不在 map 里」挡住而不再递减，漏掉这一步
					// clientCount 就永久大于真实值——无页面时永远按前台频率轮询，
					// 首个客户端接入的 Bump 补拉也永远触发不了。
					delete(h.clients, client)
					close(client.send)
					h.clientCount.Add(-1)
				}
			}
		}
	}
}

func (h *Hub) pollLoop(ctx context.Context) {
	for {
		// 始终由后端轮询（参考 fnos-logmanager 的后台事件监控）：
		// 通知生成不依赖是否有页面在线，否则关闭界面后下载完成、任务出错、
		// 下载器断连与 Tracker 故障都不会产生通知；无客户端时仅降低轮询频率。
		h.pollLocked(ctx)
		if !h.wait(ctx) {
			return
		}
	}
}

// pollDelay 本轮到下一轮的等待时长：有在线页面时遵守 poll_interval，
// 无页面时至少间隔 backgroundPollInterval，兼顾通知时效与下载器负载。
func (h *Hub) pollDelay() time.Duration {
	d := h.getPollInterval()
	if h.clientCount.Load() == 0 && d < backgroundPollInterval {
		d = backgroundPollInterval
	}
	return d
}

// wait 等待一个轮询周期；期间被 Signal/Bump 唤醒则立即返回，
// 返回 false 表示上下文已取消（进程退出）
func (h *Hub) wait(ctx context.Context) bool {
	timer := time.NewTimer(h.pollDelay())
	defer timer.Stop()
	select {
	case <-ctx.Done():
		return false
	case <-timer.C:
		return true
	case <-h.bump:
		return true
	}
}

// Signal 打断等待，尽快拉取一次（合并短时间内多次信号）
func (h *Hub) Signal() {
	select {
	case h.bump <- struct{}{}:
	default:
	}
}

// Bump 数据变更后尽快唤醒轮询；WebSocket 每轮都拉取最新快照，
// 下载器列表刷新完成后会同步更新 TTL 缓存，REST 读取仍可复用该结果。
func (h *Hub) Bump() { h.Signal() }

// pollLocked 实际拉取逻辑（仅由 pollLoop 单协程调用）。
// 与上一轮逐种子比较字节级差异，只广播变化部分：
//   - 首轮或前端不支持时发送 {type:"full"} 全量信封；
//   - 之后发送 {type:"diff", added, updated, removed}，仅含变化的种子对象。
//
// 大多数轮询周期里只有极少数种子在动（做种中的列表几乎全部静止），
// 增量报文通常只有全量的几十分之一，显著降低广播序列化与带宽开销。
func (h *Hub) pollLocked(parent context.Context) {
	ctx, cancel := context.WithTimeout(parent, 10*time.Second)
	defer cancel()
	// WebSocket 轮询必须遵守用户配置的 poll_interval，不能被 6s REST 列表 TTL 降频。
	// GetTorrentsFresh 同时更新底层 TTL 缓存，REST 请求仍能复用刚拉取的快照。
	torrents, err := h.rpc.GetTorrentsFresh(ctx)
	if err != nil {
		slog.Error("轮询种子失败", "err", err)
		h.noteConnectionFailure(err)
		return
	}
	h.noteConnectionRecovered()
	// 下载器列表按只读快照共享；同一对象指针未变表示缓存快照未变，可复用上一轮 JSON。
	h.mu.RLock()
	prev := h.prevByID
	prevModels := h.prevModels
	h.mu.RUnlock()
	bodies, byID, currentModels, err := marshalTorrentBodies(torrents, prev, prevModels)
	if err != nil {
		slog.Error("序列化种子数据失败", "err", err)
		return
	}
	if prev != nil {
		h.detectTorrentEvents(prevModels, torrents)
		h.detectTrackerAlerts(torrents, time.Now().Unix())
	}

	var data []byte

	if prev == nil {
		// 首轮：全量信封
		full := joinBodies(bodies)
		data, err = json.Marshal(map[string]interface{}{
			"type":      "full",
			"data":      json.RawMessage(full),
			"timestamp": time.Now().UnixMilli(),
		})
		if err != nil {
			slog.Error("序列化推送数据失败", "err", err)
			return
		}
	} else {
		// 逐种子 diff
		var addedIDs, updatedIDs []int
		var removed []int64
		for i, torrent := range torrents {
			id := torrent.ID
			if _, ok := prev[id]; !ok {
				addedIDs = append(addedIDs, i)
			} else if !bytes.Equal(prev[id], bodies[i]) {
				updatedIDs = append(updatedIDs, i)
			}
		}
		for id := range prev {
			if _, ok := byID[id]; !ok {
				removed = append(removed, id)
			}
		}
		if len(addedIDs) == 0 && len(updatedIDs) == 0 && len(removed) == 0 {
			// 完全无变化：仅推进基准（内容等价），跳过广播
			h.mu.Lock()
			h.curTorrents = torrents
			h.prevByID = byID
			h.prevModels = currentModels
			h.mu.Unlock()
			return
		}
		added := make([]json.RawMessage, 0, len(addedIDs))
		for _, i := range addedIDs {
			added = append(added, json.RawMessage(bodies[i]))
		}
		updated := make([]json.RawMessage, 0, len(updatedIDs))
		for _, i := range updatedIDs {
			updated = append(updated, json.RawMessage(bodies[i]))
		}
		data, err = json.Marshal(map[string]interface{}{
			"type":      "diff",
			"added":     added,
			"updated":   updated,
			"removed":   removed,
			"timestamp": time.Now().UnixMilli(),
		})
		if err != nil {
			slog.Error("序列化推送数据失败", "err", err)
			return
		}
	}

	h.mu.Lock()
	h.curTorrents = torrents
	h.prevByID = byID
	h.prevModels = currentModels
	h.mu.Unlock()
	select {
	case h.broadcast <- data:
	case <-parent.Done():
	}
}

// noteConnectionFailure 下载器连接异常：只在正常→失败的状态切换时发一次通知，避免每轮刷屏。
func (h *Hub) noteConnectionFailure(err error) {
	if h.notify == nil || err == nil {
		return
	}
	if h.connFailing.Swap(true) {
		return
	}
	h.notify.Add(notify.Notification{
		Level:    notify.LevelError,
		Category: notify.CategoryConnection,
		Event:    "connection.lost",
		Title:    "下载器连接中断",
		Message:  "无法从下载器获取种子列表：" + err.Error(),
		Params:   map[string]string{"error": err.Error()},
	})
}

// noteConnectionRecovered 下载器连接恢复：只在失败→正常的切换时通知。
func (h *Hub) noteConnectionRecovered() {
	if h.notify == nil {
		return
	}
	if !h.connFailing.Swap(false) {
		return
	}
	h.notify.Add(notify.Notification{
		Level:    notify.LevelSuccess,
		Category: notify.CategoryConnection,
		Event:    "connection.restored",
		Title:    "下载器连接已恢复",
		Message:  "已重新连接到下载器，种子列表恢复更新。",
	})
}

// detectTorrentEvents 对比相邻两轮快照，为「下载完成」与「任务新出现错误」生成通知。
// 首轮（prevModels == nil）不通知，避免启动时把历史错误一次性刷出来。
// tracker 级错误（连接失败/警告）是站点级问题，由 detectTrackerAlerts 按主机聚合通知，
// 这里只保留本地硬错误，避免一个站挂掉时按种子数量刷屏。
func (h *Hub) detectTorrentEvents(prev map[int64]*models.Torrent, current []*models.Torrent) {
	if h.notify == nil || prev == nil {
		return
	}
	for _, t := range current {
		if t == nil {
			continue
		}
		old := prev[t.ID]
		if old == nil {
			continue
		}
		if old.PercentDone < 1 && t.PercentDone >= 1 {
			h.notify.Add(notify.Notification{
				Level:    notify.LevelSuccess,
				Category: notify.CategoryTorrent,
				Event:    "torrent.completed",
				Title:    "下载完成",
				Message:  "「" + t.Name + "」已下载完成",
				Params:   map[string]string{"name": t.Name},
			})
		}
		if models.ActiveError(t) && !models.IsTrackerLevelError(t.Error) && old.Error != t.Error {
			msg := t.ErrorString
			if msg == "" {
				msg = "错误码 " + strconv.FormatInt(t.Error, 10)
			}
			h.notify.Add(notify.Notification{
				Level:        notify.LevelWarning,
				Category:     notify.CategoryTorrent,
				Event:        "torrent.error",
				Title:        "任务出错",
				Message:      "「" + t.Name + "」出现错误：" + msg,
				Params:       map[string]string{"name": t.Name, "error": msg},
				DedupeKey:    "torrent-error:" + t.HashString + ":" + msg,
				DedupeWindow: time.Hour,
			})
		}
	}
}

// marshalTorrentBodies 复用未变化只读快照的 JSON，避免每轮重复序列化整张列表。
func marshalTorrentBodies(
	torrents []*models.Torrent,
	previous map[int64][]byte,
	previousModels map[int64]*models.Torrent,
) ([][]byte, map[int64][]byte, map[int64]*models.Torrent, error) {
	bodies := make([][]byte, len(torrents))
	byID := make(map[int64][]byte, len(torrents))
	currentModels := make(map[int64]*models.Torrent, len(torrents))
	for i, torrent := range torrents {
		body := previous[torrent.ID]
		if previousModels[torrent.ID] != torrent || len(body) == 0 {
			var err error
			body, err = json.Marshal(torrent)
			if err != nil {
				return nil, nil, nil, err
			}
		}
		bodies[i] = body
		byID[torrent.ID] = body
		currentModels[torrent.ID] = torrent
	}
	return bodies, byID, currentModels, nil
}

// joinBodies 将各种子的 JSON 字节拼装为 JSON 数组体（含方括号）
func joinBodies(bodies [][]byte) []byte {
	n := 2
	for _, b := range bodies {
		n += len(b) + 1
	}
	out := make([]byte, 0, n)
	out = append(out, '[')
	for i, b := range bodies {
		if i > 0 {
			out = append(out, ',')
		}
		out = append(out, b...)
	}
	return append(out, ']')
}

// marshalFullEnvelope 构建全量信封报文（新客户端接入时补发）
func marshalFullEnvelope(torrents []*models.Torrent) ([]byte, error) {
	bodies := make([][]byte, len(torrents))
	for i, t := range torrents {
		b, err := json.Marshal(t)
		if err != nil {
			return nil, err
		}
		bodies[i] = b
	}
	return json.Marshal(map[string]interface{}{
		"type":      "full",
		"data":      json.RawMessage(joinBodies(bodies)),
		"timestamp": time.Now().UnixMilli(),
	})
}

// HandleWS 处理 WebSocket 连接
func (h *Hub) HandleWS(c *gin.Context) {
	pol := h.plat.SecurityPolicy()
	// WebSocket 不受 CORS 约束，浏览器同源策略拦不住跨站订阅，任意网页都能静默收到
	// 全量种子数据（名称/下载路径/磁力链接/Peer 地址）。Sec-Fetch-Site 由浏览器强制写入、
	// 页面脚本无法伪造，因此两种部署形态都先拒掉标记为跨站的握手。
	if c.Request.Header.Get("Sec-Fetch-Site") == "cross-site" {
		respondError(c, http.StatusForbidden, "跨站 WebSocket 连接已被拒绝")
		return
	}
	// 网关模式（AllowEmbedding）：宿主统一认证 + 服务仅本机 socket/回环可达，信任网关转发，
	// 跳过 Origin 同源判定（网关改写的 Host / 缺失的 X-Forwarded-Host 会让 WS 误判跨域而 403）。
	// 直连部署保持严格同源校验，防止任意网页静默订阅全量种子数据（名称/路径/磁力链接）。
	if !pol.AllowEmbedding {
		if origin := c.Request.Header.Get("Origin"); origin != "" && !pol.IsSameSiteOrigin(c.Request, origin) {
			respondError(c, http.StatusForbidden, "Origin 不被信任")
			return
		}
	}
	conn, err := upgrader.Upgrade(c.Writer, c.Request, nil)
	if err != nil {
		slog.Error("升级 WebSocket 失败", "err", err)
		return
	}
	client := &wsClient{conn: conn, send: make(chan []byte, maxSendBuffer)}
	select {
	case h.register <- client:
	case <-h.ctx.Done():
		_ = conn.Close()
		return
	}
	go h.writePump(client)
	h.readPump(client)
}

func (h *Hub) readPump(client *wsClient) {
	defer func() {
		select {
		case h.unregister <- client:
		case <-h.ctx.Done():
		}
		client.conn.Close()
	}()
	client.conn.SetReadLimit(4096)
	_ = client.conn.SetReadDeadline(time.Now().Add(pongWait))
	client.conn.SetPongHandler(func(string) error {
		return client.conn.SetReadDeadline(time.Now().Add(pongWait))
	})
	for {
		if _, _, err := client.conn.ReadMessage(); err != nil {
			break
		}
	}
}

func (h *Hub) writePump(client *wsClient) {
	ticker := time.NewTicker(pingPeriod)
	defer func() {
		ticker.Stop()
		client.conn.Close()
	}()
	for {
		select {
		case message, ok := <-client.send:
			_ = client.conn.SetWriteDeadline(time.Now().Add(writeWait))
			if !ok {
				_ = client.conn.WriteMessage(websocket.CloseMessage, []byte{})
				return
			}
			if err := client.conn.WriteMessage(websocket.TextMessage, message); err != nil {
				return
			}
		case <-ticker.C:
			_ = client.conn.SetWriteDeadline(time.Now().Add(writeWait))
			if err := client.conn.WriteMessage(websocket.PingMessage, nil); err != nil {
				return
			}
		}
	}
}
