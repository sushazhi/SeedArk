// 保种台的演示数据。
//
// 演示模式跑在浏览器里、没有后端，因此这里自己造一套自洽的数据，
// 让各页签都有内容可看（调研文档 §4.4 列的必补项：不同站点/不同效率的种子、
// 档案库条目、一个同内容分组）。数据是**手工编排**的而非从种子列表
// 推导：演示需要保证每个页签都有代表性内容（无效做种、保种契约、超预算各来一个），
// 推导出来的集合未必恰好覆盖这些情形。
//
// 口径与真实后端保持一致：所有释放时间/效率都标明是估算，不提供任何「自动删除」操作。

import type {
  PTCalendar,
  PTContract,
  PTContractRequest,
  PTExam,
  PTExams,
  PTFarmDay,
  PTFarmReport,
  PTLedger,
  PTMatrix,
  PTOverview,
  PTSettings,
  PTSiteFarm,
  PTSiteProfile,
  PTSiteRegistry,
  PTSiteRegistryRow,
  PTSitesResponse,
  PTSnapshot,
  PTSnapshots,
  PTTorrentRef,
  PTVaultDetail,
  PTVaultEntry,
  PTVaultList,
} from '@/types/pt'

const HOUR = 3600
const DAY = 86400
const GB = 1 << 30

/** 演示时钟：以页面打开时刻为「今天」，避免写死日期后看起来永远过期 */
const NOW = Math.floor(Date.now() / 1000)
const dayKey = (offsetDays: number) => dayKeyAt(NOW, offsetDays)
const dayKeyAt = (end: number, offsetDays: number) => {
  const d = new Date((end + offsetDays * DAY) * 1000)
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
}

// —— 站点规则（与真实实现同构：一处配置，释放日历与做种策略都取它）——
// 三个站正好覆盖三档时魔引擎，演示里就能看出「同一列在不同站不是同一个东西」：
//   影音之家 = nexusphp（录了公式常数，只能算单颗边际值）
//   开源镜像站 = manual（抄了站点时魔，唯一能与站方对账）
//   综合站   = none（该站没有时魔概念）
let profiles: PTSiteProfile[] = [
  {
    id: 'sp-1', name: '影音之家', match: 'private-hd.club', trackers: ['private-hd.club', 'tracker.private-hd.club'],
    minSeedDays: 7, minRatio: 1.2, hrSeedHours: 72, budgetGb: 200, enabled: true,
    bonusEngine: 'nexusphp', bonusT0Weeks: 4, bonusN0: 7, bonusB0: 100, bonusL: 300, bonusPerSeeding: 1, bonusMaxSeeding: 7,
  },
  {
    id: 'sp-2', name: '开源镜像站', match: 'open-mirror.net', trackers: ['open-mirror.net', 'mirror.open-mirror.net'],
    minSeedDays: 3, minRatio: 1, hrSeedHours: 0, budgetGb: 80, enabled: true,
    bonusEngine: 'manual', bonusManualPerHour: 42, bonusManualAt: NOW - 3 * DAY,
  },
  { id: 'sp-3', name: '综合站', match: 'public.pushep.com', trackers: ['public.pushep.com'], minSeedDays: 0, minRatio: 0, hrSeedHours: 0, budgetGb: 0, enabled: true, bonusEngine: 'none' },
]

// —— 保种契约（①）——
let contracts: Record<string, PTContract> = {
  'aa11bb22cc33dd44ee55ff667788990011223344': { hash: 'aa11bb22cc33dd44ee55ff667788990011223344', until: NOW + 3 * DAY, note: '站庆活动要求', createdAt: NOW - 27 * DAY },
  'ff00ee11dd22cc33bb44aa556677889900112233': { hash: 'ff00ee11dd22cc33bb44aa556677889900112233', until: NOW - 2 * DAY, note: '', createdAt: NOW - 40 * DAY },
}

function ref(r: Partial<PTTorrentRef> & Pick<PTTorrentRef, 'id' | 'name' | 'hash' | 'site' | 'size'>): PTTorrentRef {
  return {
    serverName: 'qBittorrent',
    kind: 'qbittorrent',
    seedDays: 30,
    ratio: 1.5,
    uploaded30d: 0,
    efficiency: 0,
    score: 50,
    lastUpload: NOW - DAY,
    status: 'seeding',
    labels: [],
    hrRisk: false,
    hrDeadline: 0,
    releaseAt: 0,
    releaseReason: 'unknown',
    // 上传量只报实测增量：演示数据是「已采样满 30 天」的状态
    windowDays: 30,
    // v3：稀缺度 / 释放安全 / 时魔 / 年龄
    seeders: 24,
    leechers: 3,
    scarcity: 11,
    swarm: 'normal',
    safeToRelease: false,
    releaseNote: '义务未满足',
    ageDays: 40,
    ageSource: 'client',
    bonusPerHour: 0,
    bonusPerGb: 0,
    // 没配口径 = none（不是 0）：界面靠这个键区分「没录」与「该站本来没有」
    bonusMethodKey: 'none',
    idleDays: 0,
    uploadedToday: 0,
    todayQuality: 'exact',
    invalidSeed: false,
    hasContract: false,
    contractUntil: 0,
    contractDaysLeft: 0,
    contractBreach: false,
    ...r,
  }
}

