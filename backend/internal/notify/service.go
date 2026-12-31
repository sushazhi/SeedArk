// Package notify 提供站内通知中心：事件落盘、已读管理、筛选查询，
// 以及可选的多种外部推送渠道（企业微信、飞书、Telegram、钉钉、Slack、Discord、
// Synology Chat、VoceChat、微信 ClawBot、QQ 机器人 与通用 Webhook）。渠道选型与协议
// 参考 MoviePilot v3 通知模块：通知带级别/分类/未读态、同类事件去重、最多保留固定条数，
// 外部推送异步投递不阻塞主流程；微信 ClawBot 支持扫码登录与长轮询记录接收目标。
package notify

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"log/slog"
	"net/http"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"
)

// 通知级别
const (
	LevelInfo    = "info"
	LevelSuccess = "success"
	LevelWarning = "warning"
	LevelError   = "error"
)

// 通知分类
const (
	CategorySystem     = "system"
	CategoryConnection = "connection"
	CategoryTorrent    = "torrent"
	CategoryPolicy     = "policy"
	CategoryAutoMove   = "automove"
)

// DefaultMaxItems 通知中心最多保留的条数（超出时丢弃最旧的一条）。
const DefaultMaxItems = 300

// Notification 一条站内通知。
// Title/Message 是服务端兜底文本（也是 Webhook 推送内容）；
// Event + Params 供前端按语言本地化渲染。
type Notification struct {
	ID       string            `json:"id"`
	Time     int64             `json:"time"` // Unix 秒
	Level    string            `json:"level"`
	Category string            `json:"category"`
	Event    string            `json:"event,omitempty"`
	Params   map[string]string `json:"params,omitempty"`
	Title    string            `json:"title"`
	Message  string            `json:"message"`
	Read     bool              `json:"read"`

	// 去重控制（不落盘）：同 DedupeKey 在 DedupeWindow 内只保留第一条
	DedupeKey    string        `json:"-"`
	DedupeWindow time.Duration `json:"-"`
}

// ListQuery 通知列表查询参数
type ListQuery struct {
	Filter   string // all（默认）| unread
	Category string // 空或 all 表示不过滤
	Limit    int
	Offset   int
}

// ListResult 通知列表响应
type ListResult struct {
	Items  []Notification `json:"items"`
	Total  int            `json:"total"`
	Unread int            `json:"unread"`
}

// SummaryResult 未读摘要（顶栏角标轮询用）
type SummaryResult struct {
	Unread int `json:"unread"`
	Total  int `json:"total"`
}

// legacyWebhookConfig 旧版单 Webhook 配置，仅用于兼容读取并迁移到 Channels。
type legacyWebhookConfig struct {
	Enabled bool   `json:"enabled"`
	URL     string `json:"url"`
	Secret  string `json:"secret,omitempty"`
}

type persisted struct {
	Items    []Notification       `json:"items"`
	Channels []Channel            `json:"channels,omitempty"`
	Webhook  *legacyWebhookConfig `json:"webhook,omitempty"`
}

// Service 通知中心服务（并发安全，所有变更同步落盘）
type Service struct {
	mu       sync.Mutex
	path     string
	items    []Notification
	channels map[string]Channel
	states   map[string]channelState
	max      int
	dedupe   map[string]int64
	client   *http.Client
	seq      uint64

	// 通知新增钩子（如通过 WebSocket 广播事件让前端立即刷新）；在 Add 中只读调用
	hookMu sync.RWMutex
	onAdd  func(Notification)

	// 浏览器 Web Push：VAPID 密钥与各设备订阅（见 webpush.go）
	pushMu    sync.Mutex
	pushPath  string
	pushState webPushState

	// 第三方 API Base 地址（测试时可替换为 httptest 地址）
	telegramBase string
	feishuBase   string
	wechatBase   string
	slackBase    string
	discordBase  string
	clawbotBase  string
	qqTokenBase  string
	qqAPIBase    string

	// 微信 ClawBot 扫码登录状态、接收目标缓存与长轮询生命周期
	clawMu           sync.Mutex
	clawPath         string
	clawState        clawBotState
	clawPollCancel   context.CancelFunc
	clawPollDone     chan struct{}
	clawPollDisabled bool

	// 微信 ClawBot 串行投递队列：合并突发通知、限制发送间隔、瞬时失败重试
	clawQueueMu     sync.Mutex
	clawQueue       []clawQueuedNotification
	clawQueueRun    bool
	clawLastSent    time.Time
	clawBatchWindow time.Duration
	clawMinSendGap  time.Duration
	clawRetryDelays []time.Duration

	// QQ 机器人扫码绑定状态
	qqBindBase string
	qqMu       sync.Mutex
	qqPath     string
	qqState    qqBotAuthState

	// 飞书扫码创建机器人状态
	feishuAuthBase     string
	feishuLarkAuthBase string
	feishuMu           sync.Mutex
	feishuPath         string
	feishuState        feishuAuthState

	// 钉钉扫码创建应用机器人状态与主动消息 API 基地址
	dingtalkAPIBase  string
	dingtalkAuthBase string
	dingtalkMu       sync.Mutex
	dingtalkPath     string
	dingtalkState    dingTalkAuthState
}

