import React, { useEffect, useMemo, useRef, useState } from 'react'
import {
  Bell,
  Check,
  Eraser,
  FilePlus2,
  FolderCog,
  FolderInput,
  FolderOpen,
  Gauge,
  Globe,
  Menu,
  MoreHorizontal,
  Pause,
  Play,
  Plus,
  Repeat,
  Regex,
  RotateCcw,
  Search,
  Server,
  Settings,
  ShieldCheck,
  Sprout,
  SquareCheck,
  SquareX,
  Tags,
  Trash2,
  X,
} from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { sessionApi, torrentApi } from '@/api/torrent'
import type { Session } from '@/types'
import { useTorrentActions } from '@/hooks/useTorrentActions'
import { useRevealPath } from '@/hooks/useRevealPath'
import { useSemanticPath } from '@/hooks/useSemanticPath'
import { usePlatform } from '@/platform'
import { hasFilterConditions, useAppStore } from '@/stores/appStore'
import { DEMO_MODE } from '@/demo'
import { cn, cssVars } from '@/lib/utils'
import { tagColor } from '@/utils/tagColor'
import { translateError } from '@/utils/errorText'
import { hasActiveError } from '@/utils/status'
import { toast } from '@/lib/toast'
import { copyText } from '@/utils/clipboard'
import { parseSearchQuery } from '@/utils/searchQuery'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Switch } from '@/components/ui/switch'
import { ListControls } from '@/components/ListHeader'
import { StatusIndicator } from '@/components/StatusBar'
import { DeferredDialog, LazyBatchLimitDialog, LazyBatchMoveDialog, LazyRemoveTorrentDialog } from '@/components/lazyDialogs'

interface Props {
  onOpenSettings: () => void
  onOpenAdd: () => void
  onOpenCreate: () => void
  onOpenLabels: () => void
  onOpenPT: () => void
  onOpenNotify: () => void
  onOpenClean: () => void
  onOpenAutoMove: () => void
  onOpenSeedPolicy: () => void
  onOpenMcp: () => void
  filteredIds: number[]
  isMobile?: boolean
  allowTable?: boolean
  onOpenDrawer?: () => void
}

// iOS 风格圆形图标按钮：无边框、悬停着色、移动端 44pt 触控目标
function ToolBtn({ icon: Icon, title, onClick, danger, disabled, large }: {
  icon: React.ElementType
  title: string
  onClick: () => void
  danger?: boolean
  disabled?: boolean
  large?: boolean
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      title={title}
      aria-label={title}
      className={cn(
        large ? 'h-11 w-11' : 'h-9 w-9',
        'tm-press flex items-center justify-center rounded-full shrink-0 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/60',
        disabled
          ? 'text-gray-300 dark:text-gray-600 cursor-not-allowed'
          : danger
            ? 'text-gray-500 dark:text-gray-400 hover:text-red-500 hover:bg-red-500/10'
            : 'text-gray-500 dark:text-gray-400 hover:text-primary hover:bg-primary/10',
      )}
    >
      <Icon className="w-5 h-5" strokeWidth={1.75} />
    </button>
  )
}

// 数字输入：本地草稿 + 失焦/回车提交，避免每敲一位就写一次会话
function LimitInput({ value, disabled, onCommit, ariaLabel }: {
  value: number
  disabled?: boolean
  onCommit: (n: number) => void
  ariaLabel: string
}) {
  const [draft, setDraft] = useState(String(value))
  useEffect(() => {
    setDraft(String(value))
  }, [value])
  const commit = () => {
    const n = Math.max(0, Math.round(Number(draft) || 0))
    if (n !== value) onCommit(n)
    else setDraft(String(value))
  }
  return (
    <Input
      type="number"
      min={0}
      aria-label={ariaLabel}
      value={draft}
      disabled={disabled}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => { if (e.key === 'Enter') e.currentTarget.blur() }}
      className="h-8 w-20 text-footnote tm-mono"
    />
  )
}

// 限速字段写回：SpeedLimitPopover 与顶栏 ⋯ 溢出菜单共用同一 API/toast/store 逻辑
function useSessionPatch() {
  const { t } = useTranslation()
  const setSession = useAppStore((s) => s.setSession)
  return async (p: Record<string, unknown>) => {
    try {
      await sessionApi.update(p)
      const cur = useAppStore.getState().session
      if (cur) setSession({ ...cur, ...p } as Session)
      toast.success(t('toast.updated'))
    } catch {
      // 拦截器已提示
    }
  }
}

