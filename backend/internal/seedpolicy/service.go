package seedpolicy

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

const (
	logLimit = 200
	gibBytes = int64(1) << 30
)

// Service 做种策略引擎：按站点维度的分享率/做种时长目标，达标后暂停或删除种子
type Service struct {
	manager *rpc.Manager
	store   *state.Store
	// archiver 删种前留档（可为 nil）。做种策略是唯一会**批量**删种的地方，
	// 不留档就等于把「删除后悔药」在损失最大的场景里关掉了。
	archiver Archiver

	// tickSem 串行化一轮执行：后台定时 tick 与「立即执行」接口可能同时触发，
	// 并发跑会让同一批种子被下发两次删除、已处理标记互相覆盖
	tickSem chan struct{}

	// notifier 通知中心（可为 nil）
	notifier *notify.Service
}

// Archiver 删种前留档的能力（由 pt.Service 实现）。
// 用接口而不是直接依赖 pt 包：seedpolicy 不必为「留档」把整个 PT 中心拖进来，
// 单测也能塞假实现。
type Archiver interface {
	CaptureReason(ctx context.Context, id int64, reason, note string) error
}

// New 创建做种策略服务
func New(manager *rpc.Manager, store *state.Store) *Service {
	return &Service{manager: manager, store: store, tickSem: make(chan struct{}, 1)}
}

// SetArchiver 注入留档能力（main 在 pt.Service 建好之后调用；可为 nil）
func (s *Service) SetArchiver(a Archiver) { s.archiver = a }

// SetNotifier 注入通知中心（可为 nil）
func (s *Service) SetNotifier(n *notify.Service) { s.notifier = n }

// archive 删种前逐颗留档，原因记为 policy + 规则名。
// 失败只记日志、不阻断删除：这与手动删种的既定策略一致（留档是保险，
// 不是删除的前置条件），而且在这里硬失败会让「该删的没删」把策略卡死。
func (s *Service) archive(ctx context.Context, items []planItem, rule *state.SeedPolicyRule) {
	if s.archiver == nil {
		return
	}
	for _, it := range items {
		if it.torrent == nil {
			continue
		}
		if err := s.archiver.CaptureReason(ctx, it.torrent.ID, "policy", rule.Name); err != nil {
			slog.Warn("做种策略：留档失败（继续删除）", "rule", rule.Name, "torrent", it.torrent.Name, "err", err)
		}
	}
}

// Result 一轮执行的统计，供「立即执行」接口回显
type Result struct {
	Matched       int  `json:"matched"`
	Paused        int  `json:"paused"`
	Deleted       int  `json:"deleted"`
	Previewed     int  `json:"previewed"`
	Failed        int  `json:"failed"`
	PersistFailed bool `json:"persistFailed"` // 已处理标记未能写入磁盘（重启后可能重复执行动作）
}

// planItem 一条已达标且通过保护栏的种子及其待执行动作
type planItem struct {
	torrent *rpc.Torrent
	rule    *state.SeedPolicyRule
	site    string
	reason  []state.SeedPolicyReasonPart
}

// Run 后台循环
func (s *Service) Run(ctx context.Context) {
	slog.Info("做种策略服务已启动")
	ticker := time.NewTicker(60 * time.Second)
	defer ticker.Stop()
	for {
		if _, err := s.Tick(ctx); err != nil && ctx.Err() == nil {
			slog.Warn("做种策略：本轮执行失败", "err", err)
		}
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
	}
}

// PlanEntry 一条达标计划的对外只读快照（MCP 报告 / 预览接口用）
type PlanEntry struct {
	TorrentID   int64                        `json:"torrentId"`
	TorrentName string                       `json:"torrentName"`
	Hash        string                       `json:"hash"`
	Site        string                       `json:"site"`
	Rule        string                       `json:"rule"`
	Action      string                       `json:"action"`
	Reason      []state.SeedPolicyReasonPart `json:"reason"`
}