// New 创建通知服务并从 dataDir 加载历史通知与推送渠道设置。
// 存储文件损坏时按空通知继续运行，不阻塞服务启动。
func New(dataDir string) (*Service, error) {
	s := &Service{
		max:                DefaultMaxItems,
		dedupe:             make(map[string]int64),
		channels:           make(map[string]Channel),
		states:             make(map[string]channelState),
		client:             &http.Client{Timeout: 8 * time.Second},
		telegramBase:       "https://api.telegram.org",
		feishuBase:         "https://open.feishu.cn",
		wechatBase:         "https://qyapi.weixin.qq.com",
		slackBase:          "https://slack.com",
		discordBase:        "https://discord.com/api/v10",
		clawbotBase:        defaultClawBotBase,
		qqTokenBase:        defaultQQTokenBase,
		qqAPIBase:          defaultQQAPIBase,
		qqBindBase:         defaultQQBindBase,
		feishuAuthBase:     defaultFeishuAuthBase,
		feishuLarkAuthBase: defaultFeishuLarkAuthBase,
		dingtalkAPIBase:    defaultDingTalkAPIBase,
		dingtalkAuthBase:   defaultDingTalkAuthBase,
		clawState: clawBotState{
			KnownTargets:     map[string]clawBotTargetState{},
			ContextTokens:    map[string]string{},
			ContextUpdatedAt: map[string]int64{},
		},
	}
	if strings.TrimSpace(dataDir) == "" {
		s.items = []Notification{}
		// 内存模式也生成 VAPID 密钥，保证推送接口行为一致
		s.loadPushState()
		return s, nil
	}
	s.path = filepath.Join(dataDir, "notifications.json")
	s.pushPath = filepath.Join(dataDir, "webpush.json")
	s.clawPath = filepath.Join(dataDir, "clawbot.json")
	s.loadPushState()
	s.qqPath = filepath.Join(dataDir, "qqbot.json")
	s.feishuPath = filepath.Join(dataDir, "feishu-auth.json")
	s.dingtalkPath = filepath.Join(dataDir, "dingtalk-auth.json")
	s.loadClawBotState()
	s.loadQQBotState()
	s.loadFeishuAuthState()
	s.loadDingTalkAuthState()
	data, err := os.ReadFile(s.path)
	switch {
	case err == nil:
		var p persisted
		if uerr := json.Unmarshal(data, &p); uerr != nil {
			slog.Warn("通知：通知存储文件解析失败，已从空通知继续", "err", uerr)
		} else {
			s.items = p.Items
			for _, ch := range p.Channels {
				typ := strings.ToLower(strings.TrimSpace(ch.Type))
				if !isSupportedChannel(typ) {
					continue
				}
				if ch.Config == nil {
					ch.Config = map[string]string{}
				}
				ch.Type = typ
				s.channels[typ] = ch
			}
			// 兼容旧版单 Webhook 配置：首次读取时迁移为 webhook 渠道。
			if len(s.channels) == 0 && p.Webhook != nil && (p.Webhook.Enabled || strings.TrimSpace(p.Webhook.URL) != "") {
				cfg := map[string]string{}
				if u := strings.TrimSpace(p.Webhook.URL); u != "" {
					cfg["url"] = u
				}
				if secret := strings.TrimSpace(p.Webhook.Secret); secret != "" {
					cfg["secret"] = secret
				}
				s.channels[ChannelWebhook] = Channel{Type: ChannelWebhook, Enabled: p.Webhook.Enabled, Config: cfg}
			}
		}
	case os.IsNotExist(err):
	default:
		return nil, err
	}
	if s.items == nil {
		s.items = []Notification{}
	}
	if len(s.items) > s.max {
		s.items = s.items[:s.max]
	}
	return s, nil
}

