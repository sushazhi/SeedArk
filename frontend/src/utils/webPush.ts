import { notifyApi } from '@/api/notify'
import { DEMO_MODE } from '@/demo'
import { browserNotifyEnabled, type BrowserNotifyMinLevel } from '@/utils/notifyText'

// 浏览器后台推送（Web Push）工具：
// 页面内轮询在应用切到后台后会被浏览器节流甚至冻结，只有把订阅交给后端、
// 由推送服务唤醒 Service Worker 才能在后台/关闭后弹出系统通知。
// 不可用时（非 HTTPS、开发态、演示模式）调用方退回页面内通知逻辑。

const SW_READY_TIMEOUT_MS = 5000

export function pushSupported(): boolean {
  return (
    import.meta.env.PROD &&
    !DEMO_MODE &&
    typeof window !== 'undefined' &&
    window.isSecureContext &&
    'serviceWorker' in navigator &&
    'PushManager' in window &&
    'Notification' in window
  )
}

function withTimeout<T>(promise: Promise<T>, ms: number): Promise<T | null> {
  return new Promise((resolve) => {
    let settled = false
    const timer = window.setTimeout(() => {
      if (settled) return
      settled = true
      resolve(null)
    }, ms)
    promise
      .then((value) => {
        if (settled) return
        settled = true
        window.clearTimeout(timer)
        resolve(value)
      })
      .catch(() => {
        if (settled) return
        settled = true
        window.clearTimeout(timer)
        resolve(null)
      })
  })
}

async function getServiceWorkerRegistration(): Promise<ServiceWorkerRegistration | null> {
  if (!('serviceWorker' in navigator)) return null
  try {
    const existing = await navigator.serviceWorker.getRegistration()
    if (existing) return existing
  } catch {
    // 忽略：继续等待 ready
  }
  return withTimeout(navigator.serviceWorker.ready, SW_READY_TIMEOUT_MS)
}

function base64UrlToUint8Array(value: string): Uint8Array<ArrayBuffer> {
  const padding = '='.repeat((4 - (value.length % 4)) % 4)
  const base64 = (value + padding).replace(/-/g, '+').replace(/_/g, '/')
  const raw = atob(base64)
  const bytes = new Uint8Array(new ArrayBuffer(raw.length))
  for (let i = 0; i < raw.length; i += 1) bytes[i] = raw.charCodeAt(i)
  return bytes
}

function arrayBufferToBase64Url(buffer: ArrayBuffer | null): string {
  if (!buffer) return ''
  const bytes = new Uint8Array(buffer)
  let binary = ''
  for (let i = 0; i < bytes.length; i += 1) binary += String.fromCharCode(bytes[i])
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
}

function serializeSubscription(sub: PushSubscription) {
  return {
    endpoint: sub.endpoint,
    keys: {
      p256dh: arrayBufferToBase64Url(sub.getKey('p256dh')),
      auth: arrayBufferToBase64Url(sub.getKey('auth')),
    },
  }
}

function assetUrl(path: string): string {
  try {
    return new URL(path, document.baseURI).href
  } catch {
    return path
  }
}

function appBaseUrl(): string {
  try {
    return new URL('./', document.baseURI).href
  } catch {
    return '/'
  }
}

// 确保当前浏览器已订阅推送并同步最低级别到后端；已订阅时只刷新记录。
export async function ensurePushSubscription(minLevel: BrowserNotifyMinLevel): Promise<boolean> {
  if (!pushSupported()) return false
  const registration = await getServiceWorkerRegistration()
  if (!registration) return false
  const { publicKey } = await notifyApi.pushKey()
  if (!publicKey) return false
  let subscription = await registration.pushManager.getSubscription()
  if (subscription) {
    // 后端 VAPID 密钥变更（例如数据目录被重置）后旧订阅无法验签，需要重新订阅
    const currentKey = subscription.options?.applicationServerKey
    if (currentKey && arrayBufferToBase64Url(currentKey) !== publicKey) {
      try {
        await subscription.unsubscribe()
      } catch {
        // 忽略：按无订阅处理
      }
      subscription = null
    }
  }
  if (!subscription) {
    subscription = await registration.pushManager.subscribe({
      userVisibleOnly: true,
      applicationServerKey: base64UrlToUint8Array(publicKey),
    })
  }
  const payload = serializeSubscription(subscription)
  if (!payload.keys.p256dh || !payload.keys.auth) return false
  await notifyApi.pushSubscribe({
    ...payload,
    minLevel: minLevel === 'info' ? '' : minLevel,
  })
  return true
}

// 解除当前浏览器的推送订阅，并通知后端删除记录。
export async function releasePushSubscription(): Promise<void> {
  if (!pushSupported()) return
  const registration = await getServiceWorkerRegistration()
  const subscription = registration ? await registration.pushManager.getSubscription() : null
  if (!subscription) return
  const endpoint = subscription.endpoint
  try {
    await subscription.unsubscribe()
  } catch {
    // 取消失败不再阻止后端清理：后端投递到失效端也会自动移除
  }
  try {
    await notifyApi.pushUnsubscribe(endpoint)
  } catch {
    // 后端不可达时静默失败
  }
}

// 应用启动或级别变化时静默同步：已有权限且开关打开时自动补建/刷新订阅。
export async function syncPushSubscription(minLevel: BrowserNotifyMinLevel): Promise<boolean> {
  if (!pushSupported() || !browserNotifyEnabled()) return false
  try {
    return await ensurePushSubscription(minLevel)
  } catch {
    return false
  }
}

export async function hasPushSubscription(): Promise<boolean> {
  if (!pushSupported()) return false
  try {
    const registration = await getServiceWorkerRegistration()
    if (!registration) return false
    return Boolean(await registration.pushManager.getSubscription())
  } catch {
    return false
  }
}

// 弹出浏览器桌面通知：优先经 Service Worker 展示（移动端浏览器禁止页面直接 new Notification，
// 且点击通知可统一聚焦/打开应用），不支持时退回页面通知构造器。
export async function showBrowserNotification(title: string, body: string, tag: string): Promise<void> {
  const icon = assetUrl('icons/icon-192.png')
  if ('serviceWorker' in navigator) {
    try {
      const registration = await navigator.serviceWorker.getRegistration()
      if (registration) {
        await registration.showNotification(title, {
          body,
          tag,
          icon,
          badge: icon,
          data: { url: appBaseUrl(), id: tag },
        })
        return
      }
    } catch {
      // 退回页面内通知
    }
  }
  try {
    const note = new Notification(title, { body, tag, icon })
    note.onclick = () => {
      window.focus()
      note.close()
    }
  } catch {
    // 无权限或平台禁止时静默忽略：桌面通知是增强能力
  }
}