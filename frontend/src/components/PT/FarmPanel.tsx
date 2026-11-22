import { Fragment, useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ChevronRight, Download, RefreshCw } from 'lucide-react'
import { ptApi } from '@/api/pt'
import type { PTFarmReport, PTSiteFarm } from '@/types/pt'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { cn } from '@/lib/utils'
import { formatBytes } from '@/utils/format'

// 「站点刷流」卡片：按站点 × 自然日摊开的实测上传/下载增量。
//
// 三条口径纪律必须在界面上讲清楚，否则用户拿本地数字去对站点页，对不上就不再信这张表：
//   ① 全部是**本地采样增量**，不是站点统计：促销会放大上传、免费种不计下载；
//   ② 缺可比基线的那天画空档，不画 0 ——「没采到」和「没刷」是两件事；
//   ③ 站方倍率只在有两条站点快照时才算，算不出就写原因，不拿 1.0 冒充「没促销」。

const RANGES = [7, 30] as const
type Metric = 'up' | 'down'

// 站点配色：超过 MAX_SERIES 个站的部分合并成「其他」，避免一屏二十种颜色分不清
const MAX_SERIES = 6
const COLORS = [
  'bg-sky-500/80',
  'bg-emerald-500/80',
  'bg-amber-500/80',
  'bg-violet-500/80',
  'bg-rose-500/80',
  'bg-teal-500/80',
  'bg-gray-400/60',
]

interface Stack {
  key: string
  label: string
  color: string
}

// buildStacks 把「站点 × 日」压成图上能画的一叠：前 6 个站单独着色，其余合并。
// 站点顺序沿用后端的上传降序，所以图例与表格同序，用户不用来回找。
function buildStacks(report: PTFarmReport | null, metric: Metric) {
  const stacks: Stack[] = []
  const cells: number[][] = []
  if (!report) return { stacks, cells }
  const bySite = new Map<string, PTSiteFarm>(report.sites.map((s) => [s.site, s]))
  const head = report.sites.slice(0, MAX_SERIES)
  head.forEach((s, i) => stacks.push({ key: s.site, label: s.site, color: COLORS[i] }))
  const tail = report.sites.slice(MAX_SERIES)
  if (tail.length > 0) stacks.push({ key: '__other__', label: '__other__', color: COLORS[MAX_SERIES] })
  report.series.forEach((_, dayIdx) => {
    const row = head.map((s) => {
      const day = bySite.get(s.site)?.days[dayIdx]
      return metric === 'up' ? (day?.up ?? 0) : (day?.down ?? 0)
    })
    if (tail.length > 0) {
      row.push(
        tail.reduce((sum, s) => {
          const day = bySite.get(s.site)?.days[dayIdx]
          return sum + (metric === 'up' ? (day?.up ?? 0) : (day?.down ?? 0))
        }, 0),
      )
    }
    cells.push(row)
  })
  return { stacks, cells }
}

function dayKnown(site: PTSiteFarm, index: number, metric: Metric) {
  const day = site.days[index]
  return metric === 'up' ? !!day?.known : !!day?.downKnown
}

function localDate(offsetDays = 0) {
  const d = new Date()
  d.setDate(d.getDate() + offsetDays)
  const y = d.getFullYear()
  const m = String(d.getMonth() + 1).padStart(2, '0')
  const day = String(d.getDate()).padStart(2, '0')
  return `${y}-${m}-${day}`
}

