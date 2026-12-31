// Package applog 捕获后端 slog 日志到内存环形缓冲并落盘，
// 供「通知与日志」页按级别/来源/关键字检索。日志文件采用 JSONL 追加，
// 超过容量后定期压缩保留最新条目，避免无界增长。
package applog

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"
)

// DefaultCapacity 日志页最多保留的条数。
const DefaultCapacity = 1500

// Entry 一条捕获到的日志。
type Entry struct {
	Time    int64             `json:"time"` // Unix 毫秒
	Level   string            `json:"level"`
	Source  string            `json:"source"`
	Message string            `json:"message"`
	Fields  map[string]string `json:"fields,omitempty"`
}

// Query 日志查询参数
type Query struct {
	Level  string // debug|info|warn|error，空或 all 表示不过滤
	Source string // 空或 all 表示不过滤
	Search string // 关键字（不区分大小写，匹配消息、来源与字段）
	Limit  int
	Offset int
}

// Result 日志查询结果
type Result struct {
	Items    []Entry        `json:"items"`
	Total    int            `json:"total"`
	Counts   map[string]int `json:"counts"`
	Capacity int            `json:"capacity"`
}

// Store 日志环形存储。
type Store struct {
	mu       sync.Mutex
	path     string
	entries  []Entry
	capacity int
	file     *os.File
	appends  int
}

