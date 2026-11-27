import { useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { AlertTriangle, Download, Eraser, Pencil, Plus, RefreshCw, Save, ShieldAlert, Trash2, Upload, X } from 'lucide-react'
import { ptApi } from '@/api/pt'
import { FarmPanel } from './FarmPanel'
import { SiteRegistryPanel } from './SiteRegistryPanel'
import type { PTExam, PTExamItem, PTSettings, PTSnapshot, PTSnapshotDiff } from '@/types/pt'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { confirm } from '@/lib/confirm'
import { toast } from '@/lib/toast'
import { cn } from '@/lib/utils'
import { formatDate } from '@/utils/format'

// 「站点数据」页签：手工录入站点侧数字（快照）、看本地 vs 站点偏差、录入考核目标与进度、PT 全局阈值。
//
// 为什么全要手工：这些数字只存在于站点账号页，而本面板按设计不登录站点。
// 参考 PTMyBonusCalc 的先例——它同样要求首次使用时去站点抄一次参数。
// 面板只负责「存快照 + 算差值 + 标口径」，不据此推断站点行为。

function useLoader<T>(fn: () => Promise<T>) {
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
  }, [nonce])
  return { ...state, reload: () => setNonce((n) => n + 1) }
}

const GB = 1 << 30

// sumAGap 本地复刻 ΣA 与站点页 (A = xx.x) 的差，写作百分比（正数=本地偏高）。
// 为什么比的是 A 而不是 B：曲线项会把 A 的差压小（atan 有饱和，压得最狠），
// 用 B 对账会把「参数录错了一点」看成「大致对得上」。未抄 A 值则给「—」。
function sumAGap(d: PTSnapshotDiff): string {
  const observed = d.bonusASumObserved ?? 0
  if (observed <= 0) return '—'
  const local = d.bonusSumA ?? 0
  return (((local - observed) / observed) * 100).toFixed(1)
}

// ---------- 设置 ----------

function SettingsPanel() {
  const { t } = useTranslation()
  const { loading, data, reload } = useLoader<PTSettings>(() => ptApi.settings())
  const [draft, setDraft] = useState<PTSettings | null>(null)
  const [saved, setSaved] = useState(false)
  useEffect(() => {
    if (data) setDraft(data)
  }, [data])
  if (loading || !draft) return null
  const save = async () => {
    await ptApi.saveSettings(draft)
    setSaved(true)
    reload()
    setTimeout(() => setSaved(false), 2000)
  }
  return (
    <div className="glass-subcard rounded-panel p-3">
      <div className="mb-2 text-footnote font-medium">{t('pt.site.settings')}</div>
      <div className="space-y-2">
        <label className="block text-caption1 text-gray-500 dark:text-gray-400">
          {t('pt.site.scarceThreshold')}
          <Input
            type="number"
            min="0"
            value={draft.scarceSeeders}
            onChange={(e) => setDraft({ ...draft, scarceSeeders: Number(e.target.value) })}
            className="mt-0.5 h-8 text-footnote"
          />
        </label>
        <p className="text-caption2 text-gray-400 dark:text-gray-500">{t('pt.site.scarceHint')}</p>
        <label className="block text-caption1 text-gray-500 dark:text-gray-400">
          {t('pt.site.releaseTarget')}
          <Input
            type="number"
            min="0"
            value={draft.releaseTargetFreeGb}
            onChange={(e) => setDraft({ ...draft, releaseTargetFreeGb: Number(e.target.value) })}
            className="mt-0.5 h-8 text-footnote"
          />
        </label>
      </div>
      <div className="mt-2 flex items-center gap-2">
        <Button size="sm" className="h-7 gap-1.5 text-caption1" onClick={save}>
          <Save className="h-3 w-3" />
          {t('pt.contract.save')}
        </Button>
        {saved && <span className="text-caption1" style={{ color: 'var(--color-status-seeding)' }}>{t('pt.site.saved')}</span>}
      </div>
    </div>
  )
}

// ---------- 站点快照 ----------

// 数据来源标记：只有自动采集的行才加，手工行是默认形态、不必每条都挂个「手工」
function SnapshotSourceTag({ source }: { source?: 'manual' | 'auto' }) {
  const { t } = useTranslation()
  if (source !== 'auto') return null
  return (
    <span
      className="shrink-0 rounded px-1 text-caption2"
      style={{ background: 'color-mix(in srgb, var(--color-primary) 16%, transparent)', color: 'var(--color-primary)' }}
      title={t('pt.source.tagHint')}
    >
      {t('pt.source.tagAuto')}
    </span>
  )
}

// 数据源（MoviePilot）：本面板不登录站点，站点侧的账号数值由 MoviePilot 采集后
// 经其 REST 接口提供。这一块只保存连接配置并触发一次只读拉取——不改任何种子、
// 不向对方写任何东西；令牌只进不出（保存后界面只显示「已配置」）。

// 示例地址：飞牛应用中心版 MoviePilot 的后端只绑回环 `127.0.0.1:3002`（见其打包仓
// `cmd/main` 的 BACKEND_PORT 与 `supervisor.py` 的 BACKEND_HOST 默认值），所以同机部署时
// 这就是真实可用的地址；跨机部署必须换成宿主端口 + 内网 IP，`127.0.0.1` 会指回 SeedArk 自己。
const MP_EXAMPLE_URL = 'http://127.0.0.1:3002'

