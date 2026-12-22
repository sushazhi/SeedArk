package pt

import (
	"context"
	"errors"
	"math"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/sushazhi/seedark/backend/internal/state"
)

// 本文件是 v3 的「手工录入站点侧数据」那部分：站点快照、考核目标。
//
// 为什么全部靠用户抄：这些数字只存在于站点账号页里，而本面板按设计不登录站点。
// 参考 PTMyBonusCalc 的先例——它同样要求用户「首次使用时打开站点魔力页取一次参数」。
// 我们把这些录入物只当「外部事实的快照」，不据此推断站点行为，也不跨站比较。

// 站点快照的保留与裁剪交给 snapStore（每站 400 条 / 180 天）。

// AddSnapshot 登记一条站点快照
func (s *Service) AddSnapshot(snap SiteSnapshot) (SiteSnapshot, error) {
	snap.ID = ""
	snap.Site = strings.TrimSpace(snap.Site)
	if snap.Uploaded > 0 {
		snap.HasUploaded = true
	}
	if err := validateSnapshot(snap, time.Now()); err != nil {
		return SiteSnapshot{}, err
	}
	saved, err := s.snaps.add(snap)
	if err != nil {
		return SiteSnapshot{}, errSnapshotSave(err)
	}
	return saved, nil
}

// SnapshotUpdate 编辑快照的入参。指针为 nil 表示请求未提供该字段，沿用旧值；
// 非 nil 才覆盖（包括显式置 0 / 空串）。Source/SourceAt/Domain 是数据源自动采集的
// 元数据，手工编辑不允许改动，合并时一律保留旧值，因此这里不提供对应字段。
type SnapshotUpdate struct {
	Site           *string  `json:"site"`
	At             *int64   `json:"at"`
	Uploaded       *int64   `json:"uploaded"`
	HasUploaded    *bool    `json:"hasUploaded"`
	Downloaded     *int64   `json:"downloaded"`
	Ratio          *float64 `json:"ratio"`
	Bonus          *float64 `json:"bonus"`
	SeedBonus      *float64 `json:"seedBonus"`
	LevelName      *string  `json:"levelName"`
	SeedingCount   *int     `json:"seedingCount"`
	SeedingSize    *int64   `json:"seedingSize"`
	HNRUnsatisfied *int     `json:"hnrUnsatisfied"`
	HNRPreWarning  *int     `json:"hnrPreWarning"`
	LastAccessAt   *int64   `json:"lastAccessAt"`
	Note           *string  `json:"note"`
}

// UpdateSnapshot 编辑指定快照。ID 是稳定身份，不随内容编辑变化。
func (s *Service) UpdateSnapshot(id string, upd SnapshotUpdate) (SiteSnapshot, error) {
	id = strings.TrimSpace(id)
	if id == "" {
		return SiteSnapshot{}, errBadSnapshot("快照 id 必填")
	}
	if upd.Site != nil {
		site := strings.TrimSpace(*upd.Site)
		if site == "" {
			return SiteSnapshot{}, errBadSnapshot("site 必填")
		}
		upd.Site = &site
	}
	saved, ok, err := s.snaps.update(id, upd)
	if err != nil {
		// 参数校验错误原样上抛（接口层转 400）；其余才按写盘失败处理（500）。
		if _, bad := err.(errBadSnapshot); bad {
			return SiteSnapshot{}, err
		}
		return SiteSnapshot{}, errSnapshotSave(err)
	}
	if !ok {
		return SiteSnapshot{}, &notFoundError{msg: "快照不存在"}
	}
	return saved, nil
}

// DeleteSnapshot 删除单条快照。
func (s *Service) DeleteSnapshot(id string) (bool, error) {
	ok, err := s.snaps.deleteOne(strings.TrimSpace(id))
	if err != nil {
		return ok, errSnapshotSave(err)
	}
	return ok, nil
}

