// Package notify 提供站内通知中心：事件落盘、已读管理、筛选查询，
// 以及可选的 Webhook 推送。设计参考成熟通知项目的常见做法：
// 通知带级别/分类/未读态、同类事件去重、最多保留固定条数、Webhook 异步投递不阻塞主流程。
package notify

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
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

// WebhookConfig Webhook 推送配置（持久化）
type WebhookConfig struct {
	Enabled bool   `json:"enabled"`
	URL     string `json:"url"`
	Secret  string `json:"secret,omitempty"`
}

// WebhookStatus 设置接口返回的 Webhook 配置与最近投递状态
type WebhookStatus struct {
	Enabled         bool   `json:"enabled"`
	URL             string `json:"url"`
	Secret          string `json:"secret"`
	LastDeliveredAt int64  `json:"lastDeliveredAt"`
	LastError       string `json:"lastError"`
}

type persisted struct {
	Items   []Notification `json:"items"`
	Webhook WebhookConfig  `json:"webhook"`
}

// Service 通知中心服务（并发安全，所有变更同步落盘）
type Service struct {
	mu              sync.Mutex
	path            string
	items           []Notification
	webhook         WebhookConfig
	max             int
	dedupe          map[string]int64
	client          *http.Client
	lastDeliveredAt int64
	lastError       string
	seq             uint64
}

// New 创建通知服务并从 dataDir 加载历史通知与 Webhook 设置。
// 存储文件损坏时按空通知继续运行，不阻塞服务启动。
func New(dataDir string) (*Service, error) {
	s := &Service{
		max:    DefaultMaxItems,
		dedupe: make(map[string]int64),
		client: &http.Client{Timeout: 8 * time.Second},
	}
	if strings.TrimSpace(dataDir) == "" {
		s.items = []Notification{}
		return s, nil
	}
	s.path = filepath.Join(dataDir, "notifications.json")
	data, err := os.ReadFile(s.path)
	switch {
	case err == nil:
		var p persisted
		if uerr := json.Unmarshal(data, &p); uerr != nil {
			slog.Warn("通知：通知存储文件解析失败，已从空通知继续", "err", uerr)
		} else {
			s.items = p.Items
			s.webhook = p.Webhook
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
		s.dedupe[n.DedupeKey] = now.Unix()
		if len(s.dedupe) > 512 {
			s.pruneDedupeLocked(now)
		}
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
	cfg := s.webhook
	item := n
	s.mu.Unlock()

	if cfg.Enabled && strings.TrimSpace(cfg.URL) != "" {
		go s.deliver(item, cfg)
	}
	return &item
}

func (s *Service) pruneDedupeLocked(now time.Time) {
	for k, ts := range s.dedupe {
		if now.Unix()-ts > 24*3600 {
			delete(s.dedupe, k)
		}
	}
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

// WebhookSettings 返回 Webhook 配置与最近投递状态。
func (s *Service) WebhookSettings() WebhookStatus {
	if s == nil {
		return WebhookStatus{}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	return WebhookStatus{
		Enabled:         s.webhook.Enabled,
		URL:             s.webhook.URL,
		Secret:          s.webhook.Secret,
		LastDeliveredAt: s.lastDeliveredAt,
		LastError:       s.lastError,
	}
}

// SaveWebhook 校验并保存 Webhook 配置。
func (s *Service) SaveWebhook(cfg WebhookConfig) error {
	if s == nil {
		return errors.New("通知服务未启用")
	}
	cfg.URL = strings.TrimSpace(cfg.URL)
	cfg.Secret = strings.TrimSpace(cfg.Secret)
	if cfg.Enabled && cfg.URL == "" {
		return errors.New("启用 Webhook 前请填写推送地址")
	}
	if cfg.URL != "" {
		u, err := url.Parse(cfg.URL)
		if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Host == "" {
			return errors.New("Webhook 地址必须是有效的 http(s) URL")
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	prev := s.webhook
	s.webhook = cfg
	s.persistLocked()
	if prev.URL != cfg.URL || prev.Enabled != cfg.Enabled || prev.Secret != cfg.Secret {
		s.lastError = ""
	}
	return nil
}

type webhookPayload struct {
	ID       string            `json:"id"`
	Time     int64             `json:"time"`
	Level    string            `json:"level"`
	Category string            `json:"category"`
	Event    string            `json:"event,omitempty"`
	Title    string            `json:"title"`
	Message  string            `json:"message"`
	Params   map[string]string `json:"params,omitempty"`
}

func (s *Service) deliver(n Notification, cfg WebhookConfig) {
	payload := webhookPayload{
		ID: n.ID, Time: n.Time, Level: n.Level, Category: n.Category,
		Event: n.Event, Title: n.Title, Message: n.Message, Params: n.Params,
	}
	body, err := json.Marshal(payload)
	if err != nil {
		return
	}
	ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, cfg.URL, bytes.NewReader(body))
	if err != nil {
		s.recordFailure(err)
		return
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("User-Agent", "SeedArk-Notify/1.0")
	req.Header.Set("X-SeedArk-Event", n.Event)
	if cfg.Secret != "" {
		req.Header.Set("X-SeedArk-Secret", cfg.Secret)
	}
	resp, err := s.client.Do(req)
	if err != nil {
		s.recordFailure(err)
		return
	}
	defer resp.Body.Close()
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 4096))
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		s.recordFailure(fmt.Errorf("HTTP %d", resp.StatusCode))
		return
	}
	s.mu.Lock()
	s.lastDeliveredAt = time.Now().Unix()
	s.lastError = ""
	s.mu.Unlock()
}

func (s *Service) recordFailure(err error) {
	s.mu.Lock()
	s.lastError = err.Error()
	s.mu.Unlock()
	slog.Warn("通知：Webhook 推送失败", "err", err)
}

func (s *Service) persistLocked() {
	if s.path == "" {
		return
	}
	data, err := json.Marshal(persisted{Items: s.items, Webhook: s.webhook})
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