// 六颗种子覆盖：高/低效率、僵尸、心跳正常、无效做种、契约将到期/已过期、超预算站点
const rows: PTTorrentRef[] = [
  ref({
    id: 1, name: 'Dune.Part.Two.2024.2160p.WEB-DL', hash: 'aa11bb22cc33dd44ee55ff667788990011223344',
    site: '影音之家', size: 62 * GB, seedDays: 12.4, ratio: 2.31, uploaded30d: 480 * GB,
    efficiency: 24.6, score: 88, status: 'seeding', labels: ['video', 'hd'],
    idleDays: 0, uploadedToday: 3.8 * GB, todayQuality: 'exact',
    releaseAt: NOW + 21 * DAY, releaseReason: 'min_days',
    hasContract: true, contractUntil: NOW + 3 * DAY, contractDaysLeft: 3,
    // NPHP 公式复刻：单个种子 = 删掉这个种子损失的时魔（精确差值）
    bonusPerHour: 39.4, bonusPerGb: 0.635, bonusMethodKey: 'nexusphp',
    bonusMethod: '估算 · 删掉这个种子损失 39.4/h（口径：NPHP atan；精确差值）',
  }),
  ref({
    id: 2, name: 'The.Wire.S01.1080p.BluRay', hash: 'bb22cc33dd44ee55ff6677889900112233445566',
    site: '影音之家', size: 38 * GB, seedDays: 96, ratio: 3.42, uploaded30d: 120 * GB,
    efficiency: 3.2, score: 62, status: 'seeding', labels: ['video'], hrRisk: true,
    hrDeadline: NOW + 9 * HOUR, idleDays: 1, uploadedToday: 120 * 1024 * 1024, todayQuality: 'exact',
    releaseAt: NOW + 9 * HOUR, releaseReason: 'hr',
    // 老种周龄乘子已顶满，删种损失接近全部 A 贡献（NPHP 公式性质：老种体积乘子线性）
    bonusPerHour: 38, bonusPerGb: 1, bonusMethodKey: 'nexusphp',
    bonusMethod: '估算 · 删掉这个种子损失 38/h（口径：NPHP atan；精确差值）',
  }),
  ref({
    id: 3, name: 'LibreOffice.Help.Docs.All.Langs', hash: 'ff00ee11dd22cc33bb44aa556677889900112233',
    site: '开源镜像站', size: 1.9 * GB, seedDays: 140, ratio: 1.02, uploaded30d: 2 * GB,
    efficiency: 0.4, score: 30, status: 'seeding', labels: ['docs'],
    idleDays: 63, uploadedToday: 0, todayQuality: 'unknown',
    releaseAt: NOW - 20 * DAY, releaseReason: 'ratio',
    hasContract: true, contractUntil: NOW - 2 * DAY, contractDaysLeft: -2, contractBreach: true,
    // 抄录档：42/h 是站点侧读数，本站做种 7.7GB → 5.45 点/GB·h
    bonusPerHour: 42, bonusPerGb: 5.45, bonusMethodKey: 'site',
    bonusMethod: '录入 · 站点时魔（42/h ÷ 本站在做种体积）',
  }),
  ref({
    id: 4, name: 'Vintage.Film.Collection.Remastered', hash: 'cc33dd44ee55ff66778899001122334455667788',
    site: '影音之家', size: 148 * GB, seedDays: 210, ratio: 0.42, uploaded30d: 0,
    efficiency: 0, score: 8, status: 'paused', labels: ['video'],
    idleDays: 88, uploadedToday: 0, todayQuality: 'rollback',
    invalidSeed: true, invalidReason: 'Torrent not registered with this tracker',
    bonusPerHour: 148, bonusPerGb: 1, bonusMethodKey: 'nexusphp',
    bonusMethod: '估算 · 删掉这个种子损失 148/h（口径：NPHP atan；精确差值）',
  }),
  ref({
    id: 5, name: 'ubuntu-24.04.1-desktop-amd64.iso', hash: 'dd44ee55ff6677889900112233445566778899aa',
    site: '开源镜像站', size: 5.8 * GB, seedDays: 5.2, ratio: 5.1, uploaded30d: 210 * GB,
    efficiency: 36.2, score: 96, status: 'seeding', labels: ['linux', 'iso'],
    idleDays: 0, uploadedToday: 7.2 * GB, todayQuality: 'exact',
    releaseAt: NOW - 2 * DAY, releaseReason: 'min_days',
    bonusPerHour: 42, bonusPerGb: 5.45, bonusMethodKey: 'site',
    bonusMethod: '录入 · 站点时魔（42/h ÷ 本站在做种体积）',
  }),
  ref({
    id: 6, name: 'KDE.Plasma.Wallpapers.Pack', hash: 'ee55ff6677889900112233445566778899aabb',
    site: '综合站', size: 0.96 * GB, seedDays: 8, ratio: 0.9, uploaded30d: 1.2 * GB,
    efficiency: 1.2, score: 34, status: 'seeding', labels: ['wallpapers'],
    idleDays: 4, uploadedToday: 8 * 1024 * 1024, todayQuality: 'partial',
    serverName: 'Transmission', kind: 'transmission',
  }),
]

