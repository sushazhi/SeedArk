// PT 中心对外类型：与 docs/pt-api-contract.md 一一对应（含 v3 增补）。
// 后端所有估算字段都带 windowDays/ageSource/swarm 这类口径字段，前端只做展示，不自行推算。

export type PTStatus = 'seeding' | 'downloading' | 'paused' | 'error' | 'other'

/** 今日增量可信度：exact 可比；partial 部分种子缺基线；unknown 无前一日采样；rollback 读数回退 */
export type PTDeltaQuality = 'exact' | 'partial' | 'unknown' | 'rollback'

export type PTReleaseReason = 'min_days' | 'hr' | 'ratio' | 'unknown'

/** 做种群体健康档：稀缺 → 建议继续保；未知 → 保守处理（不提示释放） */
export type PTSwarm = 'scarce' | 'normal' | 'abundant' | 'unknown'

/** 种子年龄来源：created = 站点发布时间（准）；client = 本地添加时间（会低估周龄） */
export type PTAgeSource = 'created' | 'client'

export interface PTTorrentRef {
  id: number
  name: string
  hash: string
  site: string
  serverName: string
  kind: string
  size: number
  seedDays: number
  ratio: number
  uploaded30d: number
  /**
   * uploaded30d 实际统计的天数（≤30）。上传量只报实测增量、不折算，
   * 所以靠它说明这个数覆盖了几天；0 = 采样不足一天，没有数据（显示「—」）。
   */
  windowDays: number
  // —— v3：稀缺度 / 释放安全 / 时魔 ——
  /** 主 tracker 汇报的做种人数；0 = 未知（私有站常不给 scrape） */
  seeders: number
  leechers: number
  /** 稀缺度 0-100，做种人数越少越高；未知按 100 */
  scarcity: number
  swarm: PTSwarm
  /** 义务已满足 且 swarm 不稀缺；scarce/unknown 一律 false */
  safeToRelease: boolean
  /** 人话解释，如「义务已满足 · 做种 12 人」 */
  releaseNote: string
  /** 种子年龄与来源：时魔周龄取自它，created 才准 */
  ageDays: number
  ageSource: PTAgeSource
  /** 按站点口径算出的单颗时魔与「时魔·GB」；0 = 没得算（见 bonusMethodKey） */
  bonusPerHour: number
  bonusPerGb: number
  /**
   * 口径说明（后端给人话，直出即可）：各站内核不同，同一个「时魔·GB」在不同站
   * 是不同东西（NPHP 估的单颗边际 / 抄录的站点时魔摊到体积），必须在列上标出来。
   */
  bonusMethod?: string
  /** 口径机读键：none / nexusphp / site / stale（site = 抄录档；stale = 只有每种固定加成） */
  bonusMethodKey?: PTBonusMethodKey
  savePath?: string
  efficiency: number
  score: number
  lastUpload: number
  status: PTStatus
  labels: string[]
  hrRisk: boolean
  hrDeadline: number
  releaseAt: number
  releaseReason: PTReleaseReason
  /** 距最近一次上传增长的连续天数；0 表示无采样数据、不做判断 */
  idleDays: number
  /** 今日相对前一自然日的上传增量；todayQuality 说明是否可比 */
  uploadedToday: number
  todayQuality: PTDeltaQuality
  /** 站点已删种（Tracker 宣告未注册）；占盘且不会再有上传 */
  invalidSeed: boolean
  invalidReason?: string
  /** 保种契约：承诺保种至的时间与剩余天数 */
  hasContract: boolean
  contractUntil: number
  contractDaysLeft: number
  contractBreach: boolean
}

/** 采样窗口覆盖情况：days 就是上传量统计了几天（0 = 不足一天、无数据） */
export interface PTSampleCoverage {
  days: number
  from: string
  to: string
  lastSample: number
  full: boolean
}

export interface PTContract {
  hash: string
  until: number
  note?: string
  createdAt: number
}

