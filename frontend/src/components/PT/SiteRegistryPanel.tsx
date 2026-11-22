import { useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link2, Loader2, Network, Unlink } from 'lucide-react'
import { ptApi } from '@/api/pt'
import type { PTSiteRegistry } from '@/types/pt'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { toast } from '@/lib/toast'
import { cn } from '@/lib/utils'

// 「站点对照」面板：把 tracker 主机与站点名摊成一张表。
//
// 为什么要有它：同一个站的 announce 域往往不止一个（`m-team.cc` / `tracker.m-team.cc` /
// `kp.m-team.cc`），而「站点数据」里的站名是用户自己打的。两边对不上时，概览的
// 「站点分布」会出现两行——一行规则名、一行主机名，看上去像两个站，释放日历与考核
// 也跟着各算一套。这张表把归属关系显式摆出来，并允许把「观察到但没站认领」的主机
// 绑到某个站（或新建一个站）名下。
//
// 写操作只有绑定/解绑两种，且都只改站点规则里的 Trackers 清单：不删种、不暂停，
// 也不向任何站点发请求。

function useLoader<T>(fn: () => Promise<T>, refreshKey = 0) {
  const [state, setState] = useState<{ loading: boolean; error: boolean; data: T | null }>({
    loading: true,
    error: false,
    data: null,
  })
  const [nonce, setNonce] = useState(0)
  useEffect(() => {
    let alive = true
    setState((s) => ({ ...s, loading: true, error: false }))
    fn()
      .then((d) => {
        if (alive) setState({ loading: false, error: false, data: d })
      })
      .catch(() => {
        if (alive) setState({ loading: false, error: true, data: null })
      })
    return () => {
      alive = false
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [nonce, refreshKey])
  return { ...state, reload: () => setNonce((n) => n + 1) }
}

/** 站点来源标记：规则里显式登记 / 只观察到 / 两者都有 */
function sourceLabelKey(source: 'rule' | 'observed' | 'both'): string {
  switch (source) {
    case 'rule':
      return 'pt.registry.sourceRule'
    case 'both':
      return 'pt.registry.sourceBoth'
    default:
      return 'pt.registry.sourceObserved'
  }
}

const SITE_LIST_ID = 'pt-registry-sites'

export function SiteRegistryPanel({ refreshKey = 0 }: { refreshKey?: number }) {
  const { t } = useTranslation()
  const { loading, error, data, reload } = useLoader<PTSiteRegistry>(() => ptApi.siteRegistry(), refreshKey)
  const [busy, setBusy] = useState(false)
  // 每个「待归属」行一个目标站草稿：用 list 属性挂到同一份站点名列表上，
  // 既能一键选已有站，也允许直接打一个新站名（第一次绑定时就是新建规则）。
  const [drafts, setDrafts] = useState<Record<string, string>>({})

  const sites = data?.sites ?? []
  const ruleSites = useMemo(() => sites.filter((s) => s.hasRule).map((s) => s.site), [sites])
  const hostTotal = useMemo(
    () => sites.reduce((n, s) => n + s.trackers.filter((tr) => tr.count > 0).length, 0),
    [sites],
  )

  if (loading) {
    return (
      <div className="glass-subcard flex items-center justify-center gap-2 rounded-panel p-3 text-footnote text-gray-500 dark:text-gray-400">
        <Loader2 className="h-3.5 w-3.5 animate-spin" />
        {t('pt.loading')}
      </div>
    )
  }
  if (error || !data) {
    return (
      <div className="glass-subcard flex items-center justify-between gap-2 rounded-panel p-3 text-footnote text-gray-500 dark:text-gray-400">
        <span>{t('pt.loadFailed')}</span>
        <Button variant="outline" size="sm" className="h-7 text-caption1" onClick={reload}>
          {t('pt.retry')}
        </Button>
      </div>
    )
  }

  const bind = async (site: string, host: string) => {
    const target = site.trim()
    if (!target) {
      toast.error(t('pt.registry.targetRequired'))
      return
    }
    setBusy(true)
    try {
      await ptApi.bindTracker(target, host)
      toast.success(t('pt.registry.bound', { host, site: target }))
      setDrafts((d) => ({ ...d, [host]: '' }))
      reload()
    } catch {
      /* 拦截器已提示 */
    } finally {
      setBusy(false)
    }
  }

  const unbind = async (site: string, host: string) => {
    setBusy(true)
    try {
      await ptApi.unbindTracker(site, host)
      toast.success(t('pt.registry.unbound', { host, site }))
      reload()
    } catch {
      /* 拦截器已提示 */
    } finally {
      setBusy(false)
    }
  }

  const unassigned = sites.flatMap((s) => (s.hasRule ? [] : s.trackers.map((tr) => ({ ...tr, site: s.site }))))

  return (
    <div className="glass-subcard rounded-panel p-3">
      <div className="mb-1 flex items-center gap-1.5 text-footnote font-semibold">
        <Network className="h-4 w-4 text-primary" />
        {t('pt.registry.title')}
        <span className="ml-auto text-caption2 font-normal text-gray-400 dark:text-gray-500">
          {t('pt.registry.summary', { sites: sites.length, trackers: hostTotal, pending: unassigned.length })}
        </span>
      </div>
      <p className="mb-2 text-caption2 text-gray-400 dark:text-gray-500">{t('pt.registry.hint')}</p>

      {sites.length === 0 ? (
        <p className="py-4 text-center text-footnote text-gray-400 dark:text-gray-500">{t('pt.registry.empty')}</p>
      ) : (
        <div className="max-h-[40vh] overflow-auto rounded-lg" tabIndex={0} role="region" aria-label={t('pt.registry.title')}>
          <table className="w-full min-w-[34rem] border-collapse text-footnote">
            <thead className="sticky top-0 z-10 bg-white/95 text-caption1 text-gray-500 backdrop-blur dark:bg-gray-900/95 dark:text-gray-400">
              <tr>
                <th className="whitespace-nowrap py-1 pr-2 text-left font-medium">{t('pt.registry.colSite')}</th>
                <th className="whitespace-nowrap py-1 px-2 text-left font-medium">{t('pt.registry.colTrackers')}</th>
                <th className="whitespace-nowrap py-1 pl-2 text-right font-medium">{t('pt.registry.colCount')}</th>
              </tr>
            </thead>
            <tbody>
              {sites.map((row) => (
                <tr key={row.site} className="border-t border-gray-200/60 align-top dark:border-white/10">
                  <td className="py-1.5 pr-2">
                    <span className="flex items-center gap-1.5">
                      <span className="truncate font-medium" title={row.site}>
                        {row.site}
                      </span>
                      {!row.hasRule && (
                        <span className="shrink-0 rounded-full bg-amber-100 px-1 text-caption2 text-amber-700 dark:bg-amber-500/15 dark:text-amber-300">
                          {t('pt.registry.pending')}
                        </span>
                      )}
                    </span>
                    {/* 有规则的站把匹配串挂在名字下面：归属是靠 Trackers 还是靠这个模糊串，
                        决定了「解绑」按钮点下去有没有用 */}
                    {row.hasRule && row.match && (
                      <span className="mt-0.5 block truncate text-caption2 text-gray-400 dark:text-gray-500">
                        {t('pt.registry.matchLine', { match: row.match })}
                      </span>
                    )}
                  </td>
                  <td className="px-2 py-1.5">
                    {row.trackers.length === 0 ? (
                      <span className="text-gray-400 dark:text-gray-500">—</span>
                    ) : (
                      <div className="flex flex-wrap gap-1">
                        {row.trackers.map((tr) => (
                          <span
                            key={tr.host}
                            className={cn(
                              'inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-caption1',
                              tr.count > 0
                                ? 'bg-gray-500/10 text-gray-700 dark:text-gray-200'
                                : 'bg-gray-500/5 text-gray-400 dark:text-gray-500',
                            )}
                            title={t(sourceLabelKey(tr.source))}
                          >
                            <span className="font-mono">{tr.host}</span>
                            {tr.count > 0 && <span className="tabular-nums text-caption2">×{tr.count}</span>}
                            {/* 只有「规则里登记过」的域名才给解绑：靠匹配串推断出来的归属，
                                删清单项并不会让它不再被认领，按钮点了没反应比没有更糟 */}
                            {(tr.source === 'rule' || tr.source === 'both') && (
                              <button
                                type="button"
                                className="text-gray-400 hover:text-red-500 disabled:opacity-50"
                                aria-label={t('pt.registry.unbindAria', { host: tr.host })}
                                disabled={busy}
                                onClick={() => void unbind(row.site, tr.host)}
                              >
                                <Unlink className="h-3 w-3" />
                              </button>
                            )}
                            {/* 反过来，只在种子列表里观察到的域名可以「登记」进规则：
                                归属从此不再依赖匹配串推断，换域名时也看得见这条关系 */}
                            {tr.source === 'observed' && (
                              <button
                                type="button"
                                className="text-gray-400 hover:text-primary disabled:opacity-50"
                                aria-label={t('pt.registry.pinAria', { host: tr.host })}
                                disabled={busy}
                                onClick={() => void bind(row.site, tr.host)}
                              >
                                <Link2 className="h-3 w-3" />
                              </button>
                            )}
                          </span>
                        ))}
                      </div>
                    )}
                  </td>
                  <td className="whitespace-nowrap py-1.5 pl-2 text-right tabular-nums text-gray-500 dark:text-gray-400">
                    {row.count}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      {/* 绑定表单：datalist 挂的是「已有站点名」，选不到就直接打新名字（第一次绑定即新建规则） */}
      <datalist id={SITE_LIST_ID}>
        {ruleSites.map((s) => (
          <option key={s} value={s} />
        ))}
      </datalist>
      {unassigned.length > 0 && (
        <div className="mt-2 rounded-md bg-amber-50/60 px-2 py-1.5 dark:bg-amber-500/10">
          <p className="text-caption1 font-medium text-amber-700 dark:text-amber-300">
            {t('pt.registry.pendingTitle', { count: unassigned.length })}
          </p>
          <div className="mt-1 space-y-1">
            {unassigned.map((tr) => (
              <div key={`${tr.site}|${tr.host}`} className="flex flex-wrap items-center gap-1.5">
                <span className="font-mono text-caption1 text-gray-600 dark:text-gray-300">{tr.host}</span>
                <span className="text-caption2 tabular-nums text-gray-400 dark:text-gray-500">×{tr.count}</span>
                <Input
                  list={SITE_LIST_ID}
                  value={drafts[tr.host] ?? ''}
                  placeholder={t('pt.registry.targetPh')}
                  onChange={(e) => setDrafts((d) => ({ ...d, [tr.host]: e.target.value }))}
                  className="h-7 w-40 text-caption1"
                  maxLength={80}
                />
                <Button
                  size="sm"
                  variant="outline"
                  className="h-7 gap-1 px-2 text-caption1"
                  disabled={busy || !(drafts[tr.host] ?? '').trim()}
                  onClick={() => void bind(drafts[tr.host] ?? '', tr.host)}
                >
                  <Link2 className="h-3 w-3" />
                  {t('pt.registry.bind')}
                </Button>
              </div>
            ))}
          </div>
        </div>
      )}
      <p className="mt-1.5 text-caption2 text-gray-400 dark:text-gray-500">{t('pt.registry.note')}</p>
    </div>
  )
}
