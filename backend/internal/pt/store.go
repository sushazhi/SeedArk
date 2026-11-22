package pt

import (
	"encoding/json"
	"fmt"
	"log/slog"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"
)

// 采样保留天数：略大于「近 30 天」窗口，留出跨月比对余量
const sampleKeepDays = 45

// incMaxGapSeconds 逐次累加能容忍的最大采样间隔。超过它（服务停过、下载器重启过）
// 就不再补这一段：中间的增量无从判断真伪，记进去只会造出一根假尖峰。
const incMaxGapSeconds = int64(2 * 3600)

// sampleDay 某一天里各 hash 的 uploadedEver / downloadedEver 高水位。
// 只记高水位而不是逐次采样，文件不会随轮询频率膨胀。
type sampleDay struct {
	Up map[string]int64 `json:"up"`
	// Down 下载高水位。只有 v0.1.5 起才采，老文件没有这个字段（解析后为 nil）——
	// 读的时候按「没有下载读数」处理，绝不能当成「下载了 0 字节」。
	Down map[string]int64 `json:"down,omitempty"`
	// Inc 当天**逐次采样累加**出来的实测增量（不是读数）。
	//
	// 为什么光有高水位不够：高水位要靠「同一天和前一天都有读数」才差得出增量，
	// 而刷流的种子常常当天加、当天删——等第二天再比对，它已经不在列表里了，
	// 这一整天白刷的上传就这么丢了。逐次累加在采样时就把增量记下来，
	// 种子什么时候消失都不影响已经入账的部分。
	Inc map[string]SampleDelta `json:"inc,omitempty"`
}

// counter 一次采样读到的累计计数器（用于算「距上次采样涨了多少」）
type counter struct {
	Up   int64 `json:"up"`
	Down int64 `json:"down"`
	At   int64 `json:"at"`
}

type sampleFile struct {
	Days map[string]*sampleDay `json:"days"`
	// Hosts hash → 采样时定下的站点名（规则名或 tracker 主机名）。
	//
	// 刷流场景种子删得比谁都快，而删掉之后下载器里就再也查不到它属于哪个站了：
	// 若等到出报表时再按「现存种子」归属，窗口内已经删掉的种子会整段丢掉。
	// 所以归属必须在「还看得见它」的时候落盘，且随采样窗口一起裁剪。
	Hosts map[string]string `json:"hosts,omitempty"`
	// Last hash → 上一次采到的累计读数。没有它就只能在「跨天」时差出增量，
	// 而当天加当天删的种子（刷流常态）永远等不到那一天。
	Last   map[string]counter `json:"last,omitempty"`
	LastAt int64              `json:"lastAt"`
}

// contractFile 保种契约（①）：hash -> 承诺。独立文件，与采样/档案互不影响。
type contractFile struct {
	Items     map[string]Contract `json:"items"`
	UpdatedAt int64               `json:"updatedAt"`
}

// vaultRecord 档案的内部完整记录（含磁力与留档路径，不直接对外序列化）
type vaultRecord struct {
	VaultEntry
	Magnet      string      `json:"magnet"`
	TorrentPath string      `json:"torrentPath"`
	Files       []VaultFile `json:"files"`
}

type vaultFile struct {
	Records   []vaultRecord `json:"records"`
	UpdatedAt int64         `json:"updatedAt"`
}

// store PT 中心的本地持久化：采样与档案索引两个 JSON 文件 + vault/ 下的 .torrent。
// 全部字段原子写、权限 0600（磁力里可能带 passkey）。
type store struct {
	mu     sync.Mutex
	dir    string
	sample *sampleFile
	vault  *vaultFile
	// contracts 保种契约（①）
	contracts *contractFile

	lastSampleSave int64
}

func newStore(dataDir string) (*store, error) {
	dir := filepath.Join(dataDir, "pt")
	if err := os.MkdirAll(filepath.Join(dir, "vault"), 0o700); err != nil {
		return nil, fmt.Errorf("创建 PT 数据目录失败: %w", err)
	}
	s := &store{
		dir:       dir,
		sample:    &sampleFile{Days: map[string]*sampleDay{}, Hosts: map[string]string{}, Last: map[string]counter{}},
		vault:     &vaultFile{Records: []vaultRecord{}},
		contracts: &contractFile{Items: map[string]Contract{}},
	}
	s.loadSample()
	s.loadVault()
	s.loadContracts()
	return s, nil
}

