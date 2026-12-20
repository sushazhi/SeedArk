import { useCallback, useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Bell, ChevronDown, Loader2, LogOut, QrCode, RefreshCw, Send } from 'lucide-react'
import QRCode from 'qrcode'
import { notifyApi } from '@/api/notify'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/lib/toast'
import { cn } from '@/lib/utils'
import { formatDate } from '@/utils/format'
import { BROWSER_NOTIFY_KEY, emitNotifyChanged } from '@/utils/notifyText'
import type { ClawBotStatus, NotificationSettings } from '@/types'
import { CHANNEL_META } from './channelMeta'

interface ChannelDraft {
  type: string
  enabled: boolean
  config: Record<string, string>
}

interface ChannelStateInfo {
  lastDeliveredAt: number
  lastError: string
}

function draftsFromSettings(settings: NotificationSettings): Record<string, ChannelDraft> {
  const next: Record<string, ChannelDraft> = {}
  for (const meta of CHANNEL_META) {
    const found = settings.channels.find((c) => c.type === meta.type)
    const config: Record<string, string> = {}
    for (const field of meta.fields) {
      config[field.key] = found?.config?.[field.key] ?? ''
    }
    next[meta.type] = { type: meta.type, enabled: Boolean(found?.enabled), config }
  }
  return next
}

function statusesFromSettings(settings: NotificationSettings): Record<string, ChannelStateInfo> {
  const next: Record<string, ChannelStateInfo> = {}
  for (const meta of CHANNEL_META) {
    const found = settings.channels.find((c) => c.type === meta.type)
    next[meta.type] = {
      lastDeliveredAt: found?.lastDeliveredAt ?? 0,
      lastError: found?.lastError ?? '',
    }
  }
  return next
}

