import { useCallback, useEffect, useMemo, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Bell, ChevronDown, Loader2, LogOut, QrCode, RefreshCw, Send } from 'lucide-react'
import QRCode from 'qrcode'
import { notifyApi } from '@/api/notify'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/lib/toast'
import { DEMO_MODE } from '@/demo'
import { cn } from '@/lib/utils'
import { formatDate } from '@/utils/format'
import {
  BROWSER_NOTIFY_KEY,
  browserNotifyMinLevel,
  categoryLabel,
  emitNotifyChanged,
  setBrowserNotifyMinLevel,
  type BrowserNotifyMinLevel,
} from '@/utils/notifyText'
import {
  ensurePushSubscription,
  hasPushSubscription,
  pushSupported,
  releasePushSubscription,
  syncPushSubscription,
} from '@/utils/webPush'
import type { BotQRAuthStatus, ClawBotStatus, NotificationSettings } from '@/types'
import { CHANNEL_META, MASKED_CREDENTIAL, NOTIFY_CATEGORIES, NOTIFY_MIN_LEVELS } from './channelMeta'

interface ChannelDraft {
  type: string
  enabled: boolean
  config: Record<string, string>
  categories: string[]
  minLevel: string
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
    next[meta.type] = {
      type: meta.type,
      enabled: Boolean(found?.enabled),
      config,
      categories: Array.isArray(found?.categories) ? [...found.categories] : [],
      minLevel: found?.minLevel ?? '',
    }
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

type QRChannelType = 'wechatclawbot' | 'qqbot' | 'feishu' | 'dingtalk'

function isQRChannel(type: string | null | undefined): type is QRChannelType {
  return type === 'wechatclawbot' || type === 'qqbot' || type === 'feishu' || type === 'dingtalk'
}

interface BotQRLoginPanelProps {
  status: BotQRAuthStatus | null
  title: string
  hint: string
  accountLabelKey: string
  scanHint: string
  busy: boolean
  logoutBusy: boolean
  onRequestQR: () => void
  onLogout: () => void
  children?: ReactNode
}

function BotQRLoginPanel({
  status,
  title,
  hint,
  accountLabelKey,
  scanHint,
  busy,
  logoutBusy,
  onRequestQR,
  onLogout,
  children,
}: BotQRLoginPanelProps) {
  const { t } = useTranslation()
  const [qrImage, setQrImage] = useState('')
  const qrcodeUrl = status?.qrcodeUrl

  useEffect(() => {
    if (!qrcodeUrl) {
      setQrImage('')
      return
    }
    if (qrcodeUrl.startsWith('data:image/')) {
      setQrImage(qrcodeUrl)
      return
    }
    let cancelled = false
    QRCode.toDataURL(qrcodeUrl, { width: 220, margin: 1, errorCorrectionLevel: 'M' })
      .then((data) => {
        if (!cancelled) setQrImage(data)
      })
      .catch(() => {
        if (!cancelled) setQrImage('')
      })
    return () => {
      cancelled = true
    }
  }, [qrcodeUrl])

  const connected = Boolean(status?.connected)
  const accountId = status?.accountId || status?.appId || status?.clientId

  return (
    <div className="mb-3 rounded-lg border border-gray-200/70 bg-white/55 p-3 dark:border-white/10 dark:bg-white/[0.04]">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="flex min-w-0 items-start gap-2">
          <span
            className={cn(
              'mt-0.5 flex h-7 w-7 shrink-0 items-center justify-center rounded-full',
              connected
                ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                : 'bg-primary/12 text-primary',
            )}
          >
            <QrCode className="h-3.5 w-3.5" />
          </span>
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-1.5">
              <h5 className="text-footnote font-semibold text-gray-900 dark:text-gray-100">{title}</h5>
              <span
                className={cn(
                  'rounded-full px-1.5 py-0.5 text-caption2 font-medium leading-none',
                  connected
                    ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                    : 'bg-gray-500/10 text-gray-500 dark:text-gray-400',
                )}
              >
                {connected ? t('notify.settings.clawbot.connected') : t('notify.settings.clawbot.notConnected')}
              </span>
            </div>
            {connected && accountId && (
              <p className="mt-1 break-all text-caption1 text-gray-500 dark:text-gray-400">
                {t(accountLabelKey, { id: accountId })}
              </p>
            )}
            <p className="mt-1 text-caption1 leading-relaxed text-gray-500 dark:text-gray-400">{hint}</p>
          </div>
        </div>
        {connected ? (
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="h-8 px-2.5 text-caption1"
            disabled={logoutBusy}
            onClick={onLogout}
          >
            {logoutBusy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <LogOut className="h-3.5 w-3.5" />}
            {t('notify.settings.clawbot.logout')}
          </Button>
        ) : (
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="h-8 px-2.5 text-caption1"
            disabled={busy}
            onClick={onRequestQR}
          >
            {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <RefreshCw className="h-3.5 w-3.5" />}
            {status?.qrcodeUrl ? t('notify.settings.clawbot.refreshQR') : t('notify.settings.clawbot.login')}
          </Button>
        )}
      </div>
      {!connected && status?.qrcodeUrl && (
        <div className="mt-3 flex flex-col items-center gap-2 rounded-lg bg-white p-3 dark:bg-white/95">
          {qrImage ? (
            <img src={qrImage} alt={title} className="h-44 w-44" />
          ) : (
            <div className="flex h-44 w-44 items-center justify-center px-3 text-center text-caption1 text-gray-400">
              {t('notify.settings.clawbot.qrImageFailed')}
            </div>
          )}
          <p className="text-caption1 text-gray-600 dark:text-gray-700">{scanHint}</p>
        </div>
      )}
      {status?.message && !connected && (
        <p className="mt-2 break-all text-caption1 text-amber-600 dark:text-amber-400">{status.message}</p>
      )}
      {children}
    </div>
  )
}

export function NotifySettingsTab() {
  const { t, i18n } = useTranslation()
  const [loading, setLoading] = useState(true)
  const [saving, setSaving] = useState(false)
  const [testingAll, setTestingAll] = useState(false)
  const [testingChannel, setTestingChannel] = useState<string | null>(null)
  const [error, setError] = useState('')

  const [drafts, setDrafts] = useState<Record<string, ChannelDraft>>({})
  const [statuses, setStatuses] = useState<Record<string, ChannelStateInfo>>({})
  const [expanded, setExpanded] = useState<string | null>(null)
  const [clawStatus, setClawStatus] = useState<ClawBotStatus | null>(null)
  const [clawBusy, setClawBusy] = useState(false)
  const [clawLogoutBusy, setClawLogoutBusy] = useState(false)
  const [botStatuses, setBotStatuses] = useState<Record<'qqbot' | 'feishu' | 'dingtalk', BotQRAuthStatus | null>>({
    qqbot: null,
    feishu: null,
    dingtalk: null,
  })
  const [qrBusyType, setQrBusyType] = useState<string | null>(null)
  const [qrLogoutType, setQrLogoutType] = useState<string | null>(null)

  const supported = typeof window !== 'undefined' && 'Notification' in window
  const [permission, setPermission] = useState<NotificationPermission | 'unsupported'>(
    supported ? Notification.permission : 'unsupported',
  )
  const [browserOn, setBrowserOn] = useState(
    () => supported && Notification.permission === 'granted' && window.localStorage.getItem(BROWSER_NOTIFY_KEY) === '1',
  )
  const [browserMinLevel, setBrowserMinLevelState] = useState<BrowserNotifyMinLevel>(() => browserNotifyMinLevel())
  const [pushActive, setPushActive] = useState(false)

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

  // 检测当前浏览器是否已建立 Web Push 订阅（用于展示「后台推送已启用」状态）
  useEffect(() => {
    let cancelled = false
    if (!supported || !pushSupported()) {
      setPushActive(false)
      return
    }
    void hasPushSubscription().then((active) => {
      if (!cancelled) setPushActive(active)
    })
    return () => {
      cancelled = true
    }
  }, [supported, browserOn])

  const applyBotStatusDraft = useCallback((type: 'qqbot' | 'feishu' | 'dingtalk', st: BotQRAuthStatus) => {
    if (!st.connected) return
    setDrafts((prev) => {
      const current = prev[type]
      if (!current) return prev
      const config = { ...current.config }
      let changed = false
      if (type === 'dingtalk') {
        if (!config.clientId && st.clientId) {
          config.clientId = st.clientId
          changed = true
        }
      } else {
        if (!config.appId && st.appId) {
          config.appId = st.appId
          changed = true
        }
        if (!config.openId && st.openId) {
          config.openId = st.openId
          changed = true
        }
      }
      return changed ? { ...prev, [type]: { ...current, config } } : prev
    })
  }, [])

  // 展开扫码绑定渠道时轮询登录/绑定状态；收起后停止轮询
  useEffect(() => {
    if (!isQRChannel(expanded)) return
    let cancelled = false
    let timer: number | undefined
    const tick = async () => {
      try {
        if (expanded === 'wechatclawbot') {
          const st = await notifyApi.clawBotStatus(true)
          if (cancelled) return
          setClawStatus(st)
        } else if (expanded === 'qqbot') {
          const st = await notifyApi.qqBotStatus(true)
          if (cancelled) return
          setBotStatuses((prev) => ({ ...prev, qqbot: st }))
          applyBotStatusDraft('qqbot', st)
        } else if (expanded === 'feishu') {
          const st = await notifyApi.feishuAuthStatus(true)
          if (cancelled) return
          setBotStatuses((prev) => ({ ...prev, feishu: st }))
          applyBotStatusDraft('feishu', st)
        } else if (expanded === 'dingtalk') {
          const st = await notifyApi.dingtalkAuthStatus(true)
          if (cancelled) return
          setBotStatuses((prev) => ({ ...prev, dingtalk: st }))
          applyBotStatusDraft('dingtalk', st)
        }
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
  }, [expanded, applyBotStatusDraft])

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
        const config = { ...(draft?.config ?? {}) }
        for (const field of meta.fields) {
          // 敏感字段未改动时回显的是掩码：不提交该字段，由后端沿用旧值，
          // 避免把掩码写回成真实凭据（缺陷 #19/#20）。
          // contextToken 例外：后端需要区分「掩码=沿用旧值」与「省略/空串=显式清空」，
          // 因此保留掩码提交，不能在这里删除（否则每次保存都会清空 ClawBot 令牌）。
          if (field.secret && field.key !== 'contextToken' && config[field.key] === MASKED_CREDENTIAL) {
            delete config[field.key]
          }
        }
        return {
          type: meta.type,
          enabled: Boolean(draft?.enabled),
          config,
          categories: draft?.categories ?? [],
          minLevel: draft?.minLevel ?? '',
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

  const toggleChannelCategory = (type: string, category: string) => {
    setDrafts((prev) => {
      const current = prev[type]
      if (!current) return prev
      const allSelected = current.categories.length === 0
      const active = allSelected || current.categories.includes(category)
      const base = allSelected ? [...NOTIFY_CATEGORIES] : current.categories
      const next = active ? base.filter((item) => item !== category) : [...base, category]
      if (next.length === 0) {
        toast.error(t('notify.settings.categoryRequired'))
        return prev
      }
      const ordered = NOTIFY_CATEGORIES.filter((item) => next.includes(item))
      return {
        ...prev,
        [type]: {
          ...current,
          categories: ordered.length === NOTIFY_CATEGORIES.length ? [] : ordered,
        },
      }
    })
  }

  const updateChannelMinLevel = (type: string, value: string) => {
    setDrafts((prev) => {
      const current = prev[type]
      if (!current) return prev
      return { ...prev, [type]: { ...current, minLevel: value === 'info' ? '' : value } }
    })
  }

  const handleBrowserMinLevelChange = (value: string) => {
    const level: BrowserNotifyMinLevel = value === 'error' ? 'error' : value === 'warning' ? 'warning' : 'info'
    setBrowserNotifyMinLevel(level)
    setBrowserMinLevelState(level)
    // 已启用后台推送时把新的最低级别同步到后端，由后端按订阅筛选投递
    if (browserOn && pushActive) void syncPushSubscription(level)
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

  const handleBotQRCode = async (type: 'qqbot' | 'feishu' | 'dingtalk') => {
    if (qrBusyType) return
    setQrBusyType(type)
    try {
      const st =
        type === 'qqbot'
          ? await notifyApi.qqBotQRCode()
          : type === 'feishu'
            ? await notifyApi.feishuAuthQRCode()
            : await notifyApi.dingtalkAuthQRCode()
      setBotStatuses((prev) => ({ ...prev, [type]: st }))
      applyBotStatusDraft(type, st)
    } catch {
      toast.error(t('notify.settings.clawbot.qrFailed'))
    } finally {
      setQrBusyType(null)
    }
  }

  const handleBotLogout = async (type: 'qqbot' | 'feishu' | 'dingtalk') => {
    if (qrLogoutType) return
    setQrLogoutType(type)
    try {
      const st =
        type === 'qqbot'
          ? await notifyApi.qqBotLogout()
          : type === 'feishu'
            ? await notifyApi.feishuAuthLogout()
            : await notifyApi.dingtalkAuthLogout()
      setBotStatuses((prev) => ({ ...prev, [type]: st }))
      setDrafts((prev) => {
        const current = prev[type]
        if (!current) return prev
        const config = { ...current.config }
        if (type === 'dingtalk') {
          delete config.clientId
          delete config.clientSecret
        } else {
          delete config.appId
          delete config.appSecret
        }
        return { ...prev, [type]: { ...current, config } }
      })
      toast.success(
        t(
          type === 'qqbot'
            ? 'notify.settings.botAuth.qqbotLogoutDone'
            : type === 'feishu'
              ? 'notify.settings.botAuth.feishuLogoutDone'
              : 'notify.settings.botAuth.dingtalkLogoutDone',
        ),
      )
    } catch {
      // 请求层统一提示
    } finally {
      setQrLogoutType(null)
    }
  }

  const useClawTarget = (userId: string) => {
    updateChannelField('wechatclawbot', 'toUser', userId)
    toast.success(t('notify.settings.clawbot.targetUsed'))
  }

  const qrStatusLabel = (raw?: string) => {
    const s = (raw ?? '').toLowerCase()
    if (!s || s === 'waiting' || s === 'pending') return t('notify.settings.clawbot.waiting')
    if (s === 'scanned' || s === 'scaned' || s === 'scan_success') return t('notify.settings.clawbot.scanned')
    if (s === 'expired' || s === 'expired_token') return t('notify.settings.clawbot.expired')
    if (s === 'failed' || s === 'denied' || s === 'access_denied') return t('notify.settings.botAuth.failed')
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
      setPushActive(false)
      void releasePushSubscription()
      return
    }
    let perm: NotificationPermission = Notification.permission
    if (perm === 'default') {
      perm = await Notification.requestPermission()
    }
    setPermission(perm)
    if (perm !== 'granted') {
      window.localStorage.removeItem(BROWSER_NOTIFY_KEY)
      setBrowserOn(false)
      toast.error(t('notify.settings.permissionDenied'))
      return
    }
    window.localStorage.setItem(BROWSER_NOTIFY_KEY, '1')
    setBrowserOn(true)
    if (pushSupported()) {
      // 订阅 Web Push：应用在后台/关闭时由推送服务唤醒 Service Worker 弹通知
      const ok = await ensurePushSubscription(browserMinLevel).catch(() => false)
      setPushActive(ok)
      if (!ok) {
        toast.error(t('notify.settings.browserPushFailed'))
        return
      }
    }
    toast.success(t('notify.settings.browserEnabled'))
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

      {/* 推送渠道工具栏：移动端滚动时需使用不透明背景，避免透出下方渠道卡片文字 */}
      <div className="sticky top-0 z-10 flex flex-col gap-2 rounded-tile border border-gray-200/70 bg-white p-3 shadow-sm dark:bg-gray-900 sm:flex-row sm:items-center sm:justify-between">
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
          const qrType = isQRChannel(meta.type) ? meta.type : null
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
                      <span className="rounded-full bg-primary/10 px-1.5 py-0.5 text-caption2 font-medium leading-none text-primary">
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
                  {qrType && (
                    <BotQRLoginPanel
                      status={qrType === 'wechatclawbot' ? clawStatus : botStatuses[qrType]}
                      title={t(
                        qrType === 'wechatclawbot'
                          ? 'notify.settings.clawbot.loginTitle'
                          : qrType === 'qqbot'
                            ? 'notify.settings.botAuth.qqbotTitle'
                            : qrType === 'feishu'
                              ? 'notify.settings.botAuth.feishuTitle'
                              : 'notify.settings.botAuth.dingtalkTitle',
                      )}
                      hint={t(
                        qrType === 'wechatclawbot'
                          ? 'notify.settings.clawbot.loginHint'
                          : qrType === 'qqbot'
                            ? 'notify.settings.botAuth.qqbotHint'
                            : qrType === 'feishu'
                              ? 'notify.settings.botAuth.feishuHint'
                              : 'notify.settings.botAuth.dingtalkHint',
                      )}
                      accountLabelKey={
                        qrType === 'wechatclawbot'
                          ? 'notify.settings.clawbot.account'
                          : qrType === 'dingtalk'
                            ? 'notify.settings.botAuth.clientId'
                            : 'notify.settings.botAuth.appId'
                      }
                      scanHint={t(
                        qrType === 'wechatclawbot' ? 'notify.settings.clawbot.scanHint' : 'notify.settings.botAuth.scanHint',
                        {
                          status: qrStatusLabel(
                            qrType === 'wechatclawbot' ? clawStatus?.qrcodeStatus : botStatuses[qrType]?.qrcodeStatus,
                          ),
                        },
                      )}
                      busy={qrType === 'wechatclawbot' ? clawBusy : qrBusyType === qrType}
                      logoutBusy={qrType === 'wechatclawbot' ? clawLogoutBusy : qrLogoutType === qrType}
                      onRequestQR={() => {
                        if (qrType === 'wechatclawbot') void handleClawQRCode()
                        else void handleBotQRCode(qrType)
                      }}
                      onLogout={() => {
                        if (qrType === 'wechatclawbot') void handleClawLogout()
                        else void handleBotLogout(qrType)
                      }}
                    >
                      {qrType === 'wechatclawbot' && (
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
                      )}
                    </BotQRLoginPanel>
                  )}
                  <div className="grid gap-3">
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
                  <div className="mt-3 grid gap-3 rounded-lg border border-gray-200/60 bg-white/40 p-3 dark:border-white/10 dark:bg-white/[0.02]">
                    <div className="grid gap-1.5">
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-footnote font-medium text-gray-600 dark:text-gray-300">
                          {t('notify.settings.pushCategories')}
                        </span>
                        <button
                          type="button"
                          className="text-caption1 text-primary hover:underline"
                          onClick={() => {
                            setDrafts((prev) => {
                              const current = prev[meta.type]
                              if (!current) return prev
                              return { ...prev, [meta.type]: { ...current, categories: [] } }
                            })
                          }}
                        >
                          {t('notify.settings.selectAllCategories')}
                        </button>
                      </div>
                      <div className="flex flex-wrap gap-1.5">
                        {NOTIFY_CATEGORIES.map((cat) => {
                          const active = draft.categories.length === 0 || draft.categories.includes(cat)
                          return (
                            <button
                              key={cat}
                              type="button"
                              aria-pressed={active}
                              onClick={() => toggleChannelCategory(meta.type, cat)}
                              className={cn(
                                'rounded-full border px-2.5 py-1 text-caption1 transition-colors',
                                active
                                  ? 'border-primary/40 bg-primary/12 text-primary'
                                  : 'border-gray-200 bg-transparent text-gray-500 hover:border-gray-300 dark:border-white/10 dark:text-gray-400',
                              )}
                            >
                              {categoryLabel(cat, t, i18n)}
                            </button>
                          )
                        })}
                      </div>
                      <p className="text-caption1 leading-relaxed text-gray-400 dark:text-gray-500">
                        {t('notify.settings.pushCategoriesHint')}
                      </p>
                    </div>
                    <div className="grid gap-1.5">
                      <label
                        htmlFor={`notify-ch-${meta.type}-min-level`}
                        className="text-footnote font-medium text-gray-600 dark:text-gray-300"
                      >
                        {t('notify.settings.minLevel')}
                      </label>
                      <Select
                        value={draft.minLevel || 'info'}
                        onValueChange={(value) => updateChannelMinLevel(meta.type, value)}
                      >
                        <SelectTrigger
                          id={`notify-ch-${meta.type}-min-level`}
                          className="h-9 text-footnote"
                          aria-label={t('notify.settings.minLevel')}
                        >
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          {NOTIFY_MIN_LEVELS.map((level) => (
                            <SelectItem key={level.value} value={level.value}>
                              {t(level.labelKey)}
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                      <p className="text-caption1 leading-relaxed text-gray-400 dark:text-gray-500">
                        {t('notify.settings.minLevelHint')}
                      </p>
                    </div>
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
              {supported && browserOn && pushActive && pushSupported() && (
                <p className="mt-1 text-caption1 text-emerald-600 dark:text-emerald-400">
                  {t('notify.settings.browserPushActive')}
                </p>
              )}
              {supported && !DEMO_MODE && !pushSupported() && (
                <p className="mt-1 text-caption1 text-amber-600 dark:text-amber-400">
                  {t('notify.settings.browserPushFallback')}
                </p>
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
        <div className="mt-3 flex flex-col gap-2 border-t border-gray-200/60 pt-3 dark:border-white/10 sm:flex-row sm:items-center sm:justify-between">
          <div className="min-w-0">
            <span className="text-footnote font-medium text-gray-600 dark:text-gray-300">
              {t('notify.settings.browserMinLevel')}
            </span>
            <p className="text-caption1 leading-relaxed text-gray-400 dark:text-gray-500">
              {t('notify.settings.browserMinLevelHint')}
            </p>
          </div>
          <Select value={browserMinLevel} onValueChange={handleBrowserMinLevelChange}>
            <SelectTrigger
              className="h-9 w-full text-footnote sm:w-[180px]"
              aria-label={t('notify.settings.browserMinLevel')}
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {NOTIFY_MIN_LEVELS.map((level) => (
                <SelectItem key={level.value} value={level.value}>
                  {t(level.labelKey)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      </section>

      <p className="px-1 text-caption1 leading-relaxed text-gray-400 dark:text-gray-500">
        {t('notify.settings.retentionHint')}
      </p>
    </div>
  )
}