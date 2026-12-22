package pt

import (
	"encoding/json"
	"fmt"
	"log/slog"
	"os"
	"path/filepath"
	"sort"
	"sync"
	"sync/atomic"
	"time"
)

var snapshotIDSeq atomic.Int64

// 站点快照与考核目标的持久化。
//
// 为什么需要手工录入：站点侧的 uploaded/downloaded/魔力/等级/H&R 计数只存在于
// 站点账号页里，而本面板按设计**不登录站点**。所以这两块数据一律由用户抄一次，
// 面板负责存快照、算差值、标口径。参考 tracker-tracker 的做法：
// 「我们只记录站点返回的东西，不做跨站比较」——这里同样只记录，不推断。
//
// 保留策略：每站最多 maxSnapshotsPerSite 条、超过 maxSnapshotDays 天的丢弃，
// 否则长期使用后这个文件会无界增长。

const (
	maxSnapshotsPerSite = 400
	maxSnapshotDays     = 180
)

// 快照来源。空串按手工处理（历史数据没有该字段）。
const (
	SnapshotSourceManual = "manual"
	SnapshotSourceAuto   = "auto"
)

// SiteSnapshot 一次站点侧快照。
//
// Source 区分「用户手工登记」与「数据源自动采集」：两者共存，界面上分别标记。
// 口径不同（自动那条是 MoviePilot 抓站点得到的页面值），所以不能互相覆盖，
// 也不能在算差值时把来源藏起来——用户需要知道这个点是谁抄的。
type SiteSnapshot struct {
	ID   string `json:"id"`
	Site string `json:"site"`
	// SiteName 站点规范名（读接口时算出来，不落盘）：有站点规则就是规则名，否则是
	// 归一化后的主机名。`site` 保持用户手打的原样（那是他抄数时的凭据，不能被改写），
	// 但归属、分组、diff 对账一律走 SiteName——`m-team` 与 `tracker.m-team.cc`
	// 因此落进同一行。见 internal/pt/siteregistry.go。
	SiteName string `json:"siteName,omitempty"`
	// Domain 数据源给的站点域名（MP 的 SiteUserData.domain）。站点名可以是中文别名，
	// 域名才是和下载器 tracker 主机对得上的那一层——时魔实测要靠它找到所属站点。
	Domain string `json:"domain,omitempty"`
	At     int64  `json:"at"`
	Source string `json:"source,omitempty"` // ""/"manual" = 手工；"auto" = 数据源
	// SourceAt 数据源侧这份读数自己的采集时间（MoviePilot 的 `updated_at` 之类），0 = 对方没给。
	//
	// 与 At 的区别是本字段存在的理由：At 是「我们什么时候把这条记下来」，SourceAt 是
	// 「站点数据本身是什么时候抓的」。两者差很远 = 我们同步得很勤、但 MP 侧没在刷新——
	// 那种情况下每条快照的数值都一样，实测时魔永远是 0/「—」，而用户看到的只有
	// 「同步成功、写入 0 条」，无从判断该去查谁。
	SourceAt       int64   `json:"sourceAt,omitempty"`
	Uploaded       int64   `json:"uploaded,omitempty"`
	HasUploaded    bool    `json:"hasUploaded,omitempty"`
	Downloaded     int64   `json:"downloaded,omitempty"`
	Ratio          float64 `json:"ratio,omitempty"`
	Bonus          float64 `json:"bonus,omitempty"`     // 魔力/猫粮/UCoin
	SeedBonus      float64 `json:"seedBonus,omitempty"` // 做种积分
	LevelName      string  `json:"levelName,omitempty"`
	SeedingCount   int     `json:"seedingCount,omitempty"`
	SeedingSize    int64   `json:"seedingSize,omitempty"`
	HNRUnsatisfied int     `json:"hnrUnsatisfied,omitempty"`
	HNRPreWarning  int     `json:"hnrPreWarning,omitempty"`
	LastAccessAt   int64   `json:"lastAccessAt,omitempty"`
	Note           string  `json:"note,omitempty"`
}