function siteSizes() {
  const m = new Map<string, { count: number; size: number }>()
  for (const r of rows) {
    const cur = m.get(r.site) ?? { count: 0, size: 0 }
    cur.count++
    cur.size += r.size
    m.set(r.site, cur)
  }
  return Array.from(m, ([site, v]) => ({ site, ...v }))
}

function siteStatOf(site: string) {
  const list = rows.filter((r) => r.site === site)
  const size = list.reduce((a, r) => a + r.size, 0)
  const up30 = list.reduce((a, r) => a + r.uploaded30d, 0)
  const profile = profiles.find((p) => p.name === site)
  const budgetBytes = profile && profile.budgetGb > 0 ? profile.budgetGb * GB : 0
  // 影音之家故意超预算，用来演示⑦的标记与告警
  const over = site === '影音之家'
  // 时魔列与后端同口径：配了口径的站给「实际每小时」，该站没有时魔（nexusphp/manual/none
  // 三档各一个示例）就留空显示「—」——演示里也要能看出这一列在不同站不是同一个东西
  const bonus =
    profile?.bonusEngine === 'manual'
      ? { bonusSet: true, bonusPerHour: profile.bonusManualPerHour ?? 0, bonusCapPerHour: 0, bonusEngine: 'manual' }
      : profile?.bonusEngine === 'none'
        ? {}
        : { bonusSet: true, bonusPerHour: Math.round(107 * 0.83 * 10) / 10, bonusCapPerHour: 107, bonusEngine: 'nexusphp' }
  return {
    site,
    count: list.length,
    size,
    uploaded30d: up30,
    // 对照关系跟着站点分布行一起给：名字下面那行 announce 域名就是它
    trackers: profile?.trackers ?? [],
    ratio: size > 0 ? Math.round((up30 / size) * 100) / 100 : 0,
    budgetBytes: over ? 100 * GB : budgetBytes,
    overBudget: over,
    uploadedToday: list.reduce((a, r) => a + r.uploadedToday, 0),
    todayQuality: (list.some((r) => r.todayQuality !== 'exact') ? 'partial' : 'exact') as PTTorrentRef['todayQuality'],
    ...bonus,
  }
}

