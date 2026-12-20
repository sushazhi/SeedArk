import type {
  BotQRAuthStatus,
  ClawBotStatus,
  LogEntry,
  LogList,
  NotificationChannelStatus,
  NotificationItem,
  NotificationList,
  NotificationSettings,
  NotificationSummary,
} from '@/types'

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

const DEMO_CHANNEL_TYPES = [
  'wechat',
  'wechatclawbot',
  'qqbot',
  'feishu',
  'telegram',
  'dingtalk',
  'slack',
  'discord',
  'synologychat',
  'vocechat',
  'webhook',
]
const REQUIRED_FIELDS: Record<string, string[]> = {
  wechatclawbot: ['botToken'],
  qqbot: ['appId', 'appSecret'],
  webhook: ['url'],
  telegram: ['botToken', 'chatId'],
  feishu: ['appId', 'appSecret'],
  wechat: ['corpId', 'agentId', 'appSecret'],
  slack: ['botToken', 'channel'],
  discord: ['botToken', 'channelId'],
  synologychat: ['webhook'],
  vocechat: ['host', 'apiKey', 'channelId'],
}
const URL_FIELDS: Record<string, string[]> = {
  wechatclawbot: ['baseUrl'],
  webhook: ['url'],
  dingtalk: ['webhook'],
  synologychat: ['webhook'],
  vocechat: ['host'],
  feishu: ['baseUrl'],
  telegram: ['apiUrl'],
}
let channels: NotificationChannelStatus[] = DEMO_CHANNEL_TYPES.map((type) => ({
  type,
  enabled: false,
  config: {},
  lastDeliveredAt: 0,
  lastError: '',
}))

const DEMO_CLAWBOT_TARGET = {
  userId: 'wx_demo_user',
  username: '演示用户',
  lastActive: now(),
}
let demoClawQrAt = 0
let demoClawQrCode = ''
let demoQQQrAt = 0
let demoQQQrCode = ''
let demoFeishuQrAt = 0
let demoFeishuQrCode = ''
let demoQQManaged = false
let demoFeishuManaged = false
let demoDingQrAt = 0
let demoDingQrCode = ''
let demoDingManaged = false

function validateDingTalkConfig(config: Record<string, string>): string | null {
  const clientId = (config.clientId ?? '').trim()
  const clientSecret = (config.clientSecret ?? '').trim()
  if (clientId || clientSecret) {
    if (!clientId || !clientSecret) return '钉钉 Client ID 和 Client Secret 不能为空'
    let targetType = (config.targetType ?? '').trim().toLowerCase()
    if (targetType === 'private') targetType = 'user'
    if (targetType && targetType !== 'user' && targetType !== 'group') return '接收目标类型仅支持 user 或 group'
    const userId = (config.userId ?? '').trim()
    const conversationId = (config.openConversationId ?? '').trim()
    if (!targetType) targetType = conversationId && !userId ? 'group' : 'user'
    if (targetType === 'user' && !userId) return '选择单聊时需填写接收用户 userId'
    if (targetType === 'group' && !conversationId) return '选择群聊时需填写群 openConversationId'
    return null
  }
  if (!(config.webhook ?? '').trim()) return 'Webhook 地址不能为空'
  return null
}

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

function cloneChannels(): NotificationChannelStatus[] {
  return channels.map((ch) => ({
    ...ch,
    config: { ...ch.config },
    categories: ch.categories ? [...ch.categories] : undefined,
  }))
}

export function demoNotifySettings(): NotificationSettings {
  return { channels: cloneChannels() }
}

