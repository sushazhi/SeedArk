import { useEffect, useRef, useState } from 'react'
import { ChevronRight, FolderOpen, Inbox, Search, X } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { serverApi, sessionApi, torrentApi } from '@/api/torrent'
import type { AddTorrentExtra } from '@/api/torrent'
import { usePlatform } from '@/platform'
import { toast } from '@/lib/toast'
import { TagInput } from '@/components/TagInput'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import {
  Sheet,
  SheetContent,
  SheetHeader,
  SheetTitle,
} from '@/components/ui/sheet'
import { Input } from '@/components/ui/input'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { useAppStore } from '@/stores/appStore'
import { useResponsive } from '@/hooks/useResponsive'
import { cn } from '@/lib/utils'
import type { DownloaderCaps, ServerInfo } from '@/types'
import { ClearDirHistory, DIR_HISTORY_KEY } from '@/components/DirHistory'
import { formatBytes } from '@/utils/format'
import { parseTorrentFile } from '@/utils/torrentParser'
import type { ParsedTorrent } from '@/utils/torrentParser'

function loadDirHistory(): string[] {
  try {
    const arr = JSON.parse(localStorage.getItem(DIR_HISTORY_KEY) ?? '[]') as string[]
    return Array.isArray(arr) ? arr.filter(Boolean) : []
  } catch {
    return []
  }
}

// 对话框内统一的字段标签样式
const FIELD_LABEL_CLS = 'text-footnote font-medium text-gray-600 dark:text-gray-300'

// 对话框内统一的开关行：左侧标签、右侧开关，整行可点
function SwitchRow({ label, checked, onCheckedChange, disabled }: {
  label: string
  checked: boolean
  onCheckedChange: (v: boolean) => void
  disabled?: boolean
}) {
  return (
    <label className={`flex items-center justify-between gap-3 py-1.5 ${disabled ? 'cursor-not-allowed opacity-60' : 'cursor-pointer'}`}>
      <span className={FIELD_LABEL_CLS}>{label}</span>
      <Switch checked={checked} onCheckedChange={onCheckedChange} disabled={disabled} aria-label={label} />
    </label>
  )
}

