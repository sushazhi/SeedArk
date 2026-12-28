import { useCallback, useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Ban, ChevronDown, ChevronUp, MoreHorizontal, RefreshCw, X } from 'lucide-react'
import { torrentApi } from '@/api/torrent'
import { useAppStore } from '@/stores/appStore'
import {
  isDismissed,
  loadDismissed,
  saveDismissed,
  useTrackerHealth,
  type DismissRecords,
} from '@/hooks/useTrackerHealth'
import type { TrackerHealth } from '@/utils/trackerHealth'
import { toast } from '@/lib/toast'
import { formatDuration } from '@/utils/format'
import { cn } from '@/lib/utils'
import { useResponsive } from '@/hooks/useResponsive'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'

// 一次最多显示几条告警：超过就收起，避免一排横幅把列表顶到看不见
const MAX_VISIBLE = 2

/**
 * tracker 故障横幅。
 *
 * 只报两类：整站不可达（down）与被拒（rejected）。种子级失败（站点已删种）不进横幅——
 * 那是逐种子的问题，已经在种子的错误列里，放进站级横幅会把「站挂了」的信号稀释掉。
 *
 * 每条告警可单独丢弃；丢弃粒度是「这一次故障」（记录故障起点），不是「这个站」，
 * 否则同一个站第二次挂掉就再也不会提醒；同一场持续故障不会因刷新或重宣告再次出现。
 */
