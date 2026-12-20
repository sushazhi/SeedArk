import { useCallback, useEffect, useRef, useState } from 'react'
import dayjs from 'dayjs'
import { useTranslation } from 'react-i18next'
import { ArrowDownToLine, Eraser, Loader2, RefreshCw, ScrollText, Search } from 'lucide-react'
import { logApi } from '@/api/notify'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { confirm } from '@/lib/confirm'
import { toast } from '@/lib/toast'
import { cn } from '@/lib/utils'
import type { LogEntry } from '@/types'

const PAGE_SIZE = 200
const LEVELS = ['all', 'debug', 'info', 'warn', 'error'] as const
const SOURCES = ['http', 'app', 'policy', 'automove', 'pt', 'traffic', 'notify']

function levelTextClass(level: string): string {
  switch (level) {
    case 'error':
      return 'text-red-600 dark:text-red-400'
    case 'warn':
      return 'text-amber-600 dark:text-amber-400'
    case 'debug':
      return 'text-gray-400 dark:text-gray-500'
    default:
      return 'text-sky-600 dark:text-sky-400'
  }
}

function fieldsText(fields?: Record<string, string>): string {
  if (!fields) return ''
  return Object.entries(fields)
    .map(([k, v]) => `${k}=${/\s/.test(v) ? JSON.stringify(v) : v}`)
    .join(' ')
}