export interface PTContractRequest {
  hash: string
  days?: number
  until?: number
  note?: string
}

export interface PTSiteStat {
  site: string
  count: number
  size: number
  uploaded30d: number
  ratio: number
  /** 保种预算（字节）；0 表示该站未设预算 */
  budgetBytes: number
  overBudget: boolean
  /** 今日上传增量（严格对前一自然日）与可信度 */
  uploadedToday: number
  todayQuality: PTDeltaQuality
  /** v3.1 时魔列：配了口径（或数据源实测）的站显示实际每小时；都没有的站字段缺省（显示「—」） */
  bonusSet?: boolean
  bonusPerHour?: number
  bonusCapPerHour?: number
  /** none / nexusphp / manual / measured（measured = 数据源快照差分，Δ魔力/Δ小时） */
  bonusEngine?: string
  /** measured 口径的差分跨度（小时） */
  bonusMeasuredHours?: number
  /** 这份实测值的分母取自数据源采集时间（而不是我们的登记时间） */
  bonusMeasuredBySource?: boolean
  /** 该站 A 值形态：log 形态下 f(S) 不公开，绝对值偏大，只宜站内比较 */
  bonusAModel?: string
  /** log 形态的页面 A 校准系数；>0 时绝对值已锚回站点页 */
  bonusAScale?: number
  /**
   * 接了数据源但还没算出实测值的原因码：
   * no-bonus（快照里没有魔力读数）/ one-point（只有一条读数）/
   * short-window（两条相隔不足 1 小时）/ bonus-drop（期间魔力下降）。
   * 空 = 没接数据源，或已经算出来了。
   */
  bonusPendingReason?: string
  /** 数据源里带魔力读数的快照条数（0/1/≥2） */
  bonusMeasuredPoints?: number
  /**
   * 该站名下的 announce 主机清单（后端按站点规则给出）。
   * 有规则的行是 `m-team`，没规则的行本身就是主机名——两行能并成一行全靠这份清单。
   */
  trackers?: string[]
}

/** 站点对照表的一条 tracker 归属（GET /pt/sites/registry） */
export interface PTSiteTracker {
  host: string
  /** 当前观察到的种子数；0 = 只在规则里登记过、眼下没有种子在用 */
  count: number
  /** rule = 规则里显式登记；observed = 只在种子列表里观察到；both = 都占 */
  source: 'rule' | 'observed' | 'both'
}

export interface PTSiteRegistryRow {
  site: string
  profileId?: string
  match?: string
  /** 有站点规则认领这个站；false 的行是「观察到了但没有规则」，可直接绑定 */
  hasRule: boolean
  trackers: PTSiteTracker[]
  count: number
  size: number
}

export interface PTSiteRegistry {
  sites: PTSiteRegistryRow[]
  /** 没有规则认领的主机（sites 里 hasRule=false 那些行的主机） */
  unassigned: PTSiteTracker[]
  generatedAt: number
  note: string
}

export interface PTSiteSize {
  site: string
  count: number
  size: number
}

export interface PTUpcomingDay {
  date: string
  count: number
  bytes: number
}

