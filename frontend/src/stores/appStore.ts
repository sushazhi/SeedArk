import { create } from 'zustand'
import { persist } from 'zustand/middleware'
import type { ColumnConfig, FilterOptions, Session, SidebarCollapsed, SidebarMenuVisible, Torrent } from '@/types'
import { defaultColumns, defaultFilters, inGroup, OLD_DEFAULT_WIDTHS } from './storeDefaults'
export { defaultColumns, defaultFilters, hasFilterConditions } from './storeDefaults'

// 当前可用的主题预设；旧版本持久化过的主题 id 在升级时映射到色系最接近的预设，
// 避免旧值落在一个没有样式定义的 data-theme 上。
const THEME_PRESET_IDS = new Set(['blue', 'teal', 'iris', 'sage', 'terracotta', 'graphite'])
const RETIRED_THEME_PRESETS: Record<string, string> = {
  green: 'teal',
  purple: 'iris',
  indigo: 'iris',
  orange: 'blue',
  pink: 'blue',
}

// 非「状态」分组（目录/标签/站点/错误/下载器）对新用户默认折叠。
// 已持久化的显式偏好原样保留，升级时不强制展开或收起；缺失的键回落到该缺省值。
const DEFAULT_SIDEBAR_COLLAPSED: SidebarCollapsed = { labels: true, dirs: true, sites: true, error: true, servers: true }

// pruneSelection 剔除选区中已不存在的种子 id。
// 无变化时返回原数组，避免无谓的重渲染。
function pruneSelection(selectedIds: number[], torrents: Torrent[]): number[] {
  if (selectedIds.length === 0) return selectedIds
  const ids = new Set(torrents.map((t) => t.id))
  if (selectedIds.every((id) => ids.has(id))) return selectedIds
  return selectedIds.filter((id) => ids.has(id))
}

// 批量删除的进行态。
//
// 为什么要逐条而不是一次批量下发：Transmission 的 torrent-remove 是 session 线程上的
// 同步处理器，它在 unlink 期间不响应任何其它请求，一次批量删除的 200 是「完成信号」
// 而不是「受理 ack」——中间没有任何反馈，用户只能盯着不动的列表猜。
// 所以这里按条下发、自己记进度；failed 跨收尾保留（没删掉的必须留在屏幕上）。
export interface RemoveJob {
  total: number
  done: number
  failed: Array<{ id: number; name: string; error: string }>
  /** 正在删的那颗（null = 间歇中） */
  activeId: number | null
  deleteData: boolean
}

export interface AppState {
  torrents: Torrent[]
  selectedIds: number[]
  // Shift 连选的锚点（最后点击的种子 id，不持久化）
  selectAnchorId: number | null
  // 从分组切回「全部」后待定位的种子（列表视图滚动到其中第一个可见项后清空，不持久化）
  scrollTargetIds: number[]
  filters: FilterOptions
  sortField: string
  sortOrder: 'asc' | 'desc'
  theme: 'light' | 'dark'
  themePreset: string
  language: 'zh' | 'en'
  sidebarWidth: number
  columns: ColumnConfig[]
  session: Session | null
  wsStatus: 'connecting' | 'connected' | 'disconnected'
  // 服务端轮询间隔（如 "2s"）。WS 推流节奏与前端兜底轮询共用该值，
  // 由 /settings 初始化、设置页保存后即时更新；空串表示未知，兜底用默认值
  pollInterval: string
  torrentSites: Record<number, string[]>
  // 语义路径映射（原始路径 → 宿主展示名，仅 fnOS；不持久化，随语言切换重建）
  semanticDirs: Record<string, string>
  fontSize: number
  singleLine: boolean
  // 种子行首的选择框是否显示（关闭后列表更紧凑，仍可用 Ctrl/Shift 点选）
  showCheckboxes: boolean
  // 侧边栏分组显隐（右键菜单控制）
  sidebarMenuVisible: SidebarMenuVisible
  // 状态过滤器子菜单：状态项是否在侧边栏显示（缺省视为显示）
  statusFilterVisible: Record<string, boolean>
  // 双击侧边栏分组项 → 全选该分组种子
  enableDoubleClickSelect: boolean
  groupShowSize: boolean
  showStats: boolean
  // 列表视图模式（表格/网格）
  viewMode: 'table' | 'grid'
  // 侧边栏折叠状态
  sidebarCollapsed: SidebarCollapsed