// SnapshotDiff 本地口径与站点口径的比值。它不改任何数字，只用来告诉用户
// 「本地累计流量与站点统计差多少」——促销会放大、站点只计有效 peer。
//
// 时魔三件套（BonusPerHourMeasured / BonusPerHourFormula / BonusSumA）回答
// 「时魔如何精准获取」的三条独立通道，互相之间可以交叉验证：
//   - Measured：Δ魔力/Δ小时，纯实测、与公式无关（对魔改站也成立）；
//   - Formula：nexusphp 档本地复刻的 B（依赖公式参数与做种集合）；
//   - SumA：本地复刻的 ΣA，与页面 `(A = xx.x)` 比对——比 B 更灵敏（两条曲线都会把 A 的差压小）。
//
// 两者相差很远 → 说明站点改过公式或本地数据缺失，此时只能信 Measured / 手工抄录。
type SnapshotDiff struct {
	// Site 归一后的站点名（与概览站点分布同一把尺子）；Sites 是它名下出现过的原始写法，
	// 前端据此把「按手打站名列出的快照行」对到这一条 diff 上。
	Site             string   `json:"site"`
	Sites            []string `json:"sites,omitempty"`
	DaysSince        float64  `json:"daysSince"`
	LocalVsSiteRatio float64  `json:"localVsSiteRatio"`

	// BonusPerHourMeasured 快照差分实测时魔：最近两条带魔力读数的快照 (b₂−b₁)/Δh；0 = 算不出
	BonusPerHourMeasured float64 `json:"bonusPerHourMeasured,omitempty"`
	// BonusMeasuredHours 差分跨度（小时）；跨度 <1h 噪声太大、魔力下降=被花掉，都判不可比
	BonusMeasuredHours float64 `json:"bonusMeasuredHours,omitempty"`
	// BonusMeasuredOk 差分是否可信；false 时界面必须显示「不可比 + 原因」而不是 0
	BonusMeasuredOk bool `json:"bonusMeasuredOk,omitempty"`
	// BonusMeasuredBySource 差分分母用的是数据源采集时间（SourceAt）而不是登记时间（At）。
	// 同步比数据源刷新快时，用登记时间当分母会把同一次刷新的一整天收益摊到半小时上，
	// 实测值因此虚高数倍；界面靠这个标记说明「分母是哪条时间轴」。
	BonusMeasuredBySource bool `json:"bonusMeasuredBySource,omitempty"`
	// BonusPerHourFormula nexusphp 档本地复刻的 B（×捐赠倍数）；0 = 该站不可复刻
	BonusPerHourFormula float64 `json:"bonusPerHourFormula,omitempty"`
	// BonusSumA 本地复刻的 ΣA（做种中集合）；对账锚点
	BonusSumA float64 `json:"bonusSumA,omitempty"`
	// BonusASumObserved 用户从页面抄的 `(A = xx.x)`；0 = 未抄，无从对账
	BonusASumObserved float64 `json:"bonusASumObserved,omitempty"`
	// BonusAScale log 形态的校准系数（页面 A ÷ 本地 ΣA）；0 = 未校准。
	// 它不进 BonusSumA：对账要看「原始复刻值 vs 页面」，乘过系数就让这条对账恒等，
	// 等于把公式错误藏起来。
	BonusAScale float64 `json:"bonusAScale,omitempty"`
}

// SnapshotsResponse GET /pt/snapshots
type SnapshotsResponse struct {
	Items []SiteSnapshot `json:"items"`
	Diff  []SnapshotDiff `json:"diff"`
}

// Exam 站点考核目标（用户自定义；代码里不内置任何站点的考核阈值）
type Exam struct {
	Site             string  `json:"site"`
	Name             string  `json:"name"`
	Deadline         int64   `json:"deadline,omitempty"`
	MinRatio         float64 `json:"minRatio,omitempty"`
	MinUploadGB      float64 `json:"minUploadGb,omitempty"`
	MinSeedingSizeGB float64 `json:"minSeedingSizeGb,omitempty"`
	MinSeedDays      float64 `json:"minSeedDays,omitempty"`
}