// 添加种子（支持批量：多文件 / 多磁力链接；拖拽内容自动填入）
export function AddTorrent({ open, onClose, initialFiles, initialText, isMobile: isMobileProp }: {
  open: boolean
  onClose: () => void
  initialFiles?: File[]
  initialText?: string
  isMobile?: boolean
}) {
  const { t } = useTranslation()
  const { isMobile: viewportMobile } = useResponsive()
  const isMobile = isMobileProp ?? viewportMobile
  const { can, pickFiles, pickFolder } = usePlatform()
  const session = useAppStore((s) => s.session)
  // 多服务器：可选目标服务器、当前连接索引，以及目标服务器的能力
  const [serverOptions, setServerOptions] = useState<ServerInfo[]>([])
  const [activeServerIdx, setActiveServerIdx] = useState<number | null>(null)
  const [targetServer, setTargetServer] = useState<number | null>(null)
  const [targetCaps, setTargetCaps] = useState<DownloaderCaps | null>(null)
  const dirEditedRef = useRef(false)
  // 仅多台可用服务器时提供目标选择，单台 / .env 直连保持原行为
  const selectedServer = serverOptions.length > 1 && targetServer != null ? targetServer : undefined
  const targetSessionCaps = selectedServer == null || selectedServer === activeServerIdx ? session?.caps : targetCaps ?? undefined
  // 当前下载器是否接受单种带宽优先级（qBittorrent 无此概念，见驱动 Capabilities）
  const canBandwidthPriority = targetSessionCaps?.perTorrentLimits !== false
  // qBittorrent 专属添加选项（对齐 VueTorrent 添加对话框）：能力为 false/未知时一律隐藏，避免切服务器或 TR 下误显示
  const canAddSequential = targetSessionCaps?.addSequential === true
  const canAddFirstLastPiece = targetSessionCaps?.addFirstLastPiece === true
  const canAddSkipHashCheck = targetSessionCaps?.addSkipHashCheck === true
  const canAddContentLayout = targetSessionCaps?.addContentLayout === true
  const canAddSpeedLimit = targetSessionCaps?.addSpeedLimit === true
  const canAddCategory = targetSessionCaps?.addCategory === true
  const canAddRename = targetSessionCaps?.addRename === true
  const canAddAutoTMM = targetSessionCaps?.addAutoTMM === true
  const canAddDownloadPath = targetSessionCaps?.addDownloadPath === true
  const canAddStopCondition = targetSessionCaps?.addStopCondition === true
  const canAddQueueTop = targetSessionCaps?.addQueueTop === true
  const canAddForced = targetSessionCaps?.addForced === true
  const canAddShareLimits = targetSessionCaps?.addShareLimits === true
    // 「添加后立即校验」属于 Transmission；qBittorrent 下改为显示相反语义的「跳过哈希校验」
  const canVerifyAfterAdd = targetSessionCaps?.addVerifyAfterAdd !== false

  const [tab, setTab] = useState<'file' | 'url'>('file')
  const [files, setFiles] = useState<File[]>([])
  // 飞牛环境通过文件选择器选中的 NAS 种子路径
  const [torrentPaths, setTorrentPaths] = useState<string[]>([])
  const [urlText, setUrlText] = useState('')
  const [downloadDir, setDownloadDir] = useState('')
  const [paused, setPaused] = useState(false)
  const [verify, setVerify] = useState(false)
  const [labels, setLabels] = useState<string[]>([])
  const [priority, setPriority] = useState(0)
  // qBittorrent 专属添加选项（TR / 无对应能力时界面隐藏且不下发）
  const [sequential, setSequential] = useState(false)
  const [firstLastPiece, setFirstLastPiece] = useState(false)
  const [skipHashCheck, setSkipHashCheck] = useState(false)
  const [contentLayout, setContentLayout] = useState<'default' | 'original' | 'subfolder' | 'noSubfolder'>('default')
  const [downloadLimit, setDownloadLimit] = useState('')
  const [uploadLimit, setUploadLimit] = useState('')
  const [category, setCategory] = useState('')
  const [renameTorrent, setRenameTorrent] = useState('')
  const [autoTMM, setAutoTMM] = useState(false)
  const [downloadPath, setDownloadPath] = useState('')
  const [stopCondition, setStopCondition] = useState<'default' | 'none' | 'metadataReceived' | 'filesChecked'>('default')
  const [addToTopOfQueue, setAddToTopOfQueue] = useState(false)
  const [forced, setForced] = useState(false)
  const [ratioLimit, setRatioLimit] = useState('')
  const [seedingTimeLimit, setSeedingTimeLimit] = useState('')
  const [inactiveSeedingTimeLimit, setInactiveSeedingTimeLimit] = useState('')
  // 跳过哈希校验与「添加后立即校验」互斥：开启前者时禁用后者
  const skipHashCheckActive = canAddSkipHashCheck && skipHashCheck
  const [dragging, setDragging] = useState(false)
  const [submitting, setSubmitting] = useState(false)
  const [dirHistory, setDirHistory] = useState<string[]>(loadDirHistory)
  const [parsed, setParsed] = useState<ParsedTorrent[]>([])
  // parsed[i] 对应的原始 File。用对象引用而非下标建立映射：解析是异步的，期间
  // files 可能被增删（例如部分失败后移除），下标会错位甚至越界；File 引用始终可靠
  const [parsedFiles, setParsedFiles] = useState<File[]>([])
  // 每个种子的文件勾选状态（与 parsed 对齐）；搜索词独立于每个种子
  const [selections, setSelections] = useState<boolean[][]>([])
  const [searches, setSearches] = useState<string[]>([])
  // 每个种子的文件清单是否展开（与 parsed 对齐）。默认折叠：种子动辄上千个文件，
  // 选中就把整份清单铺开会把下载目录、标签等选项挤到弹窗外
  const [expanded, setExpanded] = useState<boolean[]>([])
  const fileInputRef = useRef<HTMLInputElement>(null)

  const reset = () => {
    setFiles([])
    setTorrentPaths([])
    setUrlText('')
    setDownloadDir('')
    setPaused(false)
    setVerify(false)
    setLabels([])
    setPriority(0)
    setSequential(false)
    setFirstLastPiece(false)
    setSkipHashCheck(false)
    setContentLayout('default')
    setDownloadLimit('')
    setUploadLimit('')
    setCategory('')
    setRenameTorrent('')
    setAutoTMM(false)
    setDownloadPath('')
    setStopCondition('default')
    setAddToTopOfQueue(false)
    setForced(false)
    setRatioLimit('')
    setSeedingTimeLimit('')
    setInactiveSeedingTimeLimit('')
    setParsed([])
    setParsedFiles([])
    setSelections([])
    setSearches([])
    setExpanded([])
    setTab('file')
    setTargetServer(null)
    setTargetCaps(null)
    dirEditedRef.current = false
  }

  // 打开时消费拖拽初始内容，并自动填充默认下载目录
  useEffect(() => {
    if (!open) return
    if (initialFiles?.length) {
      setFiles((prev) => [...prev, ...initialFiles])
      setTab('file')
    }
    if (initialText) {
      setUrlText((prev) => (prev ? prev + '\n' : '') + initialText)
      setTab('url')
    }
    setDownloadDir((cur) => cur || session?.downloadDir || dirHistory[0] || '')
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, initialFiles, initialText, session?.downloadDir])

  // 打开时读取服务器列表：2 台及以上可用服务器才显示「添加到服务器」选择
  useEffect(() => {
    if (!open) return
    let cancelled = false
    serverApi.list().then((d) => {
      if (cancelled) return
      const eligible = (d.servers ?? [])
        .map((s, i) => ({ ...s, index: s.index ?? i }))
        .filter((s) => s.enabled && s.url.trim() !== '')
      setServerOptions(eligible)
      const active = eligible.find((s) => s.index === d.activeServer)?.index ?? eligible[0]?.index ?? null
      setActiveServerIdx(active)
      setTargetServer((prev) => (prev != null && eligible.some((s) => s.index === prev) ? prev : active))
    }).catch(() => {
      if (!cancelled) {
        setServerOptions([])
        setActiveServerIdx(null)
        setTargetServer(null)
      }
    })
    return () => { cancelled = true }
  }, [open])

  // 切换目标服务器时读取它自己的会话：默认下载目录与能力（如 qB 不支持带宽优先级）
  // 都按目标服务器来，避免把活动连接的路径与选项套用到另一台
  useEffect(() => {
    if (!open) return
    if (selectedServer == null || selectedServer === activeServerIdx) {
      setTargetCaps(null)
      if (!dirEditedRef.current) setDownloadDir(session?.downloadDir || dirHistory[0] || '')
      return
    }
    let cancelled = false
    setTargetCaps(null)
    // 目标服务器的默认目录回来前先清空，避免误用上一台的路径
    if (!dirEditedRef.current) setDownloadDir('')
    sessionApi.getAt(selectedServer).then((res) => {
      if (cancelled) return
      setTargetCaps(res.session?.caps ?? null)
      if (!dirEditedRef.current) setDownloadDir(res.session?.downloadDir || dirHistory[0] || '')
    }).catch(() => {})
    return () => { cancelled = true }
    // 只在打开或切换目标服务器时同步默认目录，避免其它会话刷新冲掉用户输入
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, selectedServer, activeServerIdx])

  // 解析选中的 .torrent 文件（预览文件名/大小/文件数/Tracker）
  useEffect(() => {
    let active = true
    if (files.length === 0) {
      setParsed([])
      setParsedFiles([])
      return () => {
        active = false
      }
    }
    const load = async () => {
      const results: ParsedTorrent[] = []
      const sources: File[] = []
      for (let i = 0; i < files.length; i++) {
        try {
          const f = files[i]
          const buf = new Uint8Array(await f.arrayBuffer())
          const p = parseTorrentFile(buf)
          if (p) {
            results.push(p)
            sources.push(f)
          }
        } catch {
          // 非 torrent 文件忽略（提交时仍会上传一次，由后端给出明确报错）
        }
      }
      // 文件选择可能在解析期间变化；旧批次不能覆盖新批次的预览和勾选映射。
      if (active) {
        setParsed(results)
        setParsedFiles(sources)
      }
    }
    void load()
    return () => {
      active = false
    }
  }, [files])

  // 解析结果变化时重置勾选状态为全选（默认下载全部文件），文件清单回到折叠态
  useEffect(() => {
    setSelections(parsed.map((p) => p.files.map(() => true)))
    setSearches(parsed.map(() => ''))
    setExpanded(parsed.map(() => false))
  }, [parsed])

  // 切换单个文件勾选
  const toggleFile = (pi: number, fi: number, v: boolean) => {
    setSelections((prev) => {
      const next = prev.map((row) => [...row])
      if (!next[pi]) next[pi] = []
      next[pi][fi] = v
      return next
    })
  }

  // 展开 / 收起某个种子的文件清单
  const toggleExpanded = (pi: number) => {
    setExpanded((prev) => {
      const next = [...prev]
      next[pi] = !next[pi]
      return next
    })
  }

  // 全选 / 反选
  const toggleAll = (pi: number) => {
    setSelections((prev) => {
      const next = prev.map((row) => [...row])
      const all = (next[pi] ?? []).every(Boolean)
      next[pi] = (parsed[pi]?.files ?? []).map(() => !all)
      return next
    })
  }

  // 保存目录历史（去重，最多 10 条）
  const rememberDir = (dir: string) => {
    if (!dir) return
    const next = [dir, ...dirHistory.filter((x) => x !== dir)].slice(0, 10)
    setDirHistory(next)
    localStorage.setItem(DIR_HISTORY_KEY, JSON.stringify(next))
  }

  // 手动上传：本地文件选择 / 拖拽
  const handlePickFiles = () => {
    fileInputRef.current?.click()
  }

  // 从宿主选择种子：宿主文件选择器（返回宿主路径，后端按白名单读取 .torrent 添加）
  const handlePickFromHost = async () => {
    if (!can('fs.pickFiles')) return
    const picked = await pickFiles()
    if (picked?.length) {
      setTorrentPaths((prev) => [...prev, ...picked])
    }
  }

  const submit = async () => {
    const urls = urlText
      .split('\n')
      .map((x) => x.trim())
      .filter(Boolean)
    if (tab === 'file' && files.length === 0 && torrentPaths.length === 0) {
      toast.warning(t('addTorrent.dropHint'))
      return
    }
    if (tab === 'url' && urls.length === 0) {
      toast.warning(t('addTorrent.urlPlaceholder'))
      return
    }
    setSubmitting(true)
    let ok = 0
    let fail = 0
    // 首个失败原因：批量接口返回的失败明细较多，只在汇总提示里带一条
    let firstError = ''
    // 仅按当前目标下载器的能力组装专属选项：切到 Transmission 等不支持的目标时不下发
    const extra: AddTorrentExtra = {}
    if (canAddSequential && sequential) extra.sequential = true
    if (canAddFirstLastPiece && firstLastPiece) extra.firstLastPiece = true
    if (canAddSkipHashCheck && skipHashCheck) extra.skipHashCheck = true
    if (canAddContentLayout && contentLayout !== 'default') extra.contentLayout = contentLayout
    if (canAddCategory && category.trim()) extra.category = category.trim()
    if (canAddRename && renameTorrent.trim()) extra.rename = renameTorrent.trim()
    if (canAddAutoTMM && autoTMM) extra.autoTMM = true
    if (canAddDownloadPath && !autoTMM && downloadPath.trim()) extra.downloadPath = downloadPath.trim()
    if (canAddStopCondition && stopCondition !== 'default') extra.stopCondition = stopCondition
    if (canAddQueueTop && addToTopOfQueue) extra.addToTopOfQueue = true
    if (canAddForced && forced) extra.forced = true
    if (canAddSpeedLimit) {
      const dl = Math.floor(Number(downloadLimit))
      const ul = Math.floor(Number(uploadLimit))
      if (downloadLimit.trim() && Number.isFinite(dl) && dl > 0) extra.downloadLimit = dl
      if (uploadLimit.trim() && Number.isFinite(ul) && ul > 0) extra.uploadLimit = ul
    }
    if (canAddShareLimits) {
      const ratio = Number(ratioLimit)
      const seeding = Math.floor(Number(seedingTimeLimit))
      const inactive = Math.floor(Number(inactiveSeedingTimeLimit))
      if (ratioLimit.trim() && Number.isFinite(ratio)) extra.ratioLimit = ratio
      if (seedingTimeLimit.trim() && Number.isFinite(seeding)) extra.seedingTimeLimit = seeding
      if (inactiveSeedingTimeLimit.trim() && Number.isFinite(inactive)) extra.inactiveSeedingTimeLimit = inactive
    }
    // 仅 TR 显示「添加后立即校验」；QB 下该选项被跳过哈希校验取代，不下发
    const effectiveVerify = canVerifyAfterAdd && !skipHashCheckActive ? verify : false
    try {
      if (tab === 'file') {
        // 勾选状态按 parsed 组织，提交前按 File 引用映射回实际要上传的文件
        const selByFile = new Map<File, boolean[]>()
        parsed.forEach((_, pi) => {
          const f = parsedFiles[pi]
          if (f) selByFile.set(f, selections[pi] ?? [])
        })
        const results: boolean[] = new Array(files.length).fill(false)
        for (let i = 0; i < files.length; i++) {
          try {
            const sel = selByFile.get(files[i]) ?? []
            const wanted: number[] = []
            const unwanted: number[] = []
            sel.forEach((v, idx) => (v ? wanted : unwanted).push(idx))
            const allSelected = sel.length > 0 && wanted.length === sel.length
            await torrentApi.addFile(
              files[i], downloadDir || undefined, paused, labels, priority, effectiveVerify,
              allSelected ? undefined : wanted,
              allSelected ? undefined : unwanted,
              selectedServer,
              extra,
            )
            results[i] = true
            ok++
          } catch {
            fail++
          }
        }
        if (fail > 0) setFiles((prev) => prev.filter((_, i) => !results[i]))
        // NAS 路径种子（飞牛文件选择器选中）：后端直接读取路径文件添加。
        // 已成功的从列表中移除，避免用户重试时把同一路径再加一遍
        const failedPaths: string[] = []
        for (const p of torrentPaths) {
          try {
            await torrentApi.addByPath(p, downloadDir || undefined, paused, labels, priority, effectiveVerify, selectedServer, extra)
            ok++
          } catch {
            fail++
            failedPaths.push(p)
          }
        }
        if (failedPaths.length !== torrentPaths.length) setTorrentPaths(failedPaths)
      } else if (urls.length > 1) {
        // 批量接口逐条尝试并返回失败明细，一次调用即可拿到成败结果。
        // 不要在此失败后逐条重试：后端可能已成功添加了前几条，重试会插入重复种子
        const res = await torrentApi.addUrls(urls, downloadDir || undefined, paused, labels, priority, effectiveVerify, selectedServer, extra)
        ok += (res?.ids?.length ?? 0) + (res?.pending ?? 0)
        fail += res?.failed?.length ?? 0
        firstError = res.failed?.[0]?.error ?? ''
        if (res.failed?.length) {
          // 输入框只保留失败的链接，用户修正后重试不会重复添加已成功的
          const failedSet = new Set(res.failed.map((f) => f.url))
          setUrlText(urls.filter((u) => failedSet.has(u)).join('\n'))
        }
      } else {
        for (const u of urls) {
          try {
            await torrentApi.addUrl(u, downloadDir || undefined, paused, labels, priority, effectiveVerify, selectedServer, extra)
            ok++
          } catch (e) {
            fail++
            if (!firstError) {
              const err = e as { response?: { data?: { message?: string } }; message?: string }
              firstError = err?.response?.data?.message || err?.message || ''
            }
          }
        }
      }
      if (fail === 0) {
        toast.success(`${t('addTorrent.added')} × ${ok}`)
        rememberDir(downloadDir)
        reset()
        onClose()
      } else {
        toast.warning(`${t('addTorrent.added')} ${ok}，${t('common.failed')} ${fail}${firstError ? `（${firstError}）` : ''}`)
      }
    } finally {
      setSubmitting(false)
    }
  }

  const urlCount = urlText.split('\n').filter((x) => x.trim()).length

  const header = isMobile ? (
    <SheetHeader className="shrink-0 px-4 pt-0 pb-2 pr-12 text-left">
      <SheetTitle className="pr-8">{t('addTorrent.title')}</SheetTitle>
    </SheetHeader>
  ) : (
    <DialogHeader className="shrink-0">
      <DialogTitle>{t('addTorrent.title')}</DialogTitle>
    </DialogHeader>
  )

  // 表单字段与状态共用一份：滚动区 flex-1 min-h-0 内部滚动（radix 滚动锁只放行弹窗内滚动）
  const formBody = (
    <div className={cn(
      'min-h-0 flex-1 space-y-4 overflow-y-auto overscroll-contain',
      isMobile ? 'px-4 py-1' : '-mr-1 pr-1',
    )}>
          {serverOptions.length > 1 && targetServer != null && (
            <div className="space-y-1.5">
              <span className={FIELD_LABEL_CLS}>{t('addTorrent.targetServer')}</span>
              <Select
                value={String(targetServer)}
                onValueChange={(v) => {
                  // 用户主动换服务器：允许重新套用新服务器的默认目录
                  dirEditedRef.current = false
                  setTargetServer(Number(v))
                }}
              >
                <SelectTrigger className="h-9 w-full text-body">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent className="glass-panel-solid">
                  {serverOptions.map((s) => (
                    <SelectItem key={s.index} value={String(s.index ?? 0)}>
                      {`${s.name || `${t('session.multiServer.server')} ${(s.index ?? 0) + 1}`}${s.index === activeServerIdx ? ` · ${t('session.targetCurrent')}` : ''}`}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          )}
          <Tabs value={tab} onValueChange={(k) => setTab(k as 'file' | 'url')}>
            <TabsList className="grid grid-cols-2 w-full">
              <TabsTrigger value="file">{t('addTorrent.fileTab')} ({files.length})</TabsTrigger>
              <TabsTrigger value="url">{t('addTorrent.urlTab')} ({urlCount})</TabsTrigger>
            </TabsList>
          </Tabs>

          {tab === 'file' ? (
            <>
              <input
                ref={fileInputRef}
                type="file"
                accept=".torrent"
                multiple
                className="hidden"
                onChange={(e) => {
                  const fs = Array.from(e.target.files ?? [])
                  setFiles((prev) => [...prev, ...fs])
                }}
              />
              <div
                role="button"
                tabIndex={0}
                aria-label={t('addTorrent.dropHint')}
                className={`border-2 border-dashed rounded-xl p-8 text-center cursor-pointer transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring ${
                  dragging ? 'border-primary bg-primary/5' : 'border-gray-300 dark:border-gray-600 hover:border-primary/60'
                }`}
                onClick={handlePickFiles}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' || e.key === ' ') {
                    e.preventDefault()
                    handlePickFiles()
                  }
                }}
                onDragOver={(e) => {
                  e.preventDefault()
                  setDragging(true)
                }}
                onDragLeave={() => setDragging(false)}
                onDrop={(e) => {
                  e.preventDefault()
                  setDragging(false)
                  const fs = Array.from(e.dataTransfer.files ?? [])
                  if (fs.length) setFiles((prev) => [...prev, ...fs])
                }}
              >
                <Inbox className="w-8 h-8 text-gray-400 mx-auto" />
                <p className="mt-2 text-body text-gray-500">{t('addTorrent.dropHint')}</p>
              </div>
              {can('fs.pickFiles') && (
                <Button variant="outline" className="w-full" onClick={handlePickFromHost}>
                  <FolderOpen className="w-4 h-4 mr-2" />
                  {t('addTorrent.pickFromNas')}
                </Button>
              )}
              {files.length > 0 && (
                <div className="space-y-1 max-h-40 overflow-y-auto">
                  {files.map((f, i) => (
                    <div key={`${f.name}-${i}`} className="flex items-center gap-2 text-body">
                      <Badge className="bg-blue-100 text-blue-700 dark:bg-blue-900/40 dark:text-blue-300 truncate flex-1 max-w-60">{f.name}</Badge>
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        className="h-6 w-6 text-gray-400 hover:text-red-500 shrink-0"
                        aria-label={`${t('common.remove')} ${f.name}`}
                        onClick={() => setFiles((prev) => prev.filter((_, idx) => idx !== i))}
                      >
                        <X className="w-3.5 h-3.5" />
                      </Button>
                    </div>
                  ))}
                </div>
              )}
              {torrentPaths.length > 0 && (
                <div className="space-y-1 max-h-40 overflow-y-auto">
                  {torrentPaths.map((p, i) => (
                    <div key={p} className="flex items-center gap-2 text-body">
                      <Badge className="bg-emerald-100 text-emerald-700 dark:bg-emerald-900/40 dark:text-emerald-300 truncate flex-1 max-w-60">
                        {p.split('/').pop() || p}
                      </Badge>
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        className="h-6 w-6 text-gray-400 hover:text-red-500 shrink-0"
                        aria-label={`${t('common.remove')} ${p.split('/').pop() || p}`}
                        onClick={() => setTorrentPaths((prev) => prev.filter((_, idx) => idx !== i))}
                      >
                        <X className="w-3.5 h-3.5" />
                      </Button>
                    </div>
                  ))}
                </div>
              )}
              {/* 种子内容：文件列表 + 勾选下载 + 搜索（qB 风格）；清单默认折叠，按需展开 */}
              {parsed.length > 0 && (
                <div className="space-y-2 max-h-[32dvh] overflow-y-auto pr-1">
                  {parsed.map((p, pi) => {
                    const sel = selections[pi] ?? []
                    const q = (searches[pi] ?? '').trim().toLowerCase()
                    const shown = p.files
                      .map((f, fi) => ({ f, fi }))
                      .filter(({ f }) => !q || f.name.toLowerCase().includes(q))
                    const wantedCount = sel.filter(Boolean).length
                    const wantedSize = p.files.reduce((s, f, fi) => s + (sel[fi] ? f.length : 0), 0)
                    const allSelected = wantedCount === p.files.length
                    const isOpen = expanded[pi] ?? false
                    return (
                      <div key={pi} className="glass-section rounded-tile p-2.5 space-y-2">
                        <div className="flex items-center gap-2 min-w-0">
                          <button
                            type="button"
                            onClick={() => toggleExpanded(pi)}
                            aria-expanded={isOpen}
                            className="flex items-center gap-1.5 flex-1 min-w-0 text-left"
                          >
                            <ChevronRight className={`w-3.5 h-3.5 shrink-0 text-gray-400 transition-transform ${isOpen ? 'rotate-90' : ''}`} />
                            <span className="min-w-0 truncate text-footnote font-medium" title={p.name}>{p.name}</span>
                            {p.private && (
                              <span className="text-caption2 text-primary shrink-0">{t('addTorrent.private')}</span>
                            )}
                          </button>
                          {/* 文件清单默认折叠，展开入口放在标题行右侧 */}
                          <button
                            type="button"
                            onClick={() => toggleExpanded(pi)}
                            aria-expanded={isOpen}
                            aria-label={`${isOpen ? t('addTorrent.collapseFiles') : t('addTorrent.expandFiles')} ${p.name}`}
                            className="text-caption1 text-primary hover:underline shrink-0"
                          >
                            {isOpen ? t('addTorrent.collapseFiles') : t('addTorrent.expandFiles')}
                          </button>
                        </div>
                        {isOpen && (
                          <>
                            <div className="flex items-center gap-2">
                              <div className="relative flex-1 min-w-0">
                                <Search className="absolute left-2 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-gray-400" />
                                <Input
                                  value={searches[pi] ?? ''}
                                  onChange={(e) => setSearches((prev) => {
                                    const next = [...prev]
                                    next[pi] = e.target.value
                                    return next
                                  })}
                                  placeholder={t('addTorrent.searchFiles')}
                                  aria-label={t('addTorrent.searchFiles')}
                                  className="h-8 pl-8 text-footnote bg-white/50 dark:bg-white/5 border-white/60 dark:border-white/10 rounded-lg"
                                />
                              </div>
                              <button
                                type="button"
                                onClick={() => toggleAll(pi)}
                                className="text-caption1 text-primary hover:underline shrink-0"
                              >
                                {allSelected ? t('addTorrent.deselectAll') : t('addTorrent.selectAll')}
                              </button>
                            </div>
                            <div className="max-h-44 overflow-y-auto space-y-0.5 pr-1">
                              {shown.length === 0 && (
                                <div className="text-footnote text-gray-400 text-center py-3">{t('addTorrent.noFiles')}</div>
                              )}
                              {shown.map(({ f, fi }) => (
                                <label
                                  key={fi}
                                  className="flex items-center gap-2 min-w-0 text-footnote cursor-pointer rounded-md px-1 py-1 hover:bg-white/60 dark:hover:bg-white/8"
                                >
                                  <Checkbox
                                    checked={sel[fi] ?? false}
                                    onCheckedChange={(v) => toggleFile(pi, fi, v === true)}
                                  />
                                  <span className="flex-1 min-w-0 truncate" title={f.name}>{f.name}</span>
                                  <span className="text-gray-400 tm-mono text-caption2 shrink-0">{formatBytes(f.length)}</span>
                                </label>
                              ))}
                            </div>
                          </>
                        )}
                        <div className="flex items-center justify-between text-caption1 text-gray-400">
                          <span>{t('addTorrent.selectedFiles', { n: wantedCount, total: p.files.length })}</span>
                          <span className="tm-mono">{formatBytes(wantedSize)} / {formatBytes(p.totalSize)}</span>
                        </div>
                      </div>
                    )
                  })}
                </div>
              )}
            </>
          ) : (
            <textarea
              rows={4}
              autoCapitalize="off"
              autoCorrect="off"
              spellCheck={false}
              placeholder={t('addTorrent.urlPlaceholder') + '（' + t('common.eachLineOne') + '）'}
              value={urlText}
              onChange={(e) => setUrlText(e.target.value)}
              className="w-full rounded-md border border-input bg-transparent px-3 py-2 text-body shadow-sm focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
            />
          )}

          {/* 选项按 VueTorrent 的组织顺序分为四组：保存位置 → 属性 → 布局/条件 → 开关与限制 */}
          <div className="glass-section space-y-3 rounded-tile p-3">
            {/* 1. 保存位置 */}
            <div className="space-y-1.5">
              <span className={FIELD_LABEL_CLS}>{t('addTorrent.downloadDirLabel')}</span>
              <div className="flex gap-2">
                <Input
                  placeholder={t('addTorrent.downloadDir')}
                  aria-label={t('addTorrent.downloadDirLabel')}
                  value={downloadDir}
                  disabled={canAddAutoTMM && autoTMM}
                  onChange={(e) => {
                    dirEditedRef.current = true
                    setDownloadDir(e.target.value)
                  }}
                  list="tm-dir-history"
                  className="flex-1 min-w-0 disabled:opacity-50"
                />
                {/* 宿主目录选择器：仅飞牛环境显示，浏览器 / 演示环境自动隐藏，仍可手输 */}
                {can('fs.pickFolder') && (
                  <Button
                    type="button"
                    variant="outline"
                    className="shrink-0"
                    disabled={canAddAutoTMM && autoTMM}
                    onClick={async () => {
                      const p = await pickFolder()
                      if (p) {
                        dirEditedRef.current = true
                        setDownloadDir(p)
                      }
                    }}
                  >
                    <FolderOpen className="w-4 h-4 mr-1.5" />
                    {t('action.selectDir')}
                  </Button>
                )}
              </div>
              <datalist id="tm-dir-history">
                {dirHistory.map((d) => <option key={d} value={d} />)}
              </datalist>
              <ClearDirHistory count={dirHistory.length} onClear={() => setDirHistory([])} />
            </div>

            {/* 自动种子管理会影响保存路径，紧跟在目录之后 */}
            {canAddAutoTMM && (
              <div className="-my-1.5">
                <SwitchRow label={t('addTorrent.autoTMM')} checked={autoTMM} onCheckedChange={setAutoTMM} />
              </div>
            )}
            {canAddDownloadPath && (
              <div className="space-y-1.5">
                <span className={FIELD_LABEL_CLS}>{t('addTorrent.downloadPath')}</span>
                <Input
                  aria-label={t('addTorrent.downloadPath')}
                  value={downloadPath}
                  disabled={autoTMM}
                  onChange={(e) => setDownloadPath(e.target.value)}
                  className="w-full disabled:opacity-50"
                />
              </div>
            )}

            {/* 2. 标签 / 分类 / 重命名 */}
            <div className="space-y-3 border-t border-gray-100 dark:border-gray-700 pt-3">
              <div className={`grid gap-3 ${canBandwidthPriority ? 'grid-cols-2' : 'grid-cols-1'}`}>
                <div className="space-y-1.5 min-w-0">
                  <span className={FIELD_LABEL_CLS}>{t('addTorrent.labels')}</span>
                  <TagInput
                    value={labels}
                    onChange={setLabels}
                    placeholder={t('addTorrent.labelsPlaceholder')}
                    className="min-h-9 py-0.5 [&_input]:h-7"
                  />
                </div>
                {/* 带宽优先级是 Transmission 的单种属性（能力自述里归在 perTorrentLimits）：
                    qBittorrent 没有该概念，传过去会被驱动静默丢弃，界面上就别给这个入口 */}
                {canBandwidthPriority && (
                  <div className="space-y-1.5 min-w-0">
                    <span className={FIELD_LABEL_CLS}>{t('action.priority')}</span>
                    <Select value={String(priority)} onValueChange={(v) => setPriority(Number(v))}>
                      <SelectTrigger className="h-9 w-full text-body" aria-label={t('action.priority')}>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent className="glass-panel-solid">
                        <SelectItem value="1">{t('action.priorityHigh')}</SelectItem>
                        <SelectItem value="0">{t('action.priorityNormal')}</SelectItem>
                        <SelectItem value="-1">{t('action.priorityLow')}</SelectItem>
                      </SelectContent>
                    </Select>
                  </div>
                )}
              </div>
              {(canAddCategory || canAddRename) && (
                <div className={`grid gap-3 ${canAddCategory && canAddRename ? 'grid-cols-2' : 'grid-cols-1'}`}>
                  {canAddCategory && (
                    <div className="space-y-1.5 min-w-0">
                      <span className={FIELD_LABEL_CLS}>{t('addTorrent.category')}</span>
                      <Input
                        aria-label={t('addTorrent.category')}
                        value={category}
                        onChange={(e) => setCategory(e.target.value)}
                        className="w-full"
                      />
                    </div>
                  )}
                  {canAddRename && (
                    <div className="space-y-1.5 min-w-0">
                      <span className={FIELD_LABEL_CLS}>{t('addTorrent.rename')}</span>
                      <Input
                        aria-label={t('addTorrent.rename')}
                        value={renameTorrent}
                        onChange={(e) => setRenameTorrent(e.target.value)}
                        className="w-full"
                      />
                    </div>
                  )}
                </div>
              )}
            </div>

            {/* 3. 内容布局 / 停止条件（QB） */}
            {(canAddContentLayout || canAddStopCondition) && (
              <div className={`grid gap-3 border-t border-gray-100 dark:border-gray-700 pt-3 ${canAddContentLayout && canAddStopCondition ? 'grid-cols-2' : 'grid-cols-1'}`}>
                {canAddContentLayout && (
                  <div className="space-y-1.5 min-w-0">
                    <span className={FIELD_LABEL_CLS}>{t('addTorrent.contentLayout')}</span>
                    <Select
                      value={contentLayout}
                      onValueChange={(v) => setContentLayout(v as 'default' | 'original' | 'subfolder' | 'noSubfolder')}
                    >
                      <SelectTrigger className="h-9 w-full text-body" aria-label={t('addTorrent.contentLayout')}>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent className="glass-panel-solid">
                        <SelectItem value="default">{t('addTorrent.contentLayoutDefault')}</SelectItem>
                        <SelectItem value="original">{t('addTorrent.contentLayoutOriginal')}</SelectItem>
                        <SelectItem value="subfolder">{t('addTorrent.contentLayoutSubfolder')}</SelectItem>
                        <SelectItem value="noSubfolder">{t('addTorrent.contentLayoutNoSubfolder')}</SelectItem>
                      </SelectContent>
                    </Select>
                  </div>
                )}
                {canAddStopCondition && (
                  <div className="space-y-1.5 min-w-0">
                    <span className={FIELD_LABEL_CLS}>{t('addTorrent.stopCondition')}</span>
                    <Select
                      value={stopCondition}
                      onValueChange={(v) => setStopCondition(v as 'default' | 'none' | 'metadataReceived' | 'filesChecked')}
                    >
                      <SelectTrigger className="h-9 w-full text-body" aria-label={t('addTorrent.stopCondition')}>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent className="glass-panel-solid">
                        <SelectItem value="default">{t('addTorrent.stopConditionDefault')}</SelectItem>
                        <SelectItem value="none">{t('addTorrent.stopConditionNone')}</SelectItem>
                        <SelectItem value="metadataReceived">{t('addTorrent.stopConditionMetadata')}</SelectItem>
                        <SelectItem value="filesChecked">{t('addTorrent.stopConditionFilesChecked')}</SelectItem>
                      </SelectContent>
                    </Select>
                  </div>
                )}
              </div>
            )}

            {/* 4. 开关组：通用开关在前，QB 专属开关在后 */}
            <div className="border-t border-gray-100 dark:border-gray-700 pt-1.5">
              <SwitchRow label={t('addTorrent.paused')} checked={paused} onCheckedChange={setPaused} />
              {/* 「添加后立即校验」只给 Transmission：qBittorrent 下相反语义是跳过哈希校验 */}
              {canVerifyAfterAdd && (
                <SwitchRow
                  label={t('addTorrent.verify')}
                  checked={verify && !skipHashCheckActive}
                  onCheckedChange={setVerify}
                  disabled={skipHashCheckActive}
                />
              )}
              {canAddSequential && (
                <SwitchRow label={t('addTorrent.sequential')} checked={sequential} onCheckedChange={setSequential} />
              )}
              {canAddFirstLastPiece && (
                <SwitchRow label={t('addTorrent.firstLastPiece')} checked={firstLastPiece} onCheckedChange={setFirstLastPiece} />
              )}
              {canAddSkipHashCheck && (
                <SwitchRow
                  label={t('addTorrent.skipHashCheck')}
                  checked={skipHashCheck}
                  onCheckedChange={(v) => {
                    setSkipHashCheck(v)
                    if (v) setVerify(false)
                  }}
                />
              )}
              {canAddQueueTop && (
                <SwitchRow label={t('addTorrent.addToTopOfQueue')} checked={addToTopOfQueue} onCheckedChange={setAddToTopOfQueue} />
              )}
              {canAddForced && (
                <SwitchRow label={t('addTorrent.forced')} checked={forced} onCheckedChange={setForced} />
              )}
            </div>

            {/* 5. 限速与分享限制：默认折叠，避免不常用输入项拉长弹窗 */}
            {(canAddSpeedLimit || canAddShareLimits) && (
              <details className="group border-t border-gray-100 dark:border-gray-700 pt-1.5">
                <summary className="flex cursor-pointer list-none items-center justify-between gap-3 py-1.5 text-footnote font-medium text-gray-600 dark:text-gray-300 [&::-webkit-details-marker]:hidden">
                  <span>{t('addTorrent.limitsSection')}</span>
                  <ChevronRight className="h-4 w-4 shrink-0 text-gray-400 transition-transform group-open:rotate-90" />
                </summary>
                <div className="space-y-3 pt-2">
                  {canAddSpeedLimit && (
                    <div className="grid grid-cols-2 gap-3">
                      <div className="space-y-1.5 min-w-0">
                        <span className={FIELD_LABEL_CLS}>{t('addTorrent.downloadLimit')}</span>
                        <Input
                          type="number"
                          min={0}
                          inputMode="numeric"
                          placeholder={t('addTorrent.speedLimitPlaceholder')}
                          aria-label={t('addTorrent.downloadLimit')}
                          value={downloadLimit}
                          onChange={(e) => setDownloadLimit(e.target.value)}
                          className="w-full"
                        />
                      </div>
                      <div className="space-y-1.5 min-w-0">
                        <span className={FIELD_LABEL_CLS}>{t('addTorrent.uploadLimit')}</span>
                        <Input
                          type="number"
                          min={0}
                          inputMode="numeric"
                          placeholder={t('addTorrent.speedLimitPlaceholder')}
                          aria-label={t('addTorrent.uploadLimit')}
                          value={uploadLimit}
                          onChange={(e) => setUploadLimit(e.target.value)}
                          className="w-full"
                        />
                      </div>
                    </div>
                  )}
                  {canAddShareLimits && (
                    <div className="space-y-1.5">
                      <div className="grid grid-cols-3 gap-3">
                        <div className="space-y-1.5 min-w-0">
                          <span className={FIELD_LABEL_CLS}>{t('addTorrent.ratioLimit')}</span>
                          <Input
                            type="number"
                            step="0.1"
                            placeholder={t('addTorrent.shareLimitPlaceholder')}
                            aria-label={t('addTorrent.ratioLimit')}
                            value={ratioLimit}
                            onChange={(e) => setRatioLimit(e.target.value)}
                            className="w-full"
                          />
                        </div>
                        <div className="space-y-1.5 min-w-0">
                          <span className={FIELD_LABEL_CLS}>{t('addTorrent.seedingTimeLimit')}</span>
                          <Input
                            type="number"
                            inputMode="numeric"
                            placeholder={t('addTorrent.shareLimitPlaceholder')}
                            aria-label={t('addTorrent.seedingTimeLimit')}
                            value={seedingTimeLimit}
                            onChange={(e) => setSeedingTimeLimit(e.target.value)}
                            className="w-full"
                          />
                        </div>
                        <div className="space-y-1.5 min-w-0">
                          <span className={FIELD_LABEL_CLS}>{t('addTorrent.inactiveSeedingTimeLimit')}</span>
                          <Input
                            type="number"
                            inputMode="numeric"
                            placeholder={t('addTorrent.shareLimitPlaceholder')}
                            aria-label={t('addTorrent.inactiveSeedingTimeLimit')}
                            value={inactiveSeedingTimeLimit}
                            onChange={(e) => setInactiveSeedingTimeLimit(e.target.value)}
                            className="w-full"
                          />
                        </div>
                      </div>
                      <p className="text-caption1 text-gray-400">{t('addTorrent.shareLimitHint')}</p>
                    </div>
                  )}
                </div>
              </details>
            )}
          </div>
        </div>

  )

  // 提交按钮常驻弹窗底部：种子里的文件清单再长也挤不掉它
  const footer = (
    <div className={cn('shrink-0', isMobile && 'border-t border-gray-200/40 px-4 pt-2.5 dark:border-gray-700/30')}>
      <Button className="w-full" disabled={submitting} onClick={submit}>
        {submitting ? t('addTorrent.submitting') : t('common.add')}
      </Button>
    </div>
  )

  if (isMobile) {
    // SheetContent 自带把手、右上角关闭按钮与底部安全区 padding（pb 不被覆盖，故只清 px/pt）
    return (
      <Sheet open={open} onOpenChange={(o) => { if (!o) onClose() }}>
        <SheetContent
          onDismiss={onClose}
          className="flex h-[92dvh] max-w-none flex-col gap-0 overflow-hidden px-0 pt-0"
        >
          {header}
          {formBody}
          {footer}
        </SheetContent>
      </Sheet>
    )
  }

  return (
    <Dialog open={open} onOpenChange={(o) => { if (!o) onClose() }}>
      {/* 高度封顶 + 内部滚动：radix 的滚动锁（RemoveScroll）只放行弹窗内容 shard
          内部的滚动，DialogContent 外层那个 overflow-y-auto 容器收不到滚轮/触摸手势 */}
      <DialogContent className="flex max-h-[calc(100dvh-3rem)] flex-col gap-4 sm:max-w-[480px]">
        {header}
        {formBody}
        {footer}
      </DialogContent>
    </Dialog>
  )
}
