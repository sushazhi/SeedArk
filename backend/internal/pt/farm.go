package pt

import (
	"context"
	"sort"
	"strings"
	"time"

	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/state"
)

// 站点刷流看板（GET /pt/traffic/sites）。
//
// 它回答的是刷流玩家最实际的问题：「这一周/这一个月，哪个站刷了多少，效率如何」。
// 全套数据只有一个来源——本地采样的**实测增量**，不做任何折算：
//   - 站点归属沿用 displaySite（与侧栏筛选、分组限速同源），删掉的种子按档案库的站点回填；
//   - 每天的增量按「日历前一天也有读数」才算（口径与 todayDelta 完全一致），
//     缺基线的那天画成空档，不画成 0；
//   - 站点侧（促销放大后）的数字只来自用户手工登记的站点快照，站点倍率算不出就留空，
//     绝不用 1.0 冒充「没有促销」——那会让 2x 站看起来像白干。

const (
	// farmMinDays / farmMaxDays 看板窗口：7 天对齐一周，30 天对齐「近 30 天」口径
	farmMinDays = 7
	farmMaxDays = 30
	// farmTopN 每站列出贡献最大的几颗种子
	farmTopN = 3
)

// FarmDay 一列：某站某个自然日的实测增量
type FarmDay struct {
	Date string `json:"date"`
	Up   int64  `json:"up"`
	Down int64  `json:"down"`
	// Known=false 表示当天缺可比基线（新加种 / 当天没采到），前端要画空档而不是 0
	Known bool `json:"known"`
	// DownKnown=false 表示这一天没有可比下载读数（老采样只记上传），不能拿去算分享率
	DownKnown bool `json:"downKnown"`
}

// FarmTop 单种贡献（窗口内累计）
type FarmTop struct {
	Hash       string `json:"hash"`
	Name       string `json:"name"`
	Size       int64  `json:"size"`
	Uploaded   int64  `json:"uploaded"`
	Downloaded int64  `json:"downloaded"`
	// Efficiency 上传字节 ÷ 种子体积：刷流里「一份盘换来几倍流量」的直观指标。
	// Size=0（已删种且没留档）时给 0，界面显示「—」。
	Efficiency float64 `json:"efficiency"`
	// Deleted 这颗种子已经不在下载器里（数据来自档案库/采样历史）
	Deleted bool `json:"deleted"`
}

// FarmPromo 倍率计算明细：把“用什么数、跨哪段、覆盖几天”摊开给用户。
// 只有 Detail 存在时 Prompt 才可信；算不出时 PromoNote 说明原因。
type FarmPromo struct {
	SiteUploadedFrom int64   `json:"siteUploadedFrom"`
	SiteUploadedTo   int64   `json:"siteUploadedTo"`
	SiteDelta        int64   `json:"siteDelta"`
	LocalDelta       int64   `json:"localDelta"`
	FromAt           int64   `json:"fromAt"`
	ToAt             int64   `json:"toAt"`
	SpanDays         float64 `json:"spanDays"`
	LocalDays        int     `json:"localDays"`
}

