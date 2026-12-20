import { useCallback, useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Bell, Loader2, Send, Webhook } from 'lucide-react'
import { notifyApi } from '@/api/notify'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/lib/toast'
import { formatDate } from '@/utils/format'
import { BROWSER_NOTIFY_KEY, emitNotifyChanged } from '@/utils/notifyText'

export function NotifySettingsTab() {
  const { t } = useTranslation()
  const [loading, setLoading] = useState(true)
  const [saving, setSaving] = useState(false)
  const [testing, setTesting] = useState(false)
  const [error, setError] = useState('')

  const [enabled, setEnabled] = useState(false)
  const [url, setUrl] = useState('')
  const [secret, setSecret] = useState('')
  const [lastDeliveredAt, setLastDeliveredAt] = useState(0)
  const [lastError, setLastError] = useState('')

  const supported = typeof window !== 'undefined' && 'Notification' in window
  const [permission, setPermission] = useState<NotificationPermission | 'unsupported'>(
    supported ? Notification.permission : 'unsupported',
  )
  const [browserOn, setBrowserOn] = useState(
    () => supported && Notification.permission === 'granted' && window.localStorage.getItem(BROWSER_NOTIFY_KEY) === '1',
  )

  const load = useCallback(
    async (silent = false) => {
      if (!silent) setLoading(true)
      try {
        const res = await notifyApi.getSettings()
        const w = res.webhook
        setEnabled(Boolean(w.enabled))
        setUrl(w.url ?? '')
        setSecret(w.secret ?? '')
        setLastDeliveredAt(w.lastDeliveredAt ?? 0)
        setLastError(w.lastError ?? '')
        setError('')
      } catch (e) {
        if (!silent) setError(e instanceof Error ? e.message : t('notify.loadFailed'))
      } finally {
        if (!silent) setLoading(false)
      }
    },
    [t],
  )

  useEffect(() => {
    void load()
  }, [load])

  const handleSave = async () => {
    if (saving) return
    if (enabled && !url.trim()) {
      toast.error(t('notify.settings.urlRequired'))
      return
    }
    setSaving(true)
    try {
      const res = await notifyApi.saveSettings({ enabled, url: url.trim(), secret: secret.trim() })
      const w = res.webhook
      setEnabled(Boolean(w.enabled))
      setUrl(w.url ?? '')
      setSecret(w.secret ?? '')
      setLastDeliveredAt(w.lastDeliveredAt ?? 0)
      setLastError(w.lastError ?? '')
      toast.success(t('notify.settings.saved'))
    } catch {
      // 错误提示由请求层统一处理
    } finally {
      setSaving(false)
    }
  }

  const handleTest = async () => {
    if (testing) return
    setTesting(true)
    try {
      await notifyApi.test()
      toast.success(t('notify.settings.testSent'))
      emitNotifyChanged()
      // Webhook 是异步投递，稍后刷新一次投递状态
      window.setTimeout(() => void load(true), 1200)
    } catch {
      // handled
    } finally {
      setTesting(false)
    }
  }

  const toggleBrowser = async (checked: boolean) => {
    if (!supported) return
    if (!checked) {
      window.localStorage.removeItem(BROWSER_NOTIFY_KEY)
      setBrowserOn(false)
      return
    }
    let perm: NotificationPermission = Notification.permission
    if (perm === 'default') {
      perm = await Notification.requestPermission()
    }
    setPermission(perm)
    if (perm === 'granted') {
      window.localStorage.setItem(BROWSER_NOTIFY_KEY, '1')
      setBrowserOn(true)
      toast.success(t('notify.settings.browserEnabled'))
    } else {
      window.localStorage.removeItem(BROWSER_NOTIFY_KEY)
      setBrowserOn(false)
      toast.error(t('notify.settings.permissionDenied'))
    }
  }

  if (loading) {
    return (
      <div className="flex flex-col items-center justify-center gap-2 py-16 text-gray-400">
        <Loader2 className="h-6 w-6 animate-spin" />
        <span className="text-footnote">{t('common.loading')}</span>
      </div>
    )
  }

  return (
    <div className="flex flex-col gap-4">
      {error && (
        <div className="flex items-center justify-between gap-2 rounded-lg border border-red-500/25 bg-red-500/[0.06] px-3 py-2 text-footnote text-red-600 dark:text-red-400">
          <span>{error}</span>
          <Button variant="ghost" size="sm" className="h-7 px-2 text-footnote" onClick={() => void load()}>
            {t('notify.retry')}
          </Button>
        </div>
      )}

      {/* Webhook 推送 */}
      <section className="rounded-xl border border-gray-200/70 bg-white/45 p-4 dark:border-white/10 dark:bg-white/[0.03]">
        <div className="flex items-start justify-between gap-3">
          <div className="flex items-start gap-2.5">
            <span className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-primary/12 text-primary">
              <Webhook className="h-4 w-4" />
            </span>
            <div>
              <h3 className="text-body font-semibold text-gray-900 dark:text-gray-100">{t('notify.settings.webhookTitle')}</h3>
              <p className="mt-0.5 text-footnote leading-relaxed text-gray-500 dark:text-gray-400">
                {t('notify.settings.webhookDesc')}
              </p>
            </div>
          </div>
          <Switch checked={enabled} onCheckedChange={setEnabled} aria-label={t('notify.settings.webhookTitle')} />
        </div>

        <div className="mt-4 grid gap-3">
          <div className="grid gap-1.5">
            <label htmlFor="notify-webhook-url" className="text-footnote font-medium text-gray-600 dark:text-gray-300">
              {t('notify.settings.webhookUrl')}
            </label>
            <Input
              id="notify-webhook-url"
              type="url"
              value={url}
              onChange={(e) => setUrl(e.target.value)}
              placeholder="https://example.com/webhook"
              className="h-9 font-mono text-footnote"
            />
          </div>
          <div className="grid gap-1.5">
            <label htmlFor="notify-webhook-secret" className="text-footnote font-medium text-gray-600 dark:text-gray-300">
              {t('notify.settings.webhookSecret')}
            </label>
            <Input
              id="notify-webhook-secret"
              type="password"
              autoComplete="new-password"
              value={secret}
              onChange={(e) => setSecret(e.target.value)}
              placeholder={t('notify.settings.webhookSecretPh')}
              className="h-9 font-mono text-footnote"
            />
            <p className="text-caption1 text-gray-400 dark:text-gray-500">{t('notify.settings.webhookSecretHint')}</p>
          </div>
        </div>

        {(lastDeliveredAt > 0 || lastError) && (
          <div className="mt-3 flex flex-wrap items-center gap-x-3 gap-y-1 text-caption1">
            {lastDeliveredAt > 0 && (
              <span className="text-emerald-600 dark:text-emerald-400">
                {t('notify.settings.lastDelivered', { time: formatDate(lastDeliveredAt, 'YYYY-MM-DD HH:mm:ss') })}
              </span>
            )}
            {lastError && (
              <span className="break-all text-red-600 dark:text-red-400">
                {t('notify.settings.lastError', { error: lastError })}
              </span>
            )}
          </div>
        )}

        <div className="mt-4 flex flex-wrap items-center gap-2">
          <Button size="sm" className="h-9 px-4 text-footnote" disabled={saving} onClick={() => void handleSave()}>
            {saving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t('common.save')}
          </Button>
          <Button variant="outline" size="sm" className="h-9 px-4 text-footnote" disabled={testing} onClick={() => void handleTest()}>
            {testing ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Send className="h-3.5 w-3.5" />}
            {t('notify.settings.test')}
          </Button>
          <span className="text-caption1 text-gray-400 dark:text-gray-500">{t('notify.settings.testHint')}</span>
        </div>
      </section>

      {/* 浏览器桌面通知 */}
      <section className="rounded-xl border border-gray-200/70 bg-white/45 p-4 dark:border-white/10 dark:bg-white/[0.03]">
        <div className="flex items-start justify-between gap-3">
          <div className="flex items-start gap-2.5">
            <span className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-primary/12 text-primary">
              <Bell className="h-4 w-4" />
            </span>
            <div>
              <h3 className="text-body font-semibold text-gray-900 dark:text-gray-100">{t('notify.settings.browserTitle')}</h3>
              <p className="mt-0.5 text-footnote leading-relaxed text-gray-500 dark:text-gray-400">
                {t('notify.settings.browserDesc')}
              </p>
              {supported && permission === 'denied' && (
                <p className="mt-1 text-caption1 text-amber-600 dark:text-amber-400">{t('notify.settings.blockedHint')}</p>
              )}
              {!supported && (
                <p className="mt-1 text-caption1 text-gray-400 dark:text-gray-500">{t('notify.settings.unsupported')}</p>
              )}
            </div>
          </div>
          <Switch
            checked={browserOn}
            disabled={!supported || permission === 'denied'}
            onCheckedChange={(v) => void toggleBrowser(v)}
            aria-label={t('notify.settings.browserTitle')}
          />
        </div>
      </section>

      <p className="px-1 text-caption1 leading-relaxed text-gray-400 dark:text-gray-500">
        {t('notify.settings.retentionHint')}
      </p>
    </div>
  )
}