// ExamProgress 考核进度。全部本地量都是**下界**：本地累计上传 ≠ 站点统计，
// 促销会放大、站点只计有效 peer，所以界面必须标「至少这么多」而不是「就是这么多」。
type ExamProgress struct {
	LocalUploadGB      float64  `json:"localUploadGb"`
	LocalSeedingSizeGB float64  `json:"localSeedingSizeGb"`
	LocalRatio         float64  `json:"localRatio"`
	DaysLeft           float64  `json:"daysLeft"`
	Met                []string `json:"met"`
	Missing            []string `json:"missing"`
}

// ExamItem 一条考核 + 进度
type ExamItem struct {
	Exam
	// SiteName 站点规范名（同 SiteSnapshot.SiteName）：考核里录的是手打站名，
	// 进度按 displaySite 的规则名统计，两者必须归一才能对上。
	SiteName   string       `json:"siteName,omitempty"`
	Progress   ExamProgress `json:"progress"`
	LowerBound bool         `json:"lowerBound"`
	Note       string       `json:"note"`
}

// ExamAlert 一条本地生成的提醒。Level: info | warning | critical。
type ExamAlert struct {
	Level  string `json:"level"`
	Site   string `json:"site"`
	Title  string `json:"title"`
	Detail string `json:"detail"`
}

// ExamResponse GET /pt/exams
type ExamResponse struct {
	Items  []ExamItem  `json:"items"`
	Alerts []ExamAlert `json:"alerts"`
}

type snapshotFile struct {
	Items []SiteSnapshot `json:"items"`
	Exams []Exam         `json:"exams"`
}

// snapStore 快照与考核的落盘。与采样/契约/档案各用一个文件，互不影响。
type snapStore struct {
	mu   sync.Mutex
	dir  string
	data snapshotFile
}

func newSnapStore(dir string) *snapStore {
	s := &snapStore{dir: dir, data: snapshotFile{Items: []SiteSnapshot{}, Exams: []Exam{}}}
	raw, err := os.ReadFile(filepath.Join(dir, "site-snapshots.json"))
	if err != nil {
		return s
	}
	var f snapshotFile
	if err := json.Unmarshal(raw, &f); err != nil {
		return s
	}
	if f.Items == nil {
		f.Items = []SiteSnapshot{}
	}
	if f.Exams == nil {
		f.Exams = []Exam{}
	}
	migrated := false
	for i := range f.Items {
		if f.Items[i].Uploaded > 0 {
			f.Items[i].HasUploaded = true
		}
		if f.Items[i].ID == "" {
			f.Items[i].ID = fmt.Sprintf("legacy-%d-%d", f.Items[i].At, i)
			migrated = true
		}
	}
	s.data = f
	if migrated {
		if err := s.save(); err != nil {
			slog.Warn("PT 快照 ID 迁移落盘失败", "err", err)
		}
	}
	return s
}

func (s *snapStore) save() error {
	raw, err := json.Marshal(s.data)
	if err != nil {
		return err
	}
	path := filepath.Join(s.dir, "site-snapshots.json")
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, raw, 0o600); err != nil {
		return err
	}
	if err := os.Rename(tmp, path); err != nil {
		_ = os.Remove(tmp)
		return err
	}
	return nil
}

func newSnapshotID(at int64) string {
	return fmt.Sprintf("snap-%d-%d", at, snapshotIDSeq.Add(1))
}

// trimLocked 执行保留策略；调用方必须持锁。
func (s *snapStore) trimLocked(now time.Time) {
	cutoff := now.AddDate(0, 0, -maxSnapshotDays).Unix()
	kept := make([]SiteSnapshot, 0, len(s.data.Items))
	for _, it := range s.data.Items {
		if it.At >= cutoff {
			kept = append(kept, it)
		}
	}
	// 每站最多保留 N 条：按站点分组后再截断，避免一个站点把别的站点挤掉
	bySite := map[string][]SiteSnapshot{}
	for _, it := range kept {
		bySite[it.Site] = append(bySite[it.Site], it)
	}
	out := make([]SiteSnapshot, 0, len(kept))
	for _, list := range bySite {
		sort.SliceStable(list, func(i, j int) bool { return list[i].At < list[j].At })
		if len(list) > maxSnapshotsPerSite {
			list = list[len(list)-maxSnapshotsPerSite:]
		}
		out = append(out, list...)
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].At != out[j].At {
			return out[i].At > out[j].At
		}
		return out[i].ID > out[j].ID
	})
	s.data.Items = out
}

