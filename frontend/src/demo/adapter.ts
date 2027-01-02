import type { AxiosAdapter, AxiosResponse, InternalAxiosRequestConfig } from 'axios'
import type { ApiResponse } from '@/types'
import {
  addTorrent,
  autoMoveAll,
  autoMoveRemove,
  autoMoveSave,
  demoSettings,
  findTorrent,
  freeSpace,
  getSession,
  listTorrents,
  moveTorrent,
  pauseAll,
  peersGeo,
  queueMove,
  removeTorrents,
  renameTorrent,
  seedPolicyAll,
  seedPolicyClearLogs,
  seedPolicyRemove,
  seedPolicyReset,
  seedPolicyRun,
  seedPolicySave,
  seedPolicySaveGuard,
  serverList,
  serverRemove,
  serverSave,
  serverSession,
  serverSwitch,
  serverFreeSpace,
  sessionStats,
  speedPolicyAll,
  speedPolicyRemove,
  speedPolicyRun,
  speedPolicySave,
  speedPolicySaveGuard,
  startAll,
  startTorrent,
  stopTorrent,
  torrentDetail,
  torrentSites,
  updateDemoSettings,
  updateSession,
  updateTorrent,
  verifyTorrent,
  APP_VERSION,
} from './state'
import {
  ptCalendar,
  ptAddSnapshot,
  ptClearSiteSnapshots,
  ptDeleteExam,
  ptDeleteContract,
  ptDeleteSite,
  ptDeleteSnapshot,
  ptExams,
  ptFarm,
  ptImportSnapshots,
  ptLedger,
  ptMatrix,
  ptOverview,
  ptSample,
  ptSaveExam,
  ptSaveSite,
  ptSaveSettings,
  ptSetContract,
  ptSettings,
  ptSnapshots,
  ptSites,
  ptSiteRegistry,
  ptBindTracker,
  ptUnbindTracker,
  ptUpdateSnapshot,
  ptVault,
  ptVaultDetail,
} from './pt'
import { trafficHistory } from './traffic'
import {
  demoLogsClear,
  demoLogsList,
  demoClawBotLogout,
  demoClawBotQRCode,
  demoClawBotStatus,
  demoDingTalkAuthLogout,
  demoDingTalkAuthQRCode,
  demoDingTalkAuthStatus,
  demoFeishuAuthLogout,
  demoFeishuAuthQRCode,
  demoFeishuAuthStatus,
  demoQQBotLogout,
  demoQQBotQRCode,
  demoQQBotStatus,
  demoNotifyClear,
  demoNotifyDelete,
  demoNotifyList,
  demoNotifyMarkAllRead,
  demoNotifySaveSettings,
  demoNotifySetRead,
  demoNotifySettings,
  demoNotifySummary,
  demoNotifyTest,
  demoNotifyTestChannel,
} from './notify'

// 演示模式 axios adapter：全部 /api 请求在浏览器内应答，无需真实后端。
// 未覆盖的接口返回 code!=0，由 request() 统一弹错

const wait = (ms: number) => new Promise<void>((r) => setTimeout(r, ms))

function respond(config: InternalAxiosRequestConfig, data?: unknown): AxiosResponse<ApiResponse> {
  return { data: { code: 0, message: '', data: data ?? null }, status: 200, statusText: 'OK', headers: {}, config }
}

function fail(config: InternalAxiosRequestConfig, message: string): AxiosResponse<ApiResponse> {
  return { data: { code: 1, message, data: null }, status: 200, statusText: 'OK', headers: {}, config }
}

function formDataToObject(data: FormData): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  data.forEach((value, key) => { out[key] = value })
  return out
}

function parseLabels(v: unknown): string[] | undefined {
  if (Array.isArray(v)) return v.map(String)
  if (typeof v === 'string' && v.trim()) return v.split(',').map((s) => s.trim()).filter(Boolean)
  return undefined
}