function SourcePanel({ onSynced }: { onSynced?: () => void }) {
  const { t } = useTranslation()
  const { loading, data, reload } = useLoader(() => ptApi.mpSource())
  const [enabled, setEnabled] = useState(false)
  const [baseUrl, setBaseUrl] = useState('')
  const [token, setToken] = useState('')
  const [interval, setIntervalMinutes] = useState(30)
  const [busy, setBusy] = useState(false)
  const [msg, setMsg] = useState('')

  useEffect(() => {
    if (!data) return
    setEnabled(data.enabled)
    // 没保存过地址时直接把示例填进输入框（省一次手打）；已保存的真实地址永远不覆盖
    setBaseUrl(data.baseUrl || MP_EXAMPLE_URL)
    setIntervalMinutes(data.intervalMinutes || 30)
    setToken('')
  }, [data])

  if (loading && !data) return null
  const status = data

  const save = async () => {
    setBusy(true)
    try {
      await ptApi.saveMPSource({ enabled, baseUrl, intervalMinutes: interval, token: token || undefined })
      setToken('')
      setMsg(t('pt.source.saved'))
      reload()
    } finally {
      setBusy(false)
      setTimeout(() => setMsg(''), 2500)
    }
  }

  const syncNow = async () => {
    setBusy(true)
    try {
      // 先保存当前表单再拉取：用户填完地址/令牌直接点「立即同步」是最自然的路径，
      // 不该因为忘了先点保存而表现为「点了没反应」
      await ptApi.saveMPSource({ enabled, baseUrl, intervalMinutes: interval, token: token || undefined })
      setToken('')
      const res = await ptApi.syncMPSource()
      setMsg(res.message || t('pt.source.synced'))
      onSynced?.()
    } catch {
      // 失败原因：拦截器已 toast，后端也会把它写进 lastError，reload 后卡片上可见
    } finally {
      setBusy(false)
      reload()
      setTimeout(() => setMsg(''), 4000)
    }
  }

  return (
    <div className="glass-subcard rounded-panel p-3">
      <div className="mb-1 flex items-center gap-2 text-footnote font-medium">
        <span>{t('pt.source.title')}</span>
        {status?.lastError ? (
          <span className="text-caption2 text-red-500 dark:text-red-400" title={status.lastError}>
            {t('pt.source.hasError')}
          </span>
        ) : null}
      </div>
      <p className="mb-2 text-caption2 text-gray-400 dark:text-gray-500">{t('pt.source.hint')}</p>

      <label className="mb-1 flex cursor-pointer items-center gap-2 text-caption1 text-gray-600 dark:text-gray-300">
        <input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} />
        {t('pt.source.enabled')}
      </label>

      <div className="text-caption1 text-gray-500 dark:text-gray-400">
        <div className="flex items-center justify-between gap-2">
          <span>{t('pt.source.baseUrl')}</span>
          {/* 一键填入示例：大多数人手上只有 MP 的 MCP 端点或首页地址，
              直接粘进来也能用（后端会按 /api/v1 截断归一） */}
          <button
            type="button"
            onClick={() => setBaseUrl(MP_EXAMPLE_URL)}
            className="shrink-0 rounded px-1.5 py-0.5 text-caption2 text-primary hover:bg-primary/10"
          >
            {t('pt.source.fillExample')}
          </button>
        </div>
        <Input
          value={baseUrl}
          onChange={(e) => setBaseUrl(e.target.value)}
          placeholder={MP_EXAMPLE_URL}
          className="mt-0.5 h-8 text-footnote"
        />
      </div>

      <label className="mt-1.5 block text-caption1 text-gray-500 dark:text-gray-400">
        {t('pt.source.token')}
        <Input
          type="password"
          value={token}
          onChange={(e) => setToken(e.target.value)}
          placeholder={status?.tokenSet ? t('pt.source.tokenSet') : t('pt.source.tokenEmpty')}
          className="mt-0.5 h-8 text-footnote"
        />
      </label>
      <p className="mt-0.5 text-caption2 text-gray-400 dark:text-gray-500">{t('pt.source.tokenHint')}</p>

      <label className="mt-1.5 block text-caption1 text-gray-500 dark:text-gray-400">
        {t('pt.source.interval')}
        <Input
          type="number"
          min="5"
          max="1440"
          value={interval}
          onChange={(e) => setIntervalMinutes(Number(e.target.value))}
          className="mt-0.5 h-8 text-footnote"
        />
      </label>

      <div className="mt-2 flex flex-wrap items-center gap-2">
        <Button size="sm" className="h-7 gap-1.5 text-caption1" disabled={busy} onClick={save}>
          <Save className="h-3 w-3" />
          {t('pt.contract.save')}
        </Button>
        <Button
          size="sm"
          variant="outline"
          className="h-7 gap-1.5 text-caption1"
          // 只要填了地址就能手动拉一次：不强制先开「自动同步」（手动是明确意图，后端已放开）
          disabled={busy || !baseUrl.trim()}
          title={!baseUrl.trim() ? t('pt.source.needUrl') : undefined}
          onClick={syncNow}
        >
          <RefreshCw className={cn('h-3 w-3', busy && 'animate-spin')} />
          {t('pt.source.syncNow')}
        </Button>
        {msg && <span className="text-caption1" style={{ color: 'var(--color-status-seeding)' }}>{msg}</span>}
      </div>
      <p className="mt-1 text-caption2 text-gray-400 dark:text-gray-500">{t('pt.source.syncHint')}</p>

      {status && (
        <div className="mt-2 space-y-0.5 text-caption2 text-gray-400 dark:text-gray-500">
          <div>
            {status.lastSyncAt > 0
              ? t('pt.source.lastSync', { time: formatDate(status.lastSyncAt, 'YYYY-MM-DD HH:mm') })
              : t('pt.source.neverSynced')}
            {status.snapshotCount > 0 &&
              ` · ${t('pt.source.counts', { count: status.snapshotCount, sites: status.siteCount })}`}
          </div>
          {/* 数据时间与同步时间是两个数：同步可能刚刚成功、而 MP 侧数据是一天前的，
              只写「上次同步：刚刚」会让人以为一切正常、时魔为什么不出数也就查不到根上 */}
          {status.lastDataAt > 0 && (
            <div>{t('pt.source.dataTime', { time: formatDate(status.lastDataAt, 'YYYY-MM-DD HH:mm') })}</div>
          )}
          {status.stale && (
            <div className="text-amber-600 dark:text-amber-300">
              {t('pt.source.dataStale', { hours: Math.round(status.dataAgeHours) })}
            </div>
          )}
          {status.lastMessage && <div className="break-all">{status.lastMessage}</div>}
          {status.lastError && <div className="break-all text-red-500 dark:text-red-400">{status.lastError}</div>}
        </div>
      )}
    </div>
  )
}