export function NotifySettingsTab() {
  const { t } = useTranslation()
  const [loading, setLoading] = useState(true)
  const [saving, setSaving] = useState(false)
  const [testingAll, setTestingAll] = useState(false)
  const [testingChannel, setTestingChannel] = useState<string | null>(null)
  const [error, setError] = useState('')

  const [drafts, setDrafts] = useState<Record<string, ChannelDraft>>({})
  const [statuses, setStatuses] = useState<Record<string, ChannelStateInfo>>({})
  const [expanded, setExpanded] = useState<string | null>(null)
  const [clawStatus, setClawStatus] = useState<ClawBotStatus | null>(null)
  const [clawQRImage, setClawQRImage] = useState('')
  const [clawBusy, setClawBusy] = useState(false)
  const [clawLogoutBusy, setClawLogoutBusy] = useState(false)

  const supported = typeof window !== 'undefined' && 'Notification' in window
  const [permission, setPermission] = useState<NotificationPermission | 'unsupported'>(
    supported ? Notification.permission : 'unsupported',
  )
  const [browserOn, setBrowserOn] = useState(
    () => supported && Notification.permission === 'granted' && window.localStorage.getItem(BROWSER_NOTIFY_KEY) === '1',
  )

  const applySettings = useCallback((settings: NotificationSettings) => {
    setDrafts(draftsFromSettings(settings))
    setStatuses(statusesFromSettings(settings))
  }, [])

  const load = useCallback(
    async (silent = false) => {
      if (!silent) setLoading(true)
      try {
        const res = await notifyApi.getSettings()
        applySettings(res)
        setError('')
      } catch (e) {
        if (!silent) setError(e instanceof Error ? e.message : t('notify.loadFailed'))
      } finally {
        if (!silent) setLoading(false)
      }
    },
    [applySettings, t],
  )

  // 仅刷新投递状态，不覆盖用户尚未保存的表单修改
  const refreshStatuses = useCallback(async () => {
    try {
      const res = await notifyApi.getSettings()
      setStatuses(statusesFromSettings(res))
    } catch {
      // 静默失败：状态只是辅助信息
    }
  }, [])

  useEffect(() => {
    void load()
  }, [load])

  // 展开微信 ClawBot 配置时轮询扫码/接收用户状态；收起后停止轮询
  useEffect(() => {
    if (expanded !== 'wechatclawbot') return
    let cancelled = false
    let timer: number | undefined
    const tick = async () => {
      try {
        const st = await notifyApi.clawBotStatus(true)
        if (cancelled) return
        setClawStatus(st)
      } catch {
        // 状态轮询静默失败，避免每轮弹出错误提示
      }
      if (!cancelled) timer = window.setTimeout(() => void tick(), 2500)
    }
    void tick()
    return () => {
      cancelled = true
      if (timer) window.clearTimeout(timer)
    }
  }, [expanded])

  // 将 ClawBot 登录链接渲染成二维码图片
  useEffect(() => {
    const url = clawStatus?.qrcodeUrl
    if (!url) {
      setClawQRImage('')
      return
    }
    if (url.startsWith('data:image/')) {
      setClawQRImage(url)
      return
    }
    let cancelled = false
    QRCode.toDataURL(url, { width: 220, margin: 1, errorCorrectionLevel: 'M' })
      .then((data) => {
        if (!cancelled) setClawQRImage(data)
      })
      .catch(() => {
        if (!cancelled) setClawQRImage('')
      })
    return () => {
      cancelled = true
    }
  }, [clawStatus?.qrcodeUrl])

  const enabledCount = useMemo(
    () => CHANNEL_META.filter((meta) => drafts[meta.type]?.enabled).length,
    [drafts],
  )

  const handleSave = async () => {
    if (saving) return
    setSaving(true)
    try {
      const channels = CHANNEL_META.map((meta) => {
        const draft = drafts[meta.type]
        return {
          type: meta.type,
          enabled: Boolean(draft?.enabled),
          config: draft?.config ?? {},
        }
      })
      const res = await notifyApi.saveSettings({ channels })
      applySettings(res)
      toast.success(t('notify.settings.saved'))
    } catch {
      // 错误提示由请求层统一处理
    } finally {
      setSaving(false)
    }
  }

  const handleTestAll = async () => {
    if (testingAll) return
    setTestingAll(true)
    try {
      await notifyApi.test()
      toast.success(t('notify.settings.testSent'))
      emitNotifyChanged()
      // 外部推送是异步投递，稍后刷新一次投递状态
      window.setTimeout(() => void refreshStatuses(), 1200)
    } catch {
      // handled
    } finally {
      setTestingAll(false)
    }
  }

  const handleTestChannel = async (type: string) => {
    if (testingChannel) return
    setTestingChannel(type)
    try {
      await notifyApi.testChannel(type)
      toast.success(t('notify.settings.channelTestSent', { name: t(`notify.channels.${type}.name`) }))
    } catch {
      // 请求层已提示具体失败原因
    } finally {
      setTestingChannel(null)
      void refreshStatuses()
    }
  }

  const setChannelEnabled = (type: string, checked: boolean) => {
    setDrafts((prev) => {
      const current = prev[type]
      if (!current) return prev
      return { ...prev, [type]: { ...current, enabled: checked } }
    })
    setExpanded((prev) => (checked ? type : prev === type ? null : prev))
  }

  const updateChannelField = (type: string, key: string, value: string) => {
    setDrafts((prev) => {
      const current = prev[type]
      if (!current) return prev
      return {
        ...prev,
        [type]: { ...current, config: { ...current.config, [key]: value } },
      }
    })
  }

  const toggleExpanded = (type: string) => {
    setExpanded((prev) => (prev === type ? null : type))
  }

  const handleClawQRCode = async () => {
    if (clawBusy) return
    setClawBusy(true)
    try {
      const st = await notifyApi.clawBotQRCode()
      setClawStatus(st)
    } catch {
      toast.error(t('notify.settings.clawbot.qrFailed'))
    } finally {
      setClawBusy(false)
    }
  }

  const handleClawLogout = async () => {
    if (clawLogoutBusy) return
    setClawLogoutBusy(true)
    try {
      const st = await notifyApi.clawBotLogout()
      setClawStatus(st)
      toast.success(t('notify.settings.clawbot.logoutDone'))
    } catch {
      // 请求层统一提示
    } finally {
      setClawLogoutBusy(false)
    }
  }

  const useClawTarget = (userId: string) => {
    updateChannelField('wechatclawbot', 'toUser', userId)
    toast.success(t('notify.settings.clawbot.targetUsed'))
  }

  const clawStatusLabel = (raw?: string) => {
    const s = (raw ?? '').toLowerCase()
    if (!s || s === 'waiting') return t('notify.settings.clawbot.waiting')
    if (s === 'scanned' || s === 'scaned' || s === 'scan_success') return t('notify.settings.clawbot.scanned')
    if (s === 'expired') return t('notify.settings.clawbot.expired')
    if (s === 'confirmed' || s === 'success' || s === 'connected') return t('notify.settings.clawbot.confirmed')
    return raw || t('notify.settings.clawbot.waiting')
  }

  const renderStatus = (info?: ChannelStateInfo) => {
    if (!info || (info.lastDeliveredAt <= 0 && !info.lastError)) return null
    return (
      <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-0.5 text-caption1">
        {info.lastDeliveredAt > 0 && (
          <span className="text-emerald-600 dark:text-emerald-400">
            {t('notify.settings.lastDelivered', { time: formatDate(info.lastDeliveredAt, 'YYYY-MM-DD HH:mm:ss') })}
          </span>
        )}
        {info.lastError && (
          <span
            className="line-clamp-2 break-all text-red-600 dark:text-red-400"
            title={info.lastError}
          >
            {t('notify.settings.lastError', { error: info.lastError })}
          </span>
        )}
      </div>
    )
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
    <div className="flex flex-col gap-3">
      {error && (
        <div className="flex items-center justify-between gap-2 rounded-lg border border-red-500/25 bg-red-500/[0.06] px-3 py-2 text-footnote text-red-600 dark:text-red-400">
          <span>{error}</span>
          <Button type="button" variant="ghost" size="sm" className="h-7 px-2 text-footnote" onClick={() => void load()}>
            {t('notify.retry')}
          </Button>
        </div>
      )}

      {/* 推送渠道工具栏 */}
      <div className="glass-subcard sticky top-0 z-10 flex flex-col gap-2 rounded-tile p-3 sm:flex-row sm:items-center sm:justify-between">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-body font-semibold text-gray-900 dark:text-gray-100">{t('notify.settings.channelsTitle')}</h3>
            <span className="rounded-full bg-primary/10 px-1.5 py-0.5 text-caption1 font-medium leading-none text-primary">
              {t('notify.settings.enabledCount', { count: enabledCount, total: CHANNEL_META.length })}
            </span>
          </div>
          <p className="mt-1 text-caption1 leading-relaxed text-gray-500 dark:text-gray-400">{t('notify.settings.channelsHint')}</p>
        </div>
        <div className="flex shrink-0 flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="h-9 px-3 text-footnote"
            disabled={testingAll || saving}
            onClick={() => void handleTestAll()}
          >
            {testingAll ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Send className="h-3.5 w-3.5" />}
            {t('notify.settings.test')}
          </Button>
          <Button
            type="button"
            size="sm"
            className="h-9 px-4 text-footnote"
            disabled={saving}
            onClick={() => void handleSave()}
          >
            {saving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t('common.save')}
          </Button>
        </div>
      </div>

      {/* 外部推送渠道列表 */}
      <div className="flex flex-col gap-2">
        {CHANNEL_META.map((meta) => {
          const draft = drafts[meta.type]
          if (!draft) return null
          const isOpen = expanded === meta.type
          const status = statuses[meta.type]
          const Icon = meta.icon
          return (
            <section
              key={meta.type}
              className={cn(
                'overflow-hidden rounded-xl border transition-colors',
                draft.enabled
                  ? 'border-primary/25 bg-primary/[0.03] dark:border-primary/25 dark:bg-primary/[0.05]'
                  : 'border-gray-200/70 bg-white/45 dark:border-white/10 dark:bg-white/[0.03]',
              )}
            >
              <div className="flex items-center gap-2.5 p-3">
                <span
                  className={cn(
                    'flex h-8 w-8 shrink-0 items-center justify-center rounded-full',
                    draft.enabled
                      ? 'bg-primary/12 text-primary'
                      : 'bg-gray-500/10 text-gray-500 dark:text-gray-400',
                  )}
                >
                  <Icon className="h-4 w-4" />
                </span>
                <button
                  type="button"
                  className="min-w-0 flex-1 text-left"
                  onClick={() => toggleExpanded(meta.type)}
                  aria-expanded={isOpen}
                >
                  <div className="flex flex-wrap items-center gap-1.5">
                    <h4 className="text-footnote font-semibold text-gray-900 dark:text-gray-100">
                      {t(`notify.channels.${meta.type}.name`)}
                    </h4>
                    {draft.enabled && (
                      <span className="rounded-full bg-primary/10 px-1.5 py-0.5 text-[10px] font-medium leading-none text-primary">
                        {t('notify.settings.enabledBadge')}
                      </span>
                    )}
                  </div>
                  <p className="mt-0.5 text-caption1 leading-relaxed text-gray-500 dark:text-gray-400">
                    {t(`notify.channels.${meta.type}.desc`)}
                  </p>
                  {renderStatus(status)}
                </button>
                <Switch
                  checked={draft.enabled}
                  onCheckedChange={(checked) => setChannelEnabled(meta.type, checked)}
                  aria-label={t(`notify.channels.${meta.type}.name`)}
                />
                <button
                  type="button"
                  className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full text-gray-400 transition-colors hover:bg-gray-500/10 hover:text-gray-600 dark:hover:text-gray-200"
                  onClick={() => toggleExpanded(meta.type)}
                  aria-label={t('notify.settings.toggleConfig')}
                  aria-expanded={isOpen}
                >
                  <ChevronDown className={cn('h-4 w-4 transition-transform', isOpen && 'rotate-180')} />
                </button>
              </div>
              {isOpen && (
                <div className="border-t border-gray-200/60 px-3 pb-3 pt-3 dark:border-white/10">
                  {meta.type === 'wechatclawbot' && (
                    <div className="mb-3 rounded-lg border border-gray-200/70 bg-white/55 p-3 dark:border-white/10 dark:bg-white/[0.04]">
                      <div className="flex flex-wrap items-start justify-between gap-2">
                        <div className="flex min-w-0 items-start gap-2">
                          <span
                            className={cn(
                              'mt-0.5 flex h-7 w-7 shrink-0 items-center justify-center rounded-full',
                              clawStatus?.connected
                                ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                                : 'bg-primary/12 text-primary',
                            )}
                          >
                            <QrCode className="h-3.5 w-3.5" />
                          </span>
                          <div className="min-w-0">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <h5 className="text-footnote font-semibold text-gray-900 dark:text-gray-100">
                                {t('notify.settings.clawbot.loginTitle')}
                              </h5>
                              <span
                                className={cn(
                                  'rounded-full px-1.5 py-0.5 text-[10px] font-medium leading-none',
                                  clawStatus?.connected
                                    ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                                    : 'bg-gray-500/10 text-gray-500 dark:text-gray-400',
                                )}
                              >
                                {clawStatus?.connected
                                  ? t('notify.settings.clawbot.connected')
                                  : t('notify.settings.clawbot.notConnected')}
                              </span>
                            </div>
                            {clawStatus?.connected && clawStatus.accountId && (
                              <p className="mt-1 text-caption1 text-gray-500 dark:text-gray-400">
                                {t('notify.settings.clawbot.account', { id: clawStatus.accountId })}
                              </p>
                            )}
                            <p className="mt-1 text-caption1 leading-relaxed text-gray-500 dark:text-gray-400">
                              {t('notify.settings.clawbot.loginHint')}
                            </p>
                          </div>
                        </div>
                        {clawStatus?.connected ? (
                          <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            className="h-8 px-2.5 text-caption1"
                            disabled={clawLogoutBusy}
                            onClick={() => void handleClawLogout()}
                          >
                            {clawLogoutBusy ? (
                              <Loader2 className="h-3.5 w-3.5 animate-spin" />
                            ) : (
                              <LogOut className="h-3.5 w-3.5" />
                            )}
                            {t('notify.settings.clawbot.logout')}
                          </Button>
                        ) : (
                          <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            className="h-8 px-2.5 text-caption1"
                            disabled={clawBusy}
                            onClick={() => void handleClawQRCode()}
                          >
                            {clawBusy ? (
                              <Loader2 className="h-3.5 w-3.5 animate-spin" />
                            ) : (
                              <RefreshCw className="h-3.5 w-3.5" />
                            )}
                            {clawStatus?.qrcodeUrl
                              ? t('notify.settings.clawbot.refreshQR')
                              : t('notify.settings.clawbot.login')}
                          </Button>
                        )}
                      </div>
                      {!clawStatus?.connected && clawStatus?.qrcodeUrl && (
                        <div className="mt-3 flex flex-col items-center gap-2 rounded-lg bg-white p-3 dark:bg-white/95">
                          {clawQRImage ? (
                            <img
                              src={clawQRImage}
                              alt="WeChat ClawBot QR Code"
                              className="h-44 w-44"
                            />
                          ) : (
                            <div className="flex h-44 w-44 items-center justify-center px-3 text-center text-caption1 text-gray-400">
                              {t('notify.settings.clawbot.qrImageFailed')}
                            </div>
                          )}
                          <p className="text-caption1 text-gray-600 dark:text-gray-700">
                            {t('notify.settings.clawbot.scanHint', {
                              status: clawStatusLabel(clawStatus.qrcodeStatus),
                            })}
                          </p>
                        </div>
                      )}
                      {clawStatus?.message && !clawStatus.connected && (
                        <p className="mt-2 break-all text-caption1 text-amber-600 dark:text-amber-400">
                          {clawStatus.message}
                        </p>
                      )}
                      <div className="mt-3 border-t border-gray-200/60 pt-2 dark:border-white/10">
                        <p className="text-caption1 font-medium text-gray-600 dark:text-gray-300">
                          {t('notify.settings.clawbot.targetsTitle')}
                        </p>
                        {clawStatus?.knownTargets?.length ? (
                          <div className="mt-1.5 flex flex-col gap-1">
                            {clawStatus.knownTargets.slice(0, 5).map((target) => (
                              <div
                                key={target.userId}
                                className="flex items-center justify-between gap-2 text-caption1"
                              >
                                <span className="min-w-0 truncate text-gray-600 dark:text-gray-300">
                                  {target.username || target.userId}
                                  <span className="ml-1 text-gray-400">({target.userId})</span>
                                </span>
                                <button
                                  type="button"
                                  className="shrink-0 text-primary hover:underline"
                                  onClick={() => useClawTarget(target.userId)}
                                >
                                  {t('notify.settings.clawbot.useTarget')}
                                </button>
                              </div>
                            ))}
                          </div>
                        ) : (
                          <p className="mt-1 text-caption1 text-gray-400 dark:text-gray-500">
                            {t('notify.settings.clawbot.noTargets')}
                          </p>
                        )}
                      </div>
                    </div>
                  )}                  <div className="grid gap-3">
                    {meta.fields.map((field) => (
                      <div key={field.key} className="grid gap-1.5">
                        <label
                          htmlFor={`notify-ch-${meta.type}-${field.key}`}
                          className="text-footnote font-medium text-gray-600 dark:text-gray-300"
                        >
                          {t(field.labelKey)}
                        </label>
                        <Input
                          id={`notify-ch-${meta.type}-${field.key}`}
                          type={field.secret ? 'password' : 'text'}
                          autoComplete="new-password"
                          spellCheck={false}
                          value={draft.config[field.key] ?? ''}
                          onChange={(e) => updateChannelField(meta.type, field.key, e.target.value)}
                          placeholder={field.placeholder}
                          className={cn('h-9 text-footnote', field.secret && 'font-mono')}
                        />
                        {field.hintKey && (
                          <p className="text-caption1 leading-relaxed text-gray-400 dark:text-gray-500">{t(field.hintKey)}</p>
                        )}
                      </div>
                    ))}
                  </div>
                  <div className="mt-3 flex flex-wrap items-center gap-2">
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      className="h-8 px-3 text-footnote"
                      disabled={testingChannel !== null}
                      onClick={() => void handleTestChannel(meta.type)}
                    >
                      {testingChannel === meta.type ? (
                        <Loader2 className="h-3.5 w-3.5 animate-spin" />
                      ) : (
                        <Send className="h-3.5 w-3.5" />
                      )}
                      {t('notify.settings.channelTest')}
                    </Button>
                    <span className="text-caption1 text-gray-400 dark:text-gray-500">{t('notify.settings.channelTestHint')}</span>
                  </div>
                </div>
              )}
            </section>
          )
        })}
      </div>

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