export function demoNotifySaveSettings(body: Record<string, unknown>): { ok: true; data: NotificationSettings } | { ok: false; error: string } {
  const rawChannels = Array.isArray(body.channels) ? body.channels : []
  const next: NotificationChannelStatus[] = []
  for (const raw of rawChannels) {
    if (!raw || typeof raw !== 'object') continue
    const item = raw as { type?: unknown; enabled?: unknown; config?: unknown; categories?: unknown; minLevel?: unknown }
    const type = String(item.type ?? '').trim().toLowerCase()
    if (!DEMO_CHANNEL_TYPES.includes(type)) return { ok: false, error: `不支持的通知渠道：${type}` }
    const enabled = Boolean(item.enabled)
    const validCategories = ['system', 'connection', 'torrent', 'policy', 'automove']
    const categories = Array.isArray(item.categories)
      ? Array.from(new Set(item.categories.map((c) => String(c).trim().toLowerCase()).filter((c) => validCategories.includes(c))))
      : []
    const rawMinLevel = String(item.minLevel ?? '').trim().toLowerCase()
    const minLevel = rawMinLevel === 'warning' || rawMinLevel === 'warn'
      ? 'warning'
      : rawMinLevel === 'error'
        ? 'error'
        : ''
    const config: Record<string, string> = {}
    if (item.config && typeof item.config === 'object') {
      for (const [key, value] of Object.entries(item.config as Record<string, unknown>)) {
        let text = String(value ?? '').trim()
        if (key === 'baseUrl' || key === 'apiUrl' || key === 'host') text = text.replace(/\/+$/, '')
        if (text) config[key] = text
      }
    }
    for (const key of URL_FIELDS[type] ?? []) {
      const value = config[key]
      if (value && !/^https?:\/\/[^/\s]+/i.test(value)) {
        return { ok: false, error: `${key} 必须是有效的 http(s) URL` }
      }
    }
    const prev = channels.find((c) => c.type === type)
    if (type === 'wechatclawbot') {
      // 扫码登录得到的凭据由 ClawBot 登录接口维护，前端表单不回传时保留原值
      for (const key of ['botToken', 'accountId']) {
        if (!config[key] && prev?.config[key]) config[key] = prev.config[key]
      }
    }
    if (type === 'qqbot' && demoQQManaged) {
      for (const key of ['appId', 'appSecret']) {
        if (!config[key] && prev?.config[key]) config[key] = prev.config[key]
      }
    }
    if (type === 'feishu' && demoFeishuManaged) {
      for (const key of ['appId', 'appSecret']) {
        if (!config[key] && prev?.config[key]) config[key] = prev.config[key]
      }
    }
    if (type === 'dingtalk') {
      if (demoDingManaged) {
        for (const key of ['clientId', 'clientSecret']) {
          if (!config[key] && prev?.config[key]) config[key] = prev.config[key]
        }
      }
      if (enabled) {
        const err = validateDingTalkConfig(config)
        if (err) return { ok: false, error: err }
      }
      next.push({
        type,
        enabled,
        config,
        categories: categories.length === validCategories.length ? undefined : categories,
        minLevel: minLevel || undefined,
        lastDeliveredAt: prev?.lastDeliveredAt ?? 0,
        lastError: prev?.lastError ?? '',
      })
      continue
    }
    if (enabled) {
      for (const key of REQUIRED_FIELDS[type] ?? []) {
        if (!config[key]) {
          return { ok: false, error: type === 'wechatclawbot' ? '请先扫码登录微信 ClawBot' : `${key} 不能为空` }
        }
      }
      if (type === 'feishu' && !config.openId && !config.chatId) {
        return { ok: false, error: 'Open ID 和 Chat ID 至少填写一项' }
      }
      if (type === 'qqbot' && !config.openId && !config.groupOpenId) {
        return { ok: false, error: '单聊 OpenID 和群聊 Group OpenID 至少填写一项' }
      }
    }
    next.push({
      type,
      enabled,
      config,
      categories: categories.length === validCategories.length ? undefined : categories,
      minLevel: minLevel || undefined,
      lastDeliveredAt: prev?.lastDeliveredAt ?? 0,
      lastError: prev?.lastError ?? '',
    })
  }
  if (next.length === 0) return { ok: false, error: '缺少推送渠道配置' }
  channels = next
  return { ok: true, data: { channels: cloneChannels() } }
}

export function demoNotifyTestChannel(type: string): { ok: true; data: { ok: true } } | { ok: false; error: string } {
  const ch = channels.find((c) => c.type === type)
  if (!ch || Object.values(ch.config).every((v) => !v.trim())) {
    return { ok: false, error: '请先保存渠道配置' }
  }
  for (const key of REQUIRED_FIELDS[type] ?? []) {
    if (!ch.config[key]) return { ok: false, error: `${key} 不能为空` }
  }
  if (type === 'feishu' && !ch.config.openId && !ch.config.chatId) {
    return { ok: false, error: 'Open ID 和 Chat ID 至少填写一项' }
  }
  if (type === 'wechatclawbot' && !ch.config.botToken) {
    return { ok: false, error: '请先扫码登录微信 ClawBot' }
  }
  if (type === 'qqbot' && !ch.config.openId && !ch.config.groupOpenId) {
    return { ok: false, error: '单聊 OpenID 和群聊 Group OpenID 至少填写一项' }
  }
  if (type === 'dingtalk') {
    const err = validateDingTalkConfig(ch.config)
    if (err) return { ok: false, error: err }
  }
  ch.lastDeliveredAt = now()
  ch.lastError = ''
  return { ok: true, data: { ok: true } }
}