// add 登记一条快照，并按保留策略裁剪。写盘失败必须向上返回，不能用
// “内存里已经有了”冒充保存成功。
func (s *snapStore) add(snap SiteSnapshot) (SiteSnapshot, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if snap.At <= 0 {
		snap.At = time.Now().Unix()
	}
	if snap.Uploaded > 0 {
		snap.HasUploaded = true
	}
	if snap.ID == "" {
		snap.ID = newSnapshotID(snap.At)
	}
	s.data.Items = append(s.data.Items, snap)
	before := s.data.Items[:len(s.data.Items)-1]
	s.trimLocked(time.Now())
	if err := s.save(); err != nil {
		// 写盘失败时把内存也退回原状，避免界面/后续请求看到一条并未落盘的快照。
		s.data.Items = append([]SiteSnapshot(nil), before...)
		return snap, err
	}
	return snap, nil
}

// update 以 ID 定位并合并更新一条快照，保留原 ID。
//
// 指针为 nil 的字段沿用旧值；Source/SourceAt/Domain 是数据源采集元数据，
// 手工编辑不覆盖，合并时原样保留。合并结果先过校验，再落盘；写盘失败回滚内存。
func (s *snapStore) update(id string, upd SnapshotUpdate) (SiteSnapshot, bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for i := range s.data.Items {
		if s.data.Items[i].ID != id {
			continue
		}
		old := s.data.Items[i]
		merged := old

		if upd.Site != nil {
			merged.Site = *upd.Site
		}
		if upd.At != nil {
			merged.At = *upd.At
		}
		if upd.Uploaded != nil {
			merged.Uploaded = *upd.Uploaded
		}
		if upd.HasUploaded != nil {
			merged.HasUploaded = *upd.HasUploaded
		}
		if upd.Downloaded != nil {
			merged.Downloaded = *upd.Downloaded
		}
		if upd.Ratio != nil {
			merged.Ratio = *upd.Ratio
		}
		if upd.Bonus != nil {
			merged.Bonus = *upd.Bonus
		}
		if upd.SeedBonus != nil {
			merged.SeedBonus = *upd.SeedBonus
		}
		if upd.LevelName != nil {
			merged.LevelName = *upd.LevelName
		}
		if upd.SeedingCount != nil {
			merged.SeedingCount = *upd.SeedingCount
		}
		if upd.SeedingSize != nil {
			merged.SeedingSize = *upd.SeedingSize
		}
		if upd.HNRUnsatisfied != nil {
			merged.HNRUnsatisfied = *upd.HNRUnsatisfied
		}
		if upd.HNRPreWarning != nil {
			merged.HNRPreWarning = *upd.HNRPreWarning
		}
		if upd.LastAccessAt != nil {
			merged.LastAccessAt = *upd.LastAccessAt
		}
		if upd.Note != nil {
			merged.Note = *upd.Note
		}

		if merged.Uploaded > 0 {
			merged.HasUploaded = true
		}
		if err := validateSnapshot(merged, time.Now()); err != nil {
			return old, true, err
		}
		merged.ID = id
		oldItems := append([]SiteSnapshot(nil), s.data.Items...)
		s.data.Items[i] = merged
		s.trimLocked(time.Now())
		if err := s.save(); err != nil {
			s.data.Items = oldItems
			return old, true, err
		}
		return merged, true, nil
	}
	return SiteSnapshot{}, false, nil
}

// deleteOne 删除指定 ID。
func (s *snapStore) deleteOne(id string) (bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for i := range s.data.Items {
		if s.data.Items[i].ID != id {
			continue
		}
		oldItems := append([]SiteSnapshot(nil), s.data.Items...)
		s.data.Items = append(s.data.Items[:i], s.data.Items[i+1:]...)
		if err := s.save(); err != nil {
			s.data.Items = oldItems
			return true, err
		}
		return true, nil
	}
	return false, nil
}