// acquireTick 等待单轮执行槽；等待期间可响应请求取消和服务退出。
func (s *Service) acquireTick(ctx context.Context) error {
	select {
	case s.tickSem <- struct{}{}:
		if err := ctx.Err(); err != nil {
			<-s.tickSem
			return err
		}
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}

// Tick 执行一轮策略评估。列表接口已带 trackerStats，站点判定无需逐种拉详情。
func (s *Service) Tick(ctx context.Context) (*Result, error) {
	if err := s.acquireTick(ctx); err != nil {
		return nil, err
	}
	defer func() { <-s.tickSem }()
	plan, torrents, err := s.plan(ctx)
	if err != nil {
		return nil, err
	}
	result := &Result{Matched: len(plan)}
	// 只取一次状态快照，供保护栏判断与预览落盘复用，避免对同一份状态多次 JSON 深拷贝
	st := s.store.Get()
	// 预览路径不写状态，清理已删除种子的已处理标记只能在这里做
	if !s.pruneProcessed(&st, torrents) {
		result.PersistFailed = true
	}
	if len(plan) == 0 {
		return result, nil
	}
	if !st.SeedPolicyGuard.Enforce {
		result.Previewed = len(plan)
		if !s.persistPreview(plan, &st) {
			result.PersistFailed = true
		}
		return result, nil
	}
	s.execute(ctx, plan, result)
	return result, nil
}

// Preview 只读评估：返回当前已达标且尚未被策略处理的种子，不执行动作、不落盘。
// enforce 表示保护栏开关（true 时执行 Tick 会真正动作），供调用方一并展示。
func (s *Service) Preview(ctx context.Context) ([]PlanEntry, bool, error) {
	plan, _, err := s.plan(ctx)
	if err != nil {
		return nil, false, err
	}
	entries := make([]PlanEntry, 0, len(plan))
	for _, it := range plan {
		entries = append(entries, PlanEntry{
			TorrentID:   it.torrent.ID,
			TorrentName: it.torrent.Name,
			Hash:        it.torrent.HashString,
			Site:        it.site,
			Rule:        it.rule.Name,
			Action:      it.rule.Action,
			Reason:      it.reason,
		})
	}
	return entries, s.store.Get().SeedPolicyGuard.Enforce, nil
}

// plan 计算当前已达标且未处理的种子清单（不执行、不落盘）。
// 同时返回本轮拉到的全量种子列表，供 Tick 清理失效标记用。
func (s *Service) plan(ctx context.Context) ([]planItem, []*rpc.Torrent, error) {
	st := s.store.Get()
	rules := enabledRules(st.SeedPolicyRules)
	if len(rules) == 0 {
		return nil, nil, nil
	}
	// 动作按 ID 批量下发，必须用最新列表：缓存里已被用户删掉的种子会让整批 RPC 失败
	torrents, err := s.manager.GetTorrentsFresh(ctx)
	if err != nil {
		slog.Warn("做种策略：获取种子列表失败", "err", err)
		return nil, nil, err
	}
	// 站点规则用中文名选站（与侧边栏/自动文件管理同一口径），但列表接口只带
	// trackerStats 主机名，站点名在详情的 trackers 里；这里复用同一份站点映射一次
	// RPC 取全量，失败则退回仅按主机名匹配
	siteNames := map[int64][]string{}
	if needsSites(&st, rules) {
		if m, err := s.manager.GetTorrentSites(ctx); err == nil {
			siteNames = m
		} else {
			slog.Warn("做种策略：获取站点列表失败，本轮仅按 tracker 主机名匹配", "err", err)
		}
	}
	var plan []planItem
	for _, t := range torrents {
		if t == nil {
			continue
		}
		item, ok := evaluate(&st, rules, t, siteNames)
		if !ok {
			continue
		}
		if _, done := st.ProcessedPolicy[state.PolicyKey(item.rule.ID, t.HashString)]; done {
			continue
		}
		plan = append(plan, item)
	}
	return plan, torrents, nil
}

// pruneProcessed 清理已不存在种子的已处理标记。
// 标记只对仍存在的种子有意义：种子被删除后标记再无读者，不清会在状态文件里
// 随增删无限堆积（每次落盘都要重写全表）。暂停类种子的标记仍在 live 集合中，
// 不受影响。列表为空（异常态）时不清理，避免把全部标记一次性抹掉。
// 返回 false 表示清理结果未能落盘（标记继续堆积，不影响判定正确性）。
func (s *Service) pruneProcessed(st *state.State, torrents []*rpc.Torrent) bool {
	// 聚合拉取对失败的成员只记日志后跳过（AggregateTorrents 仍返回 err==nil），
	// 这轮的 live 集合是不全的：按它清理会把那台的标记当成「种子已删」抹掉
	if len(s.manager.AggregateErrors()) > 0 {
		return true
	}
	live := make(map[string]struct{}, len(torrents))
	for _, t := range torrents {
		if t != nil && t.HashString != "" {
			live[t.HashString] = struct{}{}
		}
	}
	if len(live) == 0 {
		return true
	}
	stale := false
	for k := range st.ProcessedPolicy {
		if h, ok := state.PolicyKeyHash(k); ok {
			if _, exist := live[h]; !exist {
				stale = true
				break
			}
		}
	}
	if !stale {
		return true
	}
	removed := 0
	persisted := s.store.PersistUpdate(func(st2 *state.State) {
		removed = state.PruneHashMap(st2.ProcessedPolicy, live, state.PolicyKeyHash)
	}, "做种策略：已删除种子的标记清理未能写入状态文件")
	if removed > 0 {
		slog.Info("做种策略：清理已删除种子的已处理标记", "count", removed)
	}
	return persisted
}

func enabledRules(all []state.SeedPolicyRule) []*state.SeedPolicyRule {
	out := make([]*state.SeedPolicyRule, 0, len(all))
	for i := range all {
		if all[i].Enabled {
			out = append(out, &all[i])
		}
	}
	return out
}

// evaluate 依次套用保护栏与规则（按配置顺序命中第一条），返回待执行动作及达标依据
func evaluate(st *state.State, rules []*state.SeedPolicyRule, t *rpc.Torrent, siteNames map[int64][]string) (planItem, bool) {
	// 只处理下载完成的种子，否则会把做种目标误伤成下载中断
	if !t.IsFinished {
		return planItem{}, false
	}
	// 本地报错（多为文件缺失）时任何动作都可能放大损失；暂停中的 tracker 级错误不算活动错误
	if models.ActiveError(t) {
		return planItem{}, false
	}
	// announce 全部失败时站点侧并未记账，本地分享率不代表真实贡献
	if trackerUnreachable(t) {
		return planItem{}, false
	}
	guard := st.SeedPolicyGuard
	if guard.MinSeedHours > 0 && float64(t.SecondsSeeding)/3600 < guard.MinSeedHours {
		return planItem{}, false
	}
	sites := siteKeys(t, siteNames[t.ID])
	if matchesAny(guard.ExcludeSites, sites) || matchesAny(guard.ExcludeLabels, t.Labels) {
		return planItem{}, false
	}
	for _, r := range rules {
		// 站点要求（SiteProfile）是「这个站要求保多少天 / 多少分享率」的唯一出处。
		// 规则自身填了阈值的字段以规则为准（标签/名称级覆盖），留 0 的字段在开启
		// InheritSite 时取站点值——这样不必在两处各配一遍，日历与策略也不会互相矛盾。
		if reason, ok := reached(effectiveRule(r, st.SiteProfiles, sites), t); ok && matchesRuleScope(r, t, sites) {
			return planItem{torrent: t, rule: r, site: primarySite(t), reason: reason}, true
		}
	}
	return planItem{}, false
}

// effectiveRule 把站点要求继承进规则（原地返回副本，不改动持久化配置）。
// 未开启 InheritSite、或该种子不属于任何已配置站点时原样返回。
func effectiveRule(r *state.SeedPolicyRule, profiles []state.SiteProfile, sites []string) *state.SeedPolicyRule {
	if r == nil || !r.InheritSite {
		return r
	}
	p, ok := profileFor(profiles, sites)
	if !ok {
		return r
	}
	er := *r
	if er.MinRatio <= 0 && p.MinRatio > 0 {
		er.MinRatio = p.MinRatio
	}
	if er.MinSeedDays <= 0 && p.MinSeedDays > 0 {
		er.MinSeedDays = p.MinSeedDays
	}
	// SiteProfile 没有「最少上传量」这一项，MinUploadGB 只能由规则自己给
	return &er
}

// profileFor 取该种子所属站点对应的站点要求。
// 匹配走 state.MatchSiteProfile（与保种台同一个函数），命中多个取第一个。
func profileFor(profiles []state.SiteProfile, sites []string) (state.SiteProfile, bool) {
	for _, s := range sites {
		if p, ok := state.MatchSiteProfile(profiles, s); ok {
			return p, true
		}
	}
	return state.SiteProfile{}, false
}

// matchesRuleScope 判断种子是否落在规则的站点 / 标签 / 名称范围内
func matchesRuleScope(r *state.SeedPolicyRule, t *rpc.Torrent, sites []string) bool {
	if r.NameMatch != "" && !strings.Contains(strings.ToLower(t.Name), strings.ToLower(r.NameMatch)) {
		return false
	}
	if len(r.Labels) > 0 && !matchesAny(r.Labels, t.Labels) {
		return false
	}
	if len(r.Sites) > 0 && !matchesAny(r.Sites, sites) {
		return false
	}
	return true
}

// reached 判断达标条件：已配置的条件需全部满足，并返回结构化达标依据
func reached(r *state.SeedPolicyRule, t *rpc.Torrent) ([]state.SeedPolicyReasonPart, bool) {
	if r.MinRatio <= 0 && r.MinSeedDays <= 0 && r.MinUploadGB <= 0 {
		return nil, false
	}
	var parts []state.SeedPolicyReasonPart
	if r.MinRatio > 0 {
		if t.UploadRatio < r.MinRatio {
			return nil, false
		}
		parts = append(parts, state.SeedPolicyReasonPart{Kind: "ratio", Actual: t.UploadRatio, Target: r.MinRatio})
	}
	if r.MinSeedDays > 0 {
		days := float64(t.SecondsSeeding) / 86400
		if days < r.MinSeedDays {
			return nil, false
		}
		parts = append(parts, state.SeedPolicyReasonPart{Kind: "days", Actual: days, Target: r.MinSeedDays})
	}
	if r.MinUploadGB > 0 {
		upGB := float64(t.UploadedEver) / float64(gibBytes)
		if upGB < r.MinUploadGB {
			return nil, false
		}
		parts = append(parts, state.SeedPolicyReasonPart{Kind: "upload", Actual: upGB, Target: r.MinUploadGB})
	}
	return parts, true
}

// reasonText 服务端日志用的可读文本；界面侧由前端按语言自行渲染
func reasonText(parts []state.SeedPolicyReasonPart) string {
	out := make([]string, 0, len(parts))
	for _, p := range parts {
		switch p.Kind {
		case "days":
			out = append(out, fmt.Sprintf("做种 %.1fd≥%.1fd", p.Actual, p.Target))
		case "upload":
			out = append(out, fmt.Sprintf("上传 %.1fGB≥%.1fGB", p.Actual, p.Target))
		default:
			out = append(out, fmt.Sprintf("分享率 %.2f≥%.2f", p.Actual, p.Target))
		}
	}
	return strings.Join(out, "，")
}

// execute 按规则分组批量下发动作；失败项不落已处理标记，留待下轮重试
func (s *Service) execute(ctx context.Context, plan []planItem, result *Result) {
	byRule := make(map[string][]planItem)
	for _, it := range plan {
		byRule[it.rule.ID] = append(byRule[it.rule.ID], it)
	}
	ids := make([]int64, 0, len(plan))
	for _, items := range byRule {
		rule := items[0].rule
		ids = ids[:0]
		for _, it := range items {
			ids = append(ids, it.torrent.ID)
		}
		// 动作白名单：未知取值绝不落入删除分支。手改状态文件或历史遗留的
		// 笔误动作（曾按「非 pause 即删除」处理）会因此变成删种事故。
		var err error
		switch rule.Action {
		case state.PolicyActionPause:
			err = s.manager.StopTorrents(ctx, ids)
		case state.PolicyActionDelete:
			s.archive(ctx, items, rule)
			err = s.manager.RemoveTorrents(ctx, ids, false)
		case state.PolicyActionDeleteData:
			s.archive(ctx, items, rule)
			err = s.manager.RemoveTorrents(ctx, ids, true)
		default:
			result.Failed += len(items)
			slog.Warn("做种策略：规则动作无法识别，本轮跳过", "rule", rule.Name, "action", rule.Action)
			continue
		}
		if err != nil {
			result.Failed += len(items)
			slog.Warn("做种策略：动作失败", "rule", rule.Name, "action", rule.Action, "err", err)
			continue
		}
		if rule.Action == state.PolicyActionPause {
			result.Paused += len(items)
		} else {
			result.Deleted += len(items)
		}
		if !s.record(items, false) {
			result.PersistFailed = true
		}
		if s.notifier != nil {
			level := notify.LevelInfo
			actionLabel := "暂停"
			if rule.Action == state.PolicyActionDelete {
				level = notify.LevelWarning
				actionLabel = "删除"
			} else if rule.Action == state.PolicyActionDeleteData {
				level = notify.LevelWarning
				actionLabel = "删除并清理文件"
			}
			s.notifier.Add(notify.Notification{
				Level:    level,
				Category: notify.CategoryPolicy,
				Event:    "policy.executed",
				Title:    "做种策略已执行",
				Message:  fmt.Sprintf("规则「%s」已%s %d 个种子", rule.Name, actionLabel, len(items)),
				Params: map[string]string{
					"rule":   rule.Name,
					"action": rule.Action,
					"count":  strconv.Itoa(len(items)),
				},
			})
		}
	}
	if result.Paused+result.Deleted > 0 {
		slog.Info("做种策略执行完成", "paused", result.Paused, "deleted", result.Deleted)
	}
}

// record 写入已处理标记与执行记录。返回 false 表示落盘失败：
// 标记丢失会让重启后的下一轮把已处置的种子当成未处理，重复执行动作
func (s *Service) record(items []planItem, dryRun bool) bool {
	if len(items) == 0 {
		return true
	}
	now := state.NowUnix()
	logs := make([]state.SeedPolicyLog, 0, len(items))
	for _, it := range items {
		logs = append(logs, state.SeedPolicyLog{
			Time:    now,
			Rule:    it.rule.Name,
			Torrent: it.torrent.Name,
			Site:    it.site,
			Action:  it.rule.Action,
			Reason:  it.reason,
			DryRun:  dryRun,
		})
		// 命令行部署看不到界面，删除/暂停必须能从 journal 里追溯原因
		slog.Info("做种策略", "rule", it.rule.Name, "action", it.rule.Action, "torrent", it.torrent.Name,
			"site", it.site, "reason", reasonText(it.reason), "dryRun", dryRun)
	}
	return s.store.PersistUpdate(func(st *state.State) {
		for _, it := range items {
			st.ProcessedPolicy[state.PolicyKey(it.rule.ID, it.torrent.HashString)] = strconv.FormatInt(now, 10)
		}
		st.SeedPolicyLogs = appendLogs(st.SeedPolicyLogs, logs, dryRun)
	}, "做种策略：已处理标记与执行记录未能写入状态文件，重启后可能重复执行动作")
}

// persistPreview 预览只刷新待办清单，不落已处理标记。
// 未开启自动执行时每分钟都会评估一轮，清单未变则不写盘。
// st 为调用方已取的状态快照，复用其 SeedPolicyLogs 避免再次深拷贝。
// 返回 false 表示待办清单未能落盘。
func (s *Service) persistPreview(plan []planItem, st *state.State) bool {
	now := state.NowUnix()
	logs := make([]state.SeedPolicyLog, 0, len(plan))
	for _, it := range plan {
		logs = append(logs, state.SeedPolicyLog{
			Time:    now,
			Rule:    it.rule.Name,
			Torrent: it.torrent.Name,
			Site:    it.site,
			Action:  it.rule.Action,
			Reason:  it.reason,
			DryRun:  true,
		})
	}
	if previewEqual(st.SeedPolicyLogs, logs) {
		return true
	}
	return s.store.PersistUpdate(func(st *state.State) {
		st.SeedPolicyLogs = appendLogs(st.SeedPolicyLogs, logs, true)
	}, "做种策略：待办清单未能写入状态文件")
}

// previewEqual 比对待办清单是否变化，忽略写入时间
func previewEqual(old, added []state.SeedPolicyLog) bool {
	var cur []state.SeedPolicyLog
	for _, l := range old {
		if l.DryRun {
			cur = append(cur, l)
		}
	}
	if len(cur) != len(added) {
		return false
	}
	for i := range cur {
		if !sameLog(cur[i], added[i]) {
			return false
		}
	}
	return true
}

// sameLog 比较两条记录（Reason 为切片，结构体不能再直接用 ==）
func sameLog(a, b state.SeedPolicyLog) bool {
	if a.Rule != b.Rule || a.Torrent != b.Torrent || a.Site != b.Site || a.Action != b.Action || a.DryRun != b.DryRun {
		return false
	}
	if len(a.Reason) != len(b.Reason) {
		return false
	}
	for i := range a.Reason {
		if a.Reason[i] != b.Reason[i] {
			return false
		}
	}
	return true
}

// appendLogs 新记录置于头部并截断；预览记录只保留最新一批，避免每分钟重复刷屏
func appendLogs(old, added []state.SeedPolicyLog, replacePreview bool) []state.SeedPolicyLog {
	kept := make([]state.SeedPolicyLog, 0, len(old))
	for _, l := range old {
		if !replacePreview || !l.DryRun {
			kept = append(kept, l)
		}
	}
	out := make([]state.SeedPolicyLog, 0, len(added)+len(kept))
	out = append(out, added...)
	out = append(out, kept...)
	if len(out) > logLimit {
		out = out[:logLimit]
	}
	return out
}

// siteKeys 返回种子用于规则匹配的 tracker 标识（中文站点名、主机名与 announce 地址）。
// 站点名与侧边栏站点分组、自动文件管理同一口径，规则里选中文站点名即可命中；
// 兼容旧配置：填主机名或简称（双向子串）依然生效
func siteKeys(t *rpc.Torrent, siteNames []string) []string {
	seen := make(map[string]struct{}, len(t.TrackerStats)*2+len(siteNames))
	out := make([]string, 0, len(t.TrackerStats)*2+len(siteNames))
	add := func(v string) {
		if v == "" {
			return
		}
		if _, ok := seen[v]; ok {
			return
		}
		seen[v] = struct{}{}
		out = append(out, v)
	}
	for _, ts := range t.TrackerStats {
		add(ts.Host)
		add(ts.Announce)
	}
	for _, name := range siteNames {
		add(name)
	}
	return out
}

// needsSites 规则或保护栏按站点收窄时，才值得多花一次 RPC 拉站点名映射
func needsSites(st *state.State, rules []*state.SeedPolicyRule) bool {
	if len(st.SeedPolicyGuard.ExcludeSites) > 0 {
		return true
	}
	for _, r := range rules {
		if len(r.Sites) > 0 {
			return true
		}
	}
	return false
}

// primarySite 取主 tracker 主机名，仅用于执行记录展示
func primarySite(t *rpc.Torrent) string {
	for _, ts := range t.TrackerStats {
		if !ts.IsBackup && ts.Host != "" {
			return ts.Host
		}
	}
	if len(t.TrackerStats) > 0 {
		return t.TrackerStats[0].Host
	}
	return ""
}

// trackerUnreachable 所有非备用 tracker 都没有成功 announce 过（判定口径与详情面板一致：
// 有过 announce 时间但未成功即视为失败），此时站点侧很可能没记录到上传贡献。
// 判定复用 models.TrackerUnreachable，与驱动层推导种子级错误的口径保持一致。
func trackerUnreachable(t *rpc.Torrent) bool {
	unreachable, _ := models.TrackerUnreachable(t.TrackerStats)
	return unreachable
}

// matchesAny 双向子串匹配：规则里写站点简称（如 m-team）也能命中完整 tracker 主机名
func matchesAny(needles, haystack []string) bool {
	for _, n := range needles {
		nn := strings.ToLower(strings.TrimSpace(n))
		if nn == "" {
			continue
		}
		for _, h := range haystack {
			hh := strings.ToLower(h)
			if nn == hh || strings.Contains(hh, nn) || strings.Contains(nn, hh) {
				return true
			}
		}
	}
	return false
}
