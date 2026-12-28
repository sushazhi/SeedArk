import { client, request } from './client'
import type {
  ApiResponse,
  BotQRAuthStatus,
  ClawBotStatus,
  LogList,
  NotificationChannel,
  NotificationItem,
  NotificationList,
  NotificationSettings,
  NotificationSummary,
} from '@/types'

export interface NotificationListParams {
  filter?: 'all' | 'unread'
  category?: string
  limit?: number
  offset?: number
}

export interface LogListParams {
  level?: string
  source?: string
  q?: string
  limit?: number
  offset?: number
}

export const notifyApi = {
  list(params: NotificationListParams = {}) {
    return request<NotificationList>(client.get('/notifications', { params }))
  },
  // 顶栏角标轮询专用：失败不弹 toast（后端旧版本或通知服务降级时避免每 15s 刷一次错误）
  async summary(): Promise<NotificationSummary> {
    const resp = await client.get('/notifications/summary', { params: {}, ...{ silent: true } })
    const body = resp.data as ApiResponse<NotificationSummary>
    if (!body || body.code !== 0) throw new Error(body?.message || 'summary failed')
    return body.data
  },
  markRead(ids: string[], read = true) {
    return request<{ updated: number; unread: number }>(client.post('/notifications/read', { ids, read }))
  },
  markAllRead() {
    return request<{ updated: number; unread: number }>(client.post('/notifications/read-all'))
  },
  remove(id: string) {
    return request<{ deleted: boolean; unread: number }>(client.delete(`/notifications/${encodeURIComponent(id)}`))
  },
  clear(scope: 'read' | 'all') {
    return request<{ cleared: number; unread: number }>(client.delete('/notifications', { params: { scope } }))
  },
  getSettings() {
    return request<NotificationSettings>(client.get('/notifications/settings'))
  },
  saveSettings(payload: { channels: NotificationChannel[] }) {
    return request<NotificationSettings>(client.put('/notifications/settings', payload))
  },
  test() {
    return request<NotificationItem>(client.post('/notifications/test'))
  },
  testChannel(channel: string) {
    return request<{ ok: boolean }>(client.post('/notifications/test', { channel }))
  },
  pushKey() {
    return request<{ publicKey: string }>(client.get('/notifications/push/key'))
  },
  pushSubscribe(payload: {
    endpoint: string
    keys: { p256dh: string; auth: string }
    minLevel?: string
  }) {
    return request<{ ok: boolean }>(client.post('/notifications/push/subscribe', payload))
  },
  pushUnsubscribe(endpoint: string) {
    return request<{ ok: boolean }>(client.post('/notifications/push/unsubscribe', { endpoint }))
  },
  clawBotStatus(refresh = true) {
    return request<ClawBotStatus>(client.get('/notifications/clawbot/status', { params: { refresh: refresh ? 1 : 0 } }))
  },
  clawBotQRCode() {
    return request<ClawBotStatus>(client.post('/notifications/clawbot/qrcode'))
  },
  clawBotLogout() {
    return request<ClawBotStatus>(client.post('/notifications/clawbot/logout'))
  },
  qqBotStatus(refresh = true) {
    return request<BotQRAuthStatus>(client.get('/notifications/qqbot/status', { params: { refresh: refresh ? 1 : 0 } }))
  },
  qqBotQRCode() {
    return request<BotQRAuthStatus>(client.post('/notifications/qqbot/qrcode'))
  },
  qqBotLogout() {
    return request<BotQRAuthStatus>(client.post('/notifications/qqbot/logout'))
  },
  feishuAuthStatus(refresh = true) {
    return request<BotQRAuthStatus>(client.get('/notifications/feishu/status', { params: { refresh: refresh ? 1 : 0 } }))
  },
  feishuAuthQRCode() {
    return request<BotQRAuthStatus>(client.post('/notifications/feishu/qrcode'))
  },
  feishuAuthLogout() {
    return request<BotQRAuthStatus>(client.post('/notifications/feishu/logout'))
  },
  dingtalkAuthStatus(refresh = true) {
    return request<BotQRAuthStatus>(client.get('/notifications/dingtalk/status', { params: { refresh: refresh ? 1 : 0 } }))
  },
  dingtalkAuthQRCode() {
    return request<BotQRAuthStatus>(client.post('/notifications/dingtalk/qrcode'))
  },
  dingtalkAuthLogout() {
    return request<BotQRAuthStatus>(client.post('/notifications/dingtalk/logout'))
  },
}

export const logApi = {
  list(params: LogListParams = {}) {
    return request<LogList>(client.get('/logs', { params }))
  },
  clear() {
    return request<{ cleared: boolean }>(client.delete('/logs'))
  },
}