// addMany 批量导入，整批一次落盘；任一条已被上层校验通过。
func (s *snapStore) addMany(items []SiteSnapshot) (int, error) {
	now := time.Now()
	s.mu.Lock()
	defer s.mu.Unlock()
	oldItems := append([]SiteSnapshot(nil), s.data.Items...)
	for i := range items {
		if items[i].At <= 0 {
			items[i].At = now.Unix()
		}
		if items[i].Uploaded > 0 {
			items[i].HasUploaded = true
		}
		if items[i].ID == "" {
			items[i].ID = newSnapshotID(items[i].At)
		}
		s.data.Items = append(s.data.Items, items[i])
	}
	s.trimLocked(now)
	if err := s.save(); err != nil {
		s.data.Items = oldItems
		return 0, err
	}
	return len(items), nil
}

func (s *snapStore) all() []SiteSnapshot {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := make([]SiteSnapshot, len(s.data.Items))
	copy(out, s.data.Items)
	return out
}

// latest 每站最新一条
func (s *snapStore) latest() map[string]SiteSnapshot {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := map[string]SiteSnapshot{}
	for _, it := range s.data.Items {
		if cur, ok := out[it.Site]; !ok || it.At > cur.At {
			out[it.Site] = it
		}
	}
	return out
}

func (s *snapStore) deleteSite(site string) (bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	kept := make([]SiteSnapshot, 0, len(s.data.Items))
	hit := false
	for _, it := range s.data.Items {
		if it.Site == site {
			hit = true
			continue
		}
		kept = append(kept, it)
	}
	if !hit {
		return false, nil
	}
	oldItems := append([]SiteSnapshot(nil), s.data.Items...)
	s.data.Items = kept
	if err := s.save(); err != nil {
		s.data.Items = oldItems
		return true, err
	}
	return true, nil
}

// deleteWhere 删除满足条件的所有快照，返回删除条数。
//
// 为什么需要它：清空「整站」历史时，同一个站可能既有 `m-team` 的手打快照、
// 又有数据源写进来的 `tracker.m-team.cc`。只删字面相等的那一种，界面上
// 「清空」之后还会剩下半屏，看着像没删干净。
func (s *snapStore) deleteWhere(match func(SiteSnapshot) bool) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	kept := make([]SiteSnapshot, 0, len(s.data.Items))
	removed := 0
	for _, it := range s.data.Items {
		if match(it) {
			removed++
			continue
		}
		kept = append(kept, it)
	}
	if removed == 0 {
		return 0, nil
	}
	oldItems := append([]SiteSnapshot(nil), s.data.Items...)
	s.data.Items = kept
	if err := s.save(); err != nil {
		s.data.Items = oldItems
		return 0, err
	}
	return removed, nil
}

func (s *snapStore) exams() []Exam {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := make([]Exam, len(s.data.Exams))
	copy(out, s.data.Exams)
	return out
}

func (s *snapStore) putExam(e Exam) (Exam, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for i := range s.data.Exams {
		if s.data.Exams[i].Site == e.Site {
			old := s.data.Exams[i]
			s.data.Exams[i] = e
			if err := s.save(); err != nil {
				s.data.Exams[i] = old
				return e, err
			}
			return e, nil
		}
	}
	s.data.Exams = append(s.data.Exams, e)
	if err := s.save(); err != nil {
		s.data.Exams = s.data.Exams[:len(s.data.Exams)-1]
		return e, err
	}
	return e, nil
}

func (s *snapStore) deleteExam(site string) (bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	kept := make([]Exam, 0, len(s.data.Exams))
	hit := false
	for _, e := range s.data.Exams {
		if e.Site == site {
			hit = true
			continue
		}
		kept = append(kept, e)
	}
	if !hit {
		return false, nil
	}
	oldExams := append([]Exam(nil), s.data.Exams...)
	s.data.Exams = kept
	if err := s.save(); err != nil {
		s.data.Exams = oldExams
		return true, err
	}
	return true, nil
}