// ImportSnapshots 批量导入快照；导入项统一生成新 ID，可保留原站点/时间。
func (s *Service) ImportSnapshots(items []SiteSnapshot) (int, error) {
	if len(items) == 0 {
		return 0, errBadSnapshot("导入文件没有快照")
	}
	if len(items) > maxSnapshotsPerSite*20 {
		return 0, errBadSnapshot("单次最多导入 8000 条快照")
	}
	now := time.Now()
	for i := range items {
		items[i].ID = ""
		items[i].Site = strings.TrimSpace(items[i].Site)
		if items[i].Uploaded > 0 {
			items[i].HasUploaded = true
		}
		if err := validateSnapshot(items[i], now); err != nil {
			return 0, errBadSnapshot("第 " + strconv.Itoa(i+1) + " 条：" + err.Error())
		}
	}
	n, err := s.snaps.addMany(items)
	if err != nil {
		return 0, errSnapshotSave(err)
	}
	return n, nil
}

func validateSnapshot(snap SiteSnapshot, now time.Time) error {
	snap.Site = strings.TrimSpace(snap.Site)
	if snap.Site == "" {
		return errBadSnapshot("site 必填")
	}
	if len(snap.Site) > 80 {
		return errBadSnapshot("site 过长")
	}
	if snap.At <= 0 {
		snap.At = now.Unix()
	}
	if snap.At > now.Unix()+300 {
		return errBadSnapshot("快照时间不能晚于当前时间")
	}
	if snap.At < now.AddDate(0, 0, -maxSnapshotDays).Unix() {
		return errBadSnapshot("快照时间超出 180 天保留窗口")
	}
	if snap.Uploaded < 0 || snap.Downloaded < 0 || snap.SeedingCount < 0 ||
		snap.SeedingSize < 0 || snap.HNRUnsatisfied < 0 || snap.HNRPreWarning < 0 {
		return errBadSnapshot("流量、做种数量与 H&R 计数不能为负数")
	}
	if math.IsNaN(snap.Ratio) || math.IsInf(snap.Ratio, 0) || snap.Ratio < 0 ||
		math.IsNaN(snap.Bonus) || math.IsInf(snap.Bonus, 0) || snap.Bonus < 0 ||
		math.IsNaN(snap.SeedBonus) || math.IsInf(snap.SeedBonus, 0) || snap.SeedBonus < 0 {
		return errBadSnapshot("分享率、魔力值必须是非负有限数")
	}
	// 来源只允许两种：手工登记与数据源自动采集。空串按手工处理（历史数据）。
	switch strings.TrimSpace(snap.Source) {
	case "", SnapshotSourceManual, SnapshotSourceAuto:
	default:
		return errBadSnapshot("快照来源只能是 manual 或 auto")
	}
	return nil
}

func errSnapshotSave(err error) error {
	return &snapshotSaveError{err: err}
}

type snapshotSaveError struct{ err error }

func (e *snapshotSaveError) Error() string { return "保存快照失败: " + e.err.Error() }
func (e *snapshotSaveError) Unwrap() error { return e.err }

// IsSnapshotSaveError 区分“请求不合法”（400）与“写盘失败”（500）。
func IsSnapshotSaveError(err error) bool {
	_, ok := err.(*snapshotSaveError)
	return ok
}