func (s *store) loadContracts() {
	data, err := os.ReadFile(filepath.Join(s.dir, "contracts.json"))
	if err != nil {
		return
	}
	var f contractFile
	if err := json.Unmarshal(data, &f); err != nil {
		slog.Warn("PT 保种契约文件解析失败，已从空契约继续", "err", err)
		return
	}
	if f.Items == nil {
		f.Items = map[string]Contract{}
	}
	s.contracts = &f
}

func (s *store) loadSample() {
	data, err := os.ReadFile(filepath.Join(s.dir, "samples.json"))
	if err != nil {
		return
	}
	var f sampleFile
	if err := json.Unmarshal(data, &f); err != nil {
		slog.Warn("PT 采样文件解析失败，已从空样本继续", "err", err)
		return
	}
	if f.Days == nil {
		f.Days = map[string]*sampleDay{}
	}
	if f.Hosts == nil {
		f.Hosts = map[string]string{}
	}
	if f.Last == nil {
		f.Last = map[string]counter{}
	}
	s.sample = &f
}

func (s *store) loadVault() {
	data, err := os.ReadFile(filepath.Join(s.dir, "vault.json"))
	if err != nil {
		return
	}
	var f vaultFile
	if err := json.Unmarshal(data, &f); err != nil {
		slog.Warn("PT 档案索引解析失败，已从空档案继续", "err", err)
		return
	}
	if f.Records == nil {
		f.Records = []vaultRecord{}
	}
	s.vault = &f
}

// writeJSON 原子写：临时文件 + rename，权限 0600
func (s *store) writeJSON(name string, v any) error {
	data, err := json.Marshal(v)
	if err != nil {
		return err
	}
	path := filepath.Join(s.dir, name)
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, data, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, path)
}

func dayKey(t time.Time) string { return t.Format("2006-01-02") }

// recordSample 把当前快照写入今天的采样（高水位），并按保留窗口清理。
// ups/downs 都是 hash → 累计计数器读数；downs 可以为 nil（老调用方/只关心上传）。
// 返回本轮上传高水位实际推进的种子数（口径不变，仍是「上传有变化」的计数）。
func (s *store) recordSample(now time.Time, ups, downs map[string]int64) int {
	s.mu.Lock()
	defer s.mu.Unlock()
	key := dayKey(now)
	day, ok := s.sample.Days[key]
	if !ok {
		day = &sampleDay{Up: map[string]int64{}}
		s.sample.Days[key] = day
	}
	if day.Up == nil {
		day.Up = map[string]int64{}
	}
	n := 0
	for hash, up := range ups {
		if hash == "" {
			continue
		}
		if prev, ok := day.Up[hash]; !ok || up > prev {
			day.Up[hash] = up
			n++
		}
	}
	// —— 逐次累加：把「距上次采样涨了多少」当场记进当天增量 ——
	//
	// 这一步不是为了精度，是为了**种子消失之后还能留下账**：当天加、当天删的种子
	// 没有「第二天」可比，只有采样时顺手累加才留得住。
	// 间隔太久（服务停过、下载器重启）就不认这一段：那期间的量无法判断是不是真涨了，
	// 记进去会变成一根假尖峰——与「断档的日子留空」是同一条纪律。
	if len(ups) > 0 {
		if day.Inc == nil {
			day.Inc = map[string]SampleDelta{}
		}
		for hash, up := range ups {
			if hash == "" {
				continue
			}
			prev, ok := s.sample.Last[hash]
			if !ok || up < prev.Up || now.Unix()-prev.At > incMaxGapSeconds {
				continue
			}
			d := day.Inc[hash]
			d.Up += up - prev.Up
			if curDown, ok := downs[hash]; ok && curDown >= prev.Down {
				d.Down += curDown - prev.Down
				d.DownKnown = true
			}
			day.Inc[hash] = d
		}
		if s.sample.Last == nil {
			s.sample.Last = map[string]counter{}
		}
		for hash, up := range ups {
			if hash == "" {
				continue
			}
			c := counter{Up: up, At: now.Unix()}
			if curDown, ok := downs[hash]; ok {
				c.Down = curDown
			}
			s.sample.Last[hash] = c
		}
	}
	// 下载与上传分别记高水位：下载量对「免费种」是 0，而私有站促销下上传才是刷流收益，
	// 两者不能共用一个「有没有变化」的判断。
	if len(downs) > 0 && day.Down == nil {
		day.Down = make(map[string]int64, len(downs))
	}
	for hash, down := range downs {
		if hash == "" {
			continue
		}
		if prev, ok := day.Down[hash]; !ok || down > prev {
			day.Down[hash] = down
		}
	}
	s.sample.LastAt = now.Unix()
	// 清理超出保留窗口的日期，并顺手丢掉已经没有采样可依的站点归属
	cutoff := now.AddDate(0, 0, -sampleKeepDays).Format("2006-01-02")
	for k := range s.sample.Days {
		if k < cutoff {
			delete(s.sample.Days, k)
		}
	}
	s.pruneHostsLocked()
	s.pruneLastLocked(now)
	// 落盘节流：样本文件随种子数线性增长，每分钟全量重写没必要
	if now.Unix()-s.lastSampleSave >= 240 {
		if err := s.writeJSON("samples.json", s.sample); err != nil {
			slog.Warn("PT 采样落盘失败", "err", err)
		} else {
			s.lastSampleSave = now.Unix()
		}
	}
	return n
}