// Add 写入一条通知；被去重窗口命中时返回 nil。
func (s *Service) Add(n Notification) *Notification {
	if s == nil {
		return nil
	}
	now := time.Now()
	if n.Time == 0 {
		n.Time = now.Unix()
	}
	s.mu.Lock()
	if n.DedupeKey != "" && n.DedupeWindow > 0 {
		if last, ok := s.dedupe[n.DedupeKey]; ok && now.Unix()-last < int64(n.DedupeWindow/time.Second) {
			s.mu.Unlock()
			return nil
		}
		if _, exists := s.dedupe[n.DedupeKey]; !exists && len(s.dedupe) >= dedupeMaxEntries {
			// 先腾出容量再写入当前 key：本轮刚写入的 key 永远不会被淘汰，
			// 否则同一秒内批量写入、时间戳并列时可能把刚记下的 key 删掉（去重失效）。
			s.pruneDedupeLocked(now)
		}
		s.dedupe[n.DedupeKey] = now.Unix()
	}
	if n.ID == "" {
		n.ID = s.newIDLocked()
	}
	if n.Level == "" {
		n.Level = LevelInfo
	}
	if n.Category == "" {
		n.Category = CategorySystem
	}
	n.Read = false
	s.items = append([]Notification{n}, s.items...)
	if len(s.items) > s.max {
		s.items = s.items[:s.max]
	}
	s.persistLocked()
	targets := s.enabledChannelsLocked()
	item := n
	s.mu.Unlock()

	for _, ch := range targets {
		if !channelMatchesNotification(ch, item) {
			continue
		}
		if ch.Type == ChannelWeChatClawBot {
			// ClawBot 走串行队列：合并突发通知、控制发送节奏，避免并发推送触发限流。
			s.enqueueClawBotDelivery(ch, item)
			continue
		}
		go s.deliverOne(ch, item)
	}
	// 浏览器 Web Push：应用切到后台/关闭时仍可由推送服务唤醒 Service Worker 弹出通知
	for _, sub := range s.pushTargets(item) {
		go s.deliverPush(sub, item)
	}
	s.fireOnAdd(item)
	return &item
}

// SetOnAdd 注册通知新增回调（需在服务对外提供写入前调用）。
func (s *Service) SetOnAdd(fn func(Notification)) {
	if s == nil {
		return
	}
	s.hookMu.Lock()
	s.onAdd = fn
	s.hookMu.Unlock()
}

func (s *Service) fireOnAdd(n Notification) {
	s.hookMu.RLock()
	fn := s.onAdd
	s.hookMu.RUnlock()
	if fn != nil {
		fn(n)
	}
}

// dedupeMaxEntries 去重表（不落盘内存态）的条目上限。
// 24h 内不同 DedupeKey 的基数超过它时按时间淘汰旧条目，避免高基数错误刷屏时无界增长。
const dedupeMaxEntries = 512

// pruneDedupeLocked 清理去重表：先删超过 24h 的条目；若 24h 内的 key 基数仍然
// 超过上限（错误文案里带变化内容时 key 会不断新增，过期清理一条也删不掉），
// 再按写入时间保留最新的一半，批量重建 map 摊薄开销。
func (s *Service) pruneDedupeLocked(now time.Time) {
	for k, ts := range s.dedupe {
		if now.Unix()-ts > 24*3600 {
			delete(s.dedupe, k)
		}
	}
	if len(s.dedupe) < dedupeMaxEntries {
		return
	}
	type dedupeEntry struct {
		key string
		ts  int64
	}
	all := make([]dedupeEntry, 0, len(s.dedupe))
	for k, ts := range s.dedupe {
		all = append(all, dedupeEntry{k, ts})
	}
	sort.Slice(all, func(i, j int) bool { return all[i].ts < all[j].ts })
	keep := all[len(all)-dedupeMaxEntries/2:]
	next := make(map[string]int64, len(keep))
	for _, e := range keep {
		next[e.key] = e.ts
	}
	s.dedupe = next
}

func (s *Service) newIDLocked() string {
	buf := make([]byte, 6)
	if _, err := rand.Read(buf); err != nil {
		s.seq++
		return fmt.Sprintf("%d-%d", time.Now().UnixMilli(), s.seq)
	}
	return fmt.Sprintf("%d-%s", time.Now().UnixMilli(), hex.EncodeToString(buf))
}