// Snapshots 快照列表 + 「本地 vs 站点」偏差
func (s *Service) Snapshots(ctx context.Context) *SnapshotsResponse {
	out := &SnapshotsResponse{Items: s.snaps.all(), Diff: []SnapshotDiff{}}
	rawLatest := s.snaps.latest()
	if len(rawLatest) == 0 {
		return out
	}
	torrents, profiles, now, err := s.snapshot(ctx)
	if err != nil {
		return out
	}
	// 站点名先归一到规范名：站点数据里的站名是用户手打的（`m-team`），概览按规则名
	// 或 announce 主机名分组（`M-Team` / `tracker.m-team.cc`）。不归一，同一台站在两个
	// 页面就是两行，diff 也永远勾不上站点侧数字——界面上表现为「录了快照，本地 vs 站点
	// 那几列全是 —」。归一后 `m-team`、`tracker.m-team.cc` 落进同一行。
	canon := func(raw string) string { return state.ResolveSiteName(profiles, raw) }
	for i := range out.Items {
		out.Items[i].SiteName = canon(out.Items[i].Site)
	}
	// 同一规范名下的多种写法各留一份（前端据此把每行快照对到同一条 diff 上），
	// 最新一条按时间挑，不是按 map 遍历顺序挑。
	latest := map[string]SiteSnapshot{}
	sitesOf := map[string][]string{}
	for _, it := range rawLatest {
		key := canon(it.Site)
		if key == "" {
			continue
		}
		if cur, ok := latest[key]; !ok || it.At > cur.At {
			latest[key] = it
		}
		if !slices.Contains(sitesOf[key], it.Site) {
			sitesOf[key] = append(sitesOf[key], it.Site)
		}
	}
	// 本地累计按站点聚合，与站点侧 uploaded 对比。
	// 站点名走 displaySite 同一口径，再归一到规范名，否则勾不上站点快照里的 site 键。
	cc := s.calc(ctx, now, torrents)
	localUp := map[string]int64{}
	for _, t := range torrents {
		if t == nil {
			continue
		}
		name, _, _ := displaySite(t, cc, profiles)
		localUp[canon(name)] += t.UploadedEver
	}
	// 时魔「精准获取」的两个本地通道：nexusphp 档复刻 B/ΣA（对账），快照差分出实测值。
	// 与手工抄录（manual 档）互相独立——抄录值、复刻值、实测值三者能互为校验。
	bonusBySite := bonusCtxBySite(torrents, profiles, cc, now)
	// 差分与概览的站点分布表共用同一份实现，避免两处对「可比/不可比」判断不一致。
	measured := s.measuredBonusBySite(profiles)
	for site, snap := range latest {
		d := SnapshotDiff{Site: site, Sites: sitesOf[site], DaysSince: float64(now.Unix()-snap.At) / 86400}
		if snap.Uploaded > 0 {
			if lv := localUp[site]; lv > 0 {
				d.LocalVsSiteRatio = float64(lv) / float64(snap.Uploaded)
			}
		}
		// —— 公式复刻（nexusphp 档）——
		if bc, ok := bonusBySite[site]; ok && bc.hasParams && bc.count > 0 {
			if p := s.profileFor(site, profiles); state.BonusEngineOf(p) == state.BonusEngineNexusPHP {
				d.BonusSumA = bc.sumA
				d.BonusAScale = bc.scale
				d.BonusPerHourFormula = bonusTotalFrom(p, bc.sumAForB(), bc.perCount)
				d.BonusASumObserved = p.BonusASumObserved
			}
		}
		// —— 快照差分（与公式无关的实测通道）——
		// 只取带魔力读数（Bonus>0）的快照：没抄魔力的登记不参与，避免把 0 当成读数。
		// 跨度不足 1 小时 / 魔力下降都判不可比，原因码交给同一个差分实现。
		if m, ok := measured[site]; ok {
			d.BonusMeasuredHours = m.Hours
			d.BonusMeasuredBySource = m.BySource
			if m.Reason == "" {
				d.BonusPerHourMeasured = m.PerHour
				d.BonusMeasuredOk = true
			}
		}
		out.Diff = append(out.Diff, d)
	}
	sortDiffs(out.Diff)
	return out
}

// DeleteSnapshots 清空某站历史。
//
// 按**规范站名**清空：同一个站的手打写法（`m-team`）与主机名（`tracker.m-team.cc`）
// 会一起删掉，否则「清空整站」之后列表里还剩半屏旧写法。
func (s *Service) DeleteSnapshots(site string) (bool, error) {
	// 没有 store 的 Service 只出现在单测里（只带一个 snapStore）；此时按字面名清空即可，
	// 没有站点规则也就没有「同一个站的多种写法」。
	var profiles []state.SiteProfile
	if s.store != nil {
		profiles = s.store.Get().SiteProfiles
	}
	target := state.ResolveSiteName(profiles, site)
	if strings.TrimSpace(target) == "" {
		return false, nil
	}
	n, err := s.snaps.deleteWhere(func(it SiteSnapshot) bool {
		return state.ResolveSiteName(profiles, it.Site) == target
	})
	if err != nil {
		return n > 0, errSnapshotSave(err)
	}
	return n > 0, nil
}