// Open 打开（或创建）日志存储。dataDir 为空时返回错误。
func Open(dataDir string, capacity int) (*Store, error) {
	if strings.TrimSpace(dataDir) == "" {
		return nil, fmt.Errorf("data dir is empty")
	}
	if capacity <= 0 {
		capacity = DefaultCapacity
	}
	if err := os.MkdirAll(dataDir, 0o700); err != nil {
		return nil, err
	}
	s := &Store{path: filepath.Join(dataDir, "applog.jsonl"), capacity: capacity}
	trimmed := false
	if f, err := os.Open(s.path); err == nil {
		sc := bufio.NewScanner(f)
		sc.Buffer(make([]byte, 0, 64*1024), 1024*1024)
		for sc.Scan() {
			line := strings.TrimSpace(sc.Text())
			if line == "" {
				continue
			}
			var e Entry
			if json.Unmarshal([]byte(line), &e) == nil {
				s.entries = append(s.entries, e)
			}
		}
		_ = f.Close()
		if len(s.entries) > capacity {
			// 拷贝到恰好容量的新数组：直接重切片会把被丢弃前缀留在底层数组里，
			// 它们引用的字符串与 Fields map 在数组自然回收前都无法释放。
			start := len(s.entries) - capacity
			s.entries = append([]Entry(nil), s.entries[start:]...)
			trimmed = true
		}
	} else if !os.IsNotExist(err) {
		return nil, err
	}
	f, err := os.OpenFile(s.path, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
	if err != nil {
		return nil, err
	}
	s.file = f
	if trimmed {
		s.compactLocked()
	}
	return s, nil
}

// Append 追加一条日志（内存超限时丢弃最旧条目，文件定期压缩）。
func (s *Store) Append(e Entry) {
	if s == nil {
		return
	}
	if e.Time == 0 {
		e.Time = time.Now().UnixMilli()
	}
	if e.Level == "" {
		e.Level = "info"
	}
	if e.Source == "" {
		e.Source = "app"
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	s.entries = append(s.entries, e)
	if len(s.entries) > s.capacity {
		drop := len(s.entries) - s.capacity
		// 丢弃最旧条目时清零对应槽位，释放其字符串与 Fields map 的引用；
		// 只重切片的话这些槽位仍留在底层数组里，直到下一次扩容才回收。
		clear(s.entries[:drop])
		s.entries = s.entries[drop:]
	}
	if s.file != nil {
		if b, err := json.Marshal(e); err == nil {
			_, _ = s.file.Write(append(b, '\n'))
		}
	}
	s.appends++
	if s.appends >= s.capacity {
		s.compactLocked()
	}
}

func (s *Store) compactLocked() {
	if s.file != nil {
		_ = s.file.Close()
		s.file = nil
	}
	tmp := s.path + ".tmp"
	f, err := os.OpenFile(tmp, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0o600)
	if err != nil {
		s.reopenLocked()
		return
	}
	w := bufio.NewWriter(f)
	for _, e := range s.entries {
		if b, err := json.Marshal(e); err == nil {
			_, _ = w.Write(b)
			_ = w.WriteByte('\n')
		}
	}
	if err := w.Flush(); err != nil {
		_ = f.Close()
		_ = os.Remove(tmp)
		s.reopenLocked()
		return
	}
	if err := f.Close(); err != nil {
		_ = os.Remove(tmp)
		s.reopenLocked()
		return
	}
	if err := os.Rename(tmp, s.path); err != nil {
		_ = os.Remove(tmp)
		s.reopenLocked()
		return
	}
	s.reopenLocked()
	s.appends = 0
}

func (s *Store) reopenLocked() {
	f, err := os.OpenFile(s.path, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
	if err == nil {
		s.file = f
	}
}

// Query 按条件查询日志（最新在前）。Counts 是按来源/关键字过滤后、按级别过滤前的各等级计数。
func (s *Store) Query(q Query) Result {
	res := Result{
		Items:  []Entry{},
		Counts: map[string]int{"debug": 0, "info": 0, "warn": 0, "error": 0},
	}
	if s == nil {
		return res
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	res.Capacity = s.capacity
	level := strings.ToLower(strings.TrimSpace(q.Level))
	if level == "all" {
		level = ""
	}
	source := strings.TrimSpace(q.Source)
	if source == "all" {
		source = ""
	}
	search := strings.ToLower(strings.TrimSpace(q.Search))
	matched := make([]Entry, 0)
	for i := len(s.entries) - 1; i >= 0; i-- {
		e := s.entries[i]
		if source != "" && e.Source != source {
			continue
		}
		if search != "" && !entryMatches(e, search) {
			continue
		}
		res.Counts[e.Level]++
		if level != "" && e.Level != level {
			continue
		}
		matched = append(matched, e)
	}
	res.Total = len(matched)
	limit := q.Limit
	if limit <= 0 {
		limit = 200
	}
	if limit > 1000 {
		limit = 1000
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

func entryMatches(e Entry, search string) bool {
	if strings.Contains(strings.ToLower(e.Message), search) ||
		strings.Contains(strings.ToLower(e.Level), search) ||
		strings.Contains(strings.ToLower(e.Source), search) {
		return true
	}
	for k, v := range e.Fields {
		if strings.Contains(strings.ToLower(k), search) || strings.Contains(strings.ToLower(v), search) {
			return true
		}
	}
	return false
}

// Clear 清空内存与磁盘日志。
func (s *Store) Clear() {
	if s == nil {
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	s.entries = s.entries[:0]
	if s.file != nil {
		_ = s.file.Close()
		s.file = nil
	}
	_ = os.WriteFile(s.path, nil, 0o600)
	s.reopenLocked()
	s.appends = 0
}

// Close 关闭日志文件。
func (s *Store) Close() error {
	if s == nil {
		return nil
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.file != nil {
		err := s.file.Close()
		s.file = nil
		return err
	}
	return nil
}

// ---------- slog.Handler 捕获实现 ----------

type handler struct {
	next   slog.Handler
	store  *Store
	attrs  []slog.Attr
	groups []string
}

// NewHandler 包装 next：日志照常输出到原目标，同时写入日志存储。
// 级别过滤沿用 next 的 Enabled 判断（遵循 LOG_LEVEL）。
func NewHandler(next slog.Handler, store *Store) slog.Handler {
	if next == nil {
		next = slog.NewTextHandler(os.Stderr, nil)
	}
	return &handler{next: next, store: store}
}

func (h *handler) Enabled(ctx context.Context, level slog.Level) bool {
	return h.next.Enabled(ctx, level)
}

func (h *handler) Handle(ctx context.Context, r slog.Record) error {
	err := h.next.Handle(ctx, r)
	if h.store == nil {
		return err
	}
	fields := make(map[string]string)
	for _, a := range h.attrs {
		appendAttr(fields, h.groups, a)
	}
	r.Attrs(func(a slog.Attr) bool {
		appendAttr(fields, h.groups, a)
		return true
	})
	ts := r.Time
	if ts.IsZero() {
		ts = time.Now()
	}
	e := Entry{
		Time:    ts.UnixMilli(),
		Level:   levelName(r.Level),
		Message: r.Message,
	}
	e.Source = deriveSource(e.Message)
	if skipEntry(e.Message, fields) {
		return err
	}
	if len(fields) > 0 {
		e.Fields = fields
	}
	h.store.Append(e)
	return err
}

func (h *handler) WithAttrs(attrs []slog.Attr) slog.Handler {
	if len(attrs) == 0 {
		return h
	}
	merged := make([]slog.Attr, 0, len(h.attrs)+len(attrs))
	merged = append(merged, h.attrs...)
	merged = append(merged, attrs...)
	return &handler{next: h.next.WithAttrs(attrs), store: h.store, attrs: merged, groups: h.groups}
}

func (h *handler) WithGroup(name string) slog.Handler {
	if name == "" {
		return h
	}
	groups := make([]string, 0, len(h.groups)+1)
	groups = append(groups, h.groups...)
	groups = append(groups, name)
	return &handler{next: h.next.WithGroup(name), store: h.store, attrs: h.attrs, groups: groups}
}

func appendAttr(fields map[string]string, groups []string, a slog.Attr) {
	a.Value = a.Value.Resolve()
	if a.Equal(slog.Attr{}) {
		return
	}
	if a.Value.Kind() == slog.KindGroup {
		sub := a.Value.Group()
		if len(sub) == 0 {
			return
		}
		g := make([]string, 0, len(groups)+1)
		g = append(g, groups...)
		if a.Key != "" {
			g = append(g, a.Key)
		}
		for _, sa := range sub {
			appendAttr(fields, g, sa)
		}
		return
	}
	key := a.Key
	if len(groups) > 0 {
		key = strings.Join(groups, ".") + "." + key
	}
	if key == "" {
		return
	}
	fields[key] = a.Value.String()
}

func levelName(l slog.Level) string {
	switch {
	case l >= slog.LevelError:
		return "error"
	case l >= slog.LevelWarn:
		return "warn"
	case l >= slog.LevelInfo:
		return "info"
	default:
		return "debug"
	}
}

// deriveSource 按日志消息前缀归入来源，供日志页按来源筛选。
func deriveSource(msg string) string {
	switch {
	case msg == "request":
		return "http"
	case strings.HasPrefix(msg, "做种策略"):
		return "policy"
	case strings.HasPrefix(msg, "自动文件管理"):
		return "automove"
	case strings.HasPrefix(msg, "PT") || strings.HasPrefix(msg, "保种"):
		return "pt"
	case strings.Contains(msg, "流量"):
		return "traffic"
	case strings.HasPrefix(msg, "通知"):
		return "notify"
	default:
		return "app"
	}
}

// skipEntry 过滤日志页轮询自身产生的请求与静态资源请求，避免日志被刷屏。
func skipEntry(msg string, fields map[string]string) bool {
	if msg != "request" {
		return false
	}
	path := fields["path"]
	if strings.Contains(path, "/api/logs") || strings.Contains(path, "/api/notifications") {
		return true
	}
	if strings.Contains(path, "/api/") || strings.HasSuffix(path, "/ws") || strings.Contains(path, "/mcp") {
		return false
	}
	return true
}