export function demoNotifyTest(): NotificationItem {
  const item: NotificationItem = {
    id: `demo-${Date.now()}`,
    time: now(),
    level: 'success',
    category: 'system',
    event: 'notify.test',
    title: '测试通知',
    message: '这是一条测试通知，用于验证通知中心与推送渠道是否正常。',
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
  { time: base - 90000, level: 'warn', source: 'notify', message: '通知：推送失败', fields: { channel: 'webhook', err: 'HTTP 502' } },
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
export function demoClawBotStatus(refresh = true): ClawBotStatus {
  const ch = channels.find((c) => c.type === 'wechatclawbot')
  if (!ch) return { connected: false, knownTargets: [], baseUrl: 'https://ilinkai.weixin.qq.com' }
  if (ch.config.botToken) {
    ch.config = {
      ...ch.config,
      accountId: ch.config.accountId || 'demo-clawbot-account',
    }
    return {
      connected: true,
      accountId: ch.config.accountId,
      knownTargets: [{ ...DEMO_CLAWBOT_TARGET, lastActive: now() }],
      defaultTarget: ch.config.toUser || DEMO_CLAWBOT_TARGET.userId,
      baseUrl: ch.config.baseUrl || 'https://ilinkai.weixin.qq.com',
    }
  }
  if (demoClawQrAt > 0 && refresh && Date.now() - demoClawQrAt > 2500) {
    ch.config = {
      ...ch.config,
      botToken: 'demo-clawbot-token',
      accountId: 'demo-clawbot-account',
    }
    demoClawQrAt = 0
    demoClawQrCode = ''
    return demoClawBotStatus(false)
  }
  return {
    connected: false,
    qrcode: demoClawQrAt > 0 ? demoClawQrCode : undefined,
    qrcodeUrl: demoClawQrAt > 0
      ? `https://liteapp.weixin.qq.com/q/7GiQu1?qrcode=${encodeURIComponent(demoClawQrCode)}&bot_type=3`
      : undefined,
    qrcodeStatus: demoClawQrAt > 0 ? 'waiting' : undefined,
    qrcodeUpdatedAt: demoClawQrAt > 0 ? Math.floor(demoClawQrAt / 1000) : undefined,
    knownTargets: [],
    baseUrl: ch.config.baseUrl || 'https://ilinkai.weixin.qq.com',
  }
}

export function demoClawBotQRCode(): ClawBotStatus {
  const ch = channels.find((c) => c.type === 'wechatclawbot')
  if (!ch) return { connected: false, knownTargets: [], baseUrl: 'https://ilinkai.weixin.qq.com' }
  if (!ch.config.botToken) {
    demoClawQrAt = Date.now()
    demoClawQrCode = `demo-qr-${demoClawQrAt}`
  }
  return demoClawBotStatus(false)
}

export function demoClawBotLogout(): ClawBotStatus {
  const ch = channels.find((c) => c.type === 'wechatclawbot')
  if (ch) {
    const config = { ...ch.config }
    delete config.botToken
    delete config.accountId
    delete config.contextToken
    ch.config = config
  }
  demoClawQrAt = 0
  demoClawQrCode = ''
  return demoClawBotStatus(false)
}

export function demoQQBotStatus(refresh = true): BotQRAuthStatus {
  const ch = channels.find((c) => c.type === 'qqbot')
  if (!ch) return { connected: false }
  if (ch.config.appId && ch.config.appSecret) {
    if (!ch.config.openId) ch.config = { ...ch.config, openId: 'demo-qq-openid' }
    return { connected: true, appId: ch.config.appId, openId: ch.config.openId }
  }
  if (demoQQQrAt > 0 && refresh && Date.now() - demoQQQrAt > 2500) {
    ch.config = {
      ...ch.config,
      appId: '102456789',
      appSecret: 'demo-qq-secret',
      openId: ch.config.openId || 'demo-qq-openid',
    }
    demoQQManaged = true
    demoQQQrAt = 0
    demoQQQrCode = ''
    return demoQQBotStatus(false)
  }
  return {
    connected: false,
    qrcode: demoQQQrAt > 0 ? demoQQQrCode : undefined,
    qrcodeUrl: demoQQQrAt > 0
      ? `https://q.qq.com/qqbot/openclaw/connect.html?task_id=${encodeURIComponent(demoQQQrCode)}&source=seedark&_wv=2`
      : undefined,
    qrcodeStatus: demoQQQrAt > 0 ? 'waiting' : undefined,
    qrcodeUpdatedAt: demoQQQrAt > 0 ? Math.floor(demoQQQrAt / 1000) : undefined,
  }
}

export function demoQQBotQRCode(): BotQRAuthStatus {
  const ch = channels.find((c) => c.type === 'qqbot')
  if (!ch) return { connected: false }
  if (!ch.config.appId || !ch.config.appSecret) {
    demoQQQrAt = Date.now()
    demoQQQrCode = `demo-qq-task-${demoQQQrAt}`
  }
  return demoQQBotStatus(false)
}

export function demoQQBotLogout(): BotQRAuthStatus {
  const ch = channels.find((c) => c.type === 'qqbot')
  if (ch) {
    const config = { ...ch.config }
    delete config.appId
    delete config.appSecret
    ch.config = config
  }
  demoQQManaged = false
  demoQQQrAt = 0
  demoQQQrCode = ''
  return demoQQBotStatus(false)
}

export function demoFeishuAuthStatus(refresh = true): BotQRAuthStatus {
  const ch = channels.find((c) => c.type === 'feishu')
  if (!ch) return { connected: false }
  if (ch.config.appId && ch.config.appSecret) {
    if (!ch.config.openId) ch.config = { ...ch.config, openId: 'ou_demo_owner' }
    return { connected: true, appId: ch.config.appId, openId: ch.config.openId }
  }
  if (demoFeishuQrAt > 0 && refresh && Date.now() - demoFeishuQrAt > 2500) {
    ch.config = {
      ...ch.config,
      appId: 'cli_demo_feishu',
      appSecret: 'demo-feishu-secret',
      openId: ch.config.openId || 'ou_demo_owner',
    }
    demoFeishuManaged = true
    demoFeishuQrAt = 0
    demoFeishuQrCode = ''
    return demoFeishuAuthStatus(false)
  }
  return {
    connected: false,
    qrcode: demoFeishuQrAt > 0 ? demoFeishuQrCode : undefined,
    qrcodeUrl: demoFeishuQrAt > 0
      ? `https://accounts.feishu.cn/oauth/v1/app/registration?device_code=${encodeURIComponent(demoFeishuQrCode)}&from=sdk&source=node-sdk/seedark`
      : undefined,
    qrcodeStatus: demoFeishuQrAt > 0 ? 'waiting' : undefined,
    qrcodeUpdatedAt: demoFeishuQrAt > 0 ? Math.floor(demoFeishuQrAt / 1000) : undefined,
  }
}

export function demoFeishuAuthQRCode(): BotQRAuthStatus {
  const ch = channels.find((c) => c.type === 'feishu')
  if (!ch) return { connected: false }
  if (!ch.config.appId || !ch.config.appSecret) {
    demoFeishuQrAt = Date.now()
    demoFeishuQrCode = `demo-feishu-device-${demoFeishuQrAt}`
  }
  return demoFeishuAuthStatus(false)
}

export function demoFeishuAuthLogout(): BotQRAuthStatus {
  const ch = channels.find((c) => c.type === 'feishu')
  if (ch) {
    const config = { ...ch.config }
    delete config.appId
    delete config.appSecret
    ch.config = config
  }
  demoFeishuManaged = false
  demoFeishuQrAt = 0
  demoFeishuQrCode = ''
  return demoFeishuAuthStatus(false)
}

export function demoDingTalkAuthStatus(refresh = true): BotQRAuthStatus {
  const ch = channels.find((c) => c.type === 'dingtalk')
  if (!ch) return { connected: false }
  if (ch.config.clientId && ch.config.clientSecret) {
    return {
      connected: true,
      clientId: ch.config.clientId,
      userId: ch.config.userId,
      openConversationId: ch.config.openConversationId,
    }
  }
  if (demoDingQrAt > 0 && refresh && Date.now() - demoDingQrAt > 2500) {
    ch.config = {
      ...ch.config,
      clientId: 'ding_demo_client',
      clientSecret: 'demo-dingtalk-secret',
    }
    demoDingManaged = true
    demoDingQrAt = 0
    demoDingQrCode = ''
    return demoDingTalkAuthStatus(false)
  }
  return {
    connected: false,
    qrcode: demoDingQrAt > 0 ? demoDingQrCode : undefined,
    qrcodeUrl: demoDingQrAt > 0
      ? `https://open.dingtalk.com/scan?device_code=${encodeURIComponent(demoDingQrCode)}`
      : undefined,
    qrcodeStatus: demoDingQrAt > 0 ? 'waiting' : undefined,
    qrcodeUpdatedAt: demoDingQrAt > 0 ? Math.floor(demoDingQrAt / 1000) : undefined,
  }
}

export function demoDingTalkAuthQRCode(): BotQRAuthStatus {
  const ch = channels.find((c) => c.type === 'dingtalk')
  if (!ch) return { connected: false }
  if (!ch.config.clientId || !ch.config.clientSecret) {
    demoDingQrAt = Date.now()
    demoDingQrCode = `demo-dingtalk-device-${demoDingQrAt}`
  }
  return demoDingTalkAuthStatus(false)
}

export function demoDingTalkAuthLogout(): BotQRAuthStatus {
  const ch = channels.find((c) => c.type === 'dingtalk')
  if (ch) {
    const config = { ...ch.config }
    delete config.clientId
    delete config.clientSecret
    ch.config = config
  }
  demoDingManaged = false
  demoDingQrAt = 0
  demoDingQrCode = ''
  return demoDingTalkAuthStatus(false)
}