// Exams 考核列表与进度。
// 进度里所有本地量都是**下界**：本地累计上传 ≠ 站点统计（促销会放大、站点只计有效 peer），
// 所以只能说「至少达到」，不能说「就是这么多」。界面必须带这条口径。
func (s *Service) Exams(ctx context.Context) *ExamResponse {
	out := &ExamResponse{Items: []ExamItem{}, Alerts: []ExamAlert{}}
	exams := s.snaps.exams()
	torrents, profiles, now, err := s.snapshot(ctx)
	if err != nil {
		return out
	}
	cc := s.calc(ctx, now, torrents)
	// 与快照列表同一套站点归一口径：考核里的站名是手打的，本地量按 displaySite 归到
	// 规则名，不归一的话「录了考核、进度却一直是 0」——用户看到的就是这个。
	canon := func(raw string) string { return state.ResolveSiteName(profiles, raw) }
	uploadGB := map[string]float64{}
	seedSizeGB := map[string]float64{}
	downloadGB := map[string]float64{}
	hrRisk := map[string]int{}
	for _, t := range torrents {
		if t == nil {
			continue
		}
		site, p, hasProfile := displaySite(t, cc, profiles)
		site = canon(site)
		uploadGB[site] += float64(t.UploadedEver) / float64(1<<30)
		downloadGB[site] += float64(t.DownloadedEver) / float64(1<<30)
		if t.PercentDone >= 1 && t.SecondsSeeding > 0 {
			seedSizeGB[site] += float64(t.TotalSize) / float64(1<<30)
		}
		if hrRiskOf(t, p, hasProfile) {
			hrRisk[site]++
		}
	}
	for _, e := range exams {
		key := canon(e.Site)
		p := ExamProgress{Met: []string{}, Missing: []string{}}
		p.LocalUploadGB = uploadGB[key]
		p.LocalSeedingSizeGB = seedSizeGB[key]
		if downloadGB[key] > 0 {
			p.LocalRatio = uploadGB[key] / downloadGB[key]
		}
		if e.Deadline > 0 {
			p.DaysLeft = float64(e.Deadline-now.Unix()) / 86400
		}
		if e.MinRatio > 0 {
			if p.LocalRatio >= e.MinRatio {
				p.Met = append(p.Met, "分享率")
			} else {
				p.Missing = append(p.Missing, "分享率")
			}
		}
		if e.MinUploadGB > 0 {
			if p.LocalUploadGB >= e.MinUploadGB {
				p.Met = append(p.Met, "上传量")
			} else {
				p.Missing = append(p.Missing, "上传量")
			}
		}
		if e.MinSeedingSizeGB > 0 {
			if p.LocalSeedingSizeGB >= e.MinSeedingSizeGB {
				p.Met = append(p.Met, "做种体积")
			} else {
				p.Missing = append(p.Missing, "做种体积")
			}
		}
		out.Items = append(out.Items, ExamItem{
			Exam:       e,
			SiteName:   key,
			Progress:   p,
			LowerBound: true,
			Note:       "本地累计为站点统计的下界（促销会放大、站点只计有效 peer）",
		})
	}
	out.Alerts = buildExamAlerts(out.Items, canonicalLatest(s.snaps.latest(), canon), hrRisk)
	return out
}

// canonicalLatest 把「每站最新快照」按规范站名重新归并：同一个站的手打名与主机名
// 在提醒里必须是一行（否则两条 H&R 提醒会指着同一个站说两遍）。
// 同一规范名下取最新的一条。
func canonicalLatest(raw map[string]SiteSnapshot, canon func(string) string) map[string]SiteSnapshot {
	out := make(map[string]SiteSnapshot, len(raw))
	for _, snap := range raw {
		key := canon(snap.Site)
		if key == "" {
			continue
		}
		if cur, ok := out[key]; !ok || snap.At > cur.At {
			out[key] = snap
		}
	}
	return out
}