// List 按筛选条件返回通知（最新在前）以及全局未读数。
func (s *Service) List(q ListQuery) ListResult {
	res := ListResult{Items: []Notification{}}
	if s == nil {
		return res
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, n := range s.items {
		if !n.Read {
			res.Unread++
		}
	}
	filter := strings.ToLower(strings.TrimSpace(q.Filter))
	category := strings.TrimSpace(q.Category)
	matched := make([]Notification, 0, len(s.items))
	for _, n := range s.items {
		if filter == "unread" && n.Read {
			continue
		}
		if category != "" && category != "all" && n.Category != category {
			continue
		}
		matched = append(matched, n)
	}
	res.Total = len(matched)
	limit := q.Limit
	if limit <= 0 {
		limit = 100
	}
	if limit > 500 {
		limit = 500
	}
	offset := q.Offset
	if offset < 0 {
		offset = 0
	}
	if offset < len(matched) {
		end := offset + limit
		if end > len(matched) {
			end = len(matched)
		}
		res.Items = append(res.Items, matched[offset:end]...)
	}
	return res
}

// Summary 返回未读数与总数。
func (s *Service) Summary() SummaryResult {
	if s == nil {
		return SummaryResult{}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	var res SummaryResult
	for _, n := range s.items {
		if !n.Read {
			res.Unread++
		}
	}
	res.Total = len(s.items)
	return res
}

// SetRead 批量设置通知的已读状态，返回实际变更的条数。
func (s *Service) SetRead(ids []string, read bool) int {
	if s == nil || len(ids) == 0 {
		return 0
	}
	set := make(map[string]struct{}, len(ids))
	for _, id := range ids {
		set[id] = struct{}{}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	changed := 0
	for i := range s.items {
		if _, ok := set[s.items[i].ID]; !ok {
			continue
		}
		if s.items[i].Read != read {
			s.items[i].Read = read
			changed++
		}
	}
	if changed > 0 {
		s.persistLocked()
	}
	return changed
}

// MarkAllRead 全部标为已读，返回变更条数。
func (s *Service) MarkAllRead() int {
	if s == nil {
		return 0
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	changed := 0
	for i := range s.items {
		if !s.items[i].Read {
			s.items[i].Read = true
			changed++
		}
	}
	if changed > 0 {
		s.persistLocked()
	}
	return changed
}

// Delete 删除单条通知。
func (s *Service) Delete(id string) bool {
	if s == nil {
		return false
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	for i := range s.items {
		if s.items[i].ID == id {
			s.items = append(s.items[:i], s.items[i+1:]...)
			s.persistLocked()
			return true
		}
	}
	return false
}

// Clear 清空通知；scope 为 "read" 时只清已读，"all" 时全部清空。返回删除条数。
func (s *Service) Clear(scope string) int {
	if s == nil {
		return 0
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	kept := make([]Notification, 0, len(s.items))
	removed := 0
	for _, n := range s.items {
		if scope == "all" || n.Read {
			removed++
			continue
		}
		kept = append(kept, n)
	}
	if removed > 0 {
		s.items = kept
		s.persistLocked()
	}
	return removed
}

func (s *Service) persistLocked() {
	if s.path == "" {
		return
	}
	data, err := json.Marshal(persisted{Items: s.items, Channels: s.channelListLocked()})
	if err != nil {
		slog.Warn("通知：序列化通知存储失败", "err", err)
		return
	}
	if err := os.MkdirAll(filepath.Dir(s.path), 0o700); err != nil {
		slog.Warn("通知：创建数据目录失败", "err", err)
		return
	}
	tmp, err := os.CreateTemp(filepath.Dir(s.path), "notifications-*.tmp")
	if err != nil {
		slog.Warn("通知：写入通知存储失败", "err", err)
		return
	}
	tmpName := tmp.Name()
	_ = tmp.Chmod(0o600)
	if _, err := tmp.Write(data); err != nil {
		tmp.Close()
		os.Remove(tmpName)
		slog.Warn("通知：写入通知存储失败", "err", err)
		return
	}
	if err := tmp.Close(); err != nil {
		os.Remove(tmpName)
		slog.Warn("通知：写入通知存储失败", "err", err)
		return
	}
	if err := os.Rename(tmpName, s.path); err != nil {
		os.Remove(tmpName)
		slog.Warn("通知：写入通知存储失败", "err", err)
	}
}
