import type { LogEntry, LogList, NotificationItem, NotificationList, NotificationSettings, NotificationSummary } from '@/types'

// 演示模式的通知中心与系统日志内存后端（数据形态与真实接口一致）

const now = () => Math.floor(Date.now() / 1000)

let items: NotificationItem[] = [
  {
    id: 'demo-n-1',
    time: now() - 300,
    level: 'warning',
    category: 'policy',
    event: 'policy.executed',
    params: { rule: '分享率达标（≥1.5）', action: 'pause', count: '3' },
    title: '做种策略已执行',
    message: '规则「分享率达标（≥1.5）」已暂停 3 个种子',
    read: false,
  },
  {
    id: 'demo-n-2',
    time: now() - 2520,
    level: 'success',
    category: 'torrent',
    event: 'torrent.completed',
    params: { name: 'Big.Buck.Bunny.2008.1080p.BluRay.x264' },
    title: '下载完成',
    message: '「Big.Buck.Bunny.2008.1080p.BluRay.x264」已下载完成',
    read: false,
  },
  {
    id: 'demo-n-3',
    time: now() - 7200,
    level: 'error',
    category: 'connection',
    event: 'connection.lost',
    params: { error: 'dial tcp 192.168.1.10:9091: connect: connection refused' },
    title: '下载器连接中断',
    message: '无法从下载器获取种子列表：dial tcp 192.168.1.10:9091: connect: connection refused',
    read: false,
  },
  {
    id: 'demo-n-4',
    time: now() - 7800,
    level: 'success',
    category: 'connection',
    event: 'connection.restored',
    title: '下载器连接已恢复',
    message: '已重新连接到下载器，种子列表恢复更新。',
    read: false,
  },
  {
    id: 'demo-n-5',
    time: now() - 86400 - 3600,
    level: 'info',
    category: 'automove',
    event: 'automove.moved',
    params: { rule: '电影归档', target: '/volume1/video', count: '2' },
    title: '自动文件管理：已移动文件',
    message: '规则「电影归档」已将 2 个种子移动到 /volume1/video',
    read: true,
  },
  {
    id: 'demo-n-6',
    time: now() - 86400 * 2,
    level: 'warning',
    category: 'torrent',
    event: 'torrent.error',
    params: { name: 'KDE.Plasma.Wallpapers.Pack', error: 'could not connect to tracker' },
    title: '任务出错',
    message: '「KDE.Plasma.Wallpapers.Pack」出现错误：could not connect to tracker',
    read: true,
  },
  {
    id: 'demo-n-7',
    time: now() - 86400 * 3,
    level: 'info',
    category: 'system',
    event: 'system.started',
    title: 'SeedArk 服务已启动',
    message: 'SeedArk 服务已启动，后台任务正在运行。',
    read: true,
  },
]

let webhook = { enabled: false, url: '', secret: '', lastDeliveredAt: 0, lastError: '' }

function unreadCount(): number {
  return items.filter((x) => !x.read).length
}

export function demoNotifyList(params: Record<string, unknown> = {}): NotificationList {
  const filter = String(params.filter ?? 'all')
  const category = String(params.category ?? '')
  const limit = Math.max(1, Number(params.limit ?? 100) || 100)
  const offset = Math.max(0, Number(params.offset ?? 0) || 0)
  const matched = items.filter((n) => {
    if (filter === 'unread' && n.read) return false
    if (category && category !== 'all' && n.category !== category) return false
    return true
  })
  return { items: matched.slice(offset, offset + limit), total: matched.length, unread: unreadCount() }
}

export function demoNotifySummary(): NotificationSummary {
  return { unread: unreadCount(), total: items.length }
}

export function demoNotifySetRead(ids: string[], read: boolean): { updated: number; unread: number } {
  let updated = 0
  items = items.map((n) => {
    if (ids.includes(n.id) && n.read !== read) {
      updated++
      return { ...n, read }
    }
    return n
  })
  return { updated, unread: unreadCount() }
}

export function demoNotifyMarkAllRead(): { updated: number; unread: number } {
  let updated = 0
  items = items.map((n) => {
    if (!n.read) {
      updated++
      return { ...n, read: true }
    }
    return n
  })
  return { updated, unread: 0 }
}

export function demoNotifyDelete(id: string): { deleted: boolean; unread: number } | null {
  const before = items.length
  items = items.filter((n) => n.id !== id)
  if (items.length === before) return null
  return { deleted: true, unread: unreadCount() }
}