// buildExamAlerts 生成考核与 H&R 提醒。抽成纯函数，便于在没有下载器的情况下断言
// 「即使一个考核目标都没录，站点快照里的 H&R 风险也要提醒」。
func buildExamAlerts(items []ExamItem, latest map[string]SiteSnapshot, hrRisk map[string]int) []ExamAlert {
	alerts := []ExamAlert{}
	// 考核临近/逾期且未达标：提前 7 天升为 critical，其余未达标先给 warning。
	for _, item := range items {
		p := item.Progress
		if len(p.Missing) == 0 || item.Deadline <= 0 {
			continue
		}
		level := "warning"
		detail := "距离考核截止约 " + strconv.Itoa(int(math.Max(0, math.Ceil(p.DaysLeft)))) + " 天，仍有未达标项：" + strings.Join(p.Missing, "、")
		if p.DaysLeft <= 0 {
			level = "critical"
			detail = "考核已截止，仍有未达标项：" + strings.Join(p.Missing, "、")
		} else if p.DaysLeft <= 7 {
			level = "critical"
		}
		alerts = append(alerts, ExamAlert{Level: level, Site: item.Site, Title: "考核进度提醒", Detail: detail})
	}
	// H&R 提醒不依赖「是否录入了考核」：只要站点快照或本地做种时长显示风险，就主动提示。
	// 站点快照的 H&R 计数是用户手抄的事实；本地 hrRisk 只是下界，因此后者用 warning。
	for site, snap := range latest {
		if snap.HNRUnsatisfied > 0 {
			alerts = append(alerts, ExamAlert{
				Level: "critical", Site: site, Title: "站点 H&R 未满足",
				Detail: "最近快照记录 H&R 未满足 " + strconv.Itoa(snap.HNRUnsatisfied) + " 条，请到站点确认并及时补种。",
			})
		} else if snap.HNRPreWarning > 0 {
			alerts = append(alerts, ExamAlert{
				Level: "warning", Site: site, Title: "站点 H&R 预警告",
				Detail: "最近快照记录 H&R 预警 " + strconv.Itoa(snap.HNRPreWarning) + " 条，建议检查即将到期的种子。",
			})
		}
	}
	for site, n := range hrRisk {
		alerts = append(alerts, ExamAlert{
			Level: "warning", Site: site, Title: "本地 H&R 风险",
			Detail: "按本地做种时长估算，有 " + strconv.Itoa(n) + " 颗种子尚未满足 H&R，到期前请保持做种。",
		})
	}
	return alerts
}

// SaveExam 保存考核目标（站点为键，覆盖式）
func (s *Service) SaveExam(e Exam) (Exam, error) {
	e.Site = strings.TrimSpace(e.Site)
	if e.Site == "" {
		return Exam{}, errBadSnapshot("site 必填")
	}
	if len(e.Site) > 80 || len(e.Name) > 120 {
		return Exam{}, errBadSnapshot("站点名或考核名称过长")
	}
	if e.MinRatio < 0 || e.MinUploadGB < 0 || e.MinSeedingSizeGB < 0 || e.MinSeedDays < 0 {
		return Exam{}, errBadSnapshot("考核阈值不能为负数")
	}
	saved, err := s.snaps.putExam(e)
	if err != nil {
		return Exam{}, errSnapshotSave(err)
	}
	return saved, nil
}

// DeleteExam 删除考核目标
func (s *Service) DeleteExam(site string) (bool, error) {
	ok, err := s.snaps.deleteExam(site)
	if err != nil {
		return ok, errSnapshotSave(err)
	}
	return ok, nil
}

// errBadSnapshot 参数错误（用 error 而不是 panic：接口层要转 400）
type errBadSnapshot string

func (e errBadSnapshot) Error() string { return string(e) }

// notFoundError 资源不存在：接口层转 404，与参数错误（400）、写盘失败（500）、
// 下载器/上游失败（502）区分。
type notFoundError struct{ msg string }

func (e *notFoundError) Error() string { return e.msg }

// IsNotFound 判断是否为「资源不存在」错误（快照、档案等共用）。
func IsNotFound(err error) bool {
	var nf *notFoundError
	return errors.As(err, &nf)
}

// sortDiffs 偏差按「站点名」排，保证同一份数据每次输出顺序一致（前端 key 稳定）
func sortDiffs(list []SnapshotDiff) {
	for i := 1; i < len(list); i++ {
		for j := i; j > 0 && list[j].Site < list[j-1].Site; j-- {
			list[j], list[j-1] = list[j-1], list[j]
		}
	}
}