interface SnapshotDraft {
  site: string
  at: string
  uploadedGb: string
  downloadedGb: string
  ratio: string
  bonus: string
  seedBonus: string
  levelName: string
  seedingCount: string
  seedingSizeGb: string
  hnrUnsatisfied: string
  hnrPreWarning: string
  lastAccessAt: string
  note: string
}

const EMPTY_SNAPSHOT: SnapshotDraft = {
  site: '',
  at: '',
  uploadedGb: '',
  downloadedGb: '',
  ratio: '',
  bonus: '',
  seedBonus: '',
  levelName: '',
  seedingCount: '',
  seedingSizeGb: '',
  hnrUnsatisfied: '',
  hnrPreWarning: '',
  lastAccessAt: '',
  note: '',
}

const pad2 = (n: number) => String(n).padStart(2, '0')

function toLocalDateTime(ts?: number): string {
  if (!ts) return ''
  const d = new Date(ts * 1000)
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}T${pad2(d.getHours())}:${pad2(d.getMinutes())}`
}

function toLocalDate(ts?: number): string {
  if (!ts) return ''
  const d = new Date(ts * 1000)
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`
}

function gbString(bytes?: number): string {
  return typeof bytes === 'number' ? String(Number((bytes / GB).toFixed(4))) : ''
}

function snapshotToDraft(it: PTSnapshot): SnapshotDraft {
  return {
    site: it.site,
    at: toLocalDateTime(it.at),
    uploadedGb: it.hasUploaded || (it.uploaded ?? 0) > 0 ? gbString(it.uploaded ?? 0) : '',
    downloadedGb: gbString(it.downloaded),
    ratio: it.ratio === undefined ? '' : String(it.ratio),
    bonus: it.bonus === undefined ? '' : String(it.bonus),
    seedBonus: it.seedBonus === undefined ? '' : String(it.seedBonus),
    levelName: it.levelName ?? '',
    seedingCount: it.seedingCount === undefined ? '' : String(it.seedingCount),
    seedingSizeGb: gbString(it.seedingSize),
    hnrUnsatisfied: it.hnrUnsatisfied === undefined ? '' : String(it.hnrUnsatisfied),
    hnrPreWarning: it.hnrPreWarning === undefined ? '' : String(it.hnrPreWarning),
    lastAccessAt: toLocalDate(it.lastAccessAt),
    note: it.note ?? '',
  }
}

function optionalNumber(raw: string): number | undefined {
  const s = raw.trim()
  if (!s) return undefined
  const n = Number(s)
  return Number.isFinite(n) ? n : undefined
}

function invalidNegative(values: Array<[string, number | undefined]>): boolean {
  return values.some(([, n]) => n !== undefined && n < 0)
}