// 限速快捷弹层：全局限速 + 备用限速（与「设置 → 带宽」读写同一组会话字段）
function SpeedLimitPopover() {
  const { t } = useTranslation()
  const session = useAppStore((s) => s.session)
  const [open, setOpen] = useState(false)
  const patch = useSessionPatch()

  const anyOn = !!session && (session.speedLimitDownOn || session.speedLimitUpOn || session.altSpeedEnabled)
  const title = t('topbar.speedLimit')

  const row = 'flex items-center justify-between gap-2'

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          title={title}
          aria-label={title}
          disabled={!session}
          className={cn(
            'tm-press relative flex h-9 w-9 shrink-0 items-center justify-center rounded-full focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/60',
            !session
              ? 'text-gray-300 dark:text-gray-600 cursor-not-allowed'
              : 'text-gray-500 dark:text-gray-400 hover:text-primary hover:bg-primary/10',
          )}
        >
          <Gauge className="w-5 h-5" strokeWidth={1.75} />
          {anyOn && <span className="absolute right-1.5 top-1.5 w-1.5 h-1.5 rounded-full bg-amber-500" aria-hidden />}
        </button>
      </PopoverTrigger>
      <PopoverContent className="glass-panel-strong w-80 p-3" align="end">
        {session && (
          <div className="space-y-2 text-footnote">
            <div className="text-caption1 font-medium text-gray-400">{t('session.bandwidth')}</div>
            <div className={row}>
              <span className="text-gray-600 dark:text-gray-300">{t('session.speedLimitDown')}</span>
              <div className="flex items-center gap-1.5">
                <LimitInput
                  value={session.speedLimitDown}
                  disabled={!session.speedLimitDownOn}
                  ariaLabel={t('session.speedLimitDown')}
                  onCommit={(n) => void patch({ speedLimitDown: n })}
                />
                <Switch
                  aria-label={t('session.speedLimitDownOn')}
                  checked={session.speedLimitDownOn}
                  onCheckedChange={(v) => void patch({ speedLimitDownOn: v })}
                />
              </div>
            </div>
            <div className={row}>
              <span className="text-gray-600 dark:text-gray-300">{t('session.speedLimitUp')}</span>
              <div className="flex items-center gap-1.5">
                <LimitInput
                  value={session.speedLimitUp}
                  disabled={!session.speedLimitUpOn}
                  ariaLabel={t('session.speedLimitUp')}
                  onCommit={(n) => void patch({ speedLimitUp: n })}
                />
                <Switch
                  aria-label={t('session.speedLimitUpOn')}
                  checked={session.speedLimitUpOn}
                  onCheckedChange={(v) => void patch({ speedLimitUpOn: v })}
                />
              </div>
            </div>
            <div className="h-px bg-gray-200/70 dark:bg-white/10 !my-2.5" />
            <div className={row}>
              <span className="text-gray-600 dark:text-gray-300">{t('session.altSpeed')}</span>
              <Switch
                aria-label={t('topbar.altSpeedOn')}
                checked={session.altSpeedEnabled}
                onCheckedChange={(v) => void patch({ altSpeedEnabled: v })}
              />
            </div>
            <div className={row}>
              <span className="text-gray-600 dark:text-gray-300">{t('session.altSpeedDown')}</span>
              <LimitInput
                value={session.altSpeedDown}
                disabled={!session.altSpeedEnabled}
                ariaLabel={t('session.altSpeedDown')}
                onCommit={(n) => void patch({ altSpeedDown: n })}
              />
            </div>
            <div className={row}>
              <span className="text-gray-600 dark:text-gray-300">{t('session.altSpeedUp')}</span>
              <LimitInput
                value={session.altSpeedUp}
                disabled={!session.altSpeedEnabled}
                ariaLabel={t('session.altSpeedUp')}
                onCommit={(n) => void patch({ altSpeedUp: n })}
              />
            </div>
          </div>
        )}
      </PopoverContent>
    </Popover>
  )
}

// 预设主题（与 index.css 中 html[data-theme='x'] 一一对应，渐变色取各主题的 --brand-grad-from/to）
const THEME_PRESETS: { id: string; from: string; to: string }[] = [
  { id: 'blue', from: '#007aff', to: '#268ff0' },
  { id: 'teal', from: '#0a788a', to: '#1298ac' },
  { id: 'iris', from: '#5e4bc4', to: '#7d70f2' },
  { id: 'sage', from: '#3f7257', to: '#5a9672' },
  { id: 'terracotta', from: '#a3523c', to: '#bf6d52' },
  { id: 'graphite', from: '#63636f', to: '#8f8f9c' },
]