export function ptOverview(): PTOverview {
  const totalSize = rows.reduce((a, r) => a + r.size, 0)
  const uploaded30d = rows.reduce((a, r) => a + r.uploaded30d, 0)
  const eff = rows.filter((r) => r.size > 0)
  return {
    torrentCount: rows.length,
    seedCount: rows.filter((r) => r.status === 'seeding').length,
    totalSize,
    uploaded30d,
    avgEfficiency: Math.round((eff.reduce((a, r) => a + r.efficiency, 0) / eff.length) * 10) / 10,
    hrRiskCount: rows.filter((r) => r.hrRisk).length,
    readyCount: 2,
    readyBytes: 7.7 * GB,
    vaultCount: 3,
    vaultBytes: 12.4 * GB,
    groupCount: 2,
    // 演示数据：只有一组能证明是真重复，可省 5.8GB；另一组是跨机无法判定
    reclaimableBytes: 5.8 * GB,
    sharedGroups: 0,
    sites: ['影音之家', '开源镜像站', '综合站'].map(siteStatOf),
    upcoming: [
      { date: dayKey(1), count: 1, bytes: 62 * GB },
      { date: dayKey(21), count: 1, bytes: 38 * GB },
    ],
    generatedAt: NOW,
    coverage: { days: 30, from: dayKey(-30), to: dayKey(0), lastSample: NOW - 60, full: true },
    // v3：磁盘余量与稀缺汇总（演示数据给出「空间充足、但有几颗在兜底」的形态）
    disk: { path: '/volume1/video', freeBytes: 880 * GB, totalBytes: 2000 * GB, usedPercent: 56, lowSpace: false, targetFreeGb: 100 },
    scarcity: { scarceCount: 1, scarceBytes: 2 * GB, unknownCount: 0 },
    // 头条是各配置站「实际每小时」的合计；上限与 ΣA 对账在 sites 明细里，供提示行展示
    bonusCap: {
      perHour: 107,
      configured: true,
      bestSite: '影音之家',
      engine: 'nexusphp',
      configCount: 2,
      totalPerHour: 107 * 0.83 + 96,
      sites: [
        { site: '影音之家', engine: 'nexusphp', perHour: 107 * 0.83, capPerHour: 107, localSumA: 640, count: 28, observedA: 758.9, verified: true },
        { site: '综合站', engine: 'nexusphp', perHour: 96, capPerHour: 150, localSumA: 895, count: 24, verified: false },
      ],
    },
    // 上传量列的天数取各行最大值（与后端同口径）
    windowDays: Math.max(...rows.map((r) => r.windowDays)),
    idleCount: rows.filter((r) => r.idleDays >= 7).length,
    idleBytes: rows.filter((r) => r.idleDays >= 7).reduce((a, r) => a + r.size, 0),
    invalidCount: rows.filter((r) => r.invalidSeed).length,
    invalidBytes: rows.filter((r) => r.invalidSeed).reduce((a, r) => a + r.size, 0),
    contractCount: rows.filter((r) => r.hasContract).length,
    contractBreach: rows.filter((r) => r.contractBreach).length,
    contractDueCount: rows.filter((r) => r.hasContract && !r.contractBreach && r.contractDaysLeft <= 7).length,
    contractDueBytes: rows.filter((r) => r.hasContract && !r.contractBreach && r.contractDaysLeft <= 7).reduce((a, r) => a + r.size, 0),
    overBudgetCount: 1,
    overBudgetBytes: 148 * GB,
    uploadedToday: rows.reduce((a, r) => a + r.uploadedToday, 0),
    todayQuality: 'partial',
    todayNote: `相对 ${dayKey(-1)}：部分种子当日新加或未被采到，合计偏小`,
    warnings: [
      '1 个种子的站点已判为未注册（站点已删种），占 148 GB',
      '2 个种子连续 7 天以上没有上传增长，占 150 GB',
      '1 个种子的保种契约已过期未解除',
      '1 个站点超出保种预算，合计超出 148 GB',
    ],
  }
}

export function ptLedger(): PTLedger {
  const sorted = [...rows].sort((a, b) => b.score - a.score)
  const eff = rows.filter((r) => r.size > 0)
  return {
    rows: sorted,
    totals: {
      count: rows.length,
      size: rows.reduce((a, r) => a + r.size, 0),
      uploaded30d: rows.reduce((a, r) => a + r.uploaded30d, 0),
      avgEfficiency: Math.round((eff.reduce((a, r) => a + r.efficiency, 0) / eff.length) * 10) / 10,
      zeroUpload: rows.filter((r) => r.windowDays > 0 && r.uploaded30d <= 0).length,
      windowDays: 30,
      idleCount: rows.filter((r) => r.idleDays >= 7).length,
      invalidCount: rows.filter((r) => r.invalidSeed).length,
      contractBreach: rows.filter((r) => r.contractBreach).length,
    },
    sites: siteSizes(),
  }
}

export function ptCalendar(month?: string): PTCalendar {
  const m = month ?? new Date(NOW * 1000).toISOString().slice(0, 7)
  const ready = rows.filter((r) => r.releaseAt > 0 && r.releaseAt <= NOW)
  const soon = rows.filter((r) => r.releaseAt > NOW)
  const dayOf = (r: PTTorrentRef) => new Date(r.releaseAt * 1000).toISOString().slice(0, 10)
  return {
    month: m,
    days: [
      ...ready.map((r) => ({ date: dayOf(r), count: 0, bytes: 0, ready: true, hrRisk: 0, contractDue: 0, torrents: [] as never[] })),
      ...soon.map((r) => ({ date: dayOf(r), count: 1, bytes: r.size, ready: false, hrRisk: r.hrRisk ? 1 : 0, contractDue: 0, torrents: [{ id: r.id, name: r.name, site: r.site, size: r.size, seedDays: r.seedDays, hrRisk: r.hrRisk, releaseAt: r.releaseAt, reason: r.releaseReason }] })),
    ].reduce<PTCalendar['days']>((acc, d) => {
      const hit = acc.find((x) => x.date === d.date)
      if (hit) { hit.count += d.count; hit.bytes += d.bytes; hit.hrRisk += d.hrRisk; hit.torrents.push(...d.torrents) }
      else acc.push(d)
      return acc
    }, []),
    unknown: { count: 0, bytes: 0 },
    summary: {
      todayBytes: ready.reduce((a, r) => a + r.size, 0),
      weekBytes: 0,
      monthBytes: rows.reduce((a, r) => a + r.size, 0),
      hrCount: rows.filter((r) => r.hrRisk).length,
      contractDue: rows.filter((r) => r.hasContract && !r.contractBreach).length,
      contractBreach: rows.filter((r) => r.contractBreach).length,
    },
  }
}