  // 液态玻璃无障碍降级：默认镜像系统 prefers-*，a11yTouched 后由用户接管
  reduceGlass: boolean
  reduceMotion: boolean
  moreContrast: boolean
  a11yTouched: boolean
  // 玻璃浓度百分比（20–100），驱动 --glass-user-opacity 填充乘数与 --glass-boost 折射联动
  glassOpacity: number
  // 背景壁纸（data URL，空串 = 关闭）。玻璃折射的主要色源
  wallpaper: string

  // 组内总限速管理弹窗（跨组件打开：侧边栏分组右键 → 预填站点/标签）
  speedOpen: boolean
  speedPreset: { sites: string[]; labels: string[] } | null
  // 批量删除进度（不持久化；null = 没有正在/刚结束的批量删除）
  removeJob: RemoveJob | null
  setRemoveJob: (job: RemoveJob | null) => void
  // 未读通知数（顶栏角标；不持久化，由通知监听 hook 轮询更新）
  notifyUnread: number
  setNotifyUnread: (n: number) => void

  openSpeedPolicy: (preset?: { sites?: string[]; labels?: string[] }) => void
  closeSpeedPolicy: () => void
  setSortField: (field: string) => void
  setSortOrder: (order: 'asc' | 'desc') => void
  setFontSize: (n: number) => void
  setGroupShowSize: (v: boolean) => void
  setShowStats: (v: boolean) => void
  setViewMode: (m: 'table' | 'grid') => void
  setSingleLine: (v: boolean) => void
  setShowCheckboxes: (v: boolean) => void
  setTorrentSites: (s: Record<number, string[]>) => void
  setSemanticDirs: (patch: Record<string, string>) => void
  resetSemantic: () => void
  setWsStatus: (s: AppState['wsStatus']) => void
  setPollInterval: (v: string) => void
  setTorrents: (list: Torrent[]) => void
  applyTorrentDiff: (d: { added: Torrent[]; updated: Torrent[]; removed: number[] }) => void
  toggleSelect: (id: number) => void
  setSelection: (ids: number[]) => void
  setSelectAnchor: (id: number | null) => void
  selectAll: () => void
  clearSelection: () => void
  setFilters: (patch: Partial<FilterOptions>) => void
  clearAllFilters: () => void
  consumeScrollTarget: () => void
  toggleTheme: () => void
  setTheme: (t: 'light' | 'dark') => void
  setThemePreset: (p: string) => void
  setLanguage: (lang: 'zh' | 'en') => void
  setSidebarWidth: (w: number) => void
  toggleColumn: (key: string) => void
  setColumnWidth: (key: string, width: number) => void
  setColumns: (cols: ColumnConfig[]) => void
  resetColumns: () => void
  // 聚合视图首次出现时自动打开「归属服务器」列（每个会话只做一次）
  ensureServerColumn: () => void
  setSession: (s: Session | null) => void
  setSidebarCollapsed: (patch: Partial<AppState['sidebarCollapsed']>) => void
  setSidebarMenuVisible: (patch: Partial<AppState['sidebarMenuVisible']>) => void
  setStatusFilterVisible: (key: string, v: boolean) => void
  setEnableDoubleClickSelect: (v: boolean) => void
  setReduceGlass: (v: boolean) => void
  setReduceMotion: (v: boolean) => void
  setMoreContrast: (v: boolean) => void
  setGlassOpacity: (n: number) => void
  setWallpaper: (v: string) => void
}

// 聚合视图首次出现时是否已自动开启「归属服务器」列（仅本会话，不持久化）。
// 只自动开一次：用户之后手动关掉它，不能被下一次轮询再顶回来。
let serverColumnAutoOpened = false