// 玻璃悬浮顶栏：单行 —— Logo + 搜索 + 批量操作（选中时出现在同行）+ 排序/视图/刷新 + 添加 + 头像
export const TopBar: React.FC<Props> = ({ onOpenSettings, onOpenAdd, onOpenCreate, onOpenLabels, onOpenPT, onOpenNotify, onOpenClean, onOpenAutoMove, onOpenSeedPolicy, onOpenMcp, filteredIds, isMobile, allowTable, onOpenDrawer }) => {
  const { t } = useTranslation()
  const notifyUnread = useAppStore((s) => s.notifyUnread)
  // 清理已完成种子的入口置灰条件，与移动端底部胶囊同口径
  const hasCompleted = useAppStore((s) => s.torrents.some((x) => x.percentDone >= 1))
  const torrents = useAppStore((s) => s.torrents)
  const openSpeedPolicy = useAppStore((s) => s.openSpeedPolicy)
  const search = useAppStore((s) => s.filters.search)
  const filters = useAppStore((s) => s.filters)
  const setFilters = useAppStore((s) => s.setFilters)
  const clearAllFilters = useAppStore((s) => s.clearAllFilters)
  const selectedIds = useAppStore((s) => s.selectedIds)
  const clearSelection = useAppStore((s) => s.clearSelection)
  const setSelection = useAppStore((s) => s.setSelection)
  const session = useAppStore((s) => s.session)
  const patchSession = useSessionPatch()
  const theme = useAppStore((s) => s.theme)
  const themePreset = useAppStore((s) => s.themePreset)
  const setTheme = useAppStore((s) => s.setTheme)
  const setThemePreset = useAppStore((s) => s.setThemePreset)
  const language = useAppStore((s) => s.language)
  const setLanguage = useAppStore((s) => s.setLanguage)
  const actions = useTorrentActions()
  const { can, id, pickFolder } = usePlatform()
  const revealPath = useRevealPath()
  const sem = useSemanticPath()
  const [avatarOpen, setAvatarOpen] = useState(false)
  const [removeOpen, setRemoveOpen] = useState(false)
  const [moveOpen, setMoveOpen] = useState(false)
  const [limitOpen, setLimitOpen] = useState(false)
  const [busy, setBusy] = useState(false)

  // 搜索输入：本地草稿 + 300ms 防抖写入 store。
  // 每次按键都直接写 store 会让整个列表（含虚拟滚动与侧栏计数）逐字重算，
  // 上千颗种子时肉眼可见地卡；草稿保证输入框本身零延迟。
  const [searchDraft, setSearchDraft] = useState(search)
  // 记录「已经提交给 store 的值」，用来区分「外部改动（清胶囊 / 清除全部）」与
  // 「自己正在打字」——否则防抖回调会把用户的输入覆盖回去
  const committedRef = useRef(search)
  useEffect(() => {
    if (search === committedRef.current) return
    committedRef.current = search
    setSearchDraft(search)
  }, [search])
  useEffect(() => {
    if (searchDraft === committedRef.current) return
    const timer = setTimeout(() => {
      committedRef.current = searchDraft
      setFilters({ search: searchDraft })
    }, 300)
    return () => clearTimeout(timer)
  }, [searchDraft, setFilters])
  // 当前输入是否被当作正则：图标与 title 都随之切换，用户随时知道自己在哪种模式里
  const searchParsed = useMemo(() => parseSearchQuery(searchDraft), [searchDraft])

  const hasSelection = selectedIds.length > 0
  // 与空列表里的「清除全部筛选」用同一判定：状态 / 站点 / 目录 / 标签 / 错误 / 搜索
  const hasActiveFilters = useMemo(() => hasFilterConditions(filters), [filters])

  const clearAll = clearAllFilters

  // 触屏既没有 Ctrl+A 也没有 Shift 连选，这颗按钮是手机端唯一的分组批量入口
  const allFilteredSelected = useMemo(() => {
    if (filteredIds.length === 0) return false
    const selected = new Set(selectedIds)
    return filteredIds.every((id) => selected.has(id))
  }, [filteredIds, selectedIds])

  const toggleSelectAll = () => {
    if (!allFilteredSelected) {
      setSelection(filteredIds)
      return
    }
    // 只摘掉可见部分：换筛选条件前选中的种子仍在选区里，静默清空会让用户丢掉看不见的选择
    const visible = new Set(filteredIds)
    setSelection(selectedIds.filter((id) => !visible.has(id)))
  }

  // 宿主快捷操作：打开下载目录 / 选取配置目录（无宿主能力时复制路径兜底）
  const openDownloadDir = async () => {
    const dir = session?.downloadDir
    if (!dir) return
    await revealPath(dir)
  }
  const configDir = async () => {
    const picked = await pickFolder()
    // 取消或宿主没返回：与设置面板、种子菜单的选择器一致，不打扰
    if (!picked) return
    void copyText(picked).then((ok) => { if (ok) toast.success(t('sidebar.dirCopied', { dir: picked })) })
  }

  // 搜索框是压扁而非卸载，光标否则会留在看不见的输入框里
  useEffect(() => {
    if (!isMobile || !hasSelection) return
    const el = document.activeElement
    if (el instanceof HTMLElement && el.dataset.searchInput !== undefined) el.blur()
  }, [isMobile, hasSelection])

  // 批量校验 / 重新汇报（循环调用单种子接口，统一提示）
  const runLoop = async (fn: (id: number) => Promise<unknown>, key: string) => {
    if (selectedIds.length === 0) return
    setBusy(true)
    try {
      for (const id of selectedIds) await fn(id)
      toast.success(t(key))
      clearSelection()
    } catch {
      // 拦截器已提示
    } finally {
      setBusy(false)
    }
  }

  return (
    <header
      className={cn(
        'w-full min-w-0 select-none',
        isMobile ? 'px-2 py-1' : 'tm-dock glass-panel rounded-dock px-3 sm:px-4 py-1.5 sm:py-2',
      )}
    >
      <div className="flex items-center gap-1 sm:gap-2 min-w-0">
        {/* 移动端抽屉按钮 */}
        {isMobile && onOpenDrawer && (
          <button
            type="button"
            onClick={onOpenDrawer}
            className="h-11 w-11 shrink-0 rounded-full flex items-center justify-center text-gray-600 dark:text-gray-300 hover:bg-white/60 dark:hover:bg-white/10 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            aria-label={t('topbar.openNav')}
          >
            <Menu className="w-5 h-5" />
          </button>
        )}

        {/* Logo + 标题：移动端隐藏圆标与文字（抽屉/头像已承担品牌），宽度让给搜索；
            窄桌面只留小圆标，文字 lg 起显示，避免 768–1024 搜索被压没 */}
        <div className="hidden sm:flex items-center gap-2.5 shrink-0">
          <span className="w-9 h-9 rounded-full bg-gradient-to-br from-[var(--brand-grad-from)] to-[var(--brand-grad-to)] flex items-center justify-center shadow-[0_4px_14px_color-mix(in_srgb,var(--color-primary)_34%,transparent)]">
            <span className="text-brand-foreground font-semibold text-body tracking-tight">SA</span>
          </span>
          <div className="hidden lg:flex leading-tight items-center gap-2">
            <span className="font-semibold text-subhead text-gray-800 dark:text-gray-100">
              <span className="text-primary">SeedArk</span>
              {id === 'fnos' && <span className="text-gray-400 dark:text-gray-500 font-medium text-body"> for fnOS</span>}
            </span>
            {DEMO_MODE && (
              <span
                title={t('demo.tip')}
                className="hidden md:inline-flex items-center px-2 py-0.5 rounded-full border border-amber-500/40 bg-amber-500/10 text-amber-600 dark:text-amber-400 text-caption2 font-medium whitespace-nowrap"
              >
                {t('demo.badge')}
              </span>
            )}
          </div>
        </div>

        {/* 搜索：选中时收缩让位给批量操作（移动端直接收起）；无选中时相对整行居中 */}
        <div
          className={cn(
            'min-w-0 flex items-center transition-[width,opacity,transform,scale] duration-[350ms] [transition-timing-function:var(--ease-spring)]',
            isMobile && hasSelection
              ? 'w-0 opacity-0 scale-90 pointer-events-none shrink-0'
              : isMobile
                ? 'flex-1 min-w-0'
                : hasSelection
                  ? 'w-56 shrink-0'
                  : 'mx-auto w-full max-w-md',
          )}
        >
          <div className="relative w-full">
            {searchParsed.isRegex ? (
              <Regex className="absolute left-3 top-1/2 -translate-y-1/2 w-4 h-4 text-primary" aria-hidden />
            ) : (
              <Search className="absolute left-3 top-1/2 -translate-y-1/2 w-4 h-4 text-gray-400" aria-hidden />
            )}
            <Input
              id="search-input"
              data-search-input
              enterKeyHint="search"
              aria-label={t('topbar.searchAria')}
              value={searchDraft}
              onChange={(e) => setSearchDraft(e.target.value)}
              placeholder={isMobile ? t('common.search') : t('topbar.searchPlaceholder')}
              // 语法提示挂在 title 上：不占版面，鼠标停留即可看到「还能怎么搜」
              title={t('topbar.searchSyntax')}
              className={cn(
                isMobile ? 'h-11' : 'h-9',
                'pl-9 pr-3 rounded-full bg-white/60 dark:bg-white/10 border-transparent shadow-inner text-body focus-visible:ring-primary/50',
              )}
            />
            {/* 排除词生效时给一颗小标记：否则「明明有种子却搜不到」会无从解释 */}
            {searchParsed.hasExclude && (
              <span
                className="absolute right-2.5 top-1/2 -translate-y-1/2 text-caption2 tm-mono px-1 rounded bg-orange-500/15 text-orange-700 dark:text-orange-300"
                title={t('topbar.searchExcludeActive')}
              >
                −
              </span>
            )}
          </div>
        </div>

        {/* 批量操作 + 标签筛选 + 重置（选中时出现在同一行，窄屏横向滚动） */}
        {hasSelection && (
          <div className="flex-1 min-w-0 overflow-x-auto [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
            <div className="flex items-center gap-0.5 w-max">
              <ToolBtn
                icon={allFilteredSelected ? SquareX : SquareCheck}
                large={isMobile}
                title={t(allFilteredSelected ? 'topbar.deselectAllFiltered' : 'topbar.selectAllFiltered', { n: filteredIds.length })}
                disabled={busy || filteredIds.length === 0}
                onClick={toggleSelectAll}
              />

              <span className="w-px h-5 bg-gray-200 dark:bg-white/10 mx-1 shrink-0" aria-hidden />

              <ToolBtn icon={Play} large={isMobile} title={t('action.start')} disabled={busy} onClick={() => void actions.start(selectedIds)} />
              <ToolBtn icon={Pause} large={isMobile} title={t('action.stop')} disabled={busy} onClick={() => void actions.stop(selectedIds)} />
              <ToolBtn icon={Trash2} large={isMobile} title={t('action.remove')} danger disabled={busy} onClick={() => setRemoveOpen(true)} />
              <ToolBtn icon={FolderInput} large={isMobile} title={t('action.changePath')} disabled={busy} onClick={() => setMoveOpen(true)} />
              <ToolBtn icon={Gauge} large={isMobile} title={t('action.batchLimit')} disabled={busy} onClick={() => setLimitOpen(true)} />
              <ToolBtn icon={Tags} large={isMobile} title={t('action.editLabels')} disabled={busy} onClick={onOpenLabels} />
              <ToolBtn icon={ShieldCheck} large={isMobile} title={t('action.verify')} disabled={busy} onClick={() => runLoop((id) => torrentApi.verify(id), 'toast.verifyStarted')} />
              <ToolBtn icon={Repeat} large={isMobile} title={t('action.reannounce')} disabled={busy} onClick={() => runLoop((id) => torrentApi.reannounce(id), 'toast.reannounced')} />

              <span className="w-px h-5 bg-gray-200 dark:bg-white/10 mx-1.5 shrink-0" />

              <ToolBtn icon={RotateCcw} large={isMobile} title={t('filter.clear')} disabled={!hasActiveFilters} onClick={clearAll} />
            </div>
          </div>
        )}

        {/* 右侧操作按「列表控制 → 运行与工具 → 主操作 → 全局」从左到右排布：
            排序/视图/刷新 | 限速/自动化 | 保种台/清理/⋯ | 添加任务 | 通知/头像。
            「创建种子」与宿主目录操作收进 ⋯ 溢出菜单，控制顶栏常驻图标数量 */}
        <div className={cn('flex items-center shrink-0', isMobile ? 'gap-0.5' : 'gap-1.5 sm:gap-2')}>
          {/* 排序 / 视图 / 刷新（桌面端并入顶栏，移动端在 ListHeader） */}
          {!isMobile && <ListControls compact allowTable={allowTable} />}

          {!isMobile && <span className="w-px h-5 bg-gray-200 dark:bg-white/10 mx-0.5 shrink-0" aria-hidden />}

          {/* 限速：全局限速 + 备用限速快捷控制（所有非抽屉档常驻，极窄宽度另有 ⋯ 菜单兜底） */}
          {!isMobile && (
            <div className="shrink-0">
              <SpeedLimitPopover />
            </div>
          )}

          {/* 保种台：桌面端留在顶栏，移动端移到底部胶囊。
              移动端顶栏右侧只留连接状态/通知/头像，避免挤掉搜索框。 */}
          {!isMobile && <ToolBtn icon={Sprout} title={t('pt.title')} onClick={onOpenPT} />}

          {/* 移动批量态：钉住选中计数与取消选择，工具条自身横向滚动，不撑宽整页 */}
          {isMobile && hasSelection && (
            <div className="flex items-center shrink-0">
              <span className="min-h-6 h-auto py-0.5 px-2 rounded-full bg-primary/10 text-primary text-caption1 leading-none font-semibold tm-mono flex items-center">
                {selectedIds.length}
              </span>
              <button
                type="button"
                onClick={clearSelection}
                title={t('common.cancel')}
                aria-label={t('common.cancel')}
                className="h-11 w-11 shrink-0 flex items-center justify-center rounded-full text-gray-500 dark:text-gray-300 hover:bg-white/60 dark:hover:bg-white/10 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/60"
              >
                <X className="w-5 h-5" strokeWidth={1.75} />
              </button>
            </div>
          )}

          {/* 移动端连接状态：轻量小圆点（与 StatusBar 同源），批量态让位给工具条 */}
          {isMobile && !hasSelection && <StatusIndicator />}

          {/* 溢出菜单：创建种子 / 自动化与限速规则 / 清理已完成 / 宿主目录操作 */}
          {!isMobile && (
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <button
                  type="button"
                  className="tm-press h-9 w-9 rounded-full flex items-center justify-center text-gray-500 dark:text-gray-400 hover:text-primary hover:bg-primary/10 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/60"
                  aria-label={t('common.moreActions')}
                  title={t('common.moreActions')}
                >
                  <MoreHorizontal className="w-5 h-5" strokeWidth={1.75} />
                </button>
              </DropdownMenuTrigger>
              <DropdownMenuContent className="glass-panel-strong w-56" align="end">
                {session && (
                  <>
                    <DropdownMenuItem
                      className="text-footnote gap-2 justify-between"
                      onSelect={(e) => e.preventDefault()}
                    >
                      <span className="flex items-center gap-2">
                        <Gauge className="w-4 h-4 text-primary" />
                        {t('session.altSpeed')}
                      </span>
                      <Switch
                        aria-label={t('topbar.altSpeedOn')}
                        checked={!!session.altSpeedEnabled}
                        onCheckedChange={(v) => void patchSession({ altSpeedEnabled: v })}
                      />
                    </DropdownMenuItem>
                    <DropdownMenuSeparator className="my-0.5" />
                  </>
                )}
                <DropdownMenuItem className="text-footnote gap-2" onSelect={onOpenCreate}>
                  <FilePlus2 className="w-4 h-4 text-primary" />
                  {t('createTorrent.title')}
                </DropdownMenuItem>
                <DropdownMenuSeparator className="my-0.5" />
                <DropdownMenuItem className="text-footnote gap-2" onSelect={onOpenAutoMove}>
                  <FolderInput className="w-4 h-4 text-primary" />
                  {t('autoMove.title')}
                </DropdownMenuItem>
                <DropdownMenuItem className="text-footnote gap-2" onSelect={onOpenSeedPolicy}>
                  <Sprout className="w-4 h-4 text-primary" />
                  {t('seedPolicy.title')}
                </DropdownMenuItem>
                {/* 分组限速依赖 honorsSessionLimits 语义，与设置 → 自动化同一判定 */}
                {session?.caps?.honorsSessionLimits !== false && (
                  <DropdownMenuItem className="text-footnote gap-2" onSelect={() => openSpeedPolicy()}>
                    <Gauge className="w-4 h-4 text-primary" />
                    {t('speedPolicy.title')}
                  </DropdownMenuItem>
                )}
                <DropdownMenuItem className="text-footnote gap-2" onSelect={onOpenMcp}>
                  <Server className="w-4 h-4 text-primary" />
                  {t('session.mcp.title')}
                </DropdownMenuItem>
                <DropdownMenuSeparator className="my-0.5" />
                <DropdownMenuItem
                  className="text-footnote gap-2"
                  disabled={!hasCompleted}
                  onSelect={onOpenClean}
                >
                  <Eraser className="w-4 h-4 text-primary" />
                  {t('batchClean.title')}
                </DropdownMenuItem>
                {can('fs.revealPath') && (
                  <>
                    <DropdownMenuSeparator className="my-0.5" />
                    <DropdownMenuItem className="text-footnote gap-2" onSelect={() => void openDownloadDir()}>
                      <FolderOpen className="w-4 h-4 text-primary" />
                      {t('action.openDownloadDir')}
                    </DropdownMenuItem>
                    <DropdownMenuItem className="text-footnote gap-2" onSelect={() => void configDir()}>
                      <FolderCog className="w-4 h-4 text-primary" />
                      {t('action.configDir')}
                    </DropdownMenuItem>
                  </>
                )}
              </DropdownMenuContent>
            </DropdownMenu>
          )}

          {!isMobile && (
            <Button
              onClick={onOpenAdd}
              className="tm-btn-primary tm-press h-9 sm:h-10 w-9 sm:w-auto px-0 sm:px-4 rounded-full text-primary-foreground gap-1.5 text-body font-medium"
              aria-label={t('topbar.addTask')}
            >
              <Plus className="w-4 h-4" />
              <span className="hidden sm:inline">{t('topbar.addTask')}</span>
            </Button>
          )}

          {/* 通知与日志：铃铛入口带未读角标；移动批量态隐藏为滚动工具条让出 44px */}
          {!(isMobile && hasSelection) && (
            <button
              type="button"
              onClick={onOpenNotify}
              title={t('notify.bellTitle')}
              aria-label={notifyUnread > 0 ? `${t('notify.bellTitle')} (${notifyUnread})` : t('notify.bellTitle')}
              className={cn(
                'tm-press relative flex shrink-0 items-center justify-center rounded-full text-gray-500 transition-colors hover:bg-primary/10 hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/60 dark:text-gray-400',
                isMobile ? 'h-11 w-11' : 'h-11 w-11 sm:h-9 sm:w-9',
              )}
            >
              <Bell className="h-5 w-5" strokeWidth={1.75} />
              {notifyUnread > 0 && (
                <span className="absolute right-1 top-1 flex min-h-4 h-auto min-w-4 px-1 items-center justify-center rounded-full bg-red-500 text-caption2 font-semibold leading-none text-white shadow-sm sm:right-0 sm:top-0">
                  {notifyUnread > 99 ? '99+' : notifyUnread}
                </span>
              )}
            </button>
          )}

          {/* 头像菜单：统计 / 主题 / 语言 / 设置 */}
          <Popover open={avatarOpen} onOpenChange={setAvatarOpen}>
            <PopoverTrigger asChild>
              <button
                className={cn(
                  'rounded-full bg-gradient-to-br from-[var(--brand-grad-to)] to-[var(--brand-grad-from)] text-brand-foreground text-body font-semibold flex items-center justify-center shadow-[0_4px_14px_color-mix(in_srgb,var(--color-primary)_34%,transparent)] hover:scale-105 transition-transform duration-[220ms] [transition-timing-function:var(--ease-spring)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/70 focus-visible:ring-offset-2 focus-visible:ring-offset-white/70 dark:focus-visible:ring-offset-gray-900',
                  isMobile ? 'h-11 w-11 shrink-0' : 'h-11 w-11 sm:h-10 sm:w-10',
                )}
                aria-label={t('topbar.quickSettings')}
              >
                {language === 'zh' ? '中' : 'EN'}
              </button>
            </PopoverTrigger>
            <PopoverContent className="glass-panel-strong w-64 p-1.5" align="end">
              {/* 主题：浅色/深色 + 预设色板（选择不关闭弹层，便于实时预览） */}
              <div className="px-3 pt-2.5 pb-2">
                <p className="text-caption1 font-medium text-gray-400 mb-1.5">{t('theme.title')}</p>
                <div className="flex rounded-lg bg-gray-100 dark:bg-gray-800/80 p-0.5 mb-2.5">
                  {(['light', 'dark'] as const).map((m) => (
                    <button
                      key={m}
                      type="button"
                      aria-pressed={theme === m}
                      onClick={() => setTheme(m)}
                      className={cn(
                        'flex-1 h-8 rounded-md text-footnote font-medium transition-colors',
                        // 选中态此前用 text-primary：深色下品牌蓝压在 gray-700 上对比不足 2:1，
                        // 「亮色/暗色」几乎读不出来。改为最高对比的中性文字，选中感靠底色与阴影表达
                        theme === m
                          ? 'bg-white dark:bg-gray-700 text-gray-900 dark:text-white shadow-sm'
                          : 'text-gray-500 hover:text-gray-700 dark:text-gray-300 dark:hover:text-gray-100',
                      )}
                    >
                      {t(`theme.${m}`)}
                    </button>
                  ))}
                </div>
                <div className="flex items-center justify-between">
                  {THEME_PRESETS.map((p) => (
                    <button
                      key={p.id}
                      type="button"
                      aria-pressed={themePreset === p.id}
                      onClick={() => setThemePreset(p.id)}
                      title={t(`theme.preset.${p.id}`)}
                      aria-label={t(`theme.preset.${p.id}`)}
                      className={cn(
                        // tm-hug：色板视觉 32px，触屏用透明 ::after 外扩到 44pt 命中区。
                        // 弹层走 glass-panel-strong（非 .tm-dialog），吃不到全局的 40px 提升
                        'tm-hug w-8 h-8 rounded-full flex items-center justify-center transition-transform duration-[220ms] [transition-timing-function:var(--ease-spring)] hover:scale-110 active:scale-90',
                        themePreset === p.id && 'ring-2 ring-offset-2 ring-offset-white/80 dark:ring-offset-gray-900',
                      )}
                      style={{
                        background: `linear-gradient(135deg, ${p.from}, ${p.to})`,
                        ...(themePreset === p.id ? { '--tw-ring-color': p.from } : {}),
                      } as React.CSSProperties}
                    >
                      {themePreset === p.id && <Check className="w-3.5 h-3.5 text-brand-foreground" strokeWidth={3.5} />}
                    </button>
                  ))}
                </div>
              </div>
              <div className="mx-1.5 mb-1 h-px bg-gray-200/70 dark:bg-white/10" />

              <button
                onClick={() => { setLanguage(language === 'zh' ? 'en' : 'zh'); setAvatarOpen(false) }}
                className="w-full flex items-center gap-2 px-3 py-3 rounded-lg text-body text-left hover:bg-white/60 dark:hover:bg-white/10"
              >
                <Globe className="w-4 h-4 text-primary" />
                {language === 'zh' ? 'English' : '中文'}
              </button>
              <button
                onClick={() => { setAvatarOpen(false); onOpenSettings() }}
                className="w-full flex items-center gap-2 px-3 py-3 rounded-lg text-body text-left hover:bg-white/60 dark:hover:bg-white/10"
              >
                <Settings className="w-4 h-4 text-gray-500" />
                {t('common.settings')}
              </button>
            </PopoverContent>
          </Popover>
        </div>
      </div>

      {/* 激活筛选标签（仅在有筛选时显示） */}
      {hasActiveFilters && (
        <div className="w-full flex flex-wrap items-center gap-1 px-1 pt-2">
          {filters.labels.map((label) => (
            <FilterChip
              key={label}
              label={label === '__none__' ? t('nav.noLabel') : `#${label}`}
              onRemove={() => setFilters({ labels: filters.labels.filter((l) => l !== label) })}
              color={label === '__none__' ? '#9ca3af' : tagColor(label)}
            />
          ))}
          {filters.sites.map((siteId) => (
            <FilterChip
              key={siteId}
              label={siteId === '__other__' ? t('site.other') : `#${siteId}`}
              onRemove={() => setFilters({ sites: filters.sites.filter((s) => s !== siteId) })}
              color="var(--hue-blue)"
            />
          ))}
          {filters.downloadDirs.map((dir) => (
            <FilterChip
              key={dir}
              label={sem(dir)}
              onRemove={() => setFilters({ downloadDirs: filters.downloadDirs.filter((d) => d !== dir) })}
              color="var(--hue-green)"
            />
          ))}
          {filters.error.map((err) => {
            const errorCode = torrents.find((tor) => hasActiveError(tor) && tor.errorString === err)?.error
            const warning = errorCode === 1
            return (
              <FilterChip
                key={err}
                label={translateError(err, t, errorCode)}
                onRemove={() => setFilters({ error: filters.error.filter((e) => e !== err) })}
                color={warning ? 'var(--hue-orange)' : 'var(--hue-red)'}
              />
            )
          })}
          {filters.search && (
            <FilterChip label={`"${filters.search}"`} onRemove={() => setFilters({ search: '' })} color="var(--hue-orange)" />
          )}
        </div>
      )}

      {/* 对话框：首次打开才拉取代码，关闭后保留挂载播放退出动画 */}
      <DeferredDialog open={removeOpen}>
        <LazyRemoveTorrentDialog open={removeOpen} ids={selectedIds} onClose={() => setRemoveOpen(false)} />
      </DeferredDialog>
      <DeferredDialog open={moveOpen}>
        <LazyBatchMoveDialog open={moveOpen} ids={selectedIds} onClose={() => setMoveOpen(false)} />
      </DeferredDialog>
      <DeferredDialog open={limitOpen}>
        <LazyBatchLimitDialog open={limitOpen} ids={selectedIds} onClose={() => setLimitOpen(false)} />
      </DeferredDialog>
    </header>
  )
}

// ========== FilterChip ==========
interface FilterChipProps {
  label: string
  onRemove: () => void
  color: string
}

const FilterChip: React.FC<FilterChipProps> = ({ label, onRemove, color }) => {
  const { t } = useTranslation()
  return (
    <span
      className="tm-chip inline-flex items-center gap-1 px-2 py-1 rounded-full border text-footnote font-medium"
      style={cssVars({ '--chip': color })}
    >
      {label}
      <button
        type="button"
        onClick={onRemove}
        aria-label={`${t('common.remove')} ${label}`}
        className="tm-hug -mr-1 h-6 w-6 grid place-items-center rounded-full opacity-70 hover:opacity-100"
      >
        ×
      </button>
    </span>
  )
}