const vaultEntries: PTVaultEntry[] = [
  { id: 'v1', hash: '1122334455667788990011223344556677889900', name: 'Interstellar.2014.2160p.REMUX', site: '影音之家', size: 92 * GB, deletedAt: NOW - 6 * DAY, seedDays: 180, ratio: 4.2, uploadedEver: 386 * GB, labels: ['video', '4k'], serverName: 'qBittorrent', kind: 'qbittorrent', savePath: '/volume1/video', hasTorrent: false, canRevive: true },
  { id: 'v2', hash: '2233445566778899001122334455667788990011', name: 'debian-12.5.0-amd64-DVD-1.iso', site: '开源镜像站', size: 4.7 * GB, deletedAt: NOW - 15 * DAY, seedDays: 60, ratio: 3.05, uploadedEver: 14 * GB, labels: ['iso'], serverName: 'qBittorrent', kind: 'qbittorrent', savePath: '/downloads', hasTorrent: false, canRevive: true },
  { id: 'v3', hash: '3344556677889900112233445566778899001122', name: 'Blender.Foundation.Sintel.4K', site: '综合站', size: 12.5 * GB, deletedAt: NOW - 40 * DAY, seedDays: 210, ratio: 1.02, uploadedEver: 12.8 * GB, labels: ['video'], serverName: 'Transmission', kind: 'transmission', savePath: '/volume1/video', hasTorrent: false, canRevive: true },
]

export function ptVault(q?: string): PTVaultList {
  const query = (q ?? '').trim().toLowerCase()
  const entries = query
    ? vaultEntries.filter((e) => `${e.name} ${e.hash} ${e.site}`.toLowerCase().includes(query))
    : vaultEntries
  return { entries, total: entries.length, bytes: entries.reduce((a, e) => a + e.size, 0) }
}

export function ptVaultDetail(id: string): PTVaultDetail | null {
  const entry = vaultEntries.find((e) => e.id === id)
  if (!entry) return null
  return {
    entry,
    files: [
      { name: `${entry.name}.mkv`, size: entry.size - 20 * 1024 * 1024 },
      { name: 'sample.mkv', size: 8 * 1024 * 1024 },
      { name: 'poster.jpg', size: 12 * 1024 * 1024 },
    ],
  }
}

export function ptMatrix(): PTMatrix {
  return {
    groups: [
      {
        key: 'dune part two 2024 2160p web dl',
        name: 'Dune.Part.Two.2024.2160p.WEB-DL',
        size: 62 * GB,
        totalBytes: 130 * GB,
        // 跨下载器、体积也不同：演示「无法判断」这一档（不给可省数字）
        reclaimableBytes: 0,
        verdict: 'unknown',
        sites: ['影音之家', '综合站'],
        sameDownloader: false,
        multiServer: true,
        copies: [
          { id: 1, site: '影音之家', serverName: 'qBittorrent', kind: 'qbittorrent', status: 'seeding', size: 62 * GB, uploaded: 480 * GB, labels: ['video'] },
          { id: 9, site: '综合站', serverName: 'Transmission', kind: 'transmission', status: 'seeding', size: 68 * GB, uploaded: 96 * GB, labels: ['video'] },
        ],
      },
      {
        key: 'ubuntu 24 04 1 desktop amd64 iso',
        name: 'ubuntu-24.04.1-desktop-amd64.iso',
        size: 5.8 * GB,
        totalBytes: 11.6 * GB,
        // 同一台下载器里两条不同路径 → 真重复，这是唯一能给「可省」的情形
        reclaimableBytes: 5.8 * GB,
        verdict: 'duplicate',
        sites: ['开源镜像站'],
        sameDownloader: true,
        multiServer: false,
        copies: [
          { id: 5, site: '开源镜像站', serverName: 'qBittorrent', kind: 'qbittorrent', status: 'seeding', size: 5.8 * GB, uploaded: 210 * GB, labels: ['linux'] },
          { id: 10, site: '开源镜像站', serverName: 'qBittorrent', kind: 'qbittorrent', status: 'paused', size: 5.8 * GB, uploaded: 0, labels: ['linux'] },
        ],
      },
    ],
    summary: { groups: 2, reclaimableBytes: 5.8 * GB, sharedGroups: 0 },
  }
}

export function ptSites(): PTSitesResponse {
  return {
    profiles: [...profiles],
    detected: [
      { site: '影音之家', count: 3 },
      { site: '开源镜像站', count: 2 },
      { site: '综合站', count: 1 },
    ],
  }
}