function csvEscape(v: unknown) {
  const s = String(v ?? '')
  return /[",\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s
}

function downloadCSV(data: PTFarmReport, labels: string[]) {
  const rows = [
    labels,
    ...data.sites.map((s) => [
      s.site,
      s.uploaded,
      s.downloaded,
      Math.round(s.dailyUpload),
      s.knownDays,
      s.downDays,
      `${Math.round(s.coverage * 100)}%`,
      typeof s.promo === 'number' ? s.promo.toFixed(2) : '',
      s.promoNote ?? '',
      s.count,
      s.size,
    ]),
  ]
  const csv = rows.map((r) => r.map(csvEscape).join(',')).join('\r\n')
  const blob = new Blob([`\ufeff${csv}`], { type: 'text/csv;charset=utf-8' })
  const url = URL.createObjectURL(blob)
  const a = document.createElement('a')
  a.href = url
  a.download = `seedark-farm-${data.from}-${data.to}.csv`
  a.click()
  URL.revokeObjectURL(url)
}

function useFarm(days: number, range: { from: string; to: string } | undefined, nonce: number) {
  const [state, setState] = useState<{ loading: boolean; error: boolean; data: PTFarmReport | null }>({
    loading: true,
    error: false,
    data: null,
  })
  useEffect(() => {
    let alive = true
    setState((s) => ({ ...s, loading: true, error: false }))
    ptApi
      .farmTraffic(days, range)
      .then((d) => {
        if (alive) setState({ loading: false, error: false, data: d })
      })
      .catch(() => {
        if (alive) setState({ loading: false, error: true, data: null })
      })
    return () => {
      alive = false
    }
  }, [days, range?.from, range?.to, nonce])
  return state
}

export function FarmPanel() {
  const { t } = useTranslation()
  const [days, setDays] = useState<number>(RANGES[0])
  const [metric, setMetric] = useState<Metric>('up')
  const [customOpen, setCustomOpen] = useState(false)
  const [customFrom, setCustomFrom] = useState(localDate(-6))
  const [customTo, setCustomTo] = useState(localDate())
  const [range, setRange] = useState<{ from: string; to: string } | undefined>()
  const [nonce, setNonce] = useState(0)
  const { loading, error, data } = useFarm(days, range, nonce)
  const [hover, setHover] = useState<number | null>(null)
  const [open, setOpen] = useState<string | null>(null)

  const { stacks, cells } = useMemo(() => buildStacks(data, metric), [data, metric])
  const maxDay = useMemo(() => {
    let max = 0
    cells.forEach((row) => {
      const sum = row.reduce((a, b) => a + b, 0)
      if (sum > max) max = sum
    })
    return Math.max(1, max)
  }, [cells])

  // 两种「空」要分开：
  //   noSites   —— 一颗种子都归不到站（采样没跑，或都在归属落盘之前删掉了），只留一句说明；
  //   noTraffic —— 站是有的但这段没有上传增长：表照常列出来（让人看见「这个站在保、只是没出量」），
  //                只收掉空柱子。把表一起收掉，用户会以为面板坏了。
  const noSites = !loading && (!data || data.sites.length === 0)
  const metricTotal = metric === 'up' ? (data?.totals.uploaded ?? 0) : (data?.totals.downloaded ?? 0)
  const noTraffic = !loading && !!data && data.sites.length > 0 && metricTotal === 0
  const coveragePct = data ? Math.round((data.coverageRatio ?? 0) * 100) : 0
  const dateLabel = data?.from === data?.to ? data?.from : `${data?.from ?? ''} → ${data?.to ?? ''}`

  const chooseDays = (n: number) => {
    setRange(undefined)
    setCustomOpen(false)
    setDays(n)
  }
  const customSpan = customFrom && customTo ? (new Date(`${customTo}T00:00:00`).getTime() - new Date(`${customFrom}T00:00:00`).getTime()) / 86400000 + 1 : 0
  const customInvalid = !customFrom || !customTo || customFrom > customTo || customSpan < 1 || customSpan > 30
  const applyCustom = () => {
    if (customInvalid) return
    setRange({ from: customFrom, to: customTo })
    setCustomOpen(false)
  }

  return (
    <div className="glass-subcard rounded-panel p-3">
      <div className="mb-2 flex flex-wrap items-center gap-2">
        <span className="text-footnote font-medium">{t('pt.farm.title')}</span>
        {data && (
          <span
            className={cn(
              'rounded px-1.5 py-0.5 text-caption2 tabular-nums',
              data.coverageRatio >= 0.8
                ? 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
                : 'bg-amber-500/10 text-amber-700 dark:text-amber-300',
            )}
            title={t('pt.farm.coverageHint', { sampled: data.sampledDays, total: data.expectedDays })}
          >
            {t('pt.farm.coverage', { pct: coveragePct })}
          </span>
        )}
        <div className="ml-auto flex flex-wrap items-center gap-1">
          {RANGES.map((r) => (
            <Button
              key={r}
              variant={!range && days === r ? 'secondary' : 'ghost'}
              size="sm"
              className="h-7 px-2 text-caption1"
              onClick={() => chooseDays(r)}
            >
              {t('pt.farm.range', { days: r })}
            </Button>
          ))}
          <Button
            variant={range ? 'secondary' : 'ghost'}
            size="sm"
            className="h-7 px-2 text-caption1"
            onClick={() => setCustomOpen((v) => !v)}
          >
            {t('pt.farm.customRange')}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            className="h-7 px-2 text-caption1"
            disabled={!data}
            onClick={() =>
              data &&
              downloadCSV(data, [
                t('pt.farm.colSite'),
                t('pt.farm.colUp'),
                t('pt.farm.colDown'),
                t('pt.farm.colDaily'),
                t('pt.farm.colKnownDays'),
                t('pt.farm.colDownDays'),
                t('pt.farm.colCoverage'),
                t('pt.farm.colPromo'),
                t('pt.farm.colPromoNote'),
                t('pt.farm.colCount'),
                t('pt.farm.colSize'),
              ])
            }
          >
            <Download className="h-3.5 w-3.5" />
          </Button>
          <Button variant="ghost" size="sm" className="h-7 w-7 p-0" onClick={() => setNonce((n) => n + 1)} aria-label={t('pt.refresh')}>
            <RefreshCw className={cn('h-3.5 w-3.5', loading && 'animate-spin')} />
          </Button>
        </div>
      </div>

      {customOpen && (
        <div className="mb-2 flex flex-wrap items-end gap-1.5 rounded-md bg-gray-500/5 p-1.5">
          <label className="text-caption2 text-gray-500 dark:text-gray-400">
            {t('pt.farm.from')}
            <Input type="date" max={localDate()} value={customFrom} onChange={(e) => setCustomFrom(e.target.value)} className="mt-0.5 h-7 w-36 text-caption1" />
          </label>
          <label className="text-caption2 text-gray-500 dark:text-gray-400">
            {t('pt.farm.to')}
            <Input type="date" max={localDate()} value={customTo} onChange={(e) => setCustomTo(e.target.value)} className="mt-0.5 h-7 w-36 text-caption1" />
          </label>
          <Button size="sm" className="h-7 text-caption1" disabled={customInvalid} onClick={applyCustom}>
            {t('pt.farm.applyRange')}
          </Button>
          {customSpan > 30 && <span className="text-caption2 text-amber-600 dark:text-amber-300">{t('pt.farm.rangeTooLong')}</span>}
        </div>
      )}

      {error ? (
        <p className="py-6 text-center text-caption1 text-gray-400 dark:text-gray-500">{t('pt.farm.error')}</p>
      ) : noSites ? (
        <p className="py-6 text-center text-caption1 text-gray-400 dark:text-gray-500">
          {data && data.coverage.days === 0 && data.coverage.from
            ? t('pt.farm.emptySince', { from: data.coverage.from })
            : t('pt.farm.empty')}
        </p>
      ) : (
        <>
          {/* KPI：这段上传/下载/日均——刷流第一眼看的就是「这些天出了多少量」 */}
          <div className="mb-2 grid grid-cols-3 gap-2 text-caption1">
            <div>
              <div className="text-gray-400 dark:text-gray-500">{t('pt.farm.uploaded', { days: data?.days ?? days })}</div>
              <div className="tabular-nums">{formatBytes(data?.totals.uploaded ?? 0)}</div>
            </div>
            <div>
              <div className="text-gray-400 dark:text-gray-500">{t('pt.farm.downloaded', { days: data?.days ?? days })}</div>
              <div className="tabular-nums">{formatBytes(data?.totals.downloaded ?? 0)}</div>
            </div>
            <div>
              <div className="text-gray-400 dark:text-gray-500">{t('pt.farm.daily')}</div>
              <div className="tabular-nums">{formatBytes(data?.totals.dailyUpload ?? 0)}</div>
            </div>
          </div>

          <div className="mb-1 flex items-center gap-2">
            <div className="flex items-center gap-0.5 rounded-md bg-gray-500/5 p-0.5 text-caption2">
              {(['up', 'down'] as Metric[]).map((m) => (
                <button
                  key={m}
                  type="button"
                  className={cn(
                    'rounded px-2 py-0.5 transition-colors',
                    metric === m ? 'bg-background shadow-sm dark:bg-white/10' : 'text-gray-500 dark:text-gray-400',
                  )}
                  onClick={() => setMetric(m)}
                >
                  {m === 'up' ? t('pt.farm.metricUp') : t('pt.farm.metricDown')}
                </button>
              ))}
            </div>
            <span className="truncate text-caption2 text-gray-400 dark:text-gray-500">{dateLabel}</span>
          </div>

          {noTraffic ? (
            <p className="py-3 text-center text-caption1 text-gray-400 dark:text-gray-500">
              {metric === 'up' ? t('pt.farm.noTraffic') : t('pt.farm.noDownload')}
            </p>
          ) : (
            <>
              {/* 堆叠柱：每一列是一个自然日，缺基线的那天画一条虚线，不画 0 */}
              <div className="flex h-28 items-end gap-[2px]" role="img" aria-label={t('pt.farm.title')}>
                {cells.map((row, i) => {
                  const total = row.reduce((a, b) => a + b, 0)
                  const known = (data?.sites ?? []).some((s) => dayKnown(s, i, metric))
                  return (
                    <div
                      key={data?.series[i] ?? i}
                      className="flex h-full min-w-0 flex-1 cursor-default flex-col justify-end"
                      onMouseEnter={() => setHover(i)}
                      onMouseLeave={() => setHover(null)}
                    >
                      {total > 0 ? (
                        <div className="flex w-full flex-col-reverse" style={{ height: '100%' }}>
                          {row.map((v, k) =>
                            v > 0 ? (
                              <div
                                key={stacks[k]?.key ?? k}
                                className={cn('w-full', stacks[k]?.color)}
                                style={{ height: `${(v / maxDay) * 100}%` }}
                              />
                            ) : null,
                          )}
                        </div>
                      ) : known ? (
                        <div className="h-[2px] w-full rounded bg-gray-300 dark:bg-white/20" title={t('pt.farm.zeroDay')} />
                      ) : (
                        <div
                          className="h-[2px] w-full rounded border-t border-dashed border-gray-300 dark:border-white/15"
                          title={t('pt.farm.unknownDay')}
                        />
                      )}
                    </div>
                  )
                })}
              </div>
              {/* 悬停那天的明细：放在图下面而不是浮层里，窄屏也不会被裁 */}
              <div className="mt-1 h-4 truncate text-caption2 tabular-nums text-gray-500 dark:text-gray-400">
                {hover !== null && data ? (
                  <>
                    <span className="text-gray-600 dark:text-gray-300">{data.series[hover]}</span>
                    {` · ${metric === 'up' ? '↑' : '↓'}${formatBytes(cells[hover].reduce((a, b) => a + b, 0))}`}
                    {stacks
                      .map((s, k) => ({ s, v: cells[hover][k] ?? 0 }))
                      .filter((x) => x.v > 0)
                      .sort((a, b) => b.v - a.v)
                      .slice(0, 3)
                      .map(({ s, v }) => ` · ${s.label === '__other__' ? t('pt.farm.other') : s.label} ${formatBytes(v)}`)}
                  </>
                ) : (
                  <span>{dateLabel}</span>
                )}
              </div>
              {/* 图例：只有图上真有多个站时才需要 */}
              {stacks.length > 1 && (
                <div className="mt-1 flex flex-wrap gap-x-3 gap-y-0.5 text-caption2 text-gray-500 dark:text-gray-400">
                  {stacks.map((s) => (
                    <span key={s.key} className="flex items-center gap-1">
                      <span className={cn('h-2 w-2 rounded-sm', s.color)} />
                      {s.label === '__other__' ? t('pt.farm.other') : s.label}
                    </span>
                  ))}
                </div>
              )}
            </>
          )}

          {!!data?.sampleGaps?.length && (
            <p className="mt-1 text-caption2 text-amber-600 dark:text-amber-300">
              {t('pt.farm.sampleGaps', {
                days: data.sampleGaps.length,
                dates: data.sampleGaps.slice(0, 4).join('、') + (data.sampleGaps.length > 4 ? '…' : ''),
              })}
            </p>
          )}

          {/* 站点表：一行一个站，点开看该站贡献最大的几颗种子与倍率明细 */}
          <div className="mt-2 overflow-x-auto">
            <table className="w-full min-w-[38rem] text-caption1">
              <thead className="text-caption2 text-gray-500 dark:text-gray-400">
                <tr className="border-b border-gray-200/60 dark:border-white/10">
                  <th className="px-1.5 py-1 text-left font-medium">{t('pt.farm.colSite')}</th>
                  <th className="px-1.5 py-1 text-right font-medium">{t('pt.farm.colUp')}</th>
                  <th className="px-1.5 py-1 text-right font-medium">{t('pt.farm.colDown')}</th>
                  <th className="px-1.5 py-1 text-right font-medium">{t('pt.farm.colDaily')}</th>
                  <th className="px-1.5 py-1 text-right font-medium">{t('pt.farm.colCoverage')}</th>
                  <th className="px-1.5 py-1 text-right font-medium">{t('pt.farm.colPromo')}</th>
                  <th className="px-1.5 py-1 text-right font-medium">{t('pt.farm.colSiteUp')}</th>
                  <th className="px-1.5 py-1 text-right font-medium">{t('pt.farm.colCount')}</th>
                </tr>
              </thead>
              <tbody>
                {(data?.sites ?? []).map((s) => {
                  const expanded = open === s.site
                  const promoDetail = s.promoDetail
                  return (
                    <Fragment key={s.site}>
                      <tr
                        className="cursor-pointer border-t border-gray-200/40 hover:bg-gray-500/5 dark:border-white/5"
                        onClick={() => setOpen(expanded ? null : s.site)}
                      >
                        <td className="max-w-[10rem] truncate px-1.5 py-1">
                          <ChevronRight className={cn('mr-0.5 inline h-3 w-3 text-gray-400 transition-transform', expanded && 'rotate-90')} />
                          {s.site}
                        </td>
                        <td className="whitespace-nowrap px-1.5 py-1 text-right tabular-nums">{formatBytes(s.uploaded)}</td>
                        <td className="whitespace-nowrap px-1.5 py-1 text-right tabular-nums">
                          {s.downDays > 0 ? formatBytes(s.downloaded) : '—'}
                        </td>
                        <td className="whitespace-nowrap px-1.5 py-1 text-right tabular-nums">
                          {s.knownDays > 0 ? formatBytes(s.dailyUpload) : '—'}
                        </td>
                        <td className="whitespace-nowrap px-1.5 py-1 text-right tabular-nums">
                          <span className={cn(s.coverage < 0.8 && 'text-amber-600 dark:text-amber-300')}>
                            {Math.round((s.coverage ?? 0) * 100)}%
                          </span>
                        </td>
                        <td className="whitespace-nowrap px-1.5 py-1 text-right tabular-nums">
                          {typeof s.promo === 'number' ? (
                            <span title={t('pt.farm.promoHint', { days: (s.promoDays ?? 0).toFixed(1) })}>
                              ×{s.promo.toFixed(2)}
                            </span>
                          ) : (
                            <span className="text-gray-400 dark:text-gray-500" title={s.promoNote || t('pt.farm.promoNone')}>
                              —
                            </span>
                          )}
                        </td>
                        <td className="whitespace-nowrap px-1.5 py-1 text-right tabular-nums">
                          {s.siteUploadedSet || s.siteUploaded ? (
                            <span title={s.siteAt ? t('pt.farm.siteAt', { time: new Date(s.siteAt * 1000).toLocaleString() }) : undefined}>
                              {formatBytes(s.siteUploaded ?? 0)}
                            </span>
                          ) : (
                            <span className="text-gray-400 dark:text-gray-500">{t('pt.farm.noSnapshot')}</span>
                          )}
                        </td>
                        <td className="whitespace-nowrap px-1.5 py-1 text-right tabular-nums">
                          {s.count} · {formatBytes(s.size)}
                        </td>
                      </tr>
                      {expanded && (
                        <tr className="border-t border-gray-200/40 bg-gray-500/[0.03] dark:border-white/5">
                          <td colSpan={8} className="space-y-1.5 px-2 py-1.5">
                            {typeof s.promo === 'number' && promoDetail ? (
                              <div className="rounded bg-gray-500/5 px-2 py-1 text-caption2 text-gray-600 dark:text-gray-300">
                                <div className="font-medium">{t('pt.farm.promoDetail')}</div>
                                <div className="mt-0.5 flex flex-wrap gap-x-3 gap-y-0.5 tabular-nums">
                                  <span>{t('pt.farm.siteDelta', { size: formatBytes(promoDetail.siteDelta) })}</span>
                                  <span>{t('pt.farm.localDelta', { size: formatBytes(promoDetail.localDelta) })}</span>
                                  <span>{t('pt.farm.promoSpan', { days: promoDetail.spanDays.toFixed(1), localDays: promoDetail.localDays })}</span>
                                  <span>
                                    {new Date(promoDetail.fromAt * 1000).toLocaleDateString()} →{' '}
                                    {new Date(promoDetail.toAt * 1000).toLocaleDateString()}
                                  </span>
                                </div>
                              </div>
                            ) : s.promoNote ? (
                              <p className="text-caption2 text-gray-400 dark:text-gray-500">{s.promoNote}</p>
                            ) : null}
                            {s.top.length === 0 ? (
                              <p className="text-caption2 text-gray-400 dark:text-gray-500">{t('pt.farm.topEmpty')}</p>
                            ) : (
                              <ul className="space-y-0.5 text-caption2">
                                {s.top.map((it) => (
                                  <li key={it.hash} className="flex items-center gap-2">
                                    <span className="min-w-0 flex-1 truncate" title={it.name}>
                                      {it.name || it.hash.slice(0, 12)}
                                    </span>
                                    {it.deleted && (
                                      <span className="shrink-0 text-amber-600 dark:text-amber-300">{t('pt.farm.topDeleted')}</span>
                                    )}
                                    <span className="shrink-0 tabular-nums text-gray-500 dark:text-gray-400">
                                      ↑{formatBytes(it.uploaded)}
                                    </span>
                                    <span className="w-20 shrink-0 text-right tabular-nums text-gray-500 dark:text-gray-400">
                                      {it.size > 0 ? `×${it.efficiency.toFixed(2)}` : '—'}
                                    </span>
                                  </li>
                                ))}
                              </ul>
                            )}
                          </td>
                        </tr>
                      )}
                    </Fragment>
                  )
                })}
              </tbody>
            </table>
          </div>
          <p className="mt-1.5 text-caption2 text-gray-400 dark:text-gray-500">{data?.note ?? t('pt.farm.hint')}</p>
          {/* 未归属的增量必须露出来：它说明「有些流量算不到站」，而不是这些流量没产生 */}
          {(data?.unattributedUploaded ?? 0) > 0 && (
            <p className="mt-0.5 text-caption2 text-amber-600 dark:text-amber-300">
              {t('pt.farm.unattributed', { size: formatBytes(data?.unattributedUploaded ?? 0) })}
            </p>
          )}
        </>
      )}
    </div>
  )
}