// SiteFarm 单个站点的刷流统计
type SiteFarm struct {
	Site       string    `json:"site"`
	Days       []FarmDay `json:"days"`
	Uploaded   int64     `json:"uploaded"`
	Downloaded int64     `json:"downloaded"`
	// KnownDays / DownDays 窗口内有可比读数的天数，日均按 KnownDays 折算
	KnownDays   int     `json:"knownDays"`
	DownDays    int     `json:"downDays"`
	DailyUpload float64 `json:"dailyUpload"`
	// Coverage 窗口内该站有可信读数的比例（0..1）。低于 1 时日均是下界近似。
	Coverage float64 `json:"coverage"`
	Count    int     `json:"count"`
	Size     int64   `json:"size"`
	// —— 站点侧：最近一次手工快照（没登记就全是零值，界面显示「—」）——
	SiteUploadedSet bool    `json:"siteUploadedSet,omitempty"`
	SiteUploaded    int64   `json:"siteUploaded,omitempty"`
	SiteDownloaded  int64   `json:"siteDownloaded,omitempty"`
	SiteRatio       float64 `json:"siteRatio,omitempty"`
	SiteAt          int64   `json:"siteAt,omitempty"`
	// Promo 站点倍率 = 站点 Δ上传 ÷ 本地 Δ上传；nil = 算不出（快照不足/区间无采样）
	Promo       *float64   `json:"promo,omitempty"`
	PromoDays   float64    `json:"promoDays,omitempty"`
	PromoNote   string     `json:"promoNote,omitempty"`
	PromoDetail *FarmPromo `json:"promoDetail,omitempty"`
	Top         []FarmTop  `json:"top"`
}

// FarmTotals 全站合计
type FarmTotals struct {
	Uploaded    int64   `json:"uploaded"`
	Downloaded  int64   `json:"downloaded"`
	DailyUpload float64 `json:"dailyUpload"`
	KnownDays   int     `json:"knownDays"`
	Count       int     `json:"count"`
	Size        int64   `json:"size"`
}

// FarmReport GET /pt/traffic/sites 的响应
type FarmReport struct {
	Days     int            `json:"days"`
	From     string         `json:"from"`
	To       string         `json:"to"`
	Series   []string       `json:"series"`
	Sites    []SiteFarm     `json:"sites"`
	Totals   FarmTotals     `json:"totals"`
	Coverage SampleCoverage `json:"coverage"`
	// 全窗口的数据质量：期望天数、真正有任一站点样本的天数、缺口日期。
	ExpectedDays  int      `json:"expectedDays"`
	SampledDays   int      `json:"sampledDays"`
	CoverageRatio float64  `json:"coverageRatio"`
	SampleGaps    []string `json:"sampleGaps"`
	// Unattributed* 查不到站点归属的增量：归属落盘上线前就删掉的种子会落在这里。
	// 宁可单列成「未归属」，也不能静默丢掉——那会让窗口合计凭空少一截。
	UnattributedUploaded   int64  `json:"unattributedUploaded,omitempty"`
	UnattributedDownloaded int64  `json:"unattributedDownloaded,omitempty"`
	Note                   string `json:"note"`
}

// FarmTraffic 组装站点刷流看板。days 会被收敛到 [7,30]：采样只留 45 天，
// 再往前要不出空柱，要不得拿「没采到」冒充「没刷」，两种情况都不该给它这个入口。
func (s *Service) FarmTraffic(ctx context.Context, days int) (*FarmReport, error) {
	return s.FarmTrafficRange(ctx, days, "", "")
}

// FarmTrafficRange 支持自定义起止日期（YYYY-MM-DD，闭区间）。未给日期时沿用 days。
// 自定义区间最长 30 天，且不得晚于今天；这样既不会拿没有采样的日子冒充 0，
// 也避免 45 天保留窗口外的请求得到一条空曲线。
func (s *Service) FarmTrafficRange(ctx context.Context, days int, from, to string) (*FarmReport, error) {
	torrents, profiles, now, err := s.snapshot(ctx)
	if err != nil {
		return nil, err
	}
	from, to = strings.TrimSpace(from), strings.TrimSpace(to)
	var start, end time.Time
	if from != "" || to != "" {
		if from == "" || to == "" {
			return nil, errBadSnapshot("自定义区间必须同时提供 from 和 to")
		}
		start, err = time.ParseInLocation("2006-01-02", from, now.Location())
		if err != nil {
			return nil, errBadSnapshot("from 日期格式应为 YYYY-MM-DD")
		}
		end, err = time.ParseInLocation("2006-01-02", to, now.Location())
		if err != nil {
			return nil, errBadSnapshot("to 日期格式应为 YYYY-MM-DD")
		}
		if end.After(time.Date(now.Year(), now.Month(), now.Day(), 0, 0, 0, 0, now.Location())) {
			return nil, errBadSnapshot("to 不能晚于今天")
		}
		if start.After(end) {
			return nil, errBadSnapshot("from 不能晚于 to")
		}
		d := int(end.Sub(start).Hours()/24) + 1
		if d < 1 || d > farmMaxDays {
			return nil, errBadSnapshot("自定义区间需在 1-30 天之间")
		}
		days = d
	}
	return s.farmReportRange(torrents, profiles, s.calc(ctx, now, torrents), now, days, start, end), nil
}