export function ptSaveSite(p: PTSiteProfile): PTSiteProfile {
  const saved = { ...p, id: p.id || `sp-${Date.now()}` }
  const i = profiles.findIndex((x) => x.id === saved.id)
  if (i >= 0) profiles[i] = saved
  else profiles = [...profiles, saved]
  return saved
}

export function ptDeleteSite(id: string): boolean {
  const before = profiles.length
  profiles = profiles.filter((p) => p.id !== id)
  return profiles.length < before
}

// —— 站点对照（tracker 主机 ↔ 站点）——
// 演示里给出两个域名属于同一个站的例子（影音之家 / 开源镜像站），
// 再加一个「观察到但没站认领」的主机，用来演示绑定流程。
const OBSERVED_ORPHANS = ['mirror-edge.net']

export function ptSiteRegistry(): PTSiteRegistry {
  const countOf = (site: string) => rows.filter((r) => r.site === site).length
  const sizeOf = (site: string) => rows.filter((r) => r.site === site).reduce((n, r) => n + r.size, 0)
  const sites: PTSiteRegistryRow[] = profiles.map((p) => {
    const count = countOf(p.name)
    return {
      site: p.name,
      profileId: p.id,
      match: p.match,
      hasRule: true,
      trackers: (p.trackers ?? []).map((host) => ({ host, count, source: 'both' as const })),
      count,
      size: sizeOf(p.name),
    }
  })
  // 没被任何规则登记的主机才算「待归属」：绑定之后它就该从这一段消失
  const claimed = new Set(profiles.flatMap((p) => (p.trackers ?? []).map((t) => t.toLowerCase())))
  const unassigned = OBSERVED_ORPHANS.filter((host) => !claimed.has(host.toLowerCase())).map((host) => ({
    host,
    count: 1,
    source: 'observed' as const,
  }))
  for (const tr of unassigned) {
    sites.push({ site: tr.host, hasRule: false, trackers: [tr], count: tr.count, size: 6 * GB })
  }
  return {
    sites,
    unassigned,
    generatedAt: NOW,
    note: '演示数据：真实实现按当前种子列表推断归属，绑定只写站点规则的域名清单。',
  }
}

export function ptBindTracker(site: string, host: string): PTSiteProfile {
  const name = site.trim()
  const h = host.trim().toLowerCase()
  let p = profiles.find((x) => x.name.toLowerCase() === name.toLowerCase())
  if (!p) {
    p = { id: `sp-${Date.now()}`, name, match: name.toLowerCase(), trackers: [], minSeedDays: 0, minRatio: 0, hrSeedHours: 0, budgetGb: 0, enabled: true }
    profiles = [...profiles, p]
  }
  if (!(p.trackers ?? []).some((t) => t.toLowerCase() === h)) p.trackers = [...(p.trackers ?? []), h]
  return p
}

export function ptUnbindTracker(site: string, host: string): PTSiteProfile {
  const h = host.trim().toLowerCase()
  const p = profiles.find((x) => x.name.toLowerCase() === site.trim().toLowerCase()) ?? profiles[0]
  p.trackers = (p.trackers ?? []).filter((t) => t.toLowerCase() !== h)
  return p
}

export function ptSetContract(req: PTContractRequest): PTContract {
  const c: PTContract = {
    hash: req.hash.toLowerCase(),
    until: req.days && req.days > 0 ? NOW + req.days * DAY : (req.until ?? NOW + 30 * DAY),
    note: req.note ?? '',
    createdAt: NOW,
  }
  contracts = { ...contracts, [c.hash]: c }
  const row = rows.find((r) => r.hash === c.hash)
  if (row) {
    row.hasContract = true
    row.contractUntil = c.until
    row.contractDaysLeft = Math.floor((c.until - NOW) / DAY)
    row.contractBreach = row.contractDaysLeft < 0
  }
  return c
}

export function ptDeleteContract(hash: string): boolean {
  const key = hash.toLowerCase()
  const existed = key in contracts
  const { [key]: _drop, ...rest } = contracts
  contracts = rest
  const row = rows.find((r) => r.hash === key)
  if (row) {
    row.hasContract = false
    row.contractUntil = 0
    row.contractDaysLeft = 0
    row.contractBreach = false
  }
  return existed
}

/** 站点分布是只读视图，这里没有额外需要模拟的写操作 */
export function ptSample(): { sampled: boolean; count: number } {
  return { sampled: true, count: rows.length }
}

/**
 * 站点刷流看板：与真实后端同构的「站点 × 自然日」实测增量。
 * 口径也照抄后端：头几格 deliberately 没有基线（Known=false），
 * 只有影音之家有两条站点快照，所以只有它算得出放大系数。
 */
