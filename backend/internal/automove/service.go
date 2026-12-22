package automove

import (
	"context"
	"fmt"
	"log/slog"
	"strconv"
	"strings"
	"time"

	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/notify"
	"github.com/sushazhi/seedark/backend/internal/rpc"
	"github.com/sushazhi/seedark/backend/internal/state"
)

// Service 自动文件管理：已完成种子按规则移动到目标目录
type Service struct {
	manager *rpc.Manager
	store   *state.Store

	// tickSem 防止并发 Tick，并允许等待者响应 Context 取消。
	tickSem chan struct{}

	// notifier 通知中心（可为 nil）
	notifier *notify.Service
}

// SetNotifier 注入通知中心（可为 nil）
func (s *Service) SetNotifier(n *notify.Service) { s.notifier = n }

// moveBatch 同一轮里按规则聚合的移动结果，用于生成一条汇总通知
type moveBatch struct {
	rule   string
	target string
	names  []string
}

// New 创建自动文件管理服务
func New(manager *rpc.Manager, store *state.Store) *Service {
	return &Service{manager: manager, store: store, tickSem: make(chan struct{}, 1)}
}

// Run 后台循环
func (s *Service) Run(ctx context.Context) {
	slog.Info("自动文件管理服务已启动")
	ticker := time.NewTicker(60 * time.Second)
	defer ticker.Stop()
	for {
		if err := s.Tick(ctx); err != nil && ctx.Err() == nil {
			slog.Warn("自动文件管理：本轮执行失败", "err", err)
		}
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
	}
}