export interface PTOverview {
  torrentCount: number
  seedCount: number
  totalSize: number
  uploaded30d: number
  avgEfficiency: number
  hrRiskCount: number
  readyCount: number
  readyBytes: number
  vaultCount: number
  vaultBytes: number
  groupCount: number
  /** 同内容里真正可省的体积（只算能证明是两份独立数据的组） */
  reclaimableBytes: number
  /** 辅种组数：多站共用一份数据、不重复占盘 */
  sharedGroups: number
  sites: PTSiteStat[]
  upcoming: PTUpcomingDay[]
  generatedAt: number
  coverage: PTSampleCoverage
  /** v3 磁盘余量：释放最真实的触发条件是「盘要满了」 */
  disk: PTDiskStat
  /** v3 稀缺汇总（unknown 单列：不知道 ≠ 不稀缺） */
  scarcity: PTScarcityStat
  /** v3 时魔上限；configured=false 表示没填公式参数 */
  bonusCap: PTBonusCap
  /**
   * uploaded30d 这一列实际统计的天数（各行最大值，≤30）；0 = 没有任何一行有可用窗口。
   * 与 coverage.days 不是一回事：全库采样可能已跑 30 天，而种子全是刚加的。
   */
  windowDays: number
  idleCount: number
  idleBytes: number
  invalidCount: number
  invalidBytes: number
  contractCount: number
  contractBreach: number
  contractDueCount: number
  contractDueBytes: number
  overBudgetCount: number
  overBudgetBytes: number
  /** 概览级告警文案（②③⑦ 汇总） */
  warnings: string[]
  /** 今日上传增量：严格对比前一自然日；quality 不是 exact 时不可当作完整增量 */
  uploadedToday: number
  todayQuality: PTDeltaQuality
  todayNote: string
}

export interface PTLedgerTotals {
  count: number
  size: number
  uploaded30d: number
  avgEfficiency: number
  /** 窗口内实测零上传的种子数；没有采样数据的种子不计入 */
  zeroUpload: number
  /** uploaded30d 这一列实际统计的天数（各行最大值），表头照它写「近 N 天」；0 = 无数据 */
  windowDays: number
  idleCount: number
  invalidCount: number
  contractBreach: number
}

export interface PTLedger {
  rows: PTTorrentRef[]
  totals: PTLedgerTotals
  sites: PTSiteSize[]
}

export interface PTCalendarTorrent {
  id: number
  name: string
  site: string
  size: number
  seedDays: number
  hrRisk: boolean
  releaseAt: number
  reason: PTReleaseReason
}

export interface PTCalendarDay {
  date: string
  count: number
  bytes: number
  ready: boolean
  hrRisk: number
  torrents: PTCalendarTorrent[]
  /** 当日到期的保种契约数 */
  contractDue: number
}

export interface PTCalendarSummary {
  todayBytes: number
  weekBytes: number
  monthBytes: number
  hrCount: number
  contractDue: number
  contractBreach: number
}

export interface PTCalendar {
  month: string
  days: PTCalendarDay[]
  unknown: { count: number; bytes: number }
  summary: PTCalendarSummary
}

export interface PTVaultEntry {
  id: string
  hash: string
  name: string
  site: string
  size: number
  deletedAt: number
  seedDays: number
  ratio: number
  uploadedEver: number
  labels: string[]
  serverName: string
  kind: string
  savePath: string
  hasTorrent: boolean
  canRevive: boolean
}

export interface PTVaultFile {
  name: string
  size: number
}

export interface PTVaultList {
  entries: PTVaultEntry[]
  total: number
  bytes: number
}

export interface PTVaultDetail {
  entry: PTVaultEntry
  files: PTVaultFile[]
}

export interface PTContentCopy {
  id: number
  site: string
  serverName: string
  kind: string
  status: PTStatus
  size: number
  uploaded: number
  labels: string[]
}

/** 同内容判定：shared = 辅种共用一份数据（删了不省盘）；duplicate = 真有多份数据；unknown = 跨机/缺路径，不下结论 */
export type PTMatrixVerdict = 'shared' | 'duplicate' | 'unknown'

export interface PTContentGroup {
  key: string
  name: string
  size: number
  totalBytes: number
  /** 真正能省的体积；只有 verdict=duplicate 才非 0 */
  reclaimableBytes: number
  verdict: PTMatrixVerdict
  /** 这一组压着哪几个站的义务（风险视角） */
  sites: string[]
  sameDownloader: boolean
  /** 跨下载器：跨机路径体系不同，未做共用/重复比较 */
  multiServer: boolean
  copies: PTContentCopy[]
}

export interface PTMatrix {
  groups: PTContentGroup[]
  summary: { groups: number; reclaimableBytes: number; sharedGroups: number }
}