export function ptFarm(days: number, end = NOW): PTFarmReport {
  const n = Math.min(30, Math.max(1, days))
  const missing = Math.min(2, Math.max(0, n - 2))
  const series = Array.from({ length: n }, (_, i) => dayKeyAt(end, -(n - 1 - i)))
  const spec: Array<{ site: string; base: number; size: number; count: number; promo?: number }> = [
    { site: '影音之家', base: 24, size: 420 * GB, count: 34, promo: 2 },
    { site: '开源镜像站', base: 9, size: 190 * GB, count: 21 },
    { site: '综合站', base: 3, size: 60 * GB, count: 8 },
  ]
  const sites: PTSiteFarm[] = spec.map((s, si) => {
    const list: PTFarmDay[] = series.map((date, i) => {
      // 前几格演示「缺可比基线」：画空档，不画 0
      if (i < missing) return { date, up: 0, down: 0, known: false, downKnown: false }
      const wave = 0.55 + ((i * 7 + si * 3) % 11) / 11
      const up = Math.round(s.base * GB * wave)
      return { date, up, down: Math.round(up * 0.18), known: true, downKnown: true }
    })
    const uploaded = list.reduce((a, d) => a + d.up, 0)
    const downloaded = list.reduce((a, d) => a + d.down, 0)
    const knownDays = list.filter((d) => d.known).length
    const promoDetail = s.promo
      ? {
          siteUploadedFrom: Math.round(uploaded * 0.5),
          siteUploadedTo: Math.round(uploaded * (s.promo + 0.5)),
          siteDelta: Math.round(uploaded * s.promo),
          localDelta: uploaded,
          fromAt: end - (n - 1) * DAY,
          toAt: end,
          spanDays: Math.max(1, n - 1),
          localDays: knownDays,
        }
      : undefined
    return {
      site: s.site,
      days: list,
      uploaded,
      downloaded,
      knownDays,
      downDays: knownDays,
      dailyUpload: knownDays > 0 ? uploaded / knownDays : 0,
      coverage: knownDays / n,
      count: s.count,
      size: s.size,
      siteUploadedSet: true,
      siteUploaded: s.site ? uploaded * (s.promo ?? 1) : 0,
      siteDownloaded: Math.round(downloaded * 0.4),
      siteRatio: 3.4,
      siteAt: end - 2 * HOUR,
      promo: s.promo,
      promoDays: s.promo ? 6 : 0,
      promoNote: s.promo ? undefined : '至少登记两条带上传量的站点快照，才能算放大系数',
      promoDetail,
      top: [
        { hash: `${si}aa11bb22cc33dd44ee55ff6677889900`, name: '演示剧集 S01 1080p', size: 46 * GB, uploaded: Math.round(uploaded * 0.46), downloaded: 0, efficiency: 2.31, deleted: false },
        { hash: `${si}bb22cc33dd44ee55ff6677889900aa11`, name: '演示电影 2160p HDR', size: 78 * GB, uploaded: Math.round(uploaded * 0.31), downloaded: 0, efficiency: 1.42, deleted: false },
        { hash: `${si}cc33dd44ee55ff6677889900aa11bb22`, name: '演示纪录片合集', size: 120 * GB, uploaded: Math.round(uploaded * 0.12), downloaded: 0, efficiency: 0.63, deleted: si === 2 },
      ],
    }
  })
  const totals = sites.reduce(
    (acc, s) => ({
      uploaded: acc.uploaded + s.uploaded,
      downloaded: acc.downloaded + s.downloaded,
      dailyUpload: acc.dailyUpload + s.dailyUpload,
      knownDays: Math.max(acc.knownDays, s.knownDays),
      count: acc.count + s.count,
      size: acc.size + s.size,
    }),
    { uploaded: 0, downloaded: 0, dailyUpload: 0, knownDays: 0, count: 0, size: 0 },
  )
  return {
    days: n,
    from: series[0],
    to: series[n - 1],
    series,
    sites,
    totals,
    coverage: { days: n, from: series[0], to: series[n - 1], lastSample: end - 30, full: n >= 30 },
    expectedDays: n,
    sampledDays: n - missing,
    coverageRatio: (n - missing) / n,
    sampleGaps: series.slice(0, missing),
    note: '只统计本地采样实测增量（不是站点统计）；站点侧数字来自手工快照，放大系数按日粒度近似',
  }
}