export function TrackerHealthBanner() {
  const { t } = useTranslation()
  const torrents = useAppStore((s) => s.torrents)
  const setSelection = useAppStore((s) => s.setSelection)
  const { health, problems, affectedIds } = useTrackerHealth(torrents)
  const { isMobile } = useResponsive()
  const [dismissed, setDismissed] = useState<DismissRecords>(() => loadDismissed())
  const [expanded, setExpanded] = useState(false)
  const [busyHost, setBusyHost] = useState<string | null>(null)

  // 已恢复（不再有失败）的 host 清掉关闭记录，避免 localStorage 无限增长
  useEffect(() => {
    if (torrents.length === 0) return
    const stillFailing = new Set(health.filter((h) => h.state !== 'ok').map((h) => h.host))
    setDismissed((prev) => {
      let changed = false
      const next: DismissRecords = {}
      for (const [host, through] of Object.entries(prev)) {
        if (stillFailing.has(host)) next[host] = through
        else changed = true
      }
      if (!changed) return prev
      saveDismissed(next)
      return next
    })
  }, [health, torrents.length])

  const visible = useMemo(
    () => problems.filter((h) => !isDismissed(h, dismissed)),
    [problems, dismissed],
  )

  const dismiss = useCallback((h: TrackerHealth) => {
    setDismissed((prev) => {
      const next = { ...prev, [h.host]: Math.floor(h.since) }
      saveDismissed(next)
      return next
    })
  }, [])

  // 一键清除：把当前所有未关闭的告警（含“还有 N 条”里折叠的）都按“这一次故障”记下，
  // 下次这些站出现新的故障（起点更晚）仍会重新出现
  const dismissAll = useCallback(() => {
    setDismissed((prev) => {
      const next = { ...prev }
      for (const h of visible) next[h.host] = Math.floor(h.since)
      saveDismissed(next)
      return next
    })
    setExpanded(false)
  }, [visible])

  const idsFor = useCallback((h: TrackerHealth) => affectedIds.get(h.host) ?? [], [affectedIds])

  const reannounce = useCallback(
    async (h: TrackerHealth) => {
      const ids = idsFor(h)
      if (ids.length === 0) return
      setBusyHost(h.host)
      try {
        // 逐条下发：Transmission 的 reannounce 是同步处理器，一次性发一大把（Promise.all）
        // 会把下载器打满，也会互相阻塞。逐条串行并统计真实成败，不能再把失败也算成成功。
        let ok = 0
        let failed = 0
        for (const id of ids) {
          try {
            await torrentApi.reannounce(id)
            ok++
          } catch {
            failed++
          }
        }
        if (failed === 0) toast.success(t('trackerHealth.reannounced', { n: ok }))
        else if (ok === 0) toast.error(t('trackerHealth.reannounceFailed', { fail: failed }))
        else toast.warning(t('trackerHealth.reannouncePartial', { ok, fail: failed }))
      } finally {
        setBusyHost(null)
      }
    },
    [idsFor, t],
  )

  if (visible.length === 0) return null

  const shown = expanded ? visible : visible.slice(0, MAX_VISIBLE)
  const hiddenCount = visible.length - shown.length
  // 全部清除只在不止一条告警、或确有折叠项时给出；与单条关闭语义明确分开
  const canDismissAll = visible.length > 1 || hiddenCount > 0

  return (
    <div className="shrink-0 flex flex-col gap-1.5 px-1 py-1" role="region" aria-label={t('trackerHealth.region')}>
      {shown.map((h) => {
        const rejected = h.state === 'rejected'
        const elapsed = Math.max(0, Math.floor(Date.now() / 1000) - h.since)
        const ids = idsFor(h)
        const busy = busyHost === h.host
        const stateText = rejected
          ? t('trackerHealth.rejected', { result: h.result || t('trackerHealth.noDetail') })
          : t(isMobile ? 'trackerHealth.unreachableShort' : 'trackerHealth.unreachable', {
              elapsed: formatDuration(elapsed),
            })
        return (
          <div
            key={h.host}
            className={cn(
              'flex items-center gap-2.5 rounded-tile border px-3 py-2 transition-colors',
              rejected
                ? 'border-orange-400/50 bg-orange-500/10'
                : 'border-red-400/50 bg-red-500/10',
            )}
          >
            <span
              className={cn('w-1.5 h-1.5 rounded-full shrink-0', rejected ? 'bg-orange-500' : 'bg-red-500')}
              aria-hidden
            />

            {/* 主文案：站点 + 故障状态；次文案：影响 N 个种子（数字等宽） */}
            <div className="min-w-0 flex-1">
              <div className="flex flex-col sm:flex-row sm:items-baseline gap-0.5 sm:gap-1.5 min-w-0">
                <span
                  className={cn(
                    'font-medium shrink-0 truncate max-w-full sm:max-w-[10rem]',
                    rejected ? 'text-orange-700 dark:text-orange-200' : 'text-red-700 dark:text-red-200',
                  )}
                  title={h.host}
                >
                  {h.label}
                </span>
                <span className="tm-mono min-w-0 break-words text-gray-600 dark:text-gray-300 sm:truncate">
                  {stateText}
                </span>
              </div>
              <div className="text-caption1 tm-mono text-gray-600 dark:text-gray-300">
                {t('trackerHealth.affected', { n: h.count })}
              </div>
            </div>

            <div className="flex items-center gap-1 shrink-0">
              {/* 主操作：重新宣告（所有宽度常驻；逐条串行，成败 toast 语义不变） */}
              <button
                type="button"
                onClick={() => void reannounce(h)}
                disabled={busy || ids.length === 0}
                title={t('trackerHealth.reannounce')}
                aria-label={t('trackerHealth.reannounce')}
                className={cn(
                  'tm-press inline-flex items-center gap-1.5 rounded-full px-2.5 text-footnote font-medium transition-colors',
                  'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/60 disabled:opacity-50',
                  isMobile ? 'min-h-11' : 'min-h-8',
                  rejected
                    ? 'text-orange-700 dark:text-orange-200 hover:bg-orange-500/15'
                    : 'text-red-700 dark:text-red-200 hover:bg-red-500/15',
                )}
              >
                <RefreshCw className={cn('w-3.5 h-3.5', busy && 'animate-spin')} />
                <span className="whitespace-nowrap">{t('trackerHealth.reannounce')}</span>
              </button>

              {/* 桌面端次操作内联：选中受影响种子、关闭本次提醒 */}
              {!isMobile && (
                <>
                  <button
                    type="button"
                    onClick={() => setSelection(ids)}
                    disabled={ids.length === 0}
                    title={t('trackerHealth.select')}
                    aria-label={t('trackerHealth.select')}
                    className={cn(
                      'tm-press inline-flex items-center gap-1.5 rounded-full px-2.5 min-h-8 text-footnote transition-colors',
                      'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/60 disabled:opacity-50',
                      'text-gray-600 dark:text-gray-300 hover:bg-white/60 dark:hover:bg-white/10',
                    )}
                  >
                    <Ban className="w-3.5 h-3.5" />
                    <span className="whitespace-nowrap">{t('trackerHealth.select')}</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => dismiss(h)}
                    title={t('trackerHealth.dismiss')}
                    aria-label={t('trackerHealth.dismiss')}
                    className={cn(
                      'tm-press inline-flex items-center justify-center rounded-full min-h-8 w-8 transition-colors',
                      'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/60',
                      'text-gray-600 dark:text-gray-300 hover:bg-white/60 dark:hover:bg-white/10',
                    )}
                  >
                    <X className="w-3.5 h-3.5" />
                  </button>
                </>
              )}

              {/* 窄屏次操作收进「更多操作」菜单，保证 44pt 触控 */}
              {isMobile && (
                <DropdownMenu>
                  <DropdownMenuTrigger asChild>
                    <button
                      type="button"
                      title={t('common.moreActions')}
                      aria-label={t('common.moreActions')}
                      className={cn(
                        'tm-press inline-flex items-center justify-center rounded-full h-11 w-11 transition-colors',
                        'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/60',
                        'text-gray-600 dark:text-gray-300 hover:bg-white/60 dark:hover:bg-white/10',
                      )}
                    >
                      <MoreHorizontal className="w-4 h-4" />
                    </button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent className="glass-panel-strong w-44" align="end">
                    <DropdownMenuItem
                      className="text-footnote gap-2 min-h-11"
                      disabled={ids.length === 0}
                      onSelect={() => setSelection(ids)}
                    >
                      <Ban className="w-4 h-4 text-primary" />
                      {t('trackerHealth.select')}
                    </DropdownMenuItem>
                    <DropdownMenuItem
                      className="text-footnote gap-2 min-h-11"
                      onSelect={() => dismiss(h)}
                    >
                      <X className="w-4 h-4 text-primary" />
                      {t('trackerHealth.dismiss')}
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>
              )}
            </div>
          </div>
        )
      })}

      <div className="flex items-center gap-1">
        {(hiddenCount > 0 || expanded) && (
          <button
            type="button"
            onClick={() => setExpanded((v) => !v)}
            className="inline-flex items-center gap-1 min-h-8 px-2 rounded-full text-caption1 text-gray-500 dark:text-gray-400 transition-colors hover:bg-white/60 dark:hover:bg-white/10 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/60"
          >
            {expanded ? <ChevronUp className="w-3.5 h-3.5" /> : <ChevronDown className="w-3.5 h-3.5" />}
            {expanded
              ? t('trackerHealth.collapse')
              : t('trackerHealth.more', { n: hiddenCount })}
          </button>
        )}
        {/* 一条条点 × 太琐碎：一次清空当前全部告警（含折叠起来的），
            仍按「这一次故障」记账，站点下次再挂还会重新提醒 */}
        {canDismissAll && (
          <button
            type="button"
            onClick={dismissAll}
            title={t('trackerHealth.dismissAllHint')}
            aria-label={t('trackerHealth.dismissAllHint')}
            className="tm-press ml-auto inline-flex items-center gap-1 min-h-8 px-2 rounded-full text-caption1 text-gray-500 dark:text-gray-400 transition-colors hover:bg-white/60 dark:hover:bg-white/10 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/60"
          >
            <X className="w-3.5 h-3.5" />
            {t('trackerHealth.dismissAll')}
          </button>
        )}
      </div>
    </div>
  )
}
