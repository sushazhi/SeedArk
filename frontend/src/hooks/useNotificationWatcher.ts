import { useEffect } from 'react'
import { notifyApi } from '@/api/notify'
import i18n from '@/i18n'
import { useAppStore } from '@/stores/appStore'
import {
  browserNotifyEnabled,
  browserNotifyMinLevel,
  NOTIFY_CHANGED_EVENT,
  notificationMeetsMinLevel,
  notificationText,
} from '@/utils/notifyText'
import { showBrowserNotification, syncPushSubscription } from '@/utils/webPush'

// 全局通知监听：轮询未读摘要更新顶栏角标；开启浏览器桌面通知时，
// 未读数增加会拉取最新未读通知并弹出系统通知（点击聚焦窗口）。
// 开启过桌面通知且环境支持 Web Push 时，顺带把推送订阅同步给后端，
// 保证应用切后台/关闭时也能由推送服务唤醒 Service Worker 弹出通知。
export function useNotificationWatcher() {
  useEffect(() => {
    let cancelled = false
    let first = true
    let lastUnread = -1
    let lastNotified = Math.floor(Date.now() / 1000)
    let busy = false
    let pending = false

    // 静默升级：已授权且开关打开时补建/刷新后台推送订阅（失败不影响页面内通知）
    if (browserNotifyEnabled()) {
      void syncPushSubscription(browserNotifyMinLevel())
    }

    const showBrowserNotifications = async () => {
      if (!browserNotifyEnabled()) return
      try {
        const res = await notifyApi.list({ filter: 'unread', limit: 10 })
        const freshAll = res.items.filter((n) => !n.read && n.time > lastNotified).reverse()
        if (freshAll.length === 0) return
        lastNotified = Math.max(lastNotified, ...freshAll.map((n) => n.time))
        const minLevel = browserNotifyMinLevel()
        const fresh = freshAll.filter((n) => notificationMeetsMinLevel(n.level, minLevel))
        if (fresh.length === 0) return
        for (const n of fresh) {
          if (cancelled) return
          const text = notificationText(n, i18n.t.bind(i18n), i18n)
          await showBrowserNotification(text.title, text.message, n.id)
        }
      } catch {
        // 忽略：桌面通知是增强能力，失败不影响角标轮询
      }
    }

    const poll = async () => {
      if (busy) {
        // 正在请求时又有新事件（如 WS 通知广播），本轮结束后补拉一次，避免被后台节流拖到下一轮
        pending = true
        return
      }
      busy = true
      try {
        const sum = await notifyApi.summary()
        if (cancelled) return
        useAppStore.getState().setNotifyUnread(sum.unread)
        if (!first && sum.unread > lastUnread) {
          void showBrowserNotifications()
        }
        lastUnread = sum.unread
        first = false
      } catch {
        // 通知服务不可用时不打扰用户（例如旧版后端或降级启动）
      } finally {
        busy = false
        if (pending && !cancelled) {
          pending = false
          void poll()
        }
      }
    }

    void poll()
    const timer = window.setInterval(() => void poll(), 15000)
    const onChanged = () => void poll()
    const onVisible = () => {
      if (document.visibilityState === 'visible') void poll()
    }
    window.addEventListener(NOTIFY_CHANGED_EVENT, onChanged)
    document.addEventListener('visibilitychange', onVisible)
    return () => {
      cancelled = true
      window.clearInterval(timer)
      window.removeEventListener(NOTIFY_CHANGED_EVENT, onChanged)
      document.removeEventListener('visibilitychange', onVisible)
    }
  }, [])
}