export interface PTSiteProfile {
  id: string
  name: string
  match: string
  /**
   * 该站自己的 announce 主机清单（`m-team.cc`、`tracker.m-team.cc`、`kp.m-team.cc`…）。
   * 与 match 的分工：match 是「一个模糊串」，回答「像不像这个站」；这里是「一份明确清单」，
   * 回答「这个域名归这个站」。两者都有，一个站才能同时拥有主域、备用域与各地区子域，
   * 而站点分布与站点数据不会各算一行。见 docs/pt-api-contract.md「站点对照」。
   */
  trackers?: string[]
  minSeedDays: number
  minRatio: number
  hrSeedHours: number
  /** 保种体积预算（GB）；0 = 不设 */
  budgetGb: number
  enabled: boolean
  // —— v3 规则卡：站点侧的保号/H&R/时魔参数，全部由用户录入 ——
  /** H&R 豁免分享率（判定式是 上传量 ÷ 种子体积） */
  hrAmnestyRatio?: number
  /** H&R 观察窗（小时）：超窗未达标记一次未达标 */
  hrInspectHours?: number
  /** 累计未达标几次封号（只用于提示） */
  hrBanCount?: number
  deleteUnpackedDays?: number
  deletePackedDays?: number
  deleteNoTransferDays?: number
  // 时魔公式常数（NexusPHP mybonus.php）；全为 0 = 未配置，界面不估算
  bonusT0Weeks?: number
  bonusN0?: number
  bonusB0?: number
  bonusL?: number
  bonusPerSeeding?: number
  bonusMaxSeeding?: number
  /**
   * 官种匹配正则（对种子名匹配，大小写不敏感）。空 = 不区分官种，所有做种都计入数量项。
   * 有的站把数量项限成官种（Springsunday：「0.4 × 做种数，最多计 50 个不小于 3GB 的官种」），
   * 不录这一项本地时魔会偏高。
   */
  bonusOfficialPattern?: string
  /** 计入数量项的最小体积（GB）；0 = 不限。Springsunday 填 3 */
  bonusOfficialMinGb?: number
  /**
   * 时魔运算引擎。回答的是「这个站的时魔从哪来」，不是「公式长什么样」：
   * - none：不算，显示「—」（Gazelle 这类本来就没有时魔的站选它）
   * - nexusphp：按 NPHP 公式估单颗边际 A 值（只用于站内排序，校不到站方总时魔）
   * - manual：抄一个站点魔力页上的「你当前每小时能获取」，按本站做种体积均摊
   * 留空按 nexusphp 处理（v3 老配置语义不变）。
   */
  bonusEngine?: 'none' | 'nexusphp' | 'manual'
  /**
   * 公式曲线形态（只在 nexusphp 档有效）。同一条「A → B」的换算，各站魔改的差异有两层：
   * 常数不同是换参数，曲线不同是换函数——后者靠调 B0/L 永远凑不出来。
   * - atan（缺省）：B = B0×(2/π)×atan(A/L)，有上限 B0，原版 NexusPHP
   * - log：B = B0×ln(1+A/L)，无上限（Springsunday/春天 这类魔改站）
   */
  bonusCurve?: 'atan' | 'log'
  /**
   * 单颗 A 值的形态（只在 nexusphp 档有效）。曲线管「A 怎么变成 B」，形态管
   * 「A 怎么由体积/周龄/做种人数算出来」——站点两层都可能魔改。
   * - classic（缺省）：A_t = (1−10^(−周龄/T0)) × 体积GB × (1+√2×10^(−(做种人数−1)/(N0−1)))
   * - log：A_t = 体积GB × (0.25+0.32×ln(1+周龄)) × (0.12+2.88×10^(−⌈(做种人数−1)/5⌉/(N0−1)))
   */
  bonusAModel?: 'classic' | 'log'
  /** 手工抄录的站点侧时魔（点/小时）；manual 档必填 */
  bonusManualPerHour?: number
  /** 上面那个数的抄录时刻（unix 秒），界面标「N 天前抄的」 */
  bonusManualAt?: number
  /** 捐赠者「N 倍时魔」；0/缺省 = 非捐赠者。站点页面会打印「Donors always get N times of bonus」 */
  bonusDonorTimes?: number
  /** 从 mybonus.php 页面抄的 `(A = xx.x)`，用于与本地复刻的 ΣA 对账 */
  bonusASumObserved?: number
  /** 站点页加成百分比之和（等级 / 二级验证 / 持续在线等，加法叠加；如 府尹 6% + 2FA 10% → 16） */
  bonusExtraPct?: number
  /** 规则来源 URL 与最后核对时间（界面据此标「已核对 / 待核对 / 超 90 天」） */
  ruleSource?: string
  ruleCheckedAt?: number
  levels?: PTSiteLevel[]
}