function snapshotBody(form: SnapshotDraft): Partial<PTSnapshot> & { site: string } {
  const uploadedGb = optionalNumber(form.uploadedGb)
  const downloadedGb = optionalNumber(form.downloadedGb)
  const ratio = optionalNumber(form.ratio)
  const bonus = optionalNumber(form.bonus)
  const seedBonus = optionalNumber(form.seedBonus)
  const seedingCount = optionalNumber(form.seedingCount)
  const seedingSizeGb = optionalNumber(form.seedingSizeGb)
  const hnrUnsatisfied = optionalNumber(form.hnrUnsatisfied)
  const hnrPreWarning = optionalNumber(form.hnrPreWarning)
  if (
    invalidNegative([
      ['uploaded', uploadedGb],
      ['downloaded', downloadedGb],
      ['ratio', ratio],
      ['bonus', bonus],
      ['seedBonus', seedBonus],
      ['seedingCount', seedingCount],
      ['seedingSize', seedingSizeGb],
      ['hnrUnsatisfied', hnrUnsatisfied],
      ['hnrPreWarning', hnrPreWarning],
    ])
  ) {
    throw new Error('negative')
  }
  const at = form.at ? Math.floor(new Date(form.at).getTime() / 1000) : undefined
  if (at !== undefined && (!Number.isFinite(at) || at <= 0)) throw new Error('date')
  return {
    site: form.site.trim(),
    at,
    uploaded: uploadedGb === undefined ? undefined : Math.round(uploadedGb * GB),
    hasUploaded: form.uploadedGb.trim() !== '',
    downloaded: downloadedGb === undefined ? undefined : Math.round(downloadedGb * GB),
    ratio,
    bonus,
    seedBonus,
    levelName: form.levelName.trim() || undefined,
    seedingCount: seedingCount === undefined ? undefined : Math.round(seedingCount),
    seedingSize: seedingSizeGb === undefined ? undefined : Math.round(seedingSizeGb * GB),
    hnrUnsatisfied: hnrUnsatisfied === undefined ? undefined : Math.round(hnrUnsatisfied),
    hnrPreWarning: hnrPreWarning === undefined ? undefined : Math.round(hnrPreWarning),
    lastAccessAt: form.lastAccessAt ? Math.floor(new Date(`${form.lastAccessAt}T00:00:00`).getTime() / 1000) : undefined,
    note: form.note.trim() || undefined,
  }
}

