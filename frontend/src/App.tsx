import { lazy, Suspense, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { Plus } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { torrentApi, sessionApi, settingsApi } from '@/api/torrent'
import { AddTorrent } from '@/components/AddTorrent'
import { AuthTokenDialog } from '@/components/AuthTokenDialog'
import { LocalDownloaderPrompt } from '@/components/LocalDownloaderPrompt'
import { DesktopSidebar, MobileDrawer, STATUS_ITEMS } from '@/components/Sidebar'
import { PwaUpdatePrompt } from '@/components/PwaUpdatePrompt'
import { StatusBar } from '@/components/StatusBar'
import { TorrentDetail } from '@/components/TorrentDetail'
import { TorrentList } from '@/components/TorrentList'
import { DisconnectedList } from '@/components/TorrentList/EmptyList'
import { useFilter } from '@/hooks/useFilter'
import { useGlassChrome } from '@/hooks/useGlassChrome'
import { useKeyboardShortcuts } from '@/hooks/useKeyboardShortcuts'
import { useLayoutRegion } from '@/hooks/useLayoutRegion'
import { useNotificationWatcher } from '@/hooks/useNotificationWatcher'
import { useResponsive } from '@/hooks/useResponsive'
import { useEnsureSemanticPaths } from '@/hooks/useSemanticPath'
import { useSafeAreaGuard } from '@/hooks/useSafeAreaGuard'
import { useSwipeGesture } from '@/hooks/useSwipeGesture'
import { useWebSocket } from '@/hooks/useWebSocket'
import { usePlatform } from '@/platform'
import { useAppStore } from '@/stores/appStore'
import type { AppState } from '@/stores/appStore'
import type { Torrent } from '@/types'
import { TopBar } from '@/components/TopBar'
import { ListHeader } from '@/components/ListHeader'
import { FloatingBar } from '@/components/FloatingBar'
import { Button } from '@/components/ui/button'
import { DeferredDialog, LazyBatchCleanDialog } from '@/components/lazyDialogs'
import { useEverOpened } from '@/hooks/useEverOpened'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { ConfirmHost } from '@/lib/confirm'
import { ThemeColors } from '@/lib/theme'
import { cn, cssVars } from '@/lib/utils'
import { ToastArea } from '@/components/ToastArea'
import { toast } from '@/lib/toast'
import { changeLanguage } from '@/i18n'

// 低频重型弹窗按需加载：不进首屏主包，首次打开立即拉取，空闲时再预取
const loadSettingsModal = () => import('@/components/SettingsModal')
const loadPTDialog = () => import('@/components/PT/PTDialog')
const loadSpeedPolicy = () => import('@/components/SpeedPolicyManager')
const loadAutoMove = () => import('@/components/AutoMoveManager')
const loadSeedPolicy = () => import('@/components/SeedPolicyManager')
const loadMcp = () => import('@/components/McpManager')
const loadToolsDialogs = () => import('@/components/ToolsDialogs')
const loadCreateTorrent = () => import('@/components/CreateTorrentDialog')
const loadNotifyDialog = () => import('@/components/Notify/NotifyDialog')
const LazySettingsModal = lazy(() => loadSettingsModal().then((m) => ({ default: m.SettingsModal })))
const LazyPTDialog = lazy(() => loadPTDialog().then((m) => ({ default: m.PTDialog })))
const LazySpeedPolicyManager = lazy(() => loadSpeedPolicy().then((m) => ({ default: m.SpeedPolicyManager })))
const LazyAutoMoveManager = lazy(() => loadAutoMove().then((m) => ({ default: m.AutoMoveManager })))
const LazySeedPolicyManager = lazy(() => loadSeedPolicy().then((m) => ({ default: m.SeedPolicyManager })))
const LazyMcpManager = lazy(() => loadMcp().then((m) => ({ default: m.McpManager })))
const LazyCreateTorrentDialog = lazy(() => loadCreateTorrent().then((m) => ({ default: m.CreateTorrentDialog })))
const LazyNotifyDialog = lazy(() => loadNotifyDialog().then((m) => ({ default: m.NotifyDialog })))

// 弹窗打开过一次后保持挂载，关闭时仍能播放退出动画

// 玻璃折射强度由 CSS 消费（--glass-blur-*），系统值作为两个开关的初始状态
const SYS_TRANSPARENCY = '(prefers-reduced-transparency: reduce)'
const SYS_MOTION = '(prefers-reduced-motion: reduce)'
const SYS_CONTRAST = '(prefers-contrast: more)'

// 滑动切分类只属于列表区：顶栏搜索框里横向选字、抽屉里的下滑都不该被当成切分类
const SWIPE_CHROME = '.tm-dock-top, .tm-dock-bottom, [role="dialog"], [role="menu"], .tm-ctx'

export default function App() {
  const { t, i18n } = useTranslation()
  const { isCoarse } = useResponsive()
  const { env } = usePlatform()
  useWebSocket()
  useNotificationWatcher()

  // 点击系统通知时由 Service Worker 转发消息，直接打开通知中心
  useEffect(() => {
    if (!('serviceWorker' in navigator)) return
    const onServiceWorkerMessage = (event: MessageEvent) => {
      if (event.data && event.data.type === 'open-notifications') setNotifyOpen(true)
    }
    navigator.serviceWorker.addEventListener('message', onServiceWorkerMessage)
    return () => navigator.serviceWorker.removeEventListener('message', onServiceWorkerMessage)
  }, [])

  const torrents = useAppStore((s) => s.torrents)
  const session = useAppStore((s) => s.session)
  const filters = useAppStore((s) => s.filters)
  const theme = useAppStore((s) => s.theme)
  const themePreset = useAppStore((s) => s.themePreset)
  const language = useAppStore((s) => s.language)
  const selectedIds = useAppStore((s) => s.selectedIds)
  const torrentSites = useAppStore((s) => s.torrentSites)
  const setTorrentSites = useAppStore((s) => s.setTorrentSites)
  const wsStatus = useAppStore((s) => s.wsStatus)
  const setTheme = useAppStore((s) => s.setTheme)
  const setLanguage = useAppStore((s) => s.setLanguage)
  const setSession = useAppStore((s) => s.setSession)
  const fontSize = useAppStore((s) => s.fontSize)
  const sortField = useAppStore((s) => s.sortField)
  const sortOrder = useAppStore((s) => s.sortOrder)

  const statusFilterVisible = useAppStore((s) => s.statusFilterVisible)
  const reduceGlass = useAppStore((s) => s.reduceGlass)
  const reduceMotion = useAppStore((s) => s.reduceMotion)
  const moreContrast = useAppStore((s) => s.moreContrast)
  const glassOpacity = useAppStore((s) => s.glassOpacity)
  const wallpaper = useAppStore((s) => s.wallpaper)
  const a11yTouched = useAppStore((s) => s.a11yTouched)
  const speedOpen = useAppStore((s) => s.speedOpen)
  const speedPreset = useAppStore((s) => s.speedPreset)
  const closeSpeedPolicy = useAppStore((s) => s.closeSpeedPolicy)

  const [drawerOpen, setDrawerOpen] = useState(false)
  const [settingsOpen, setSettingsOpen] = useState(false)
  // 打开设置时可指定落到哪一节（如自动探测添加服务器后跳到多服务器管理）；普通打开为 undefined
  const [settingsPane, setSettingsPane] = useState<string | undefined>(undefined)
  const openSettings = (pane?: string) => {
    setSettingsPane(pane)
    setSettingsOpen(true)
  }
  const closeSettings = () => {
    setSettingsOpen(false)
    setSettingsPane(undefined)
  }
  const [createOpen, setCreateOpen] = useState(false)
  // 统计并进保种台后只剩一个入口：一颗弹窗、一个 open 状态
  const [ptOpen, setPtOpen] = useState(false)
  const [notifyOpen, setNotifyOpen] = useState(false)
  const [cleanOpen, setCleanOpen] = useState(false)
  // 顶栏「自动化」菜单直开的三个管理器（与设置 → 自动化里的入口等价）
  const [autoMoveOpen, setAutoMoveOpen] = useState(false)
  const [seedPolicyOpen, setSeedPolicyOpen] = useState(false)
  const [mcpOpen, setMcpOpen] = useState(false)
  const [addOpen, setAddOpen] = useState(false)
  // 首次会话读取是否已有结果：避免已配置部署在首屏请求返回前误闪「未连接」空态
  const [sessionChecked, setSessionChecked] = useState(false)
  const settingsMounted = useEverOpened(settingsOpen)
  const createMounted = useEverOpened(createOpen)
  const ptMounted = useEverOpened(ptOpen)
  const notifyMounted = useEverOpened(notifyOpen)
  const speedMounted = useEverOpened(speedOpen)
  const [detailTorrent, setDetailTorrent] = useState<Torrent | null>(null)
  const [labelModalOpen, setLabelModalOpen] = useState(false)
  const [batchLabels, setBatchLabels] = useState<string[]>([])
  const [labelMode, setLabelMode] = useState<'set' | 'add' | 'remove'>('set')
  // 拖拽添加到对话框的初始内容
  const [addInitial, setAddInitial] = useState<{ files: File[]; text: string } | null>(null)
  // 供快捷键回调读取最新过滤结果（避免 hooks 顺序依赖）
  const filteredRef = useRef<Torrent[]>([])

  // 停靠玻璃的几何/材质联动：顶栏与底栏实测位置决定滚动层避让与渐隐
  const shellRef = useRef<HTMLDivElement>(null)
  const topDockRef = useRef<HTMLDivElement>(null)
  const statusDockRef = useRef<HTMLDivElement>(null)
  // 边界只留给状态栏。居中悬浮胶囊不占边界：它只有 56px 宽，但任何预留净空
  // 都是按整条列表的宽度算的，等于为一颗圆钮让出一条全宽空带。
  // 它不遮挡列表靠的是自身"滑动即隐藏"（见 useHideOnScroll），不是靠让位。
  const dropRef = useRef<HTMLDivElement>(null)
  useGlassChrome({
    shell: shellRef,
    top: topDockRef,
    bottoms: [statusDockRef],
  })

  // 五档布局决策唯一来源：按壳体宽度与输入能力推导抽屉/窄轨/完整侧栏、表格档位与详情形态。
  const layout = useLayoutRegion({
    shell: shellRef,
    content: dropRef,
    detailOpen: detailTorrent !== null,
    allowPane: true,
  })
  const isCompactLayout = layout.sidebarForm === 'drawer'

  // 只在 full 侧栏档强制收起抽屉：rail 与 drawer 之间切换保留用户的抽屉开关意图，但不会泄漏到 full 再弹回。
  useEffect(() => {
    if (layout.sidebarForm === 'full') setDrawerOpen(false)
  }, [layout.sidebarForm])

  // 窄轨放不下表格（allowTable=false）时列表强制为卡片，交互也应按窄触屏卡（点按开详情、菜单/勾选常显）。
  const cardOnlyLayout = isCompactLayout || !layout.allowTable

  // data-touch-ui 表达触屏交互增强；data-mobile 只表达抽屉档移动布局。
  useLayoutEffect(() => {
    document.documentElement.dataset.touchUi = cardOnlyLayout || isCoarse ? 'true' : 'false'
    document.documentElement.dataset.mobile = isCompactLayout ? 'true' : 'false'
  }, [cardOnlyLayout, isCoarse, isCompactLayout])

  // fnOS App 等内嵌 WebView 虚报 inset-top 时归零，顶栏不被推离屏幕顶
  useSafeAreaGuard()

  useKeyboardShortcuts({
    onAdd: () => setAddOpen(true),
    onSelectAll: () => {
      useAppStore.getState().setSelection(filteredRef.current.map((x) => x.id))
    },
  })

  // 移动端左右滑动切换分类：顺序与显隐都复用侧栏列表，滑得到的分类必然点得到
  const statusOrder = useMemo(
    () =>
      STATUS_ITEMS.filter((item) => item.key === 'all' || statusFilterVisible[item.key] !== false).map(
        (item) => item.key,
      ),
    [statusFilterVisible],
  )
  const swipeRef = useRef(filters.status[0] || 'all')
  useEffect(() => {
    swipeRef.current = filters.status[0] || 'all'
  }, [filters.status])

  const stepStatus = (delta: number) => {
    const at = statusOrder.indexOf(swipeRef.current)
    // 当前分类已不在列表中（如刚被隐藏的分组）时从左端重新起步
    const next = statusOrder[(at < 0 ? 0 : at) + delta]
    if (!next) return
    // 先同步游标：连续快速横滑时不必等 React 重渲染，也不会被上一次网络请求拖住
    swipeRef.current = next
    useAppStore.getState().setFilters({ status: [next] })
  }

  useSwipeGesture({
    threshold: 80,
    ignoreSelector: SWIPE_CHROME,
    onSwipeLeft: () => stepStatus(1),
    onSwipeRight: () => stepStatus(-1),
  })

  const filtered = useFilter(torrents, filters, torrentSites, sortField, sortOrder)
  useEffect(() => {
    filteredRef.current = filtered
  }, [filtered])
  const filteredIds = useMemo(() => filtered.map((x) => x.id), [filtered])
  const allLabels = useMemo(
    () => Array.from(new Set(torrents.flatMap((x) => x.labels ?? []))).sort((a, b) => a.localeCompare(b, 'zh')),
    [torrents],
  )

  useEffect(() => {
    document.documentElement.classList.toggle('dark', theme === 'dark')
    document.documentElement.dataset.theme = themePreset
  }, [theme, themePreset])

  useEffect(() => {
    const root = document.documentElement
    root.style.removeProperty('font-size')
    root.style.setProperty('--font-scale', String(fontSize / 14))
  }, [fontSize])

  // 未手动干预前跟随系统偏好；用户在「界面设置」里拨过任一开关后即由用户接管
  useEffect(() => {
    if (a11yTouched) return
    const queries = [
      { mql: window.matchMedia(SYS_TRANSPARENCY), key: 'reduceGlass' },
      { mql: window.matchMedia(SYS_MOTION), key: 'reduceMotion' },
      { mql: window.matchMedia(SYS_CONTRAST), key: 'moreContrast' },
    ] as const
    const sync = () => {
      const next = Object.fromEntries(queries.map(({ mql, key }) => [key, mql.matches]))
      const cur = useAppStore.getState()
      if (next.reduceGlass !== cur.reduceGlass || next.reduceMotion !== cur.reduceMotion || next.moreContrast !== cur.moreContrast) {
        useAppStore.setState(next as Pick<AppState, 'reduceGlass' | 'reduceMotion' | 'moreContrast'>)
      }
    }
    sync()
    queries.forEach(({ mql }) => mql.addEventListener('change', sync))
    return () => queries.forEach(({ mql }) => mql.removeEventListener('change', sync))
  }, [a11yTouched])

  useEffect(() => {
    const root = document.documentElement
    root.dataset.a11yGlass = reduceGlass ? 'reduce' : 'full'
    root.dataset.a11yMotion = reduceMotion ? 'reduce' : 'full'
    root.dataset.a11yContrast = moreContrast ? 'more' : 'normal'
    root.style.setProperty('--glass-user-opacity', String(glassOpacity / 100))
    // 浓度滑杆反向驱动折射增强：低填充必须配高模糊/饱和，玻璃才"有东西可透"
    root.style.setProperty('--glass-boost', String(1 - glassOpacity / 100))
  }, [reduceGlass, reduceMotion, moreContrast, glassOpacity])

  // 壁纸：data-wallpaper 开关控制 CSS 侧洗罩层，--shell-wallpaper 提供 url()
  useEffect(() => {
    const root = document.documentElement
    if (wallpaper) {
      root.dataset.wallpaper = 'on'
      root.style.setProperty('--shell-wallpaper', `url("${wallpaper}")`)
    } else {
      delete root.dataset.wallpaper
      root.style.removeProperty('--shell-wallpaper')
    }
  }, [wallpaper])

  // 跟随宿主环境（如 fnOS 的系统主题/语言）；通用平台拿不到 env，保持用户自设
  useEffect(() => {
    if (env.theme) {
      setTheme(env.theme === 'dark' ? 'dark' : 'light')
    }
  }, [env.theme, setTheme])

  useEffect(() => {
    if (env.language) {
      const lang = String(env.language)
      setLanguage(lang.startsWith('zh') ? 'zh' : 'en')
    }
  }, [env.language, setLanguage])

  useEffect(() => {
    torrentApi.sites().then(setTorrentSites).catch(() => {})
  }, [setTorrentSites])

  useEffect(() => {
    if (wsStatus === 'connected') {
      torrentApi.sites().then(setTorrentSites).catch(() => {})
    }
  }, [wsStatus, setTorrentSites])

  // 语义路径（仅 fnOS）：把下载器报上的 /vol1/... 目录转成宿主展示名。
  // 拉取与退避逻辑见 useEnsureSemanticPaths；设置面板里的路径字段同样复用该 hook。
  const torrentDirs = useMemo(
    () => Array.from(new Set(torrents.map((x) => x.downloadDir).filter(Boolean))),
    [torrents],
  )
  useEnsureSemanticPaths(torrentDirs)

  useEffect(() => {
    let cancelled = false
    void changeLanguage(language).catch(() => {
      if (cancelled) return
      const fallback = i18n.language.startsWith('zh') ? 'zh' : 'en'
      setLanguage(fallback)
      toast.error(i18n.t('common.loadFailed'))
    })
    return () => { cancelled = true }
  }, [language, i18n, setLanguage])

  useEffect(() => {
    document.documentElement.lang = language === 'zh' ? 'zh-CN' : 'en'
  }, [language])

  useEffect(() => {
    let cancelled = false
    sessionApi
      .get()
      .then((s) => { if (!cancelled) setSession(s) })
      .catch(() => { if (!cancelled) setSession(null) })
      .finally(() => { if (!cancelled) setSessionChecked(true) })
    return () => { cancelled = true }
  }, [setSession])

  // WebSocket 连上后若会话仍为空（首屏会话请求偶发失败），补读一次：
  // 避免已配置且暂时没有种子的部署一直停在「未连接下载器」空态。
  // 未配置时接口仍返回 null，不改变状态也不会形成循环。
  useEffect(() => {
    if (wsStatus !== 'connected' || !sessionChecked || session) return
    let cancelled = false
    sessionApi
      .get()
      .then((s) => { if (!cancelled && s) setSession(s) })
      .catch(() => {})
    return () => { cancelled = true }
  }, [wsStatus, sessionChecked, session, setSession])

  // 轮询间隔：后端 WS 推流节奏与前端 REST 兜底轮询共用，启动时读一次并同步到 store
  useEffect(() => {
    settingsApi
      .get()
      .then((s) => useAppStore.getState().setPollInterval(s.pollInterval ?? ''))
      .catch(() => {})
  }, [])

  // 首屏交互稳定后再预取低频弹窗代码；打开时会话卡顿更小，也不与首屏资源抢带宽
  useEffect(() => {
    const id = window.setTimeout(() => {
      void Promise.all([
        loadSettingsModal(),
        loadPTDialog(),
        loadSpeedPolicy(),
        loadAutoMove(),
        loadSeedPolicy(),
        loadMcp(),
        loadToolsDialogs(),
        loadCreateTorrent(),
        loadNotifyDialog(),
      ]).catch(() => {})
    }, 2000)
    return () => window.clearTimeout(id)
  }, [])

  const saveBatchLabels = async () => {
    try {
      if (labelMode === 'set') {
        await torrentApi.updateMany(selectedIds, { labels: batchLabels })
      } else {
        const selected = torrents.filter((t) => selectedIds.includes(t.id))
        if (labelMode === 'add') {
          await Promise.all(selected.map((t) =>
            torrentApi.update(t.id, { labels: [...new Set([...(t.labels ?? []), ...batchLabels])] }),
          ))
        } else {
          const removeSet = new Set(batchLabels)
          const byId = new Map(selected.map((t) => [t.id, t]))
          for (const id of selectedIds) {
            const item = byId.get(id)
            await torrentApi.update(id, { labels: (item?.labels ?? []).filter((l) => !removeSet.has(l)) })
          }
        }
      }
      setLabelModalOpen(false)
      setBatchLabels([])
      useAppStore.getState().clearSelection()
      toast.success(t('toast.updated'))
    } catch {
      // handled by interceptor
    }
  }

  // 拖拽添加种子文件/磁力链接
  const [dragOver, setDragOver] = useState(false)
  const [, forceUpdate] = useState(0)
  const dragFiles = useRef<string[]>([])
  const dragText = useRef<string>('')

  useEffect(() => {
    const el = dropRef.current
    if (!el) return
    const prevent = (e: DragEvent) => { e.preventDefault(); e.stopPropagation() }
    const onDragOver = (e: DragEvent) => {
      prevent(e)
      setDragOver(true)
      dragFiles.current = Array.from(e.dataTransfer?.files || []).map(f => f.name)
      const text = e.dataTransfer?.getData('text/plain')
      if (text?.trim()) dragText.current = text.trim()
      forceUpdate(n => n + 1)
    }
    const onDragLeave = (e: DragEvent) => { if (!el.contains(e.relatedTarget as Node)) setDragOver(false) }
    const onDrop = (e: DragEvent) => {
      prevent(e)
      setDragOver(false)
      const files = Array.from(e.dataTransfer?.files || [])
      const text = e.dataTransfer?.getData('text/plain')?.trim() ?? ''
      if (files.length > 0) {
        setAddInitial({ files, text })
        setAddOpen(true)
        return
      }
      if (text) {
        setAddInitial({ files: [], text })
        setAddOpen(true)
      }
    }
    el.addEventListener('dragover', onDragOver)
    el.addEventListener('dragleave', onDragLeave)
    el.addEventListener('drop', onDrop)
    return () => {
      el.removeEventListener('dragover', onDragOver)
      el.removeEventListener('dragleave', onDragLeave)
      el.removeEventListener('drop', onDrop)
    }
  }, [])

  // 主内容列在侧栏右侧全出血铺开；移动端铺满整宽
  // 侧栏宽度要让位给表格：829px 半屏窗口下固定 300px 只剩约 500px 内容区，
  // 列被压成窄条、右侧列被视口裁掉。这里按视口收窄“显示宽”，
  // 不改写用户保存的偏好值（回到宽屏自动恢复）
  // 内容层贴侧栏右沿起步，列表自身的 12px 内边距负责 gutter，避免双重内缩造成左右不对称。
  const contentLeft = isCompactLayout
    ? '0px'
    : `calc(var(--shell-gap) + var(--safe-left) + ${layout.sidebarSlot}px)`
  const paneOpen = layout.paneSlot > 0 && detailTorrent !== null
  const contentRight = paneOpen
    ? `calc(var(--shell-gap) + var(--safe-right) + ${layout.paneSlot}px)`
    : '0px'
  const detailVariant = paneOpen ? 'pane' : layout.detailVariant === 'sheet' ? 'sheet' : 'dialog'

  // 已打开的常驻右栏因窗口缩小失去挂载条件时直接收起，而不是原地变成模态 Dialog/Sheet 突然盖住列表。
  const prevDetailVariantRef = useRef(detailVariant)
  useLayoutEffect(() => {
    if (prevDetailVariantRef.current === 'pane' && detailVariant !== 'pane' && detailTorrent !== null) {
      setDetailTorrent(null)
    }
    prevDetailVariantRef.current = detailVariant
  }, [detailVariant, detailTorrent])

  return (
    <>
      <div ref={shellRef} className="tm-shell h-full w-full text-gray-800 dark:text-gray-100" style={{ height: '100dvh' }}>
      {/* 内容层：全出血，列表从屏幕顶端开始滚动，才会真正穿过停靠玻璃 */}
      <div className="tm-content" style={{ left: contentLeft, right: contentRight }} ref={dropRef}>
        {dragOver && (
          // 拖拽落点提示：此前是整屏 bg-primary/20 + 16px 图标 + 20px 标题，
          // 深色主题下大块品牌蓝非常刺眼，也与玻璃材质克制的观感冲突。
          // 改为「轻着色 + 一枚玻璃卡片」：底色降到 /8，提示内容收进 glass-panel-strong
          <div className="absolute inset-0 z-50 flex items-center justify-center bg-primary/[0.07] border-2 border-dashed border-primary/50 rounded-panel pointer-events-none">
            <div className="glass-panel-strong rounded-panel px-6 py-5 text-center max-w-md">
              <span className="mx-auto mb-3 flex h-11 w-11 items-center justify-center rounded-full bg-primary/12">
                <Plus className="w-6 h-6 text-primary" strokeWidth={2.2} />
              </span>
              <p className="text-subhead font-semibold text-gray-800 dark:text-gray-100">{t('common.dragToAdd')}</p>
              {dragFiles.current.length > 0 && (
                <p className="text-footnote mt-1.5 text-gray-500 dark:text-subtle break-all">{dragFiles.current.join(', ')}</p>
              )}
              {dragText.current && dragText.current.startsWith('magnet:') && (
                <p className="text-footnote mt-1 text-gray-500 dark:text-subtle truncate">{dragText.current}</p>
              )}
            </div>
          </div>
        )}
        {(wsStatus === 'disconnected' || (sessionChecked && !session)) && torrents.length === 0 ? (
          // 断线/尚未配置下载器且库中无数据：列表空态会谎称「还没有添加任何任务」，
          // 这里改说真实状态并给出下一步（全新安装未选择下载器时 session 为空）
          <DisconnectedList onOpenSettings={() => openSettings()} />
        ) : (
          <TorrentList
            torrents={filtered}
            isMobile={cardOnlyLayout}
            allowTable={layout.allowTable}
            rowHeightPx={layout.rowHeight}
            singleClickOpensDetail={layout.canOpenPane}
            onOpenDetail={setDetailTorrent}
            onOpenBatchClean={() => setCleanOpen(true)}
          />
        )}
      </div>

      {/* 侧栏：抽屉档由 MobileDrawer 承担，窄轨与完整侧栏位于顶/底停靠栏之间 */}
      {!isCompactLayout && (
        <DesktopSidebar
          rail={layout.sidebarForm === 'rail'}
          displayWidth={layout.sidebarSlot}
          maxWidth={400}
          onOpenDrawer={() => setDrawerOpen(true)}
          onOpenSettings={() => openSettings()}
        />
      )}

      {/* 顶部停靠栏 */}
      <div
        ref={topDockRef}
        className={isCompactLayout
          ? 'tm-dock-top tm-dock glass-panel rounded-dock overflow-hidden'
          : 'tm-dock-top flex flex-col gap-2 sm:gap-3'}
      >
        <TopBar
          isMobile={isCompactLayout}
          allowTable={layout.allowTable}
          onOpenDrawer={() => setDrawerOpen(true)}
          onOpenSettings={() => openSettings()}
          onOpenAdd={() => setAddOpen(true)}
          onOpenCreate={() => setCreateOpen(true)}
          onOpenPT={() => setPtOpen(true)}
          onOpenNotify={() => setNotifyOpen(true)}
          onOpenClean={() => setCleanOpen(true)}
          onOpenAutoMove={() => setAutoMoveOpen(true)}
          onOpenSeedPolicy={() => setSeedPolicyOpen(true)}
          onOpenMcp={() => setMcpOpen(true)}
          onOpenLabels={() => {
            const first = torrents.find((t) => selectedIds.includes(t.id))
            setLabelMode('set')
            setBatchLabels(first?.labels ?? [])
            setLabelModalOpen(true)
          }}
          filteredIds={filteredIds}
        />
        {isCompactLayout && <ListHeader count={filtered.length} isMobile />}
      </div>

      {/* 底部停靠栏 */}
      {/* 桌面/窄轨档底部状态栏；抽屉档只留右下悬浮胶囊，连接摘要收进顶栏 */}
      <div ref={statusDockRef} className="tm-dock-bottom">
        {!isCompactLayout && <StatusBar isMobile={false} />}
      </div>

      {isCompactLayout && (
        <FloatingBar
          isMobile
          onOpenAdd={() => setAddOpen(true)}
          onOpenCreate={() => setCreateOpen(true)}
          onOpenClean={() => setCleanOpen(true)}
          onOpenPT={() => setPtOpen(true)}
          scrollHost={dropRef}
        />
      )}

      {layout.sidebarForm !== 'full' && (
        <MobileDrawer
          visible={drawerOpen}
          onClose={() => setDrawerOpen(false)}
          onOpenSettings={() => {
            setDrawerOpen(false)
            openSettings()
          }}
        />
      )}

      <AddTorrent
        open={addOpen}
        isMobile={isCompactLayout}
        onClose={() => {
          setAddOpen(false)
          setAddInitial(null)
        }}
        initialFiles={addInitial?.files}
        initialText={addInitial?.text}
      />
      {createMounted && (
        <Suspense fallback={null}>
          <LazyCreateTorrentDialog open={createOpen} onClose={() => setCreateOpen(false)} />
        </Suspense>
      )}
      <DeferredDialog open={cleanOpen}>
        <LazyBatchCleanDialog open={cleanOpen} onClose={() => setCleanOpen(false)} />
      </DeferredDialog>
      <div
        className={paneOpen ? 'absolute z-20 flex flex-col' : 'contents'}
        style={paneOpen ? {
          top: 'var(--pad-top)',
          bottom: 'var(--pad-bottom)',
          right: 'calc(var(--shell-gap) + var(--safe-right))',
          width: layout.paneSlot,
        } : undefined}
      >
        <TorrentDetail
          torrent={detailTorrent}
          onClose={() => setDetailTorrent(null)}
          onOpenChange={(open) => { if (!open) setDetailTorrent(null) }}
          isMobile={detailVariant === 'sheet'}
          variant={detailVariant}
        />
      </div>
      {settingsMounted && (
        <Suspense fallback={null}>
          <LazySettingsModal open={settingsOpen} onClose={closeSettings} isMobile={isCompactLayout} initialPane={settingsPane} />
        </Suspense>
      )}
      {ptMounted && (
        <Suspense fallback={null}>
          <LazyPTDialog open={ptOpen} onClose={() => setPtOpen(false)} />
        </Suspense>
      )}
      {notifyMounted && (
        <Suspense fallback={null}>
          <LazyNotifyDialog open={notifyOpen} onClose={() => setNotifyOpen(false)} />
        </Suspense>
      )}
      {/* 组内总限速：设置页与侧边栏分组右键共用同一实例 */}
      {speedMounted && (
        <Suspense fallback={null}>
          <LazySpeedPolicyManager open={speedOpen} onClose={closeSpeedPolicy} preset={speedPreset} />
        </Suspense>
      )}
      {/* 顶栏「自动化」菜单直开的管理器：首次打开才拉代码 */}
      <DeferredDialog open={autoMoveOpen}>
        <LazyAutoMoveManager open={autoMoveOpen} onClose={() => setAutoMoveOpen(false)} />
      </DeferredDialog>
      <DeferredDialog open={seedPolicyOpen}>
        <LazySeedPolicyManager open={seedPolicyOpen} onClose={() => setSeedPolicyOpen(false)} />
      </DeferredDialog>
      <DeferredDialog open={mcpOpen}>
        <LazyMcpManager open={mcpOpen} onClose={() => setMcpOpen(false)} />
      </DeferredDialog>
      <PwaUpdatePrompt />
      <AuthTokenDialog />
      <LocalDownloaderPrompt onOpenSettings={openSettings} />
      <ConfirmHost />
      {/* 系统 chrome 颜色跟随品牌预设，否则 PWA 下顶栏色带断层会破坏玻璃延伸感 */}
      <ThemeColors />

      {/* 批量打标签（覆盖 / 添加 / 移除 三种模式） */}
      <Dialog open={labelModalOpen} onOpenChange={setLabelModalOpen}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{`${t('action.editLabels')} (${selectedIds.length})`}</DialogTitle>
          </DialogHeader>
          <div className="grid grid-cols-3 gap-1 p-1 rounded-lg bg-gray-100 dark:bg-gray-800/70">
            {([
              ['set', t('labels.modeSet')],
              ['add', t('labels.modeAdd')],
              ['remove', t('labels.modeRemove')],
            ] as const).map(([mode, label]) => (
              <button
                key={mode}
                type="button"
                aria-pressed={labelMode === mode}
                onClick={() => setLabelMode(mode)}
                className={cn(
                  'h-8 rounded-md text-footnote font-medium transition-colors',
                  labelMode === mode
                    ? 'bg-white dark:bg-gray-700 text-primary shadow-sm'
                    : 'text-gray-500 hover:text-gray-700 dark:text-subtle',
                )}
              >
                {label}
              </button>
            ))}
          </div>
          <Select
            value={batchLabels[batchLabels.length - 1]}
            onValueChange={(v) => setBatchLabels((prev) => (prev.includes(v) ? prev : [...prev, v]))}
          >
            <SelectTrigger className="w-full" aria-label={t('action.editLabels')}>
              <SelectValue placeholder={t('action.editLabels')} />
            </SelectTrigger>
            <SelectContent>
              {allLabels.map((l) => (
                <SelectItem key={l} value={l}>{l}</SelectItem>
              ))}
            </SelectContent>
          </Select>
          {batchLabels.length > 0 && (
            <div className="flex flex-wrap gap-1 mt-2">
              {batchLabels.map((label, idx) => (
                <span
                  key={label}
                  className="tm-chip inline-flex items-center gap-1 px-2 py-0.5 rounded-full border text-footnote"
                  style={cssVars({ '--chip': 'var(--hue-purple)' })}
                >
                  {label}
                  <button
                    type="button"
                    onClick={() => setBatchLabels((prev) => prev.filter((_, i) => i !== idx))}
                    aria-label={`${t('common.remove')} ${label}`}
                    className="tm-hug ml-0.5 hover:text-red-500"
                  >
                    ×
                  </button>
                </span>
              ))}
            </div>
          )}
          <div className="flex justify-end gap-2 mt-4">
            <Button variant="outline" onClick={() => setLabelModalOpen(false)}>{t('common.cancel')}</Button>
            <Button onClick={saveBatchLabels}>{t('common.confirm')}</Button>
          </div>
        </DialogContent>
      </Dialog>
      </div>
      <ToastArea />
    </>
  )
}