export interface PTDetectedSite {
  site: string
  count: number
}

export interface PTSitesResponse {
  profiles: PTSiteProfile[]
  detected: PTDetectedSite[]
}

export interface PTVaultReviveResult {
  id: number
  via: 'torrent' | 'magnet'
}

// ---------- v3 增补 ----------

export interface PTDiskStat {
  path: string
  freeBytes: number
  totalBytes: number
  usedPercent: number
  lowSpace: boolean
  targetFreeGb: number
}

export interface PTScarcityStat {
  scarceCount: number
  scarceBytes: number
  unknownCount: number
}

/**
 * 时魔口径机读键。同名一个「时魔·GB」列在不同站含义不同，界面靠它决定标签与配色：
 * - none：没得算（没录引擎 / 该站没有时魔）
 * - nexusphp：NPHP 公式估的单颗边际值（不能与站方对账）
 * - site：抄录的站点时魔 ÷ 本站在做种体积（唯一能与站方对账的口径）
 * - stale：公式常数不全，只算得出「每种固定加成」那一项
 */
export type PTBonusMethodKey = 'none' | 'nexusphp' | 'site' | 'stale'

/** 站点的时魔口径引擎：none 不显示 / nexusphp 公式估 / manual 用户抄站点时魔 */
export type PTSiteBonusEngine = 'none' | 'nexusphp' | 'manual'

export interface PTBonusCap {
  perHour: number
  configured: boolean
  /** 取得该上限的站点展示名（configured=false 时为空） */
  bestSite?: string
  /** 该站用的引擎：none / nexusphp / manual */
  engine?: string
  /** 所有站里配了时魔口径的站数（配合总站数说明覆盖率） */
  configCount: number
  /** 没配口径、但有数据源实测值的站数（与 configCount 分开：实测不是用户配的） */
  measuredCount?: number
  /** 真正计入合计的站数（log 形态 A 值的站被剔除，见 excludedCount） */
  totalCount?: number
  /** 算得出但因口径不可比而未计入合计的站数（log 形态 A 值，f(S) 站点不公开） */
  excludedCount?: number
  /**
   * 各配置站**实际每小时**的合计（nexusphp=本地复刻 B(ΣA,颗数)，manual=抄录值）。
   * 头条应该用它——上限（perHour）是「打满」的数，跟站点页显示的当前值对不上，
   * 用户会以为面板算错了。
   */
  totalPerHour: number
  /** 每站明细（估 / 上限 / ΣA 对账 / 是否核对过） */
  sites?: PTBonusSiteCard[]
}