function SnapshotPanel({ refreshKey = 0 }: { refreshKey?: number }) {
  const { t } = useTranslation()
  const { loading, data, reload } = useLoader(() => ptApi.snapshots())
  // 数据源同步成功后，快照列表必须跟着刷新——否则用户点了「立即同步」却看不到新行
  const firstRender = useRef(true)
  useEffect(() => {
    if (firstRender.current) {
      firstRender.current = false
      return
    }
    reload()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [refreshKey])
  const [form, setForm] = useState<SnapshotDraft>(EMPTY_SNAPSHOT)
  const [editID, setEditID] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [msg, setMsg] = useState('')
  const fileRef = useRef<HTMLInputElement>(null)

  const items: PTSnapshot[] = data?.items ?? []
  const diffs: PTSnapshotDiff[] = data?.diff ?? []
  const latestBySite = useMemo(() => {
    const out = new Map<string, string>()
    items.forEach((it, i) => {
      const id = it.id || `${it.site}-${it.at}-${i}`
      // 按**规范站名**判「最新」：同一台站的手打名与主机名是两条记录，但只该有一条
      // 被当成「最新快照」去和站点侧对账，否则同一份读数会显示两次。
      const key = it.siteName ?? it.site
      if (!out.has(key)) out.set(key, id)
    })
    return out
  }, [items])
  const sites = useMemo(() => Array.from(new Set(items.map((it) => it.site))), [items])

  const reset = () => {
    setForm(EMPTY_SNAPSHOT)
    setEditID(null)
  }

  const submit = async () => {
    if (!form.site.trim()) {
      toast.error(t('pt.site.snapshotSiteRequired'))
      return
    }
    setBusy(true)
    try {
      const body = snapshotBody(form)
      if (editID) {
        await ptApi.updateSnapshot(editID, body)
        toast.success(t('pt.site.snapshotUpdated'))
      } else {
        await ptApi.addSnapshot(body)
        toast.success(t('pt.site.snapshotSaved'))
      }
      reset()
      reload()
      setMsg(editID ? t('pt.site.snapshotUpdated') : t('pt.site.snapshotSaved'))
      setTimeout(() => setMsg(''), 2500)
    } catch (e) {
      if (e instanceof Error && e.message === 'negative') toast.error(t('pt.site.snapshotNonNegative'))
      else if (e instanceof Error && e.message === 'date') toast.error(t('pt.site.snapshotBadDate'))
      // 其它错误由请求拦截器提示
    } finally {
      setBusy(false)
    }
  }

  const beginEdit = (it: PTSnapshot, fallbackID: string) => {
    setEditID(it.id || fallbackID)
    setForm(snapshotToDraft(it))
    setMsg('')
  }

  const removeOne = async (it: PTSnapshot, fallbackID: string) => {
    const ok = await confirm({
      title: t('pt.site.snapshotDelete'),
      content: t('pt.site.snapshotDeleteConfirm', { site: it.site, time: formatDate(it.at, 'YYYY-MM-DD HH:mm') }),
      danger: true,
      okText: t('common.delete'),
    })
    if (!ok) return
    try {
      await ptApi.deleteSnapshot(it.id || fallbackID)
      if (editID === (it.id || fallbackID)) reset()
      reload()
    } catch {
      /* 拦截器已提示 */
    }
  }

  const clearSite = async (site: string) => {
    const ok = await confirm({
      title: t('pt.site.snapshotClearSite'),
      content: t('pt.site.snapshotClearConfirm', { site }),
      danger: true,
      okText: t('common.delete'),
    })
    if (!ok) return
    try {
      await ptApi.clearSiteSnapshots(site)
      if (form.site === site) reset()
      reload()
    } catch {
      /* 拦截器已提示 */
    }
  }

  const exportSnapshots = () => {
    const payload = JSON.stringify({ exportedAt: new Date().toISOString(), items }, null, 2)
    const blob = new Blob([payload], { type: 'application/json;charset=utf-8' })
    const url = URL.createObjectURL(blob)
    const a = document.createElement('a')
    a.href = url
    a.download = `seedark-site-snapshots-${toLocalDate(Date.now() / 1000)}.json`
    a.click()
    URL.revokeObjectURL(url)
  }

  const importSnapshots = async (file: File) => {
    try {
      const text = await file.text()
      const parsed = JSON.parse(text) as unknown
      const raw = Array.isArray(parsed) ? parsed : (parsed as { items?: unknown }).items
      if (!Array.isArray(raw) || raw.length === 0) throw new Error('empty')
      const rows = raw.filter((x): x is PTSnapshot => !!x && typeof x === 'object' && typeof (x as PTSnapshot).site === 'string')
      if (rows.length === 0) throw new Error('empty')
      const res = await ptApi.importSnapshots(rows)
      toast.success(t('pt.site.snapshotImported', { count: res.imported }))
      reload()
    } catch (e) {
      if (e instanceof Error && e.message === 'empty') toast.error(t('pt.site.snapshotImportEmpty'))
      else if (e instanceof SyntaxError) toast.error(t('pt.site.snapshotImportInvalid'))
      // 请求错误由拦截器提示
    } finally {
      if (fileRef.current) fileRef.current.value = ''
    }
  }

  return (
    <div className="glass-subcard rounded-panel p-3">
      <div className="mb-2 flex items-center justify-between gap-2">
        <span className="text-footnote font-medium">{t('pt.site.snapshot')}</span>
        <div className="flex items-center gap-1">
          {editID && (
            <Button variant="ghost" size="sm" className="h-7 gap-1 px-2 text-caption1" onClick={reset}>
              <X className="h-3 w-3" />
              {t('common.cancel')}
            </Button>
          )}
          <Button variant="ghost" size="sm" className="h-7 px-2 text-caption1" disabled={items.length === 0} onClick={exportSnapshots}>
            <Download className="h-3.5 w-3.5" />
            {t('pt.site.snapshotExport')}
          </Button>
          <Button variant="ghost" size="sm" className="h-7 px-2 text-caption1" onClick={() => fileRef.current?.click()}>
            <Upload className="h-3.5 w-3.5" />
            {t('pt.site.snapshotImport')}
          </Button>
          <input
            ref={fileRef}
            type="file"
            accept="application/json,.json"
            className="hidden"
            onChange={(e) => {
              const f = e.target.files?.[0]
              if (f) importSnapshots(f)
            }}
          />
          <Button variant="ghost" size="sm" className="h-7 w-7 p-0" onClick={reload} aria-label={t('pt.refresh')}>
            <RefreshCw className={cn('h-3.5 w-3.5', loading && 'animate-spin')} />
          </Button>
        </div>
      </div>

      {/* 登记/编辑表单：所有数字均显式校验；上传量允许填 0，并用 hasUploaded 标记 */}
      <div className="mb-3 grid grid-cols-2 gap-1.5 sm:grid-cols-4">
        <Input placeholder={t('pt.site.snapshotSite')} value={form.site} onChange={(e) => setForm({ ...form, site: e.target.value })} className="col-span-2 h-7 text-caption1" maxLength={80} />
        <Input type="datetime-local" value={form.at} onChange={(e) => setForm({ ...form, at: e.target.value })} className="h-7 text-caption1" title={t('pt.site.snapshotAtInput')} />
        <Input type="number" min="0" step="0.001" placeholder={t('pt.site.snapshotUploaded')} value={form.uploadedGb} onChange={(e) => setForm({ ...form, uploadedGb: e.target.value })} className="h-7 text-caption1" />
        <Input type="number" min="0" step="0.001" placeholder={t('pt.site.snapshotDownloaded')} value={form.downloadedGb} onChange={(e) => setForm({ ...form, downloadedGb: e.target.value })} className="h-7 text-caption1" />
        <Input type="number" min="0" step="0.01" placeholder={t('pt.site.snapshotRatio')} value={form.ratio} onChange={(e) => setForm({ ...form, ratio: e.target.value })} className="h-7 text-caption1" />
        <Input type="number" min="0" step="0.01" placeholder={t('pt.site.snapshotBonus')} value={form.bonus} onChange={(e) => setForm({ ...form, bonus: e.target.value })} className="h-7 text-caption1" />
        <Input type="number" min="0" step="0.01" placeholder={t('pt.site.snapshotSeedBonus')} value={form.seedBonus} onChange={(e) => setForm({ ...form, seedBonus: e.target.value })} className="h-7 text-caption1" />
        <Input placeholder={t('pt.site.snapshotLevel')} value={form.levelName} onChange={(e) => setForm({ ...form, levelName: e.target.value })} className="h-7 text-caption1" />
        <Input type="number" min="0" placeholder={t('pt.site.snapshotSeedingCount')} value={form.seedingCount} onChange={(e) => setForm({ ...form, seedingCount: e.target.value })} className="h-7 text-caption1" />
        <Input type="number" min="0" step="0.001" placeholder={t('pt.site.snapshotSeedingSize')} value={form.seedingSizeGb} onChange={(e) => setForm({ ...form, seedingSizeGb: e.target.value })} className="h-7 text-caption1" />
        <Input type="number" min="0" placeholder={t('pt.site.snapshotHnrUnsat')} value={form.hnrUnsatisfied} onChange={(e) => setForm({ ...form, hnrUnsatisfied: e.target.value })} className="h-7 text-caption1" />
        <Input type="number" min="0" placeholder={t('pt.site.snapshotHnrWarn')} value={form.hnrPreWarning} onChange={(e) => setForm({ ...form, hnrPreWarning: e.target.value })} className="h-7 text-caption1" />
        <Input type="date" max={toLocalDate(Date.now() / 1000)} value={form.lastAccessAt} onChange={(e) => setForm({ ...form, lastAccessAt: e.target.value })} className="h-7 text-caption1" title={t('pt.site.snapshotLastAccess')} />
        <Input placeholder={t('pt.site.snapshotNote')} value={form.note} onChange={(e) => setForm({ ...form, note: e.target.value })} className="col-span-2 h-7 text-caption1 sm:col-span-3" />
      </div>
      <div className="mb-2 flex items-center gap-2">
        <Button size="sm" className="h-7 gap-1 text-caption1" onClick={submit} disabled={busy || !form.site.trim()}>
          {editID ? <Save className="h-3 w-3" /> : <Plus className="h-3 w-3" />}
          {editID ? t('pt.site.snapshotSaveEdit') : t('pt.site.snapshotAdd')}
        </Button>
        {msg && <span className="text-caption1" style={{ color: 'var(--color-status-seeding)' }}>{msg}</span>}
        {sites.length > 0 && !editID && (
          <span className="ml-auto text-caption2 text-gray-400 dark:text-gray-500">{t('pt.site.snapshotValidHint')}</span>
        )}
      </div>

      {loading ? null : items.length === 0 ? (
        <p className="py-4 text-center text-caption1 text-gray-400 dark:text-gray-500">{t('pt.site.snapshotEmpty')}</p>
      ) : (
        <div className="max-h-[28vh] space-y-1 overflow-auto">
          {items.slice(0, 100).map((it, i) => {
            const id = it.id || `${it.site}-${it.at}-${i}`
            // 站名先归一到规范名再取 diff：后端 diff 也按规范名分组，两边口径必须一致
            // （否则「录了快照、本地 vs 站点那几列全是 —」就是这么来的）
            const siteKey = it.siteName ?? it.site
            const d = diffs.find((x) => x.site === siteKey || x.sites?.includes(it.site))
            const isLatest = latestBySite.get(siteKey) === id
            return (
              <div key={id} className={cn('flex items-center gap-2 rounded-md px-1.5 py-1 text-caption1 hover:bg-gray-500/5', editID === id && 'bg-sky-500/10')}>
                <span
                  className="min-w-0 flex-1 truncate"
                  title={siteKey !== it.site ? t('pt.site.snapshotSiteRaw', { site: it.site }) : undefined}
                >
                  {siteKey}
                </span>
                <SnapshotSourceTag source={it.source} />
                {/* 自动快照带上数据源自己的采集时间：同一条「19:10」如果是同步时间，
                    数值没变就会被读成「MP 刚采的」，而真实情况可能是数据停在昨天 */}
                {it.source === 'auto' && (it.sourceAt ?? 0) > 0 && (
                  <span
                    className="shrink-0 text-caption2 text-gray-400 dark:text-gray-500"
                    title={t('pt.source.rowDataTime', { time: formatDate(it.sourceAt as number, 'YYYY-MM-DD HH:mm') })}
                  >
                    {t('pt.source.rowDataShort', { time: formatDate(it.sourceAt as number, 'M-D HH:mm') })}
                  </span>
                )}
                {it.levelName && <span className="shrink-0 text-gray-500 dark:text-gray-400">{it.levelName}</span>}
                {(it.hasUploaded || (it.uploaded ?? 0) > 0) && (
                  <span className="shrink-0 tabular-nums text-gray-500 dark:text-gray-400" title={t('pt.site.snapshotUploaded')}>
                    ↑{((it.uploaded ?? 0) / GB).toFixed(2)}G
                  </span>
                )}
                {typeof it.bonus === 'number' && <span className="shrink-0 tabular-nums text-gray-500 dark:text-gray-400">{it.bonus.toLocaleString()}</span>}
                <span className="shrink-0 text-gray-400 dark:text-gray-500">{formatDate(it.at, 'M-D HH:mm')}</span>
                {isLatest && d && d.localVsSiteRatio > 0 && (
                  <span className="shrink-0 tabular-nums text-caption2 text-gray-500 dark:text-gray-400" title={t('pt.site.diffHint')}>
                    ×{d.localVsSiteRatio.toFixed(2)}
                  </span>
                )}
                {/* 时魔三通道：实测（快照差分）/ 复刻（NPHP 公式）/ 对账（页面 A 值）。 */}
                {isLatest && d && (d.bonusPerHourMeasured ?? 0) > 0 && (
                  <span
                    className="shrink-0 tabular-nums text-caption2"
                    style={{ color: 'var(--color-status-seeding)' }}
                    title={t(d.bonusMeasuredBySource ? 'pt.site.bonusMeasuredHintSource' : 'pt.site.bonusMeasuredHint', { hours: (d.bonusMeasuredHours ?? 0).toFixed(1) })}
                  >
                    {d.bonusPerHourMeasured!.toFixed(1)}/h
                  </span>
                )}
                {isLatest && d && (d.bonusPerHourMeasured ?? 0) <= 0 && (d.bonusMeasuredHours ?? 0) > 0 && (
                  <span className="shrink-0 text-caption2 text-amber-600 dark:text-amber-300" title={t('pt.site.bonusMeasuredBad')}>
                    {t('pt.site.bonusMeasuredBadShort')}
                  </span>
                )}
                {isLatest && d && (d.bonusPerHourFormula ?? 0) > 0 && (
                  <span
                    className="shrink-0 tabular-nums text-caption2 text-gray-500 dark:text-gray-400"
                    title={
                      (d.bonusAScale ?? 0) > 0
                        ? t('pt.site.bonusFormulaHintScaled', {
                            sumA: (d.bonusSumA ?? 0).toFixed(1),
                            k: (d.bonusAScale ?? 0).toFixed(3),
                            scaled: ((d.bonusSumA ?? 0) * (d.bonusAScale ?? 0)).toFixed(1),
                            observed: (d.bonusASumObserved ?? 0).toFixed(1),
                          })
                        : t('pt.site.bonusFormulaHint', {
                            sumA: (d.bonusSumA ?? 0).toFixed(1),
                            observed: (d.bonusASumObserved ?? 0).toFixed(1),
                            delta: sumAGap(d),
                          })
                    }
                  >
                    {d.bonusPerHourFormula!.toFixed(1)}/h
                  </span>
                )}
                <button type="button" className="shrink-0 text-gray-400 hover:text-sky-500" aria-label={t('pt.site.snapshotEdit')} onClick={() => beginEdit(it, id)}>
                  <Pencil className="h-3 w-3" />
                </button>
                {isLatest && (
                  <button type="button" className="shrink-0 text-gray-400 hover:text-amber-500" aria-label={t('pt.site.snapshotClearSite')} onClick={() => clearSite(it.site)}>
                    <Eraser className="h-3 w-3" />
                  </button>
                )}
                <button type="button" className="shrink-0 text-gray-400 hover:text-red-500" aria-label={t('pt.site.snapshotDelete')} onClick={() => removeOne(it, id)}>
                  <Trash2 className="h-3 w-3" />
                </button>
              </div>
            )
          })}
        </div>
      )}
      <p className="mt-1.5 text-caption2 text-gray-400 dark:text-gray-500">{t('pt.site.diffHint')}</p>
    </div>
  )
}

// ---------- 考核 ----------

function ExamPanel() {
  const { t } = useTranslation()
  const { loading, data, reload } = useLoader(() => ptApi.exams())
  const [form, setForm] = useState({ site: '', name: '', deadline: '', minRatio: '', minUploadGb: '', minSeedingSizeGb: '' })
  const [busy, setBusy] = useState(false)

  const submit = async () => {
    if (!form.site.trim()) return
    const values = [form.minRatio, form.minUploadGb, form.minSeedingSizeGb].map(optionalNumber)
    if (values.some((n) => n !== undefined && (!Number.isFinite(n) || n < 0))) {
      toast.error(t('pt.site.examNonNegative'))
      return
    }
    setBusy(true)
    try {
      const body: PTExam = {
        site: form.site.trim(),
        name: form.name || form.site.trim(),
        deadline: form.deadline ? Math.floor(new Date(form.deadline).getTime() / 1000) : undefined,
        minRatio: form.minRatio ? Number(form.minRatio) : undefined,
        minUploadGb: form.minUploadGb ? Number(form.minUploadGb) : undefined,
        minSeedingSizeGb: form.minSeedingSizeGb ? Number(form.minSeedingSizeGb) : undefined,
      }
      await ptApi.saveExam(body)
      setForm({ site: '', name: '', deadline: '', minRatio: '', minUploadGb: '', minSeedingSizeGb: '' })
      reload()
    } finally {
      setBusy(false)
    }
  }

  const items: PTExamItem[] = data?.items ?? []
  const alerts = data?.alerts ?? []
  return (
    <div className="glass-subcard rounded-panel p-3">
      <div className="mb-1 text-footnote font-medium">{t('pt.site.exam')}</div>
      <p className="mb-2 text-caption1 text-gray-500 dark:text-gray-400">{t('pt.site.examIntro')}</p>
      {alerts.length > 0 && (
        <div className="mb-2 space-y-1">
          {alerts.map((a, i) => (
            <div
              key={`${a.site}-${a.title}-${i}`}
              className={cn(
                'flex items-start gap-1.5 rounded-md px-2 py-1.5 text-caption2',
                a.level === 'critical'
                  ? 'bg-red-500/10 text-red-700 dark:text-red-300'
                  : 'bg-amber-500/10 text-amber-700 dark:text-amber-300',
              )}
            >
              {a.level === 'critical' ? <ShieldAlert className="mt-0.5 h-3 w-3 shrink-0" /> : <AlertTriangle className="mt-0.5 h-3 w-3 shrink-0" />}
              <div className="min-w-0">
                <span className="font-medium">{a.site} · {a.title}</span>
                <span className="ml-1">{a.detail}</span>
              </div>
            </div>
          ))}
        </div>
      )}
      <div className="mb-2 grid grid-cols-2 gap-1.5 sm:grid-cols-3">
        <Input placeholder={t('pt.site.examSite')} value={form.site} onChange={(e) => setForm({ ...form, site: e.target.value })} className="h-7 text-caption1" />
        <Input placeholder={t('pt.site.examName')} value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} className="h-7 text-caption1" />
        <Input type="date" value={form.deadline} onChange={(e) => setForm({ ...form, deadline: e.target.value })} className="h-7 text-caption1" />
        <Input type="number" min="0" step="0.01" placeholder={t('pt.site.examMinRatio')} value={form.minRatio} onChange={(e) => setForm({ ...form, minRatio: e.target.value })} className="h-7 text-caption1" />
        <Input type="number" min="0" placeholder={t('pt.site.examMinUpload')} value={form.minUploadGb} onChange={(e) => setForm({ ...form, minUploadGb: e.target.value })} className="h-7 text-caption1" />
        <Input type="number" min="0" placeholder={t('pt.site.examMinSeedSize')} value={form.minSeedingSizeGb} onChange={(e) => setForm({ ...form, minSeedingSizeGb: e.target.value })} className="h-7 text-caption1" />
      </div>
      <Button size="sm" className="mb-2 h-7 gap-1 text-caption1" onClick={submit} disabled={busy || !form.site.trim()}>
        <Plus className="h-3 w-3" />
        {t('pt.site.examAdd')}
      </Button>

      {loading ? null : items.length === 0 ? (
        <p className="py-4 text-center text-caption1 text-gray-400 dark:text-gray-500">{t('pt.site.examEmpty')}</p>
      ) : (
        <div className="space-y-1.5">
          {items.map((e) => {
            const p = e.progress
            return (
              <div key={e.site} className="rounded-md px-1.5 py-1 text-caption1 hover:bg-gray-500/5">
                <div className="flex items-center gap-2">
                  <span className="min-w-0 flex-1 truncate font-medium">{e.name || e.site}</span>
                  {p.daysLeft !== 0 && (
                    <span className={cn('shrink-0 tabular-nums', p.daysLeft < 3 && 'text-amber-600 dark:text-amber-300')}>
                      {t('pt.site.examDaysLeft', { days: Math.round(p.daysLeft) })}
                    </span>
                  )}
                  <button
                    type="button"
                    className="shrink-0 text-gray-400 hover:text-red-500"
                    aria-label={t('common.delete')}
                    onClick={async () => {
                      const ok = await confirm({
                        title: t('pt.site.examDelete'),
                        content: t('pt.site.examDeleteConfirm', { site: e.site }),
                        danger: true,
                        okText: t('common.delete'),
                      })
                      if (!ok) return
                      await ptApi.deleteExam(e.site)
                      reload()
                    }}
                  >
                    <Trash2 className="h-3 w-3" />
                  </button>
                </div>
                <div className="mt-0.5 flex flex-wrap gap-x-3 gap-y-0.5 text-caption2">
                  {p.met.length > 0 && (
                    <span style={{ color: 'var(--color-status-seeding)' }}>
                      {t('pt.site.examMet')}：{p.met.join(' / ')}
                    </span>
                  )}
                  {p.missing.length > 0 && (
                    <span className="text-amber-600 dark:text-amber-300">
                      {t('pt.site.examMissing')}：{p.missing.join(' / ')}
                    </span>
                  )}
                </div>
              </div>
            )
          })}
        </div>
      )}
      {/* 「下界」这条口径必须常驻：否则用户会拿本地数字去对站点，然后不信整个面板 */}
      <p className="mt-1.5 flex items-start gap-1 text-caption2 text-gray-400 dark:text-gray-500">
        <AlertTriangle className="mt-0.5 h-3 w-3 shrink-0" />
        {t('pt.site.examLowerBound')}
      </p>
    </div>
  )
}

export function SiteDataTab() {
  const { t } = useTranslation()
  // 数据源同步成功 → 让快照面板重读（两者各有 loader，靠这个计数联动）
  const [syncTick, setSyncTick] = useState(0)
  return (
    <div className="space-y-3">
      <FarmPanel />
      <p className="text-caption1 text-gray-500 dark:text-gray-400">{t('pt.site.intro')}</p>
      {/* 站点对照排在最前：它是「一个站有几个域名」的唯一入口，下面快照与考核的站名
          都按它的归属对账——先让用户把归属理顺，再谈数字 */}
      <SiteRegistryPanel refreshKey={syncTick} />
      <div className="grid gap-3 lg:grid-cols-2">
        <div className="min-w-0 space-y-3">
          <SnapshotPanel refreshKey={syncTick} />
          <SourcePanel onSynced={() => setSyncTick((n) => n + 1)} />
          <SettingsPanel />
        </div>
        <div className="min-w-0">
          <ExamPanel />
        </div>
      </div>
    </div>
  )
}