func (s *Service) farmReport(torrents []*models.Torrent, profiles []state.SiteProfile, cc *calcCtx, now time.Time, days int) *FarmReport {
	return s.farmReportRange(torrents, profiles, cc, now, days, time.Time{}, time.Time{})
}

// farmReport 纯计算部分：给定一次种子快照与计算上下文，摊出「站点 × 自然日」的实测增量。
// 与 IO 分开是为了能在没有下载器的情况下测口径——这张表最容易出的错是
// 「把算不出的日子画成 0」，而那种错只有逐格断言才抓得住。
func (s *Service) farmReportRange(torrents []*models.Torrent, profiles []state.SiteProfile, cc *calcCtx, now time.Time, days int, customFrom, customTo time.Time) *FarmReport {
	if days <= 0 {
		days = farmMaxDays
	}
	if days < 1 {
		days = 1
	}
	if customTo.IsZero() && days < farmMinDays {
		days = farmMinDays
	}
	if days > farmMaxDays {
		days = farmMaxDays
	}
	end := now
	if !customTo.IsZero() {
		end = customTo
	}
	if customFrom.IsZero() {
		customFrom = end.AddDate(0, 0, -(days - 1))
	} else {
		days = int(end.Sub(customFrom).Hours()/24) + 1
	}

	series := make([]string, 0, days)
	for i := 0; i < days; i++ {
		day := customFrom.AddDate(0, 0, i)
		series = append(series, dayKey(day))
	}

	// ① 种子 → 站点归属，外加站点的「现有颗数与体积」。
	// 这里的名字必须与概览站点表字面一致，否则两页的「同一个站」对不同账。
	siteOfHash := map[string]string{}
	siteOfBase := map[string]string{}
	ambiguousBase := map[string]bool{}
	noteSite := func(key, site string) {
		base := sampleBaseHash(key)
		if prev, ok := siteOfBase[base]; !ok {
			siteOfBase[base] = site
		} else if prev != site {
			ambiguousBase[base] = true
		}
	}
	hashSize := map[string]int64{}
	hashName := map[string]string{}
	liveByHash := map[string]bool{}
	countOf := map[string]int{}
	sizeOf := map[string]int64{}
	seenSiteHash := map[string]bool{}
	for _, t := range torrents {
		key := torrentSampleKey(t)
		if key == "" {
			continue
		}
		hash := sampleBaseHash(key)
		site, _, _ := displaySite(t, cc, profiles)
		if site == "" {
			site = "未识别"
		}
		siteOfHash[key] = site
		noteSite(key, site)
		hashSize[hash] = t.TotalSize
		hashName[hash] = t.Name
		liveByHash[hash] = true
		// 同一站里同 infohash 的多下载器实例只算一颗：否则「种子 / 体积」会凭空翻倍。
		if sk := site + "\x00" + hash; !seenSiteHash[sk] {
			seenSiteHash[sk] = true
			countOf[site]++
			sizeOf[site] += t.TotalSize
		}
	}
	// ②' 采样时记下的归属：窗口内已经删掉的种子只能靠它。
	// 刷流种子删得比谁都快，这条覆盖的正是「已经不在下载器里」的那部分流量。
	for key, site := range s.local.hosts() {
		if _, ok := siteOfHash[key]; ok {
			continue
		}
		// 采样时可能还没配站点规则，落盘的是 tracker 主机名；之后补配了规则就升成规则名，
		// 否则同一个站在「站点分布」叫 M-Team、在刷流看板叫 tracker.m-team.io，看起来
		// 像两份数据打了架。规则名本身不再改写：改名不动历史归属（那会把流量挪到别站）。
		if p, ok := matchProfile(profiles, site); ok && p.Name != "" {
			site = p.Name
		}
		siteOfHash[key] = site
		noteSite(key, site)
	}
	// ③ 连采样归属都没有的（例如归属落盘上线之前就删掉的种子）：按档案库再捞一次
	for _, rec := range s.local.vaultAll() {
		rec.Hash = strings.ToLower(strings.TrimSpace(rec.Hash))
		if rec.Hash == "" || liveByHash[rec.Hash] {
			continue
		}
		if _, ok := siteOfHash[rec.Hash]; ok {
			continue
		}
		site := rec.Site
		if site == "" {
			site = "未识别"
		}
		siteOfHash[rec.Hash] = site
		noteSite(rec.Hash, site)
		if rec.Size > 0 {
			hashSize[rec.Hash] = rec.Size
		}
		if rec.Name != "" {
			hashName[rec.Hash] = rec.Name
		}
	}

	// ③ 逐日增量按站点聚合成等长数组（前端直接按下标对齐，不用自己补空档）。
	deltas := s.local.dailyDeltasUntil(now, end, days)
	index := make(map[string]int, len(series))
	for i, d := range series {
		index[d] = i
	}
	globalKnown := map[string]bool{}
	farms := map[string]*SiteFarm{}
	getFarm := func(site string) *SiteFarm {
		f, ok := farms[site]
		if !ok {
			f = &SiteFarm{Site: site, Top: []FarmTop{}}
			f.Days = make([]FarmDay, len(series))
			for i, d := range series {
				f.Days[i] = FarmDay{Date: d}
			}
			farms[site] = f
		}
		return f
	}
	// 先把有现有种子的站摆出来（哪怕是 0，也让用户看见「这个站这周一颗没动」）
	for site := range countOf {
		getFarm(site)
	}
	// hashUploaded 用于单种贡献榜
	type contrib struct{ up, down int64 }
	perHash := map[string]contrib{}
	var lostUp, lostDown int64
	for hash, byDay := range deltas {
		site, ok := siteOfHash[hash]
		if !ok {
			// 旧档案/旧采样只存了裸 hash；同 hash 出现在多个站点时无法判定，宁可计入未归属。
			base := sampleBaseHash(hash)
			if !ambiguousBase[base] {
				site, ok = siteOfBase[base]
			}
		}
		if !ok || site == "" {
			// 归属查不到（归属落盘上线前就删掉的种子）不能悄悄丢：
			// 静默丢掉会让「窗口上传」比实际少一大截，用户还以为站点没出量。
			for _, d := range byDay {
				lostUp += d.Up
				lostDown += d.Down
			}
			continue
		}
		f := getFarm(site)
		var c contrib
		for date, d := range byDay {
			i, ok := index[date]
			if !ok {
				continue
			}
			day := &f.Days[i]
			if !day.Known {
				day.Known = true
				f.KnownDays++
			}
			globalKnown[date] = true
			day.Up += d.Up
			if d.DownKnown && !day.DownKnown {
				day.DownKnown = true
				f.DownDays++
			}
			day.Down += d.Down
			f.Uploaded += d.Up
			f.Downloaded += d.Down
			c.up += d.Up
			c.down += d.Down
		}
		if c.up != 0 || c.down != 0 {
			perHash[hash] = contrib{up: perHash[hash].up + c.up, down: perHash[hash].down + c.down}
		}
	}

	// ④ 站点数字（最近一次手工快照）与站点倍率
	latestSnap := s.snaps.latest()
	report := &FarmReport{
		Days:                   days,
		From:                   series[0],
		To:                     series[len(series)-1],
		Series:                 series,
		Sites:                  []SiteFarm{},
		Coverage:               cc.coverage,
		ExpectedDays:           days,
		SampledDays:            len(globalKnown),
		CoverageRatio:          ratioFloat(len(globalKnown), days),
		SampleGaps:             []string{},
		UnattributedUploaded:   lostUp,
		UnattributedDownloaded: lostDown,
		Note:                   "只统计本地采样实测增量（不是站点统计）；站点数字来自手工快照，倍率按日粒度近似——免费种不计下载、2x 上传双倍，都会让站点侧高于本地。",
	}
	for _, date := range series {
		if !globalKnown[date] {
			report.SampleGaps = append(report.SampleGaps, date)
		}
	}
	if lostUp > 0 {
		report.Note += " 另有一段增量查不到站点归属（这些种子在归属落盘上线之前就已删除），计入「未归属」而不猜站。"
	}
	// ⑤ 单种贡献榜：同一站内同 infohash 的多下载器实例合并，避免同一颗种子
	// 在榜单里出现多行；已删种标记按裸 hash 判断。
	type topKey struct{ site, hash string }
	topAgg := map[topKey]*FarmTop{}
	for key, c := range perHash {
		base := sampleBaseHash(key)
		site := siteOfHash[key]
		if site == "" {
			continue
		}
		k := topKey{site: site, hash: base}
		it := topAgg[k]
		if it == nil {
			it = &FarmTop{
				Hash:    base,
				Name:    hashName[base],
				Size:    hashSize[base],
				Deleted: !liveByHash[base],
			}
			topAgg[k] = it
		}
		it.Uploaded += c.up
		it.Downloaded += c.down
	}
	topBySite := map[string][]FarmTop{}
	for k, it := range topAgg {
		if it.Size > 0 {
			it.Efficiency = round2(float64(it.Uploaded) / float64(it.Size))
		}
		topBySite[k.site] = append(topBySite[k.site], *it)
	}
	for site := range topBySite {
		list := topBySite[site]
		sort.SliceStable(list, func(i, j int) bool {
			if list[i].Uploaded != list[j].Uploaded {
				return list[i].Uploaded > list[j].Uploaded
			}
			return list[i].Name < list[j].Name
		})
		if len(list) > farmTopN {
			list = list[:farmTopN]
		}
		topBySite[site] = list
	}

	for site, f := range farms {
		f.Count = countOf[site]
		f.Size = sizeOf[site]
		if f.KnownDays > 0 {
			f.DailyUpload = float64(f.Uploaded) / float64(f.KnownDays)
		}
		f.Coverage = ratioFloat(f.KnownDays, days)
		if t := topBySite[site]; len(t) > 0 {
			f.Top = t
		}
		if snap, ok := latestSnap[site]; ok {
			f.SiteUploadedSet = siteUploadedPresent(snap)
			f.SiteUploaded = snap.Uploaded
			f.SiteDownloaded = snap.Downloaded
			f.SiteRatio = snap.Ratio
			f.SiteAt = snap.At
		}
		if promo, detail, note := s.promoOf(site, deltas, siteOfHash, siteOfBase, ambiguousBase, series); note == "" {
			f.Promo = &promo
			f.PromoDays = detail.SpanDays
			f.PromoDetail = &detail
		} else {
			f.PromoNote = note
		}
		report.Totals.Uploaded += f.Uploaded
		report.Totals.Downloaded += f.Downloaded
		report.Totals.Count += f.Count
		report.Totals.Size += f.Size
		report.Sites = append(report.Sites, *f)
	}
	// 全站日均的分母是“窗口内任一站点有样本的日历天数”。此前取各站最大天数，
	// 在 A 站只有前半段、B 站只有后半段时会把两天流量除成一天。
	report.Totals.KnownDays = len(globalKnown)
	if report.Totals.KnownDays > 0 {
		report.Totals.DailyUpload = float64(report.Totals.Uploaded) / float64(report.Totals.KnownDays)
	}

	// 上传多的排前面：刷流看板第一眼要看的就是「哪个站在出量」
	sort.SliceStable(report.Sites, func(i, j int) bool {
		if report.Sites[i].Uploaded != report.Sites[j].Uploaded {
			return report.Sites[i].Uploaded > report.Sites[j].Uploaded
		}
		return report.Sites[i].Site < report.Sites[j].Site
	})
	return report
}

