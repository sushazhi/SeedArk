import type { NotificationItem } from '@/types'
import { siteLabel } from './siteAlias'

type TFn = (key: string, options?: Record<string, unknown>) => string
type I18nLike = { exists: (key: string) => boolean }

// 通知变更后广播事件：顶栏角标/监听 hook 立即刷新，不必等下一轮轮询
export const NOTIFY_CHANGED_EVENT = 'sa:notify-changed'
// 浏览器桌面通知开关与最低级别（本地偏好，按设备保存）
export const BROWSER_NOTIFY_KEY = 'sa-browser-notify'
export const BROWSER_NOTIFY_MIN_LEVEL_KEY = 'sa-browser-notify-min-level'
export type BrowserNotifyMinLevel = 'info' | 'warning' | 'error'

function normalizeNotifyLevel(level?: string): BrowserNotifyMinLevel {
  const v = (level ?? '').toLowerCase()
  if (v === 'error') return 'error'
  if (v === 'warning' || v === 'warn') return 'warning'
  return 'info'
}

export function browserNotifyMinLevel(): BrowserNotifyMinLevel {
  if (typeof window === 'undefined') return 'info'
  return normalizeNotifyLevel(window.localStorage.getItem(BROWSER_NOTIFY_MIN_LEVEL_KEY) ?? 'info')
}

export function setBrowserNotifyMinLevel(level: BrowserNotifyMinLevel) {
  if (typeof window === 'undefined') return
  if (level === 'info') window.localStorage.removeItem(BROWSER_NOTIFY_MIN_LEVEL_KEY)
  else window.localStorage.setItem(BROWSER_NOTIFY_MIN_LEVEL_KEY, level)
}

// 判断单条通知是否达到浏览器桌面通知的最低级别要求。
export function notificationMeetsMinLevel(level: string | undefined, minLevel: BrowserNotifyMinLevel): boolean {
  const rank = (v?: string) => {
    const normalized = normalizeNotifyLevel(v)
    return normalized === 'error' ? 2 : normalized === 'warning' ? 1 : 0
  }
  return rank(level) >= rank(minLevel)
}

export function emitNotifyChanged() {
  window.dispatchEvent(new Event(NOTIFY_CHANGED_EVENT))
}

export function browserNotifyEnabled(): boolean {
  return typeof window !== 'undefined' && 'Notification' in window && Notification.permission === 'granted' &&
    window.localStorage.getItem(BROWSER_NOTIFY_KEY) === '1'
}

// 通知文案：优先按 event + params 做本地化渲染，未知事件回退到后端下发的 title/message。
// 这样中英文界面都能显示对应语言，Webhook 仍收到服务端兜底文本。
export function notificationText(n: NotificationItem, t: TFn, i18n: I18nLike): { title: string; message: string } {
  if (n.event) {
    const base = `notify.events.${n.event}`
    if (i18n.exists(`${base}.title`)) {
      const params: Record<string, unknown> = { ...(n.params ?? {}) }
      // tracker 通知的 host 与横幅同源，显示时同样套用站点别名（未收录则原样显示主机名）
      if (typeof params.host === 'string' && params.host) params.host = siteLabel(params.host)
      if (n.params?.action) {
        const actionKey = `notify.policyActions.${n.params.action}`
        if (i18n.exists(actionKey)) params.action = t(actionKey)
      }
      const hasTitle = i18n.exists(`${base}.title`)
      const hasMessage = i18n.exists(`${base}.message`)
      if (hasTitle || hasMessage) {
        return {
          title: hasTitle ? t(`${base}.title`, params) : n.title,
          message: hasMessage ? t(`${base}.message`, params) : n.message,
        }
      }
    }
  }
  return { title: n.title, message: n.message }
}

export function categoryLabel(category: string, t: TFn, i18n: I18nLike): string {
  const key = `notify.categories.${category}`
  return i18n.exists(key) ? t(key) : category
}