export const useAppStore = create<AppState>()(
  persist(
    (set, get) => ({
      torrents: [],
      selectedIds: [],
      selectAnchorId: null,
      scrollTargetIds: [],
      filters: defaultFilters,
      sortField: 'name',
      sortOrder: 'asc',
      theme: 'light',
      themePreset: 'blue',
      language: 'zh',
      sidebarWidth: 300,
      columns: defaultColumns,
      session: null,
      wsStatus: 'connecting',
      pollInterval: '',
      torrentSites: {},
      semanticDirs: {},
      fontSize: 16,
      singleLine: true,
      showCheckboxes: true,
      sidebarMenuVisible: { status: true, labels: true, dirs: true, sites: true, error: true, servers: true },
      statusFilterVisible: {},
      enableDoubleClickSelect: false,
      groupShowSize: true,
      showStats: true,
      viewMode: 'grid',
      sidebarCollapsed: { ...DEFAULT_SIDEBAR_COLLAPSED },
      reduceGlass: false,
      reduceMotion: false,
      moreContrast: false,
      a11yTouched: false,
      glassOpacity: 100,
      wallpaper: '',
      speedOpen: false,
      speedPreset: null,
      removeJob: null,
      notifyUnread: 0,

      setRemoveJob: (job) => set({ removeJob: job }),
      setNotifyUnread: (n) => set({ notifyUnread: Math.max(0, n) }),
      openSpeedPolicy: (preset) => set({ speedOpen: true, speedPreset: preset ? { sites: preset.sites ?? [], labels: preset.labels ?? [] } : null }),
      closeSpeedPolicy: () => set({ speedOpen: false, speedPreset: null }),
      setFontSize: (n) => set({ fontSize: n }),
      setGroupShowSize: (v) => set({ groupShowSize: v }),
      setShowStats: (v) => set({ showStats: v }),
      setViewMode: (m) => set({ viewMode: m }),
      setSingleLine: (v) => set({ singleLine: v }),
      setShowCheckboxes: (v) => set({ showCheckboxes: v }),
      setTorrentSites: (s) => set({ torrentSites: s }),
      setSemanticDirs: (patch) => set((state) => ({ semanticDirs: { ...state.semanticDirs, ...patch } })),
      resetSemantic: () => set({ semanticDirs: {} }),
      setWsStatus: (s) => set({ wsStatus: s }),
      setPollInterval: (v) => set({ pollInterval: v }),
      setTorrents: (list) => {
        set((state) => {
          // 整表替换（切服务器 / REST 兜底 / 断线重连补发）后，选区里已不存在的 id
          // 必须剔除：否则批量操作会把无效 id 发给后端，跨服务器时还会误伤同号种子
          const selectedIds = pruneSelection(state.selectedIds, list)
          return selectedIds === state.selectedIds ? { torrents: list } : { torrents: list, selectedIds }
        })
        // 列表里出现带归属的种子 ⇒ 后端处于聚合视图，把归属列自动打开一次
        if (list.some((t) => t.serverIndex != null)) get().ensureServerColumn()
      },
      // 增量推送合并：仅更新变化的种子，未变化的保持引用不变（利于 memo 跳过重渲染）
      applyTorrentDiff: ({ added, updated, removed }) => {
        if (added.length === 0 && updated.length === 0 && removed.length === 0) return
        set((state) => {
          const map = new Map(state.torrents.map((t) => [t.id, t]))
          for (const id of removed) map.delete(id)
          for (const t of added) map.set(t.id, t)
          for (const t of updated) map.set(t.id, t)
          const torrents = Array.from(map.values())
          // 没有删除项时选区必然仍有效，跳过整表选区清理。
          const selectedIds = removed.length > 0 ? pruneSelection(state.selectedIds, torrents) : state.selectedIds
          return selectedIds === state.selectedIds ? { torrents } : { torrents, selectedIds }
        })
        if (added.some((t) => t.serverIndex != null) || updated.some((t) => t.serverIndex != null)) {
          get().ensureServerColumn()
        }
      },
      toggleSelect: (id) =>
        set((state) => ({
          selectedIds: state.selectedIds.includes(id)
            ? state.selectedIds.filter((x) => x !== id)
            : [...state.selectedIds, id],
        })),
      setSelection: (ids) => set({ selectedIds: ids }),
      setSelectAnchor: (id) => set({ selectAnchorId: id }),
      selectAll: () => set((state) => ({ selectedIds: state.torrents.map((t) => t.id) })),
      clearSelection: () => set({ selectedIds: [] }),
      setSortField: (field) => set({ sortField: field }),
      setSortOrder: (order) => set({ sortOrder: order }),
      setFilters: (patch) =>
        set((state) => {
          const filters = { ...state.filters, ...patch }
          // 从任一分组（状态/标签/站点/目录/错误）切回「全部」时列表会重排，
          // 记下当前选区，让列表视图渲染后滚回之前选中的种子（锚点优先）
          let scrollTargetIds = state.scrollTargetIds
          if (inGroup(state.filters) && !inGroup(filters) && state.selectedIds.length > 0) {
            const anchor = state.selectAnchorId
            scrollTargetIds =
              anchor != null && state.selectedIds.includes(anchor)
                ? [anchor, ...state.selectedIds.filter((id) => id !== anchor)]
                : [...state.selectedIds]
          }
          return { filters, scrollTargetIds }
        }),
      consumeScrollTarget: () => set({ scrollTargetIds: [] }),
      // 一键清掉全部筛选条件（保留排序/列宽等展示偏好）。
      // 筛选条件会被持久化，而「错误分布」这类条件会随种子错误信息变化而失效：
      // 一旦失效，列表会长期空白且没有任何可见的筛选标记，必须留一条明确的出路。
      clearAllFilters: () =>
        set((state) => ({
          filters: { ...state.filters, status: ['all'], labels: [], sites: [], downloadDirs: [], error: [], servers: [], search: '' },
        })),
      toggleTheme: () => set((state) => ({ theme: state.theme === 'light' ? 'dark' : 'light' })),
      setTheme: (t) => set({ theme: t }),
      setThemePreset: (p) => set({ themePreset: p }),
      setLanguage: (lang) => {
        localStorage.setItem('tm-language', lang)
        set({ language: lang })
      },
      setSidebarWidth: (w) => set({ sidebarWidth: Math.min(Math.max(w, 180), 480) }),
      toggleColumn: (key) =>
        set((state) => ({
          columns: state.columns.map((c) => (c.key === key ? { ...c, visible: !c.visible } : c)),
        })),
      setColumnWidth: (key, width) =>
        set((state) => ({
          columns: state.columns.map((c) =>
            // 上限同样要钳住：只 clamp 下限的话，一甩鼠标就能把单列拉出整个视口
            c.key === key ? { ...c, width: Math.min(900, Math.max(60, Math.round(width))) } : c,
          ),
        })),
      setColumns: (cols) => set({ columns: cols }),
      resetColumns: () => set({ columns: defaultColumns }),
      ensureServerColumn: () => {
        if (serverColumnAutoOpened) return
        serverColumnAutoOpened = true
        const cols = get().columns
        const col = cols.find((c) => c.key === 'server')
        // 已经开着（或用户自己删过这一列）就不动，避免把用户的布局改回去
        if (!col || col.visible) return
        set({ columns: cols.map((c) => (c.key === 'server' ? { ...c, visible: true } : c)) })
      },
      setSession: (s) => set({ session: s }),
      setSidebarCollapsed: (patch) =>
        set((state) => ({ sidebarCollapsed: { ...state.sidebarCollapsed, ...patch } })),
      setSidebarMenuVisible: (patch) =>
        set((state) => ({ sidebarMenuVisible: { ...state.sidebarMenuVisible, ...patch } })),
      setStatusFilterVisible: (key, v) =>
        set((state) => ({ statusFilterVisible: { ...state.statusFilterVisible, [key]: v } })),
      setEnableDoubleClickSelect: (v) => set({ enableDoubleClickSelect: v }),
      setReduceGlass: (v) => set({ reduceGlass: v, a11yTouched: true }),
      setReduceMotion: (v) => set({ reduceMotion: v, a11yTouched: true }),
      setMoreContrast: (v) => set({ moreContrast: v, a11yTouched: true }),
      setGlassOpacity: (n) => set({ glassOpacity: Math.min(100, Math.max(20, Math.round(n))) }),
      setWallpaper: (v) => set({ wallpaper: v }),
    }),
    {
      name: 'tm-store',
      partialize: (state) => ({
        theme: state.theme,
        themePreset: state.themePreset,
        language: state.language,
        sidebarWidth: state.sidebarWidth,
        columns: state.columns,
        filters: state.filters,
        sortField: state.sortField,
        sortOrder: state.sortOrder,
        fontSize: state.fontSize,
        singleLine: state.singleLine,
        showCheckboxes: state.showCheckboxes,
        sidebarMenuVisible: state.sidebarMenuVisible,
        statusFilterVisible: state.statusFilterVisible,
        enableDoubleClickSelect: state.enableDoubleClickSelect,
        groupShowSize: state.groupShowSize,
        showStats: state.showStats,
        viewMode: state.viewMode,
        sidebarCollapsed: state.sidebarCollapsed,
        reduceGlass: state.reduceGlass,
        reduceMotion: state.reduceMotion,
        moreContrast: state.moreContrast,
        a11yTouched: state.a11yTouched,
        glassOpacity: state.glassOpacity,
        wallpaper: state.wallpaper,
      }),
      // 兼容旧版本持久化数据：补齐新增字段，避免运行时 undefined 崩溃
      merge: (persisted, current) => {
        const p = (persisted ?? {}) as Partial<AppState>
        // 补齐持久化列配置中缺失的新列（保留用户自定义顺序，新列追加到末尾）
        const persistedCols = p.columns ?? []
        const missing = defaultColumns.filter((dc) => !persistedCols.some((c) => c.key === dc.key))
        const widthByKey = new Map(defaultColumns.map((c) => [c.key, c.width]))
        // 旧默认列宽 → 新默认值：只改"用户从没拖过"的列（宽度仍等于旧默认值）。
        // 新默认值与旧默认值不重合，因此这段重复执行不会二次改写
        const columns = [...persistedCols, ...missing].map((c) =>
          OLD_DEFAULT_WIDTHS[c.key] === c.width ? { ...c, width: widthByKey.get(c.key) ?? c.width } : c,
        )
        return {
          ...current,
          ...p,
          columns,
          filters: { ...defaultFilters, ...(p.filters ?? {}) },
          // 旧版本持久化里没有 servers 键：默认值在前、持久化值覆盖在后，
          // 这样既补上缺失的键，又不会丢掉用户已有的显隐设置
          sidebarMenuVisible: { servers: true, ...(p.sidebarMenuVisible ?? { status: true, labels: true, dirs: true, sites: true, error: true }) },
          statusFilterVisible: p.statusFilterVisible ?? {},
          showCheckboxes: p.showCheckboxes ?? true,
          enableDoubleClickSelect: p.enableDoubleClickSelect ?? false,
          groupShowSize: p.groupShowSize ?? true,
          showStats: p.showStats ?? true,
          viewMode: p.viewMode ?? 'table',
          themePreset: (() => {
            const saved = p.themePreset ?? 'blue'
            return RETIRED_THEME_PRESETS[saved] ?? (THEME_PRESET_IDS.has(saved) ? saved : 'blue')
          })(),
          wallpaper: p.wallpaper ?? '',
          sidebarCollapsed: { ...DEFAULT_SIDEBAR_COLLAPSED, ...(p.sidebarCollapsed ?? {}) },
        }
      },
    },
  ),
)