// —— 站点快照与考核（演示模式同样支持新增/编辑/删除/导入导出）——
let demoSnapshots: PTSnapshot[] = [
  { id: 'demo-snap-1', site: '影音之家', at: NOW - 7 * DAY, uploaded: 1.2 * 1024 * GB, hasUploaded: true, downloaded: 0.2 * 1024 * GB, ratio: 3.1, bonus: 82000, levelName: 'Elite', seedingCount: 34, seedingSize: 420 * GB },
  { id: 'demo-snap-2', site: '影音之家', at: NOW - DAY, uploaded: 1.8 * 1024 * GB, hasUploaded: true, downloaded: 0.3 * 1024 * GB, ratio: 3.4, bonus: 91400, levelName: 'Elite', seedingCount: 36, seedingSize: 440 * GB, hnrUnsatisfied: 1 },
  { id: 'demo-snap-3', site: '开源镜像站', at: NOW - 2 * DAY, uploaded: 180 * GB, hasUploaded: true, ratio: 2.2, bonus: 4200, levelName: 'Member', seedingCount: 21, seedingSize: 190 * GB },
] as PTSnapshot[]

export function ptSnapshots(): PTSnapshots {
  return { items: [...demoSnapshots], diff: [] }
}

export function ptAddSnapshot(body: Partial<PTSnapshot> & { site: string }): PTSnapshot {
  const snap: PTSnapshot = {
    ...body,
    id: `demo-snap-${Date.now()}`,
    site: body.site,
    at: body.at ?? NOW,
    hasUploaded: body.uploaded !== undefined || body.hasUploaded,
  }
  if ((snap.uploaded ?? 0) > 0) snap.hasUploaded = true
  demoSnapshots = [snap, ...demoSnapshots]
  return snap
}

export function ptUpdateSnapshot(id: string, body: Partial<PTSnapshot> & { site: string }): PTSnapshot | null {
  const i = demoSnapshots.findIndex((s) => s.id === id)
  if (i < 0) return null
  const saved = { ...demoSnapshots[i], ...body, id }
  if ((saved.uploaded ?? 0) > 0) saved.hasUploaded = true
  demoSnapshots[i] = saved
  return saved
}

export function ptDeleteSnapshot(id: string): boolean {
  const before = demoSnapshots.length
  demoSnapshots = demoSnapshots.filter((s) => s.id !== id)
  return demoSnapshots.length < before
}

export function ptClearSiteSnapshots(site: string): boolean {
  const before = demoSnapshots.length
  demoSnapshots = demoSnapshots.filter((s) => s.site !== site)
  return demoSnapshots.length < before
}

export function ptImportSnapshots(items: PTSnapshot[]): number {
  items.forEach((it, i) => demoSnapshots.push({
    ...it,
    id: `demo-import-${Date.now()}-${i}`,
    hasUploaded: it.hasUploaded || (it.uploaded ?? 0) > 0,
  }))
  return items.length
}

let demoExams: PTExam[] = [
  { site: '影音之家', name: '月末保号考核', deadline: NOW + 5 * DAY, minRatio: 1.2, minUploadGb: 800, minSeedingSizeGb: 400 },
  { site: '开源镜像站', name: '新手考核', deadline: NOW + 2 * DAY, minRatio: 1, minUploadGb: 200, minSeedingSizeGb: 150 },
]

export function ptExams(): PTExams {
  const items = demoExams.map((e) => {
    const met: string[] = []
    const missing: string[] = []
    if (e.minRatio) (3.4 >= e.minRatio ? met : missing).push('分享率')
    if (e.minUploadGb) (1600 >= e.minUploadGb ? met : missing).push('上传量')
    if (e.minSeedingSizeGb) (420 >= e.minSeedingSizeGb ? met : missing).push('做种体积')
    return {
      ...e,
      lowerBound: true,
      note: '本地累计为站点统计的下界（演示数据）',
      progress: {
        localUploadGb: 1600,
        localSeedingSizeGb: 420,
        localRatio: 3.4,
        daysLeft: e.deadline ? (e.deadline - NOW) / DAY : 0,
        met,
        missing,
      },
    }
  })
  return {
    items,
    alerts: items
      .filter((e) => e.progress.missing.length > 0 && e.progress.daysLeft <= 7)
      .map((e) => ({
        level: e.progress.daysLeft <= 3 ? ('critical' as const) : ('warning' as const),
        site: e.site,
        title: '考核进度提醒',
        detail: `距离截止约 ${Math.max(0, Math.ceil(e.progress.daysLeft))} 天，仍有未达标项：${e.progress.missing.join('、')}`,
      })),
  }
}

export function ptSaveExam(e: PTExam): PTExam {
  const i = demoExams.findIndex((x) => x.site === e.site)
  if (i >= 0) demoExams[i] = e
  else demoExams = [...demoExams, e]
  return e
}

export function ptDeleteExam(site: string): boolean {
  const before = demoExams.length
  demoExams = demoExams.filter((e) => e.site !== site)
  return demoExams.length < before
}

let demoSettings: PTSettings = { scarceSeeders: 10, releaseTargetFreeGb: 50 }

export function ptSettings(): PTSettings {
  return { ...demoSettings }
}

export function ptSaveSettings(s: PTSettings): PTSettings {
  demoSettings = s
  return s
}
