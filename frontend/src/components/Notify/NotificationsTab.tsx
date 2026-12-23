import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import dayjs from 'dayjs'
import { useTranslation } from 'react-i18next'
import {
  AlertCircle,
  AlertTriangle,
  BellOff,
  Check,
  CheckCheck,
  CheckCircle2,
  Eraser,
  Info,
  Loader2,
  RefreshCw,
  Trash2,
  X,
} from 'lucide-react'
import { notifyApi } from '@/api/notify'
import { Button } from '@/components/ui/button'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { confirm } from '@/lib/confirm'
import { toast } from '@/lib/toast'
import { cn } from '@/lib/utils'
import { useAppStore } from '@/stores/appStore'
import type { NotificationItem } from '@/types'
import { formatDate } from '@/utils/format'
import { categoryLabel, emitNotifyChanged, notificationText } from '@/utils/notifyText'

const PAGE_SIZE = 100
const CATEGORIES = ['system', 'connection', 'torrent', 'policy', 'automove']

function levelStyle(level: NotificationItem['level']): { box: string; Icon: typeof Info } {
  switch (level) {
    case 'success':
      return { box: 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400', Icon: CheckCircle2 }
    case 'warning':
      return { box: 'bg-amber-500/15 text-amber-600 dark:text-amber-400', Icon: AlertTriangle }
    case 'error':
      return { box: 'bg-red-500/12 text-red-600 dark:text-red-400', Icon: AlertCircle }
    default:
      return { box: 'bg-primary/12 text-primary', Icon: Info }
  }
}

function MiniIconBtn({
  title,
  onClick,
  danger,
  children,
}: {
  title: string
  onClick: () => void
  danger?: boolean
  children: React.ReactNode
}) {
  return (
    <button
      type="button"
      title={title}
      aria-label={title}
      onClick={(e) => {
        e.stopPropagation()
        onClick()
      }}
      className={cn(
        'tm-press flex h-8 w-8 items-center justify-center rounded-full transition-colors',
        danger
          ? 'text-gray-400 hover:bg-red-500/10 hover:text-red-500'
          : 'text-gray-400 hover:bg-primary/10 hover:text-primary',
      )}
    >
      {children}
    </button>
  )
}

export function NotificationsTab() {
  const { t, i18n } = useTranslation()
  const [filter, setFilter] = useState<'all' | 'unread'>('all')
  const [category, setCategory] = useState('all')
  const [items, setItems] = useState<NotificationItem[]>([])
  const [total, setTotal] = useState(0)
  const [unread, setUnread] = useState(0)
  const [loading, setLoading] = useState(true)
  const [loadingMore, setLoadingMore] = useState(false)
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const loadedLimitRef = useRef(PAGE_SIZE)
  const requestSeqRef = useRef(0)

  const syncUnread = useCallback((n: number) => {
    setUnread(n)
    useAppStore.getState().setNotifyUnread(n)
    emitNotifyChanged()
  }, [])

  const load = useCallback(
    async (opts: { silent?: boolean; append?: boolean } = {}) => {
      const seq = ++requestSeqRef.current
      if (!opts.silent) setLoading(true)
      if (opts.append) setLoadingMore(true)
      try {
        const limit = opts.append ? PAGE_SIZE : Math.max(PAGE_SIZE, loadedLimitRef.current)
        const offset = opts.append ? items.length : 0
        const res = await notifyApi.list({
          filter,
          category: category === 'all' ? undefined : category,
          limit,
          offset,
        })
        if (seq !== requestSeqRef.current) return
        if (opts.append) {
          setItems((prev) => [...prev, ...res.items])
          loadedLimitRef.current = Math.max(PAGE_SIZE, items.length + res.items.length)
        } else {
          setItems(res.items)
          loadedLimitRef.current = Math.max(PAGE_SIZE, res.items.length)
        }
        setTotal(res.total)
        setUnread(res.unread)
        useAppStore.getState().setNotifyUnread(res.unread)
        setError('')
      } catch (e) {
        if (seq !== requestSeqRef.current) return
        if (!opts.silent) setError(e instanceof Error ? e.message : t('notify.loadFailed'))
      } finally {
        if (seq === requestSeqRef.current) {
          setLoading(false)
          setLoadingMore(false)
        }
      }
    },
    [filter, category, items.length, t],
  )

  // 筛选变化时重新加载；首次进入和切回标签页也会刷新
  useEffect(() => {
    loadedLimitRef.current = PAGE_SIZE
    void load()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [filter, category])

  // 打开期间每 10s 静默刷新，及时看到后台新产生的事件
  useEffect(() => {
    const timer = window.setInterval(() => void load({ silent: true }), 10000)
    return () => window.clearInterval(timer)
  }, [load])

  const handleToggleRead = async (n: NotificationItem) => {
    const nextRead = !n.read
    try {
      const res = await notifyApi.markRead([n.id], nextRead)
      if (filter === 'unread' && nextRead) {
        setItems((prev) => prev.filter((x) => x.id !== n.id))
        setTotal((v) => Math.max(0, v - 1))
      } else {
        setItems((prev) => prev.map((x) => (x.id === n.id ? { ...x, read: nextRead } : x)))
      }
      setUnread(res.unread)
      useAppStore.getState().setNotifyUnread(res.unread)
      emitNotifyChanged()
    } catch {
      // 错误提示由请求层统一处理
    }
  }

  const handleMarkAll = async () => {
    if (busy || unread === 0) return
    setBusy(true)
    try {
      const res = await notifyApi.markAllRead()
      setItems((prev) => (filter === 'unread' ? [] : prev.map((x) => ({ ...x, read: true }))))
      if (filter === 'unread') setTotal(0)
      setUnread(res.unread)
      useAppStore.getState().setNotifyUnread(res.unread)
      emitNotifyChanged()
      toast.success(t('notify.toast.allRead'))
    } catch {
      // handled
    } finally {
      setBusy(false)
    }
  }

  const handleDelete = async (n: NotificationItem) => {
    try {
      const res = await notifyApi.remove(n.id)
      setItems((prev) => prev.filter((x) => x.id !== n.id))
      setTotal((v) => Math.max(0, v - 1))
      setUnread(res.unread)
      useAppStore.getState().setNotifyUnread(res.unread)
      emitNotifyChanged()
    } catch {
      // handled
    }
  }

  const handleClear = async (scope: 'read' | 'all') => {
    if (busy) return
    if (scope === 'all') {
      const ok = await confirm({
        title: t('notify.confirm.clearAllTitle'),
        content: t('notify.confirm.clearAllContent'),
        danger: true,
        okText: t('notify.actions.clearAll'),
      })
      if (!ok) return
    }
    setBusy(true)
    try {
      const res = await notifyApi.clear(scope)
      toast.success(t('notify.toast.cleared', { count: res.cleared }))
      loadedLimitRef.current = PAGE_SIZE
      await load({ silent: true })
      useAppStore.getState().setNotifyUnread(res.unread)
      emitNotifyChanged()
    } catch {
      // handled
    } finally {
      setBusy(false)
    }
  }

  const groups = useMemo(() => {
    const map = new Map<string, NotificationItem[]>()
    for (const n of items) {
      const key = dayjs(n.time * 1000).format('YYYY-MM-DD')
      const arr = map.get(key)
      if (arr) arr.push(n)
      else map.set(key, [n])
    }
    const today = dayjs().format('YYYY-MM-DD')
    const yesterday = dayjs().subtract(1, 'day').format('YYYY-MM-DD')
    return Array.from(map.entries()).map(([key, list]) => ({
      key,
      label: key === today ? t('notify.today') : key === yesterday ? t('notify.yesterday') : key,
      list,
    }))
  }, [items, t])

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        {/* 全部 / 未读 分段筛选（GitHub 通知收件箱风格） */}
        <div className="inline-flex h-9 items-center rounded-lg bg-gray-100 p-0.5 dark:bg-white/[0.08]">
          {(['all', 'unread'] as const).map((key) => (
            <button
              key={key}
              type="button"
              aria-pressed={filter === key}
              onClick={() => setFilter(key)}
              className={cn(
                'inline-flex h-8 items-center gap-1.5 rounded-md px-3 text-footnote font-medium transition-colors',
                filter === key
                  ? 'bg-white text-gray-900 shadow-sm dark:bg-gray-700 dark:text-white'
                  : 'text-gray-500 hover:text-gray-700 dark:text-gray-400 dark:hover:text-gray-200',
              )}
            >
              {key === 'all' ? t('notify.filter.all') : t('notify.filter.unread')}
              {key === 'unread' && unread > 0 && (
                <span className="h-4 min-w-4 rounded-full bg-primary px-1 text-center text-caption2 font-semibold leading-none inline-flex items-center justify-center text-primary-foreground">
                  {unread > 99 ? '99+' : unread}
                </span>
              )}
            </button>
          ))}
        </div>

        <Select value={category} onValueChange={setCategory}>
          <SelectTrigger className="h-9 w-[130px] text-footnote" aria-label={t('notify.filter.category')}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="all">{t('notify.filter.allCategories')}</SelectItem>
            {CATEGORIES.map((c) => (
              <SelectItem key={c} value={c}>{categoryLabel(c, t, i18n)}</SelectItem>
            ))}
          </SelectContent>
        </Select>

        <div className="ml-auto flex flex-wrap items-center gap-1">
          <Button
            variant="ghost"
            size="sm"
            className="h-8 gap-1.5 px-2.5 text-footnote"
            disabled={busy || unread === 0}
            onClick={() => void handleMarkAll()}
          >
            <CheckCheck className="h-4 w-4" />
            <span className="hidden sm:inline">{t('notify.actions.markAllRead')}</span>
          </Button>
          <Button
            variant="ghost"
            size="sm"
            className="h-8 gap-1.5 px-2.5 text-footnote"
            disabled={busy || !items.some((n) => n.read)}
            onClick={() => void handleClear('read')}
          >
            <Eraser className="h-4 w-4" />
            <span className="hidden sm:inline">{t('notify.actions.clearRead')}</span>
          </Button>
          <Button
            variant="ghost"
            size="sm"
            className="h-8 gap-1.5 px-2.5 text-footnote text-gray-500 hover:text-red-500 dark:text-gray-400"
            disabled={busy || total === 0}
            onClick={() => void handleClear('all')}
          >
            <Trash2 className="h-4 w-4" />
            <span className="hidden sm:inline">{t('notify.actions.clearAll')}</span>
          </Button>
          <MiniIconBtn title={t('common.refresh')} onClick={() => void load()}>
            <RefreshCw className={cn('h-4 w-4', loading && items.length > 0 && 'animate-spin')} />
          </MiniIconBtn>
        </div>
      </div>

      {error && (
        <div className="flex items-center justify-between gap-2 rounded-lg border border-red-500/25 bg-red-500/[0.06] px-3 py-2 text-footnote text-red-600 dark:text-red-400">
          <span>{error}</span>
          <Button variant="ghost" size="sm" className="h-7 px-2 text-footnote" onClick={() => void load()}>
            {t('notify.retry')}
          </Button>
        </div>
      )}

      {loading && items.length === 0 ? (
        <div className="flex flex-col items-center justify-center gap-2 py-16 text-gray-400">
          <Loader2 className="h-6 w-6 animate-spin" />
          <span className="text-footnote">{t('common.loading')}</span>
        </div>
      ) : items.length === 0 ? (
        <div className="flex flex-col items-center justify-center gap-2 py-16 text-center text-gray-400 dark:text-gray-500">
          <span className="flex h-12 w-12 items-center justify-center rounded-full bg-gray-100 dark:bg-white/[0.06]">
            <BellOff className="h-6 w-6" />
          </span>
          <p className="text-body text-gray-500 dark:text-gray-400">
            {filter === 'unread' ? t('notify.emptyUnread') : t('notify.empty')}
          </p>
          <p className="text-footnote">{t('notify.emptyHint')}</p>
        </div>
      ) : (
        <div className="flex flex-col gap-3">
          {groups.map((group) => (
            <div key={group.key}>
              <div className="sticky top-0 z-[1] mb-1 flex items-center gap-2 bg-transparent px-1 py-1 text-caption1 font-medium text-gray-400 backdrop-blur-sm dark:text-gray-500">
                <span>{group.label}</span>
                <span className="h-px flex-1 bg-gray-200/70 dark:bg-white/10" />
              </div>
              <div className="flex flex-col">
                {group.list.map((n) => {
                  const { box, Icon } = levelStyle(n.level)
                  const text = notificationText(n, t, i18n)
                  return (
                    <div
                      key={n.id}
                      onClick={() => {
                        if (!n.read) void handleToggleRead(n)
                      }}
                      className={cn(
                        'group relative flex cursor-default items-start gap-3 rounded-xl px-2 py-2.5 transition-colors sm:px-3',
                        !n.read
                          ? 'bg-primary/[0.045] hover:bg-primary/[0.08]'
                          : 'hover:bg-gray-100/70 dark:hover:bg-white/[0.05]',
                      )}
                    >
                      <span className={cn('mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-full', box)}>
                        <Icon className="h-4 w-4" />
                      </span>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-start gap-2">
                          {!n.read && <span className="mt-[7px] h-2 w-2 shrink-0 rounded-full bg-primary" aria-label={t('notify.unread')} />}
                          <p
                            className={cn(
                              'break-words text-body leading-snug',
                              n.read
                                ? 'font-normal text-gray-600 dark:text-gray-300'
                                : 'font-semibold text-gray-900 dark:text-gray-50',
                            )}
                          >
                            {text.title}
                          </p>
                        </div>
                        <p className="mt-1 break-words whitespace-pre-wrap text-footnote leading-relaxed text-gray-500 dark:text-gray-400">
                          {text.message}
                        </p>
                        <div className="mt-1.5 flex flex-wrap items-center gap-x-2 gap-y-1 text-caption1 text-gray-400 dark:text-gray-500">
                          <span className="inline-flex items-center rounded-full bg-gray-100 px-1.5 py-0.5 text-caption2 dark:bg-white/[0.08]">
                            {categoryLabel(n.category, t, i18n)}
                          </span>
                          <span title={formatDate(n.time, 'YYYY-MM-DD HH:mm:ss')}>
                            {dayjs(n.time * 1000).format('HH:mm')}
                          </span>
                        </div>
                      </div>
                      <div className="flex shrink-0 items-start gap-0.5 transition-opacity sm:opacity-0 sm:group-hover:opacity-100 sm:focus-within:opacity-100">
                        <MiniIconBtn
                          title={n.read ? t('notify.actions.markUnread') : t('notify.actions.markRead')}
                          onClick={() => void handleToggleRead(n)}
                        >
                          {n.read ? <Check className="h-4 w-4 opacity-50" /> : <Check className="h-4 w-4" />}
                        </MiniIconBtn>
                        <MiniIconBtn danger title={t('notify.actions.delete')} onClick={() => void handleDelete(n)}>
                          <X className="h-4 w-4" />
                        </MiniIconBtn>
                      </div>
                    </div>
                  )
                })}
              </div>
            </div>
          ))}

          {items.length < total && (
            <div className="flex justify-center pt-1">
              <Button
                variant="outline"
                size="sm"
                className="h-8 px-4 text-footnote"
                disabled={loadingMore}
                onClick={() => void load({ append: true, silent: true })}
              >
                {loadingMore && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                {t('notify.loadMore', { shown: items.length, total })}
              </Button>
            </div>
          )}
        </div>
      )}
    </div>
  )
}