// acquireTick waits for the single Tick slot or returns when the caller is cancelled.
func (s *Service) acquireTick(ctx context.Context) error {
	select {
	case s.tickSem <- struct{}{}:
		// Prefer cancellation if it raced with acquiring the slot.
		if err := ctx.Err(); err != nil {
			<-s.tickSem
			return err
		}
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}

// releaseTick releases the Tick slot acquired by acquireTick.
func (s *Service) releaseTick() {
	<-s.tickSem
}

// Tick 执行一轮规则匹配
func (s *Service) Tick(ctx context.Context) error {
	if err := s.acquireTick(ctx); err != nil {
		return err
	}
	defer s.releaseTick()

	st := s.store.Get()
	rules := st.AutoMoveRules
	hasEnabled := false
	hasSites := false
	for _, r := range rules {
		if r.Enabled {
			hasEnabled = true
			if len(r.Sites) > 0 {
				hasSites = true
			}
		}
	}
	if !hasEnabled {
		return nil
	}
	torrents, err := s.manager.GetTorrents(ctx)
	if err != nil {
		slog.Warn("自动文件管理：获取种子列表失败", "err", err)
		return err
	}
	s.pruneProcessed(&st, torrents)
	moved := 0
	var batches []moveBatch
	for _, t := range torrents {
		if t == nil || !t.IsFinished {
			continue
		}
		if _, done := st.ProcessedMoves[t.HashString]; done {
			continue
		}
		// 浅拷贝，避免修改 Trackers 污染 GetTorrents 的共享缓存
		tt := *t
		// 站点规则需要 Trackers 信息（列表接口不返回，按需拉取详情）
		if hasSites && len(tt.Trackers) == 0 {
			if detail, err := s.manager.GetTorrentDetail(ctx, tt.ID); err == nil && detail != nil {
				tt.Trackers = detail.Trackers
			}
		}
		rule := findRule(st, &tt)
		if rule == nil {
			continue
		}
		if tt.DownloadDir == rule.TargetDir {
			// 已在目标目录，直接标记避免重复扫描
			s.store.PersistUpdate(func(st2 *state.State) { st2.ProcessedMoves[tt.HashString] = strconv.FormatInt(state.NowUnix(), 10) },
				"自动文件管理：已处理标记未能写入状态文件，重启后会重新扫描该种子")
			continue
		}
		if err := s.manager.SetTorrentLocation(ctx, tt.ID, rule.TargetDir, true); err != nil {
			slog.Warn("自动文件管理：移动失败", "torrent", tt.Name, "to", rule.TargetDir, "err", err)
			continue
		}
		s.store.PersistUpdate(func(st2 *state.State) { st2.ProcessedMoves[tt.HashString] = strconv.FormatInt(state.NowUnix(), 10) },
			"自动文件管理：已移动标记未能写入状态文件，重启后会重新扫描该种子")
		moved++
		matched := false
		for i := range batches {
			if batches[i].rule == rule.Name && batches[i].target == rule.TargetDir {
				batches[i].names = append(batches[i].names, tt.Name)
				matched = true
				break
			}
		}
		if !matched {
			batches = append(batches, moveBatch{rule: rule.Name, target: rule.TargetDir, names: []string{tt.Name}})
		}
		slog.Info("自动文件管理：已移动", "torrent", tt.Name, "to", rule.TargetDir, "rule", rule.Name)
	}
	if moved > 0 {
		slog.Info("自动文件管理完成", "moved", moved)
	}
	if s.notifier != nil {
		for _, b := range batches {
			s.notifier.Add(notify.Notification{
				Level:    notify.LevelSuccess,
				Category: notify.CategoryAutoMove,
				Event:    "automove.moved",
				Title:    "自动文件管理：已移动文件",
				Message:  fmt.Sprintf("规则「%s」已将 %d 个种子移动到 %s", b.rule, len(b.names), b.target),
				Params: map[string]string{
					"rule":   b.rule,
					"target": b.target,
					"count":  strconv.Itoa(len(b.names)),
					"names":  strings.Join(b.names, "、"),
				},
			})
		}
	}
	return nil
}

// pruneProcessed 清理已不存在种子的已处理标记。
// 标记丢失是安全的：已完成移动的种子下轮会走「已在目标目录」分支被重新标记，
// 不会发生二次搬移；而不清理则标记会随种子的增删在状态文件里无限堆积。
// 列表为空（异常态）时跳过，避免把全部标记一次性抹掉。
func (s *Service) pruneProcessed(st *state.State, torrents []*rpc.Torrent) {
	// 聚合拉取对失败的成员只记日志后跳过（GetTorrents 仍返回 err==nil），
	// 这轮的 live 集合是不全的：按它清理会把那台的移动标记当成「种子已删」抹掉，
	// 而标记没了下轮就会按规则再搬一次
	if len(s.manager.AggregateErrors()) > 0 {
		return
	}
	live := make(map[string]struct{}, len(torrents))
	for _, t := range torrents {
		if t != nil && t.HashString != "" {
			live[t.HashString] = struct{}{}
		}
	}
	if len(live) == 0 {
		return
	}
	stale := false
	for k := range st.ProcessedMoves {
		if _, ok := live[k]; !ok {
			stale = true
			break
		}
	}
	if !stale {
		return
	}
	removed := 0
	s.store.PersistUpdate(func(st2 *state.State) {
		removed = state.PruneHashMap(st2.ProcessedMoves, live, func(k string) (string, bool) { return k, true })
	}, "自动文件管理：标记清理未能写入状态文件，标记会在状态文件里继续堆积")
	if removed > 0 {
		slog.Info("自动文件管理：清理已删除种子的标记", "count", removed)
	}
}

func findRule(st state.State, t *rpc.Torrent) *state.AutoMoveRule {
	// 规则按配置顺序匹配，命中第一条即返回
	for i := range st.AutoMoveRules {
		r := &st.AutoMoveRules[i]
		if !r.Enabled || r.TargetDir == "" {
			continue
		}
		if matchRule(r, t) {
			return r
		}
	}
	return nil
}

func matchRule(r *state.AutoMoveRule, t *rpc.Torrent) bool {
	// 名称包含
	if r.NameMatch != "" && !strings.Contains(strings.ToLower(t.Name), strings.ToLower(r.NameMatch)) {
		return false
	}
	// 标签（任选其一）：小写化、双向子串，与 seedpolicy 的 matchesAny 口径一致
	if len(r.Labels) > 0 && !matchesAny(r.Labels, t.Labels) {
		return false
	}
	// 站点（任选其一）：站点名与 announce 主机名互为候选
	if len(r.Sites) > 0 && !matchesAny(r.Sites, trackerHosts(t.Trackers)) {
		return false
	}
	return true
}

// trackerHosts 汇总 tracker 的站点名与主机名，作为站点匹配的候选集。
// 空值不放入候选集：双向子串匹配时空串会被任意规则命中。
func trackerHosts(trackers []models.Tracker) []string {
	out := make([]string, 0, len(trackers)*2)
	for _, tr := range trackers {
		name := tr.SiteName
		if name == "" {
			name = hostOf(tr.Announce)
		}
		if name != "" {
			out = append(out, name)
		}
		if host := hostOf(tr.Announce); host != "" {
			out = append(out, host)
		}
	}
	return out
}

// matchesAny 双向子串匹配：规则里写简称（如 m-team）也能命中完整标签 / tracker 主机名，
// 与 seedpolicy/service.go 的 matchesAny 保持同一口径。
func matchesAny(needles, haystack []string) bool {
	for _, n := range needles {
		nn := strings.ToLower(strings.TrimSpace(n))
		if nn == "" {
			continue
		}
		for _, h := range haystack {
			hh := strings.ToLower(h)
			if hh == "" {
				continue
			}
			if nn == hh || strings.Contains(hh, nn) || strings.Contains(nn, hh) {
				return true
			}
		}
	}
	return false
}

// hostOf 提取 announce 地址的主机名（如 trackers.m-team.cc）
func hostOf(u string) string {
	u = strings.TrimPrefix(u, "https://")
	u = strings.TrimPrefix(u, "http://")
	u = strings.TrimPrefix(u, "udp://")
	u = strings.TrimPrefix(u, "wss://")
	u = strings.TrimPrefix(u, "ws://")
	if idx := strings.IndexByte(u, '/'); idx >= 0 {
		u = u[:idx]
	}
	if idx := strings.IndexByte(u, ':'); idx >= 0 {
		u = u[:idx]
	}
	return u
}
