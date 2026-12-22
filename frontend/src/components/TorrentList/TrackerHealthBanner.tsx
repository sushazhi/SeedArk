import { useCallback, useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Ban, ChevronDown, ChevronUp, RefreshCw, X } from 'lucide-react'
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

  return (
    <div className="shrink-0 flex flex-col gap-1 px-1 pb-1" role="region" aria-label={t('trackerHealth.region')}>
      {shown.map((h) => {
        const rejected = h.state === 'rejected'
        const elapsed = Math.max(0, Math.floor(Date.now() / 1000) - h.since)
        const ids = idsFor(h)
        return (
          <div
            key={h.host}
            className={cn(
              'group flex items-center gap-2 h-8 px-2.5 rounded-full text-footnote',
              'border backdrop-blur transition-colors',
              rejected
                ? 'border-orange-400/40 bg-orange-500/10 text-orange-700 dark:text-orange-300'
                : 'border-red-400/40 bg-red-500/10 text-red-700 dark:text-red-300',
            )}
          >
            <span
              className={cn(
                'w-1.5 h-1.5 rounded-full shrink-0',
                rejected ? 'bg-orange-500' : 'bg-red-500',
              )}
              aria-hidden
            />
            <span className="font-medium shrink-0 max-w-[9rem] truncate" title={h.host}>
              {h.label}
            </span>
            <span className="min-w-0 truncate text-gray-600 dark:text-gray-300">
              {rejected
                ? t('trackerHealth.rejected', { result: h.result || t('trackerHealth.noDetail') })
                : t('trackerHealth.unreachable', { elapsed: formatDuration(elapsed) })}
            </span>
            <span className="shrink-0 tm-mono text-caption1 opacity-80">
              {t('trackerHealth.affected', { n: h.count })}
            </span>
            <div className="ml-auto flex items-center gap-0.5 shrink-0">
              <button
                type="button"
                onClick={() => void reannounce(h)}
                disabled={busyHost === h.host || ids.length === 0}
                title={t('trackerHealth.reannounce')}
                aria-label={t('trackerHealth.reannounce')}
                className="tm-press inline-flex items-center gap-1 h-6 px-2 rounded-full hover:bg-white/60 dark:hover:bg-white/10 disabled:opacity-50"
              >
                <RefreshCw className={cn('w-3 h-3', busyHost === h.host && 'animate-spin')} />
                <span className="hidden sm:inline">{t('trackerHealth.reannounce')}</span>
              </button>
              <button
                type="button"
                onClick={() => setSelection(ids)}
                disabled={ids.length === 0}
                title={t('trackerHealth.select')}
                aria-label={t('trackerHealth.select')}
                className="tm-press inline-flex items-center gap-1 h-6 px-2 rounded-full hover:bg-white/60 dark:hover:bg-white/10 disabled:opacity-50"
              >
                <Ban className="w-3 h-3" />
                <span className="hidden sm:inline">{t('trackerHealth.select')}</span>
              </button>
              <button
                type="button"
                onClick={() => dismiss(h)}
                title={t('trackerHealth.dismiss')}
                aria-label={t('trackerHealth.dismiss')}
                className="tm-press inline-flex items-center justify-center w-6 h-6 rounded-full hover:bg-white/60 dark:hover:bg-white/10"
              >
                <X className="w-3 h-3" />
              </button>
            </div>
          </div>
        )
      })}

      <div className="flex items-center gap-1">
        {(hiddenCount > 0 || expanded) && (
          <button
            type="button"
            onClick={() => setExpanded((v) => !v)}
            className="inline-flex items-center gap-1 h-6 px-2 rounded-full text-caption1 text-gray-500 dark:text-gray-400 hover:bg-white/60 dark:hover:bg-white/10"
          >
            {expanded ? <ChevronUp className="w-3 h-3" /> : <ChevronDown className="w-3 h-3" />}
            {expanded
              ? t('trackerHealth.collapse')
              : t('trackerHealth.more', { n: hiddenCount })}
          </button>
        )}
        {/* 一条条点 × 太琐碎：一次清空当前全部告警（含折叠起来的），
            仍按「这一次故障」记账，站点下次再挂还会重新提醒 */}
        <button
          type="button"
          onClick={dismissAll}
          title={t('trackerHealth.dismissAllHint')}
          aria-label={t('trackerHealth.dismissAllHint')}
          className="tm-press ml-auto inline-flex items-center gap-1 h-6 px-2 rounded-full text-caption1 text-gray-500 dark:text-gray-400 hover:bg-white/60 dark:hover:bg-white/10"
        >
          <X className="w-3 h-3" />
          {t('trackerHealth.dismissAll')}
        </button>
      </div>
    </div>
  )
}
