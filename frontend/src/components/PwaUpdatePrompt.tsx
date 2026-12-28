import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'

// PWA 更新提示（检测到新版本时提示刷新）
export function PwaUpdatePrompt() {
  const { t } = useTranslation()
  const [show, setShow] = useState(false)

  useEffect(() => {
    if (!('serviceWorker' in navigator)) return
    let disposed = false
    let refreshing = false
    let reg: ServiceWorkerRegistration | null = null
    let unwatchWorker: (() => void) | null = null
    // 首次访问时 SW 的 clients.claim() 也会触发 controllerchange；此时页面本来就是最新版本，不必刷新
    const hadController = !!navigator.serviceWorker.controller

    const onControllerChange = () => {
      if (refreshing || !hadController) return
      refreshing = true
      window.location.reload()
    }
    const onUpdateFound = () => {
      unwatchWorker?.()
      unwatchWorker = null
      const worker = reg?.installing
      if (!worker) return
      const onStateChange = () => {
        if (!disposed && worker.state === 'installed' && navigator.serviceWorker.controller) {
          setShow(true)
        }
      }
      worker.addEventListener('statechange', onStateChange)
      unwatchWorker = () => worker.removeEventListener('statechange', onStateChange)
      onStateChange()
    }

    navigator.serviceWorker.addEventListener('controllerchange', onControllerChange)
    navigator.serviceWorker.ready.then((r) => {
      if (disposed) return
      reg = r
      r.addEventListener('updatefound', onUpdateFound)
      // ready 解析前可能已经开始安装新版本
      if (r.installing) onUpdateFound()
    })

    return () => {
      disposed = true
      navigator.serviceWorker.removeEventListener('controllerchange', onControllerChange)
      reg?.removeEventListener('updatefound', onUpdateFound)
      unwatchWorker?.()
    }
  }, [])

  if (!show) return null
  return (
    // 与 Toaster 同一档材质：此前是不透明灰块，贴在玻璃界面上会断层
    <div className="fixed bottom-4 left-1/2 -translate-x-1/2 z-50 flex items-center gap-3 px-4 py-2.5 rounded-panel glass-panel-strong text-body text-gray-700 dark:text-gray-200">
      <span>{t('pwa.newVersion')}</span>
      <button
        type="button"
        className="font-medium text-primary hover:opacity-80 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring rounded"
        onClick={() => window.location.reload()}
      >
        {t('pwa.refresh')}
      </button>
      <button
        type="button"
        className="tm-hug grid h-6 w-6 place-items-center rounded-full text-gray-400 hover:text-gray-600 dark:hover:text-gray-200 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
        aria-label={t('common.close')}
        onClick={() => setShow(false)}
      >
        ✕
      </button>
    </div>
  )
}