export interface PTBonusSiteCard {
  site: string
  /** none / nexusphp / manual / measured */
  engine: string
  /** 实际每小时 */
  perHour: number
  /** measured 口径的差分跨度（小时） */
  measuredHours?: number
  /** 该跨度的分母取自数据源采集时间 */
  measuredBySource?: boolean
  /** nexusphp 理论上限 */
  capPerHour?: number
  /** 算得出但绝对值不可比（log 形态 A 值）：只列明细、未计入概览合计 */
  excluded?: boolean
  /** log 形态的校准系数（页面 A ÷ 本地 ΣA）；0/缺省 = 未校准，绝对值只宜站内比较 */
  aScale?: number
  /**
   * A 值形态：classic（原版 NPHP）/ log（魔改，f(S) 不公开）。
   * log 站本地按体积 GB 假设 f，绝对值会偏大，只宜站内相对比较。
   */
  aModel?: string
  /** 本地复刻 ΣA（与站点的 (A = xx.x) 对账） */
  localSumA?: number
  /** 本地在做种颗数 */
  count?: number
  /** 站点页抄的 (A = xx.x)；0 = 未抄 */
  observedA?: number
  /** 规则 90 天内核对过 */
  verified: boolean
}

export interface PTEvictionTrigger {
  freeBytes: number
  targetFreeGb: number
  needBytes: number
  low: boolean
}

export interface PTEvictionCandidate {
  hash: string
  name: string
  site: string
  size: number
  seeders: number
  scarcity: number
  bonusPerGb: number
  /**
   * 该站在候选集里的相对位置（0=本站最该先放，1=本站最后才放）。
   * 排序按它而不是 bonusPerGb 的绝对值：各站货币不可通约，绝对值只在站内有意义。
   */
  bonusEff?: number
  efficiency: number
  safeToRelease: boolean
  reason: string
  /** 删到这一行为止能腾出多少，界面直接显示「删到第 N 行可腾出 X」 */
  cumulativeBytes: number
}

export interface PTEviction {
  trigger: PTEvictionTrigger
  candidates: PTEvictionCandidate[]
  totalBytes: number
  note: string
}

export interface PTHeatCell {
  count: number
  bytes: number
}

export interface PTActivity {
  /** cells[day][hour]，day 0=周一 */
  cells: PTHeatCell[][]
  peakHour: number
  deadHours: number[]
  note: string
}

export interface PTLoneItem {
  path: string
  size: number
  kind: 'dir' | 'file'
  modifiedAt: number
  guess: string
}

export interface PTLone {
  roots: string[]
  items: PTLoneItem[]
  scanned: number
  note: string
}

export interface PTSiteLevel {
  name: string
  weeks: number
  downloadedGb: number
  ratio: number
  bonus?: number
  seedBonus?: number
  uploads?: number
  kept?: boolean
  /** 非空表示「任一满足即可」的双路径（PTer 式） */
  alternatives?: PTSiteLevel[]
}

export interface PTSnapshot {
  /** 稳定 ID；旧数据由后端在加载时补齐 */
  id?: string
  site: string
  /**
   * 站点规范名（后端按站点规则算出来，不落盘）：有规则就是规则名，否则是归一化主机名。
   * `site` 保持手打原样（那是用户抄数时的凭据），但归属、分组、对账一律看这个——
   * 所以「m-team」与「tracker.m-team.cc」会落进同一行。
   */
  siteName?: string
  at: number
  /**
   * 数据来源：`auto` = 从 MoviePilot 数据源自动采集，缺省 = 用户手工登记。
   * 两者共存且口径不同（自动那条是 MoviePilot 抓站点得到的页面值），
   * 界面必须标出来，不能让用户以为每一行都是自己抄的。
   */
  source?: 'manual' | 'auto'
  /**
   * 数据源侧这份读数自己的采集时间（MoviePilot 的 `updated_at` 之类）；缺省 = 对方没给。
   *
   * 与 `at` 不是一回事：`at` 是「我们什么时候记下这条」，`sourceAt` 是「站点数据本身是
   * 什么时候抓的」。两者差很远 = 我们同步得很勤、MP 侧却没在刷新——那时每条快照的数值
   * 都一样，实测时魔永远是 0 或「—」。
   */
  sourceAt?: number
  uploaded?: number
  /** 显式标记上传读数存在；允许上传量为 0 的快照参与倍率计算 */
  hasUploaded?: boolean
  downloaded?: number
  ratio?: number
  bonus?: number
  seedBonus?: number
  levelName?: string
  seedingCount?: number
  seedingSize?: number
  hnrUnsatisfied?: number
  hnrPreWarning?: number
  lastAccessAt?: number
  note?: string
}