export function LogsTab() {
  const { t, i18n } = useTranslation()
  const [level, setLevel] = useState<string>('all')
  const [source, setSource] = useState<string>('all')
  const [searchDraft, setSearchDraft] = useState('')
  const [search, setSearch] = useState('')
  const [autoRefresh, setAutoRefresh] = useState(true)
  const [items, setItems] = useState<LogEntry[]>([])
  const [total, setTotal] = useState(0)
  const [counts, setCounts] = useState<Record<string, number>>({})
  const [capacity, setCapacity] = useState(0)
  const [loading, setLoading] = useState(true)
  const [loadingMore, setLoadingMore] = useState(false)
  const [exporting, setExporting] = useState(false)
  const [error, setError] = useState('')
  const seqRef = useRef(0)
  const loadedLimitRef = useRef(PAGE_SIZE)

  useEffect(() => {
    const timer = window.setTimeout(() => setSearch(searchDraft.trim()), 300)
    return () => window.clearTimeout(timer)
  }, [searchDraft])

  const loadLatest = useCallback(
    async (opts: { silent?: boolean } = {}) => {
      const seq = ++seqRef.current
      if (!opts.silent) setLoading(true)
      try {
        const res = await logApi.list({
          level: level === 'all' ? undefined : level,
          source: source === 'all' ? undefined : source,
          q: search || undefined,
          limit: Math.max(PAGE_SIZE, loadedLimitRef.current),
          offset: 0,
        })
        if (seq !== seqRef.current) return
        setItems(res.items)
        setTotal(res.total)
        setCounts(res.counts ?? {})
        setCapacity(res.capacity ?? 0)
        loadedLimitRef.current = Math.max(PAGE_SIZE, res.items.length)
        setError('')
      } catch (e) {
        if (seq !== seqRef.current) return
        if (!opts.silent) setError(e instanceof Error ? e.message : t('notify.logs.loadFailed'))
      } finally {
        if (seq === seqRef.current) setLoading(false)
      }
    },
    [level, source, search, t],
  )

  useEffect(() => {
    loadedLimitRef.current = PAGE_SIZE
    void loadLatest()
  }, [loadLatest])

  // 自动刷新：每 2s 静默拉取当前筛选条件下的最新日志
  useEffect(() => {
    if (!autoRefresh) return
    const timer = window.setInterval(() => void loadLatest({ silent: true }), 2000)
    return () => window.clearInterval(timer)
  }, [autoRefresh, loadLatest])

  const loadMore = async () => {
    if (loadingMore) return
    setLoadingMore(true)
    const seq = ++seqRef.current
    try {
      const res = await logApi.list({
        level: level === 'all' ? undefined : level,
        source: source === 'all' ? undefined : source,
        q: search || undefined,
        limit: PAGE_SIZE,
        offset: items.length,
      })
      if (seq !== seqRef.current) return
      setItems((prev) => [...prev, ...res.items])
      setTotal(res.total)
      loadedLimitRef.current = Math.max(PAGE_SIZE, items.length + res.items.length)
    } catch {
      // handled
    } finally {
      setLoadingMore(false)
    }
  }

  const handleClear = async () => {
    const ok = await confirm({
      title: t('notify.logs.clearTitle'),
      content: t('notify.logs.clearConfirm'),
      danger: true,
      okText: t('notify.logs.clear'),
    })
    if (!ok) return
    try {
      await logApi.clear()
      toast.success(t('notify.logs.cleared'))
      loadedLimitRef.current = PAGE_SIZE
      await loadLatest({ silent: true })
    } catch {
      // handled
    }
  }

  const handleExport = async () => {
    if (exporting) return
    setExporting(true)
    try {
      // 导出当前筛选条件下的全部日志（后端单页上限 1000，必要时翻页）
      const all: LogEntry[] = []
      for (let offset = 0; ; ) {
        const res = await logApi.list({
          level: level === 'all' ? undefined : level,
          source: source === 'all' ? undefined : source,
          q: search || undefined,
          limit: 1000,
          offset,
        })
        all.push(...res.items)
        offset += res.items.length
        if (res.items.length === 0 || offset >= res.total) break
      }
      if (all.length === 0) return
      const lines = all.map((e) => {
        const time = dayjs(e.time).format('YYYY-MM-DD HH:mm:ss.SSS')
        const fields = fieldsText(e.fields)
        return `${time} ${e.level.toUpperCase().padEnd(5)} [${e.source}] ${e.message}${fields ? ` ${fields}` : ''}`
      })
      const blob = new Blob([`${lines.join('\n')}\n`], { type: 'text/plain;charset=utf-8' })
      const url = URL.createObjectURL(blob)
      const a = document.createElement('a')
      a.href = url
      a.download = `seedark-logs-${dayjs().format('YYYYMMDD-HHmmss')}.log`
      document.body.appendChild(a)
      a.click()
      a.remove()
      URL.revokeObjectURL(url)
    } catch {
      toast.error(t('notify.logs.loadFailed'))
    } finally {
      setExporting(false)
    }
  }

  const sourceLabel = (src: string) => {
    const key = `notify.logs.sources.${src}`
    return i18n.exists(key) ? t(key) : src
  }

  return (
    <div className="flex flex-col gap-3">
      {/* 级别筛选 chips（带当前筛选范围的各等级计数） */}
      <div className="flex flex-wrap items-center gap-1.5">
        {LEVELS.map((lv) => {
          const count = lv === 'all'
            ? Object.values(counts).reduce((a, b) => a + b, 0)
            : counts[lv] ?? 0
          const active = level === lv
          return (
            <button
              key={lv}
              type="button"
              aria-pressed={active}
              onClick={() => setLevel(lv)}
              className={cn(
                'inline-flex h-8 items-center gap-1.5 rounded-full px-2.5 text-caption1 font-medium transition-colors',
                active
                  ? 'bg-primary text-primary-foreground shadow-sm'
                  : 'bg-gray-100 text-gray-600 hover:bg-gray-200/80 dark:bg-white/[0.07] dark:text-gray-300 dark:hover:bg-white/[0.12]',
              )}
            >
              <span className="uppercase">{lv === 'all' ? t('notify.logs.all') : lv}</span>
              <span className={cn('tabular-nums', active ? 'text-primary-foreground/80' : 'text-gray-400 dark:text-gray-500')}>
                {count}
              </span>
            </button>
          )
        })}
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <Select value={source} onValueChange={setSource}>
          <SelectTrigger className="h-9 w-[128px] text-footnote" aria-label={t('notify.logs.source')}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="all">{t('notify.logs.allSources')}</SelectItem>
            {SOURCES.map((s) => (
              <SelectItem key={s} value={s}>{sourceLabel(s)}</SelectItem>
            ))}
          </SelectContent>
        </Select>

        <div className="relative min-w-[160px] flex-1">
          <Search className="pointer-events-none absolute left-2.5 top-1/2 h-4 w-4 -translate-y-1/2 text-gray-400" />
          <Input
            value={searchDraft}
            onChange={(e) => setSearchDraft(e.target.value)}
            placeholder={t('notify.logs.searchPlaceholder')}
            className="h-9 pl-8 text-footnote"
          />
        </div>

        <div className="flex items-center gap-1.5">
          <label className="flex cursor-pointer select-none items-center gap-1.5 text-footnote text-gray-500 dark:text-gray-400">
            <Switch checked={autoRefresh} onCheckedChange={setAutoRefresh} aria-label={t('notify.logs.autoRefresh')} />
            <span className="hidden sm:inline">{t('notify.logs.autoRefresh')}</span>
          </label>
          <Button
            variant="ghost"
            size="sm"
            className="h-8 w-8 px-0"
            title={t('common.refresh')}
            aria-label={t('common.refresh')}
            onClick={() => void loadLatest()}
          >
            <RefreshCw className={cn('h-4 w-4', loading && items.length > 0 && 'animate-spin')} />
          </Button>
          <Button
            variant="ghost"
            size="sm"
            className="h-8 w-8 px-0"
            title={t('notify.logs.export')}
            aria-label={t('notify.logs.export')}
            disabled={items.length === 0 || exporting}
            onClick={() => void handleExport()}
          >
            {exporting ? <Loader2 className="h-4 w-4 animate-spin" /> : <ArrowDownToLine className="h-4 w-4" />}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            className="h-8 w-8 px-0 text-gray-500 hover:text-red-500 dark:text-gray-400"
            title={t('notify.logs.clear')}
            aria-label={t('notify.logs.clear')}
            onClick={() => void handleClear()}
          >
            <Eraser className="h-4 w-4" />
          </Button>
        </div>
      </div>

      {error && (
        <div className="flex items-center justify-between gap-2 rounded-lg border border-red-500/25 bg-red-500/[0.06] px-3 py-2 text-footnote text-red-600 dark:text-red-400">
          <span>{error}</span>
          <Button variant="ghost" size="sm" className="h-7 px-2 text-footnote" onClick={() => void loadLatest()}>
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
            <ScrollText className="h-6 w-6" />
          </span>
          <p className="text-body text-gray-500 dark:text-gray-400">{t('notify.logs.empty')}</p>
        </div>
      ) : (
        <>
          <div className="overflow-hidden rounded-xl border border-gray-200/70 bg-white/40 dark:border-white/10 dark:bg-black/15">
            {items.map((e, idx) => {
              const fields = fieldsText(e.fields)
              return (
                <div
                  key={`${e.time}-${idx}`}
                  className="flex flex-col gap-0.5 border-b border-gray-100 px-3 py-1.5 font-mono text-[12px] leading-relaxed last:border-b-0 hover:bg-gray-50 sm:flex-row sm:items-baseline sm:gap-2.5 dark:border-white/[0.06] dark:hover:bg-white/[0.03]"
                >
                  <span className="shrink-0 tabular-nums text-gray-400 dark:text-gray-500">
                    {dayjs(e.time).format('MM-DD HH:mm:ss.SSS')}
                  </span>
                  <span className={cn('w-[42px] shrink-0 font-semibold uppercase', levelTextClass(e.level))}>
                    {e.level}
                  </span>
                  <span className="shrink-0 rounded bg-gray-100 px-1 text-[11px] text-gray-500 dark:bg-white/[0.08] dark:text-gray-400">
                    {sourceLabel(e.source)}
                  </span>
                  <div
                    className="line-clamp-3 min-w-0 flex-1 break-all text-gray-700 dark:text-gray-200"
                    title={`${e.message}${fields ? ` ${fields}` : ''}`}
                  >
                    {e.message}
                    {fields && <span className="ml-1.5 text-gray-400 dark:text-gray-500">{fields}</span>}
                  </div>
                </div>
              )
            })}
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2 text-caption1 text-gray-400 dark:text-gray-500">
            <span>{t('notify.logs.summary', { shown: items.length, total, capacity })}</span>
            {items.length < total && (
              <Button
                variant="outline"
                size="sm"
                className="h-8 px-4 text-footnote"
                disabled={loadingMore}
                onClick={() => void loadMore()}
              >
                {loadingMore && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                {t('notify.loadMore', { shown: items.length, total })}
              </Button>
            )}
          </div>
        </>
      )}
    </div>
  )
}