// promoOf 站点 Δ上传 ÷ 本地 Δ上传，跨度为最近两条带上传读数的快照。
//
// 为什么只能近似：快照是用户手抄的，时间点不对齐到自然日，所以本地一侧用
// 「快照所在日之间的日桶之和」，跨度不足半天或本地读数为 0 时判为算不出，
// 并把原因写进 note——把「算不出」显示成 1.0 会直接误导刷流决策。
func (s *Service) promoOf(site string, deltas map[string]map[string]SampleDelta, siteOfHash, siteOfBase map[string]string, ambiguousBase map[string]bool, series []string) (promo float64, detail FarmPromo, note string) {
	history := s.snaps.all()
	sort.SliceStable(history, func(i, j int) bool { return history[i].At > history[j].At })
	var cur, prev SiteSnapshot
	found := 0
	for _, h := range history {
		if h.Site != site || !siteUploadedPresent(h) {
			continue
		}
		if found == 0 {
			cur = h
			found = 1
			continue
		}
		prev = h
		found = 2
		break
	}
	if found < 2 {
		return 0, FarmPromo{}, "只有一条站点上传快照，至少登记两条才能算倍率"
	}
	if cur.Uploaded < prev.Uploaded {
		return 0, FarmPromo{}, "站点上传读数下降（可能换号/清零），不计算倍率"
	}
	span := float64(cur.At-prev.At) / 86400
	if span < 0.5 {
		return 0, FarmPromo{}, "两条快照间隔不足半天，噪声太大，不计算倍率"
	}
	from := dayKey(time.Unix(prev.At, 0))
	to := dayKey(time.Unix(cur.At, 0))
	if len(series) == 0 || from < series[0] || to > series[len(series)-1] {
		return 0, FarmPromo{}, "快照区间超出当前看板日期范围，调整区间或补登快照后再算"
	}
	var local int64
	localDays := map[string]bool{}
	for key, byDay := range deltas {
		// 关键：倍率必须只算当前站点的本地增量。此前这里遍历全部站点，
		// 导致 A 站倍率被 B 站流量稀释。
		owner, ok := siteOfHash[key]
		if !ok {
			base := sampleBaseHash(key)
			if !ambiguousBase[base] {
				owner, ok = siteOfBase[base]
			}
		}
		if !ok || owner != site {
			continue
		}
		for date, d := range byDay {
			if date > from && date <= to {
				local += d.Up
				localDays[date] = true
			}
		}
	}
	detail = FarmPromo{
		SiteUploadedFrom: prev.Uploaded,
		SiteUploadedTo:   cur.Uploaded,
		SiteDelta:        cur.Uploaded - prev.Uploaded,
		LocalDelta:       local,
		FromAt:           prev.At,
		ToAt:             cur.At,
		SpanDays:         round1(span),
		LocalDays:        len(localDays),
	}
	if local <= 0 {
		return 0, detail, "这段时间本地没有采到该站的上传增量，算不出倍率"
	}
	return round2(float64(detail.SiteDelta) / float64(local)), detail, ""
}

func ratioFloat(a, b int) float64 {
	if b <= 0 {
		return 0
	}
	return round2(float64(a) / float64(b))
}

func siteUploadedPresent(s SiteSnapshot) bool {
	return s.HasUploaded || s.Uploaded > 0
}