function num(v: unknown): number | undefined {
  const n = Number(v)
  return Number.isFinite(n) ? n : undefined
}

export const demoAdapter: AxiosAdapter = async (config) => {
  await wait(50 + Math.random() * 100)
  const method = (config.method ?? 'get').toLowerCase()
  const url = (config.url ?? '').split('?')[0].replace(/\/+$/, '') || '/'
  let body: Record<string, unknown> = {}
  if (config.data instanceof FormData) {
    body = formDataToObject(config.data)
  } else if (typeof config.data === 'string') {
    try { body = JSON.parse(config.data) as Record<string, unknown> } catch { body = {} }
  } else if (config.data && typeof config.data === 'object') {
    body = config.data as Record<string, unknown>
  }
  const params = (config.params ?? {}) as Record<string, unknown>
  const ids = (v: unknown): number[] => (Array.isArray(v) ? v.map(Number) : []).filter((n) => Number.isFinite(n))

  // —— 种子 ——
  if (url === '/torrents' && method === 'get') return respond(config, listTorrents())
  if (url === '/torrents/sites' && method === 'get') return respond(config, torrentSites())
  if (url === '/torrents/add' && method === 'post') {
    const file = body.file as { name?: string } | undefined
    return respond(config, {
      id: addTorrent({
        url: body.url as string | undefined,
        path: body.path as string | undefined,
        name: file?.name,
        downloadDir: body.downloadDir as string | undefined,
        paused: body.paused === true || body.paused === 'true',
        verify: body.verify === true || body.verify === 'true',
        labels: parseLabels(body.labels),
        bandwidthPriority: num(body.bandwidthPriority),
      }),
    })
  }
  if (url === '/torrents/add-batch' && method === 'post') {
    const urls = Array.isArray(body.urls) ? (body.urls as string[]) : []
    const newIds = urls.map((u) => addTorrent({
      url: u,
      downloadDir: body.downloadDir as string | undefined,
      paused: body.paused === true,
      labels: parseLabels(body.labels),
      bandwidthPriority: num(body.bandwidthPriority),
    }))
    return respond(config, { ids: newIds })
  }
  if (url === '/torrents/start' && method === 'post') { ids(body.ids).forEach((id) => { const t = findTorrent(id); if (t) startTorrent(t, false) }); return respond(config) }
  if (url === '/torrents/start-now' && method === 'post') { ids(body.ids).forEach((id) => { const t = findTorrent(id); if (t) startTorrent(t, true) }); return respond(config) }
  if (url === '/torrents/stop' && method === 'post') { ids(body.ids).forEach((id) => { const t = findTorrent(id); if (t) stopTorrent(t) }); return respond(config) }
  if (url === '/torrents/start-all' && method === 'post') { startAll(true); return respond(config) }
  if (url === '/torrents/pause-all' && method === 'post') { pauseAll(); return respond(config) }
  if (url === '/torrents/reannounce-all' && method === 'post') return respond(config)
  if (url === '/torrents/move' && method === 'post') { ids(body.ids).forEach((id) => { const t = findTorrent(id); if (t) moveTorrent(t, String(body.location ?? '')) }); return respond(config) }
  if (url === '/torrents/update' && method === 'post') { ids(body.ids).forEach((id) => { const t = findTorrent(id); if (t) updateTorrent(t, body) }); return respond(config) }
  if (url === '/torrents' && method === 'delete') { removeTorrents(ids((body as { ids?: number[] }).ids)); return respond(config) }

  const m = /^\/torrents\/(\d+)(?:\/(start|start-now|stop|verify|reannounce|move|rename|queue))?$/.exec(url)
  if (m) {
    const t = findTorrent(Number(m[1]))
    if (!t) return fail(config, '种子不存在（演示数据已被删除）')
    const sub = m[2]
    if (!sub && method === 'get') return respond(config, torrentDetail(t.id))
    if (!sub && method === 'put') { updateTorrent(t, body); return respond(config) }
    if (method === 'delete' && !sub) { removeTorrents([t.id]); return respond(config) }
    if (method === 'post') {
      switch (sub) {
        case 'start': startTorrent(t, false); break
        case 'start-now': startTorrent(t, true); break
        case 'stop': stopTorrent(t); break
        case 'verify': verifyTorrent(t); break
        case 'reannounce': break
        case 'move': moveTorrent(t, String(body.location ?? '')); break
        case 'rename': renameTorrent(t, String(body.path ?? ''), String(body.name ?? '')); break
        case 'queue': queueMove(t, String(body.direction ?? '')); break
      }
      return respond(config)
    }
  }

  // —— 系统 / 会话 ——
  if (url === '/peers/geo' && method === 'post') return respond(config, peersGeo(Array.isArray(body.ips) ? (body.ips as string[]) : []))
  if (url === '/paths/semantic' && method === 'post') return respond(config, { available: false, map: {} })
  if (url.startsWith('/system/') && method === 'post') return respond(config)
  if (url === '/session' && method === 'get') return respond(config, getSession())
  if (url === '/session' && method === 'put') { updateSession(body); return respond(config) }
  if (url === '/session/status' && method === 'get') return respond(config, { connected: true, version: APP_VERSION })
  if (url === '/session/stats' && method === 'get') return respond(config, sessionStats())
  if (url === '/session/port-test' && method === 'get') return respond(config, { open: true })
  if (url === '/session/blocklist/update' && method === 'post') return respond(config, { entries: 0 })
  if (url === '/session/free-space' && method === 'get') return respond(config, freeSpace(String(params.path ?? '')))

  // —— 应用设置 ——
  if (url === '/settings' && method === 'get') return respond(config, { ...demoSettings })
  if (url === '/settings' && method === 'put') { updateDemoSettings(body); return respond(config, { updated: true }) }

  // —— 多服务器 ——
  if (url === '/servers' && method === 'get') return respond(config, serverList())
  // 演示模式没有本机下载器可探测：返回空候选，不弹引导窗
  if (url === '/servers/detect' && method === 'get') return respond(config, { candidates: [] })
  if (url === '/servers' && method === 'post') { serverSave((body.servers ?? []) as never[]); return respond(config) }
  if (url === '/servers/switch' && method === 'post') return respond(config, serverSwitch(num(body.index) ?? 0))
  // 指定服务器的会话：桌面端设置面板按服务器标签各读各的，缺这条会让
  // 「下载器设置」进去就报错（adapter 兜底返回「未提供该接口」）
  const srvSession = /^\/servers\/(\d+)\/session$/.exec(url)
  if (srvSession) {
    const idx = Number(srvSession[1])
    const res = serverSession(idx)
    if (!res) return fail(config, '服务器不存在')
    if (method === 'get') return respond(config, res)
    // 写：演示模式只把改动记进内存（不区分具体键，行为上等价于"已保存"）
    return respond(config, { updated: true })
  }
  const serverDel = /^\/servers\/(\d+)$/.exec(url)
  if (serverDel && method === 'delete') { serverRemove(Number(serverDel[1])); return respond(config) }
  // 指定服务器的磁盘余量：聚合视图下侧栏逐台显示
  const srvFree = /^\/servers\/(\d+)\/free-space$/.exec(url)
  if (srvFree && method === 'get') {
    const res = serverFreeSpace(Number(srvFree[1]))
    if (!res) return fail(config, '服务器不存在')
    return respond(config, res)
  }

  // —— 做种策略 ——
  if (url === '/seedpolicy' && method === 'get') return respond(config, seedPolicyAll())
  if (url === '/seedpolicy' && method === 'post') return respond(config, seedPolicySave(body as never))
  if (url === '/seedpolicy/guard' && method === 'post') return respond(config, seedPolicySaveGuard(body as never))
  if (url === '/seedpolicy/run' && method === 'post') return respond(config, seedPolicyRun())
  if (url === '/seedpolicy/reset' && method === 'post') return respond(config, seedPolicyReset())
  if (url === '/seedpolicy/clear-logs' && method === 'post') return respond(config, seedPolicyClearLogs())
  const seedDel = /^\/seedpolicy\/(.+)$/.exec(url)
  if (seedDel && method === 'delete') { seedPolicyRemove(seedDel[1]); return respond(config) }

  // —— 分组限速 ——
  if (url === '/speedpolicy' && method === 'get') return respond(config, speedPolicyAll())
  if (url === '/speedpolicy' && method === 'post') return respond(config, speedPolicySave(body as never))
  if (url === '/speedpolicy/guard' && method === 'post') return respond(config, speedPolicySaveGuard(body as never))
  if (url === '/speedpolicy/run' && method === 'post') return respond(config, speedPolicyRun())
  const speedDel = /^\/speedpolicy\/(.+)$/.exec(url)
  if (speedDel && method === 'delete') { speedPolicyRemove(speedDel[1]); return respond(config) }

  // —— 自动文件管理 ——
  if (url === '/automove' && method === 'get') return respond(config, autoMoveAll())
  if (url === '/automove' && method === 'post') return respond(config, autoMoveSave(body as never))
  if (url === '/automove/run' && method === 'post') return respond(config)
  const autoDel = /^\/automove\/(.+)$/.exec(url)
  if (autoDel && method === 'delete') { autoMoveRemove(autoDel[1]); return respond(config) }

  // —— 保种台 ——
  // 演示数据手工编排（见 demo/pt.ts）：七个页签都要有代表性内容，
  // 否则公开演示页会出现空白页签或报「未提供该接口」
  if (url === '/traffic/history' && method === 'get') return respond(config, trafficHistory(params.range as string | undefined))
  if (url === '/pt/overview' && method === 'get') return respond(config, ptOverview())
  if (url === '/pt/ledger' && method === 'get') return respond(config, ptLedger())
  if (url === '/pt/calendar' && method === 'get') return respond(config, ptCalendar(params.month as string | undefined))
  if (url === '/pt/matrix' && method === 'get') return respond(config, ptMatrix())
  if (url === '/pt/sample' && method === 'post') return respond(config, ptSample())
  if (url === '/pt/traffic/sites' && method === 'get') {
    const from = params.from as string | undefined
    const to = params.to as string | undefined
    if (from && to) {
      const start = new Date(`${from}T00:00:00`).getTime()
      const end = new Date(`${to}T00:00:00`).getTime()
      const days = Math.round((end - start) / 86400000) + 1
      if (days >= 1 && days <= 30) return respond(config, ptFarm(days, end / 1000))
    }
    return respond(config, ptFarm(Number(params.days) || 7))
  }
  if (url === '/pt/snapshots' && method === 'get') return respond(config, ptSnapshots())
  if (url === '/pt/snapshots' && method === 'post') return respond(config, ptAddSnapshot(body as never))
  if (url === '/pt/snapshots/import' && method === 'post') {
    const items = (body as { items?: Array<Record<string, unknown>> }).items ?? []
    return respond(config, { imported: ptImportSnapshots(items as never) })
  }
  const snapID = /^\/pt\/snapshots\/id\/([^/]+)$/.exec(url)
  if (snapID && method === 'put') {
    const saved = ptUpdateSnapshot(decodeURIComponent(snapID[1]), body as never)
    return saved ? respond(config, saved) : fail(config, '快照不存在')
  }
  if (snapID && method === 'delete') {
    return ptDeleteSnapshot(decodeURIComponent(snapID[1])) ? respond(config, { deleted: true }) : fail(config, '快照不存在')
  }
  const snapSite = /^\/pt\/snapshots\/site\/([^/]+)$/.exec(url)
  if (snapSite && method === 'delete') {
    return ptClearSiteSnapshots(decodeURIComponent(snapSite[1]))
      ? respond(config, { deleted: true })
      : fail(config, '该站点没有快照')
  }
  if (url === '/pt/exams' && method === 'get') return respond(config, ptExams())
  if (url === '/pt/exams' && method === 'post') return respond(config, ptSaveExam(body as never))
  const examDel = /^\/pt\/exams\/([^/]+)$/.exec(url)
  if (examDel && method === 'delete') {
    return ptDeleteExam(decodeURIComponent(examDel[1])) ? respond(config, { deleted: true }) : fail(config, '该站点没有考核目标')
  }
  if (url === '/pt/settings' && method === 'get') return respond(config, ptSettings())
  if (url === '/pt/settings' && method === 'post') return respond(config, ptSaveSettings(body as never))
  // 数据源（MoviePilot）：演示模式不联网，只能给「未配置」的初始态。
  // 同步按钮在演示里会明确失败——比返回一个假的成功更诚实（用户会以为真连上了）
  if (url === '/pt/source' && method === 'get') {
    return respond(config, {
      enabled: false, baseUrl: '', tokenSet: false, intervalMinutes: 30,
      lastSyncAt: 0, lastError: '', lastCount: 0, snapshotCount: 0, siteCount: 0,
    })
  }
  if (url === '/pt/source' && method === 'post') {
    return respond(config, {
      enabled: Boolean(body.enabled), baseUrl: String(body.baseUrl ?? ''), tokenSet: Boolean(body.token),
      intervalMinutes: Number(body.intervalMinutes ?? 30), lastSyncAt: 0, lastError: '',
      lastCount: 0, snapshotCount: 0, siteCount: 0,
    })
  }
  if (url === '/pt/source/sync' && method === 'post') {
    return fail(config, '演示模式不联网，无法同步 MoviePilot 数据源')
  }
  if (url === '/pt/sites' && method === 'get') return respond(config, ptSites())
  if (url === '/pt/sites' && method === 'post') return respond(config, ptSaveSite(body as never))
  if (url === '/pt/sites/seed' && method === 'post') return respond(config, { created: 0 })
  // 站点对照：演示模式也走一遍绑定/解绑，方便在无后端时检查交互
  if (url === '/pt/sites/registry' && method === 'get') return respond(config, ptSiteRegistry())
  if (url === '/pt/sites/trackers/bind' && method === 'post') {
    return respond(config, ptBindTracker(String(body.site ?? ''), String(body.host ?? '')))
  }
  if (url === '/pt/sites/trackers/unbind' && method === 'post') {
    return respond(config, ptUnbindTracker(String(body.site ?? ''), String(body.host ?? '')))
  }
  if (url === '/pt/contract' && method === 'post') return respond(config, ptSetContract(body as never))
  // 档案文件必须先于 /pt/vault/:id 匹配，否则会被当成档案详情
  if (/^\/pt\/vault\/[^/]+\/file$/.test(url) && method === 'get') {
    // 与真实实现一致：v1 只留档磁力，没有 .torrent 文件时返回失败而不是伪造一个
    return fail(config, '该档案未留存 .torrent 文件（v1 仅留档磁力）')
  }
  if (/^\/pt\/vault\/[^/]+\/revive$/.test(url) && method === 'post') {
    return respond(config, { id: Date.now() % 100000, via: 'magnet' })
  }
  if (url === '/pt/vault' && method === 'get') return respond(config, ptVault(params.q as string | undefined))
  const ptVaultOne = /^\/pt\/vault\/([^/]+)$/.exec(url)
  if (ptVaultOne && method === 'get') {
    const d = ptVaultDetail(decodeURIComponent(ptVaultOne[1]))
    return d ? respond(config, d) : fail(config, '档案不存在')
  }
  if (ptVaultOne && method === 'delete') return respond(config, { deleted: true })
  const ptContractDel = /^\/pt\/contract\/([^/]+)$/.exec(url)
  if (ptContractDel && method === 'delete') {
    return ptDeleteContract(decodeURIComponent(ptContractDel[1]))
      ? respond(config, { deleted: true })
      : fail(config, '该种子没有保种契约')
  }
  const ptSiteDel = /^\/pt\/sites\/([^/]+)$/.exec(url)
  if (ptSiteDel && method === 'delete') {
    return ptDeleteSite(decodeURIComponent(ptSiteDel[1]))
      ? respond(config, { deleted: true })
      : fail(config, '站点规则不存在')
  }

  // —— 通知中心与系统日志 ——
  if (url === '/notifications' && method === 'get') return respond(config, demoNotifyList(params))
  if (url === '/notifications/summary' && method === 'get') return respond(config, demoNotifySummary())
  if (url === '/notifications/read' && method === 'post') {
    return respond(config, demoNotifySetRead(Array.isArray(body.ids) ? body.ids.map(String) : [], body.read !== false))
  }
  if (url === '/notifications/read-all' && method === 'post') return respond(config, demoNotifyMarkAllRead())
  if (url === '/notifications/clawbot/status' && method === 'get') {
    return respond(config, demoClawBotStatus(String(params.refresh ?? '1') !== '0'))
  }
  if (url === '/notifications/clawbot/qrcode' && method === 'post') return respond(config, demoClawBotQRCode())
  if (url === '/notifications/clawbot/logout' && method === 'post') return respond(config, demoClawBotLogout())
  if (url === '/notifications/qqbot/status' && method === 'get') {
    return respond(config, demoQQBotStatus(String(params.refresh ?? '1') !== '0'))
  }
  if (url === '/notifications/qqbot/qrcode' && method === 'post') return respond(config, demoQQBotQRCode())
  if (url === '/notifications/qqbot/logout' && method === 'post') return respond(config, demoQQBotLogout())
  if (url === '/notifications/feishu/status' && method === 'get') {
    return respond(config, demoFeishuAuthStatus(String(params.refresh ?? '1') !== '0'))
  }
  if (url === '/notifications/feishu/qrcode' && method === 'post') return respond(config, demoFeishuAuthQRCode())
  if (url === '/notifications/feishu/logout' && method === 'post') return respond(config, demoFeishuAuthLogout())
  if (url === '/notifications/dingtalk/status' && method === 'get') {
    return respond(config, demoDingTalkAuthStatus(String(params.refresh ?? '1') !== '0'))
  }
  if (url === '/notifications/dingtalk/qrcode' && method === 'post') return respond(config, demoDingTalkAuthQRCode())
  if (url === '/notifications/dingtalk/logout' && method === 'post') return respond(config, demoDingTalkAuthLogout())
  if (url === '/notifications/settings' && method === 'get') return respond(config, demoNotifySettings())
  if (url === '/notifications/settings' && method === 'put') {
    const r = demoNotifySaveSettings(body)
    return r.ok ? respond(config, r.data) : fail(config, r.error)
  }
  if (url === '/notifications/test' && method === 'post') {
    const channel = typeof body.channel === 'string' ? body.channel.trim().toLowerCase() : ''
    if (channel) {
      const r = demoNotifyTestChannel(channel)
      return r.ok ? respond(config, r.data) : fail(config, r.error)
    }
    return respond(config, demoNotifyTest())
  }
  if (url === '/notifications' && method === 'delete') return respond(config, demoNotifyClear(String(params.scope ?? 'read')))
  const notifyOne = /^\/notifications\/([^/]+)$/.exec(url)
  if (notifyOne && method === 'delete') {
    const r = demoNotifyDelete(decodeURIComponent(notifyOne[1]))
    return r ? respond(config, r) : fail(config, '通知不存在')
  }
  if (url === '/logs' && method === 'get') return respond(config, demoLogsList(params))
  if (url === '/logs' && method === 'delete') {
    demoLogsClear()
    return respond(config, { cleared: true })
  }

  return fail(config, `演示模式未提供该接口: ${method.toUpperCase()} ${url}`)
}