// recordSites 记下「这颗种子属于哪个站」。必须在种子还在下载器里时调用，
// 否则删掉之后就再也补不回来了（刷流场景的种子存活时间常常只有几小时）。
//
// 归属只记一次：站点规则改名不该改变历史归属，那会让同一颗种子的流量
// 在两次报表之间从 A 站跳到 B 站。
func (s *store) recordSites(sites map[string]string) {
	if len(sites) == 0 {
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.sample.Hosts == nil {
		s.sample.Hosts = map[string]string{}
	}
	changed := false
	for hash, site := range sites {
		if hash == "" || site == "" {
			continue
		}
		if _, ok := s.sample.Hosts[hash]; ok {
			continue
		}
		s.sample.Hosts[hash] = site
		changed = true
	}
	if !changed {
		return
	}
	// 归属跟着采样一起裁剪：只保留还出现在某个保留日里的 hash，
	// 否则这个 map 会随种子上上下下无界增长。归属落盘与采样共用 samples.json，
	// 所以这里也顺手写一次（节流口径与 recordSample 一致）。
	if now := time.Now(); now.Unix()-s.lastSampleSave >= 240 {
		if err := s.writeJSON("samples.json", s.sample); err != nil {
			slog.Warn("PT 站点归属落盘失败", "err", err)
		} else {
			s.lastSampleSave = now.Unix()
		}
	}
}

// hosts 全部已记录的种子 → 站点归属（副本，调用方只读）
func (s *store) hosts() map[string]string {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := make(map[string]string, len(s.sample.Hosts))
	for k, v := range s.sample.Hosts {
		out[k] = v
	}
	return out
}

// pruneHostsLocked 丢掉已经不在任何保留日里的站点归属（调用方持锁）
func (s *store) pruneHostsLocked() {
	if len(s.sample.Hosts) == 0 {
		return
	}
	alive := make(map[string]bool, len(s.sample.Hosts))
	for _, day := range s.sample.Days {
		if day == nil {
			continue
		}
		for hash := range day.Up {
			alive[hash] = true
		}
	}
	for hash := range s.sample.Hosts {
		if !alive[hash] {
			delete(s.sample.Hosts, hash)
		}
	}
}

// pruneLastLocked 丢掉太久没再采到的「上次读数」。它们已经不可能再产生有效的
// 逐次累加（间隔超过容忍值就作废），留着只会让文件无界增长。
func (s *store) pruneLastLocked(now time.Time) {
	if len(s.sample.Last) == 0 {
		return
	}
	cutoff := now.Unix() - 2*incMaxGapSeconds
	for hash, c := range s.sample.Last {
		if c.At < cutoff {
			delete(s.sample.Last, hash)
		}
	}
}

// baseline30 返回该 hash 在窗口内最早一天的上传高水位。
//
// 「最早一天」按 hash 各自算，而不是全库最早那一天：采样是逐颗累积的，后加入的
// 种子本来就错过了全库第一天，若要求它出现在全库最早那天，它会在有数据的情况下
// 一直显示「无数据」（上传窗口只能靠这颗种子自己的第一条采样建立）。
//
// ok=false 表示窗口内还没有这颗种子的采样，调用方按「无数据」处理（不折算、不猜）。
func (s *store) baseline30(hash string, now time.Time) (value int64, at time.Time, ok bool) {
	if hash == "" {
		return 0, time.Time{}, false
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	cutoff := dayKey(now.AddDate(0, 0, -30))
	today := dayKey(now)
	best := ""
	for k, day := range s.sample.Days {
		if k < cutoff || k > today || day == nil {
			continue
		}
		if _, exists := day.Up[hash]; !exists {
			continue
		}
		if best == "" || k < best {
			best = k
		}
	}
	if best == "" {
		return 0, time.Time{}, false
	}
	v := s.sample.Days[best].Up[hash]
	t, err := time.ParseInLocation("2006-01-02", best, now.Location())
	if err != nil {
		return 0, time.Time{}, false
	}
	return v, t, true
}

// flush 强制落盘（服务退出或手动采样时调用）
func (s *store) flush() {
	s.mu.Lock()
	defer s.mu.Unlock()
	if err := s.writeJSON("samples.json", s.sample); err != nil {
		slog.Warn("PT 采样落盘失败", "err", err)
	} else {
		s.lastSampleSave = time.Now().Unix()
	}
}

// ---------- 保种契约（①） ----------

// contractAll 全部契约的副本（调用方只读，避免持锁期间做展示计算）
func (s *store) contractAll() map[string]Contract {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := make(map[string]Contract, len(s.contracts.Items))
	for k, v := range s.contracts.Items {
		out[k] = v
	}
	return out
}

// contractGet 单条契约
func (s *store) contractGet(hash string) (Contract, bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	c, ok := s.contracts.Items[hash]
	return c, ok
}

// contractPut 写入/覆盖一条契约并落盘
func (s *store) contractPut(c Contract) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.contracts.Items == nil {
		s.contracts.Items = map[string]Contract{}
	}
	s.contracts.Items[c.Hash] = c
	s.contracts.UpdatedAt = time.Now().Unix()
	if err := s.writeJSON("contracts.json", s.contracts); err != nil {
		return err
	}
	return nil
}

// contractDelete 删除一条契约并落盘
func (s *store) contractDelete(hash string) (bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.contracts.Items[hash]; !ok {
		return false, nil
	}
	delete(s.contracts.Items, hash)
	s.contracts.UpdatedAt = time.Now().Unix()
	if err := s.writeJSON("contracts.json", s.contracts); err != nil {
		return true, err
	}
	return true, nil
}

// ---------- 采样覆盖与活跃度（②） ----------

// coverage 采样窗口的覆盖情况：最早采样日到今天有多少天（0 = 不足一天）。
// 上传量只报实测增量、不做折算，因此这个天数就是「上传量统计了几天」，
// 界面照它写「近 N 天上传」，不用再解释 ≈ 是怎么算出来的。
func (s *store) coverage(now time.Time) SampleCoverage {
	s.mu.Lock()
	defer s.mu.Unlock()
	cutoff := dayKey(now.AddDate(0, 0, -30))
	today := dayKey(now)
	from := ""
	for k := range s.sample.Days {
		if k < cutoff || k > today {
			continue
		}
		if from == "" || k < from {
			from = k
		}
	}
	days := 0
	if from != "" {
		// 起点按当天 00:00 算：采样是持续滚动的，跨过几个自然日就覆盖了几天
		if at, err := time.ParseInLocation("2006-01-02", from, now.Location()); err == nil {
			days = int(now.Sub(at).Hours() / 24)
		}
		if days > 30 {
			days = 30
		}
	}
	return SampleCoverage{
		Days:       days,
		From:       from,
		To:         today,
		LastSample: s.sample.LastAt,
		Full:       days >= 29,
	}
}

// lastIncreaseDays 返回窗口内每个 hash「最近一次上传增长」发生在哪天，以及
// 该 hash 是否在采样里出现过（seen）。
//
// 只记高水位，因此增长 = 当天的值严格大于上一次记录的值；某天有值但没有变大
// 不算增长。seen 用来区分两种「没有增长」：确实一直没上传（seen=true），
// 与压根没有采样数据（seen=false，此时不该判定为僵尸种子）。
func (s *store) lastIncreaseDays(now time.Time) (last map[string]string, seen map[string]bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	cutoff := dayKey(now.AddDate(0, 0, -30))
	today := dayKey(now)
	keys := make([]string, 0, len(s.sample.Days))
	for k := range s.sample.Days {
		if k < cutoff || k > today {
			continue
		}
		keys = append(keys, k)
	}
	sort.Strings(keys)

	last = map[string]string{}
	seen = map[string]bool{}
	prev := map[string]int64{}
	for _, k := range keys {
		day := s.sample.Days[k]
		if day == nil {
			continue
		}
		for hash, up := range day.Up {
			if !seen[hash] {
				seen[hash] = true
				prev[hash] = up
				continue
			}
			if up > prev[hash] {
				last[hash] = k
				prev[hash] = up
			}
		}
	}
	// 下游规则以裸 infohash 查询：多实例同 hash 时取任一实例最近一次增长，
	// 只要出现过就算 seen。内部仍然按实例键分别比较大水位，避免互相覆盖。
	lastByHash := make(map[string]string, len(last))
	for key, date := range last {
		base := sampleBaseHash(key)
		if old, ok := lastByHash[base]; !ok || date > old {
			lastByHash[base] = date
		}
	}
	seenByHash := make(map[string]bool, len(seen))
	for key, ok := range seen {
		if ok {
			seenByHash[sampleBaseHash(key)] = true
		}
	}
	return lastByHash, seenByHash
}

// ---------- 今日增量 ----------

// TodayDelta 今日相对「严格前一自然日」的上传增量。
//
// 口径纪律（对标 MoviePilot 的 SiteStatistic）：没有前一日基线时**不计算增量**，
// 也不把它当成 0——没有基线只是「不可比」，不是「没上传」；昨值为 0 时算出来的
// 是累计值而非增量，同样不采信；读数回退（计数器重置、换下载器）时不补算、
// 不推断，更不当成负增量。
//
// 一点不同：SiteStatistic 要给 PB 级读数标 ≈，是因为它读的是站点网页上三位小数
// 的显示值，最小步长约 1.02T。SeedArk 读的是下载器上报的字节级累计计数器，
// 不存在那个舍入问题，所以这里需要标注的只有「有没有可比基线」。
type TodayDelta struct {
	Known    map[string]int64 // 实例键 -> 增量（仅含可信项）
	Unknown  map[string]bool  // 实例键 -> 今日有读数但缺可比基线
	Rollback map[string]bool  // 实例键 -> 读数回退，不计入
	// HashKnown/HashUnknown/HashRollback 是按裸 infohash 聚合的兼容视图：
	// 契约、概览等规则仍以 hash 为参数。多下载器同 hash 时数值相加。
	HashKnown    map[string]int64
	HashUnknown  map[string]bool
	HashRollback map[string]bool
	Total        int64 // Known 的合计
	HasPrev      bool  // 是否存在前一自然日的采样
	PrevDay      string
	Today        string
	// BySample 今日增量来自「采样时逐次累加」而不是与前一日高水位相减。
	// 两者对被删种子的覆盖不同（累加涵盖当天加、当天删的种子），说明文案必须区分。
	BySample bool
}

func (s *store) todayDelta(now time.Time) TodayDelta {
	s.mu.Lock()
	defer s.mu.Unlock()
	today := dayKey(now)
	prev := dayKey(now.AddDate(0, 0, -1))
	d := TodayDelta{
		Known:        map[string]int64{},
		Unknown:      map[string]bool{},
		Rollback:     map[string]bool{},
		HashKnown:    map[string]int64{},
		HashUnknown:  map[string]bool{},
		HashRollback: map[string]bool{},
		Today:        today,
		PrevDay:      prev,
	}
	todayDay := s.sample.Days[today]
	prevDay := s.sample.Days[prev]
	d.HasPrev = prevDay != nil
	if todayDay == nil {
		return d
	}
	// ① 采样时逐次累加出来的今日增量：当天加、当天删的种子也有账，
	// 而且不用等「昨天有采样」——开机第一分钟就有数。
	for hash, inc := range todayDay.Inc {
		if hash == "" {
			continue
		}
		d.Known[hash] = inc.Up
		d.Total += inc.Up
		d.BySample = true
	}
	// ② 没有累加记录的老样本（升级前的历史 / 累加被间隔判废的那一次）仍按前一日高水位差
	for hash, cur := range todayDay.Up {
		if _, done := todayDay.Inc[hash]; done {
			continue
		}
		if prevDay == nil {
			d.Unknown[hash] = true
			continue
		}
		base, ok := prevDay.Up[hash]
		if !ok {
			// 前一日没有这颗种子：新加种或当时未被采到，无法判断增量
			d.Unknown[hash] = true
			continue
		}
		if cur < base {
			// 计数器重置或换了下载器：不补算、不当成负增量
			d.Rollback[hash] = true
			continue
		}
		delta := cur - base
		d.Known[hash] = delta
		d.Total += delta
	}
	d.HashKnown = mergeTodayByHash(d.Known)
	d.HashUnknown = mergeBoolByHash(d.Unknown)
	d.HashRollback = mergeBoolByHash(d.Rollback)
	return d
}

// ---------- 按日增量（站点刷流看板） ----------

// SampleDelta 某个自然日的实测增量。存在即「算得出」，缺席即「不可比」——
// 与 todayDelta 同一把尺子，调用方据此区分「当天没刷」和「当天没采到」。
type SampleDelta struct {
	Up   int64
	Down int64
	// DownKnown 当天是否有可比下载读数。老采样只记上传，此时 Down 恒为 0 但没有意义，
	// 不能拿去算分享率——那会得出「全是免费种」的假结论。
	DownKnown bool
}

// dailyDeltas 按 hash 摊开窗口内每天的实测增量：map[hash]map["2006-01-02"]SampleDelta。
//
// 规则与 todayDelta 严格一致：当天有读数 + **日历上的前一天**也有读数 + 读数没回退
// 才算得出增量。差一点都不算——某天整轮没采到（服务停了）时，跨两天的累计量记成
// 「昨天一天刷的」，会把柱状图画出一根假尖峰。
func (s *store) dailyDeltas(now time.Time, days int) map[string]map[string]SampleDelta {
	return s.dailyDeltasUntil(now, now, days)
}

// dailyDeltasUntil 是 dailyDeltas 的可指定结束日版本。自定义日期区间时，
// 结束日可能早于今天，但存储仍按 now 的保留窗口读取。
func (s *store) dailyDeltasUntil(now, end time.Time, days int) map[string]map[string]SampleDelta {
	out := map[string]map[string]SampleDelta{}
	if days <= 0 {
		return out
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	today := dayKey(end)
	cutoff := dayKey(end.AddDate(0, 0, -(days - 1)))
	keys := make([]string, 0, len(s.sample.Days))
	for k, day := range s.sample.Days {
		if day == nil || k < cutoff || k > today {
			continue
		}
		keys = append(keys, k)
	}
	sort.Strings(keys)

	for _, k := range keys {
		day := s.sample.Days[k]
		// ① 优先用采样时逐次累加出来的增量：它包含「当天加、当天删」的种子，
		// 而高水位差必须等到第二天才比得出来——那些种子那时已经不在列表里了。
		for hash, d := range day.Inc {
			// 零增量也是一次成功的“当天读数”，不能当成缺失：跳过它会少算
			// knownDays，并把真实 0 画成空档。
			if hash == "" {
				continue
			}
			if out[hash] == nil {
				out[hash] = map[string]SampleDelta{}
			}
			out[hash][k] = d
		}
		// ② 老数据（升级前没有 Inc）仍按高水位差还原；已经有 Inc 的 hash 跳过，避免重复计
		at, err := time.ParseInLocation("2006-01-02", k, now.Location())
		if err != nil {
			continue
		}
		prev := s.sample.Days[at.AddDate(0, 0, -1).Format("2006-01-02")]
		if prev == nil {
			continue
		}
		for hash, cur := range day.Up {
			if hash == "" {
				continue
			}
			if _, done := day.Inc[hash]; done {
				continue
			}
			base, ok := prev.Up[hash]
			if !ok || cur < base {
				continue
			}
			d := SampleDelta{Up: cur - base}
			// 下载要高水位两边都在才算：只有上传的老采样里 Down 是空 map，
			// 那边 `cur, ok := ...` 自然为 false，不会把「没采」算成「下载 0」。
			if curDown, ok := day.Down[hash]; ok {
				if baseDown, ok := prev.Down[hash]; ok && curDown >= baseDown {
					d.Down = curDown - baseDown
					d.DownKnown = true
				}
			}
			if out[hash] == nil {
				out[hash] = map[string]SampleDelta{}
			}
			out[hash][k] = d
		}
	}
	return out
}

// ---------- 档案 ----------

// vaultSetReason 给已留档的记录补删除原因（策略自动删种用）。
// 返回错误只在写盘失败时；找不到记录返回 nil——留档本身可能因拉不到详情而失败，
// 这时不该让删种流程因为「没有记录可标记」而报错。
func (s *store) vaultSetReason(hash, reason, note string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	for i := range s.vault.Records {
		if s.vault.Records[i].Hash != hash {
			continue
		}
		s.vault.Records[i].Reason = reason
		s.vault.Records[i].ReasonNote = note
		return s.writeJSON("vault.json", s.vault)
	}
	return nil
}

func (s *store) vaultPut(rec vaultRecord) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	for i := range s.vault.Records {
		if s.vault.Records[i].ID == rec.ID {
			// 重复留档（同一颗种子被多次删除）：元数据以最新一次为准，但文件清单与
			// 留档路径只在新记录确实带值时覆盖，避免第二次留档拉不到文件列表，
			// 把首次留下的清单清空（旧实现整条替换，注释与行为不符）
			if len(rec.Files) == 0 && len(s.vault.Records[i].Files) > 0 {
				rec.Files = s.vault.Records[i].Files
			}
			if rec.TorrentPath == "" && s.vault.Records[i].TorrentPath != "" {
				rec.TorrentPath = s.vault.Records[i].TorrentPath
			}
			if rec.Magnet == "" && s.vault.Records[i].Magnet != "" {
				rec.Magnet = s.vault.Records[i].Magnet
			}
			s.vault.Records[i] = rec
			s.vault.UpdatedAt = time.Now().Unix()
			return s.writeJSON("vault.json", s.vault)
		}
	}
	s.vault.Records = append(s.vault.Records, rec)
	s.vault.UpdatedAt = time.Now().Unix()
	return s.writeJSON("vault.json", s.vault)
}

func (s *store) vaultAll() []vaultRecord {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := make([]vaultRecord, len(s.vault.Records))
	copy(out, s.vault.Records)
	return out
}

func (s *store) vaultFind(id string) (vaultRecord, bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, r := range s.vault.Records {
		if r.ID == id {
			return r, true
		}
	}
	return vaultRecord{}, false
}

func (s *store) vaultRemove(id string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	for i := range s.vault.Records {
		if s.vault.Records[i].ID == id {
			path := s.vault.Records[i].TorrentPath
			s.vault.Records = append(s.vault.Records[:i], s.vault.Records[i+1:]...)
			s.vault.UpdatedAt = time.Now().Unix()
			if err := s.writeJSON("vault.json", s.vault); err != nil {
				slog.Warn("PT 档案索引落盘失败", "err", err)
			}
			if path != "" {
				_ = os.Remove(path)
			}
			return true
		}
	}
	return false
}

// safeHash 把 infohash 收敛成安全文件名，避免路径穿越
func safeHash(hash string) string {
	h := strings.ToLower(strings.TrimSpace(hash))
	var b strings.Builder
	for _, r := range h {
		if (r >= '0' && r <= '9') || (r >= 'a' && r <= 'f') {
			b.WriteRune(r)
		}
	}
	if b.Len() == 0 {
		return ""
	}
	return b.String()
}

// vaultTorrentPath 留档 .torrent 的预期路径。
// 只接受规范化的 40/64 位 hex infohash：早先只做「保留 hex 字符」过滤，非法输入会被
// 塌缩成单字符文件名（"../evil" 与 "e" 同名），不同种子可能互相覆盖；这里要求过滤
// 前后完全一致，既杜绝塌缩，也顺带保证不会拼出 vault 目录外的路径。
func (s *store) vaultTorrentPath(hash string) string {
	h := safeHash(hash)
	if len(h) != 40 && len(h) != 64 {
		return ""
	}
	if h != strings.ToLower(strings.TrimSpace(hash)) {
		return ""
	}
	return filepath.Join(s.dir, "vault", h+".torrent")
}

func (s *store) vaultStats() (count int, bytes int64) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, r := range s.vault.Records {
		count++
		bytes += r.Size
	}
	return count, bytes
}

// sortRecordsNewest 档案按删除时间倒序，供列表接口使用
func sortRecordsNewest(recs []vaultRecord) {
	sort.SliceStable(recs, func(i, j int) bool { return recs[i].DeletedAt > recs[j].DeletedAt })
}