export function demoNotifyClear(scope: string): { cleared: number; unread: number } {
  const before = items.length
  items = scope === 'all' ? [] : items.filter((n) => !n.read)
  return { cleared: before - items.length, unread: unreadCount() }
}

export function demoNotifySettings(): NotificationSettings {
  return { webhook: { ...webhook } }
}

export function demoNotifySaveSettings(body: Record<string, unknown>): { ok: true; data: NotificationSettings } | { ok: false; error: string } {
  const enabled = Boolean(body.enabled)
  const url = String(body.url ?? '').trim()
  const secret = String(body.secret ?? '').trim()
  if (enabled && !url) return { ok: false, error: '启用 Webhook 前请填写推送地址' }
  if (url && !/^https?:\/\/[^/\s]+/i.test(url)) return { ok: false, error: 'Webhook 地址必须是有效的 http(s) URL' }
  webhook = { enabled, url, secret, lastDeliveredAt: webhook.lastDeliveredAt, lastError: webhook.lastError }
  return { ok: true, data: { webhook: { ...webhook } } }
}

export function demoNotifyTest(): NotificationItem {
  const item: NotificationItem = {
    id: `demo-${Date.now()}`,
    time: now(),
    level: 'success',
    category: 'system',
    event: 'notify.test',
    title: '测试通知',
    message: '这是一条测试通知，用于验证通知中心与 Webhook 推送是否正常。',
    read: false,
  }
  items = [item, ...items]
  return item
}

// —— 系统日志 ——
const base = Date.now()
let logs: LogEntry[] = [
  { time: base - 800, level: 'info', source: 'http', message: 'request', fields: { method: 'GET', path: '/api/notifications', status: '200', duration: '3ms' } },
  { time: base - 5200, level: 'warn', source: 'policy', message: '做种策略：动作失败', fields: { rule: '小体积清理', action: 'delete', err: 'rpc timeout' } },
  { time: base - 9000, level: 'info', source: 'policy', message: '做种策略执行完成', fields: { paused: '3', deleted: '0' } },
  { time: base - 16000, level: 'debug', source: 'traffic', message: '流量历史：采样完成', fields: { up: '12.8 GB', down: '3.1 GB' } },
  { time: base - 42000, level: 'info', source: 'automove', message: '自动文件管理：已移动', fields: { torrent: 'Big.Buck.Bunny.2008.1080p', to: '/volume1/video', rule: '电影归档' } },
  { time: base - 43000, level: 'info', source: 'automove', message: '自动文件管理完成', fields: { moved: '2' } },
  { time: base - 90000, level: 'warn', source: 'notify', message: '通知：Webhook 推送失败', fields: { err: 'HTTP 502' } },
  { time: base - 120000, level: 'warn', source: 'pt', message: 'PT 中心：采样失败', fields: { err: 'context deadline exceeded' } },
  { time: base - 180000, level: 'error', source: 'http', message: 'request', fields: { method: 'POST', path: '/api/torrents/delete', status: '502', duration: '10012ms' } },
  { time: base - 240000, level: 'info', source: 'http', message: 'request', fields: { method: 'GET', path: '/api/torrents', status: '200', duration: '18ms' } },
  { time: base - 300000, level: 'info', source: 'app', message: '已连接下载器', fields: { kind: 'qbittorrent', version: '5.1.2' } },
  { time: base - 301000, level: 'info', source: 'app', message: '服务已启动', fields: { addr: '0.0.0.0:8080' } },
]

export function demoLogsList(params: Record<string, unknown> = {}): LogList {
  const level = String(params.level ?? '').trim()
  const source = String(params.source ?? '').trim()
  const q = String(params.q ?? '').trim().toLowerCase()
  const limit = Math.max(1, Number(params.limit ?? 200) || 200)
  const offset = Math.max(0, Number(params.offset ?? 0) || 0)
  const counts: Record<string, number> = { debug: 0, info: 0, warn: 0, error: 0 }
  const matched: LogEntry[] = []
  for (const e of [...logs].sort((a, b) => b.time - a.time)) {
    if (source && source !== 'all' && e.source !== source) continue
    if (q) {
      const hay = [e.message, e.level, e.source, ...Object.entries(e.fields ?? {}).flat()].join(' ').toLowerCase()
      if (!hay.includes(q)) continue
    }
    counts[e.level] = (counts[e.level] ?? 0) + 1
    if (level && level !== 'all' && e.level !== level) continue
    matched.push(e)
  }
  return { items: matched.slice(offset, offset + limit), total: matched.length, counts, capacity: 1500 }
}

export function demoLogsClear() {
  logs = []
}