export interface PTSnapshotDiff {
  /** 归一后的站点名（与概览站点分布同一把尺子） */
  site: string
  /** 该站名下出现过的原始写法（手打名 / 主机名），前端据此把快照行对到这一条 diff 上 */
  sites?: string[]
  daysSince: number
  /** 本地累计 ÷ 站点累计：告诉用户「本地口径与站点差多少」 */
  localVsSiteRatio: number
  /**
   * 时魔三通道（互相独立、可交叉验证）：
   * - measured：Δ魔力/Δ小时，纯实测（对魔改公式站也成立）
   * - formula：nexusphp 档本地复刻的 B（依赖公式参数 + 做种集合）
   * - sumA：本地复刻的 ΣA，与页面 `(A = xx.x)` 比对——比 B 灵敏（B 被 atan 饱和压缩）
   * formula 与 sumA/observed 相差很远 → 站点改过公式或数据缺失，只能信 measured / 手工抄录
   */
  bonusPerHourMeasured?: number
  /** 差分跨度（小时） */
  bonusMeasuredHours?: number
  /** 分母是数据源采集时间而不是登记时间：同步比 MP 刷新快时只有这条口径成立 */
  bonusMeasuredBySource?: boolean
  /** log 形态的校准系数（页面 A ÷ 本地 ΣA）；>0 表示公式值已按页面 A 校准 */
  bonusAScale?: number
  /** 差分是否可信（跨度 ≥1h 且魔力未下降）；false 时显示「不可比」而不是 0 */
  bonusMeasuredOk?: boolean
  /** nexusphp 档本地复刻的 B（点/小时）；0 = 该站不可复刻 */
  bonusPerHourFormula?: number
  /** 本地复刻的 ΣA（对账锚点） */
  bonusSumA?: number
  /** 用户从页面抄的 `(A = xx.x)`；0 = 未抄 */
  bonusASumObserved?: number
}

export interface PTSnapshots {
  items: PTSnapshot[]
  diff: PTSnapshotDiff[]
}

// ---------- 数据源（MoviePilot 站点统计） ----------
//
// 本面板不登录站点，站点侧数值由 MoviePilot 采集后经其 REST 提供；
// 这里只做单向只读拉取，令牌只进不出（接口只回 tokenSet）。

export interface PTMPSourceStatus {
  enabled: boolean
  baseUrl: string
  /** 是否已保存令牌；明文永远不回传 */
  tokenSet: boolean
  intervalMinutes: number
  lastSyncAt: number
  lastError: string
  lastCount: number
  /** 最近一次同步的结果说明（含实际读取的端点）；写入 0 条时是唯一的线索 */
  lastMessage?: string
  /** 已写入的自动快照条数与覆盖站点数 */
  snapshotCount: number
  siteCount: number
  /**
   * 数据源侧最新一条读数的采集时间（epoch 秒）；0 = 对方没给这个字段。
   * 与 lastSyncAt 分开看：同步可能刚刚成功，而数据是一天前的——那时实测时魔不会出数，
   * 但界面只写「上次同步：刚刚」会让人以为一切正常。
   */
  lastDataAt: number
  /** 那份读数距今多少小时（0 = 未知） */
  dataAgeHours: number
  /** 数据源侧读数已经超过后端阈值（12 小时）没变化 = MP 很可能没在刷新站点数据 */
  stale: boolean
  /** 连续「零写入且无解析失败」的同步次数 */
  unchangedSyncs: number
}

export interface PTMPSyncResult {
  at: number
  written: number
  skipped: number
  sites: string[]
  message: string
}

export interface PTMPSourceConfig {
  enabled: boolean
  baseUrl: string
  /** 留空 = 保留原令牌；填值 = 覆盖 */
  token?: string
  intervalMinutes: number
  clearToken?: boolean
}

export interface PTExam {
  site: string
  name: string
  deadline?: number
  minRatio?: number
  minUploadGb?: number
  minSeedingSizeGb?: number
  minSeedDays?: number
}

export interface PTExamProgress {
  localUploadGb: number
  localSeedingSizeGb: number
  localRatio: number
  daysLeft: number
  met: string[]
  missing: string[]
}

export interface PTExamItem extends PTExam {
  /** 站点规范名（考核里录的是手打站名，进度按规则名统计，靠它归一） */
  siteName?: string
  progress: PTExamProgress
  /** 恒定 true：本地累计永远是站点统计的下界 */
  lowerBound: boolean
  note: string
}

export interface PTExamAlert {
  level: 'info' | 'warning' | 'critical'
  site: string
  title: string
  detail: string
}

export interface PTExams {
  items: PTExamItem[]
  alerts: PTExamAlert[]
}

export interface PTSettings {
  scarceSeeders: number
  releaseTargetFreeGb: number
}

// —— 站点刷流看板（GET /pt/traffic/sites）：全部为本地采样的实测增量 ——

export interface PTFarmDay {
  date: string
  up: number
  down: number
  /** false = 当天缺可比基线（新加种 / 当天没采到），必须画成空档而不是 0 */
  known: boolean
  /** false = 当天没有可比下载读数（老采样只记上传） */
  downKnown: boolean
}

export interface PTFarmTop {
  hash: string
  name: string
  size: number
  uploaded: number
  downloaded: number
  /** 上传 ÷ 体积：一份盘换来几倍流量 */
  efficiency: number
  /** 已经不在下载器里（数据来自采样历史与档案库） */
  deleted: boolean
}

/** 倍率计算明细：让用户能看到用了哪两条快照、各站/本地增量及覆盖天数 */
export interface PTFarmPromo {
  siteUploadedFrom: number
  siteUploadedTo: number
  siteDelta: number
  localDelta: number
  fromAt: number
  toAt: number
  spanDays: number
  localDays: number
}

export interface PTSiteFarm {
  site: string
  days: PTFarmDay[]
  uploaded: number
  downloaded: number
  knownDays: number
  downDays: number
  /** 字节/天，按 knownDays 折算 */
  dailyUpload: number
  /** 当前窗口内有可信读数的比例 0..1 */
  coverage: number
  count: number
  size: number
  /** 站点侧：最近一次手工快照（没登记则缺省，界面显示「—」） */
  siteUploadedSet?: boolean
  siteUploaded?: number
  siteDownloaded?: number
  siteRatio?: number
  siteAt?: number
  /** 促销放大系数 = 站点侧 Δ上传 ÷ 本地 Δ上传；缺省 = 算不出（原因在 promoNote） */
  promo?: number
  promoDays?: number
  promoNote?: string
  promoDetail?: PTFarmPromo
  top: PTFarmTop[]
}

export interface PTFarmTotals {
  uploaded: number
  downloaded: number
  dailyUpload: number
  knownDays: number
  count: number
  size: number
}

export interface PTFarmReport {
  days: number
  from: string
  to: string
  /** 日期键升序，与每个站点的 days 下标一一对应 */
  series: string[]
  sites: PTSiteFarm[]
  totals: PTFarmTotals
  coverage: PTSampleCoverage
  /** 窗口期望天数与真正有样本的天数 */
  expectedDays: number
  sampledDays: number
  coverageRatio: number
  /** 没有可归属样本的日期 */
  sampleGaps: string[]
  /** 查不到站点归属的增量（归属落盘上线前就删掉的种子）：单列，不猜站也不静默丢 */
  unattributedUploaded?: number
  unattributedDownloaded?: number
  note: string
}
