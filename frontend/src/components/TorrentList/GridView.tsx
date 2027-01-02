import { useLayoutEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useVirtualizer } from '@tanstack/react-virtual'
import { useAppStore } from '@/stores/appStore'
import { formatBytes, formatDuration, formatRatio, formatSpeed } from '@/utils/format'
import { translateError } from '@/utils/errorText'
import { tagColor } from '@/utils/tagColor'
import { hasActiveError, isTrackerWarning } from '@/utils/status'
import { StatusTag } from '@/components/status/StatusTag'
import type { EditMode, EditTarget, MenuCtx } from '@/components/TorrentMenu'
import { buildTorrentMenu, EditModals, TorrentMenuDropdown } from '@/components/TorrentMenu'
import { useTorrentActions } from '@/hooks/useTorrentActions'
import { useTorrentMenuHandler } from '@/hooks/useTorrentMenuHandler'
import { useResponsive } from '@/hooks/useResponsive'
import { usePlatform } from '@/platform'
import { DeferredDialog, LazyRemoveTorrentDialog, LazyReplaceTrackerDialog } from '@/components/lazyDialogs'
import { Checkbox } from '@/components/ui/checkbox'
import { ProgressBar } from '@/components/TorrentList/ProgressBar'
import { EmptyList } from '@/components/TorrentList/EmptyList'
import { TrackerHealthBanner } from '@/components/TorrentList/TrackerHealthBanner'
import { ServerInline } from '@/components/TorrentList/ServerCell'
import { cn, cssVars } from '@/lib/utils'
import { MoreVertical } from 'lucide-react'
import type { Torrent } from '@/types'

// 指标分隔点：只在同一行内出现，避免换行后行首挂一个孤点
function Sep({ className }: { className?: string }) {
  return <span aria-hidden className={cn('text-gray-300 dark:text-gray-600 shrink-0', className)}>·</span>
}

// 种子名里的分隔符。浏览器的默认断行把 "Redemption.1994" 这类点分长串当作一个
// 不可断单词，前面紧跟中文时会在中文处提前折行（第一行只剩几个字），第二行再
// 被省略号截断；在这些分隔符后补 <wbr> 断点，让两行标题按文件名结构铺满。
const NAME_BREAK_RE = /[.\-_+&@/\\·|]+/g

function renderBreakableName(name: string) {
  const nodes: React.ReactNode[] = []
  let last = 0
  for (const m of name.matchAll(NAME_BREAK_RE)) {
    const end = m.index! + m[0].length
    nodes.push(name.slice(last, end), <wbr key={end} />)
    last = end
  }
  nodes.push(name.slice(last))
  return nodes
}

// 图一风格卡片列表（桌面/移动共用）
export function GridView({ torrents, onOpenDetail, isMobile, onOpenBatchClean, singleClickOpensDetail = false }: {
  torrents: Torrent[]
  onOpenDetail: (t: Torrent) => void
  isMobile?: boolean
  onOpenBatchClean?: () => void
  singleClickOpensDetail?: boolean
}) {
  const { t } = useTranslation()
  const { isCoarse } = useResponsive()
  const actions = useTorrentActions()
  const { can } = usePlatform()
  const selectedIds = useAppStore((s) => s.selectedIds)
  const showCheckboxes = useAppStore((s) => s.showCheckboxes)
  const toggleSelect = useAppStore((s) => s.toggleSelect)
  const setSelection = useAppStore((s) => s.setSelection)
  const clearSelection = useAppStore((s) => s.clearSelection)
  const selectAnchorId = useAppStore((s) => s.selectAnchorId)
  const setSelectAnchor = useAppStore((s) => s.setSelectAnchor)
  const scrollTargetIds = useAppStore((s) => s.scrollTargetIds)
  const consumeScrollTarget = useAppStore((s) => s.consumeScrollTarget)
  const [editTarget, setEditTarget] = useState<EditTarget | null>(null)
  const [removeIds, setRemoveIds] = useState<number[] | null>(null)
  const [trackerOpen, setTrackerOpen] = useState(false)
  // 卡片错误原因的就地展开：同一时刻只展开一张卡（长列表里不该出现多个展开块改变行高）
  const [errorOpenId, setErrorOpenId] = useState<number | null>(null)
  // 标签「+N」就地展开：同样只展开一张卡，点「收起」或再点别的卡即收回
  const [labelsOpenId, setLabelsOpenId] = useState<number | null>(null)
  const listRef = useRef<HTMLDivElement>(null)
  const lastClickRef = useRef<{ id: number; t: number }>({ id: -1, t: 0 })

  // 虚拟滚动：卡片与表格行一样是等高列表项（差异只在元信息行是否折行），
  // 千级种子时全量挂载会拖慢首屏与每次刷新，故与桌面表格同一套虚拟化。
  // 估算高度取实测常见值，渲染出来的行再由 measureElement 逐个实测修正
  const virtualizer = useVirtualizer({
    count: torrents.length,
    getScrollElement: () => listRef.current,
    estimateSize: () => 88,
    overscan: 8,
  })

  // 从分组切回「全部」后滚回之前选中的种子；在绘制前定位，避免先闪一下旧位置。
  // 按 scrollTargetIds 的顺序（最后点选的锚点在前）定位第一个仍在新列表里的种子。
  // 虚拟化后目标行通常不在 DOM 里，只能按索引跳；未实测行的估算高度会累计出偏差，
  // 故目标行渲染出来后再按它的实际位置校正（最多三轮，收敛即停）
  useLayoutEffect(() => {
    if (scrollTargetIds.length === 0) return
    consumeScrollTarget()
    const target = scrollTargetIds.find((id) => torrents.some((t) => t.id === id))
    if (target === undefined) return
    const idx = torrents.findIndex((t) => t.id === target)
    virtualizer.scrollToIndex(idx, { align: 'center' })
    let raf = 0
    let tries = 0
    const align = () => {
      const host = listRef.current
      const el = host?.querySelector<HTMLElement>(`[data-torrent-id="${target}"]`)
      if (!host || !el || tries >= 3) return
      const delta =
        el.getBoundingClientRect().top - host.getBoundingClientRect().top - (host.clientHeight - el.offsetHeight) / 2
      if (Math.abs(delta) < 2) return
      tries += 1
      host.scrollTop += delta
      raf = requestAnimationFrame(align)
    }
    raf = requestAnimationFrame(align)
    return () => { if (raf) cancelAnimationFrame(raf) }
  }, [scrollTargetIds, torrents, consumeScrollTarget, virtualizer])

  // 所有 Hook 必须写在下面的空列表早返回之前。
  // useTorrentMenuHandler 是自定义 Hook（内部调用 useTranslation / useTorrentActions /
  // useRevealPath / useCallback），此前它排在 `torrents.length === 0` 的早返回之后：
  // 首屏列表为空时走 EmptyList 分支（Hook 少几个），XHR 返回种子后重渲染就会多出 Hook，
  // React 抛 #310（Rendered more hooks than during the previous render）并卸载整棵树 ——
  // 表现为移动端「列表一闪之后整页空白」。移动端固定走卡片视图，桌面走表格，
  // 所以这个崩溃只在移动端可见。
  const handleMenuClick = useTorrentMenuHandler({
    onOpenDetail,
    onOpenBatchClean,
    onEdit: setEditTarget,
    onRemove: (id) => setRemoveIds([id]),
    onReplaceTrackers: () => setTrackerOpen(true),
    canRevealPath: can('fs.revealPath'),
  })

  if (torrents.length === 0) {
    return <EmptyList />
  }

  const handleSelect = (torrent: Torrent, e: React.MouseEvent) => {
    // Shift 连选：从锚点到当前项整段选中（触屏无 Shift 键，不会走到这里）
    if (e.shiftKey && !e.ctrlKey && !e.metaKey) {
      const anchorId = selectAnchorId ?? torrents[0]?.id
      if (anchorId != null) {
        const a = torrents.findIndex((x) => x.id === anchorId)
        const b = torrents.findIndex((x) => x.id === torrent.id)
        const from = a < 0 ? 0 : Math.min(a, b)
        const to = a < 0 ? b : Math.max(a, b)
        setSelection(torrents.slice(from, to + 1).map((x) => x.id))
      }
      return
    }
    if (e.ctrlKey || e.metaKey) {
      toggleSelect(torrent.id)
      setSelectAnchor(torrent.id)
      return
    }
    // 常驻详情右栏模式（宽屏细指针）：普通单击幂等选中该卡并填充右栏，不再「再点取消」。
    // Shift/Ctrl/Cmd 已在上面多选分支返回；⋮ 菜单、复选框等内部按钮均已 stopPropagation。
    if (singleClickOpensDetail && !e.shiftKey && !e.ctrlKey && !e.metaKey) {
      setSelection([torrent.id])
      setSelectAnchor(torrent.id)
      onOpenDetail(torrent)
      return
    }
    // 触屏没有右键也没有悬停：点按即打开详情，选择交给常显的 checkbox 与 ⋮
    if (isMobile || isCoarse) {
      onOpenDetail(torrent)
      return
    }
    // 再点一次已选中的唯一项 = 取消选中；300ms 内同行两击是双击前半程，不取消
    const now = Date.now()
    const repeatClick = lastClickRef.current.id === torrent.id && now - lastClickRef.current.t <= 300
    lastClickRef.current = { id: torrent.id, t: now }
    if (repeatClick) return
    if (selectedIds.length === 1 && selectedIds[0] === torrent.id) {
      clearSelection()
      return
    }
    setSelection([torrent.id])
    setSelectAnchor(torrent.id)
  }

  // 菜单内容按需构建：每屏十几张卡片，若每次渲染都为每颗种子生成二十来个菜单项
  // （含图标元素），千级列表下每轮刷新就会造出上万对象。工厂函数只在菜单真正
  // 打开时调用一次（Radix 弹层与手写右键菜单都是打开时才渲染内容）
  const menuCtx: MenuCtx = {
    actions,
    t: (k) => t(k),
    onOpenDetail,
    canRevealPath: can('fs.revealPath'),
    onEdit: (mode: EditMode, tt: Torrent) => setEditTarget({ torrent: tt, mode }),
    onOpenBatchClean,
  }

  return (
    <div
      ref={listRef}
      role="list"
      className="tm-scroll h-full"
      style={{ paddingLeft: 'calc(var(--safe-left) + 0.75rem)', paddingRight: 'calc(var(--safe-right) + 0.75rem)' }}
    >
      {/* tracker 故障横幅：跟着内容滚动（移动端列表本来就只有一列，置顶不会遮住卡片） */}
      <TrackerHealthBanner />
      <div className="relative max-w-5xl mx-auto" style={{ height: virtualizer.getTotalSize() }}>
        {virtualizer.getVirtualItems().map((vi) => {
          const torrent = torrents[vi.index]
          // 虚拟项在数据收缩后可能短暂越界（列表刚被过滤/删除），跳过，
          // 下一帧 virtualizer 会自行修正
          if (!torrent) return null
          const selected = selectedIds.includes(torrent.id)
          const pct = torrent.percentDone
          const labels = torrent.labels ?? []
          const warning = isTrackerWarning(torrent)
          const errorReason = hasActiveError(torrent) ? translateError(torrent.errorString, t, torrent.error) : ''
          const errorOpen = errorOpenId === torrent.id
          const labelsOpen = labelsOpenId === torrent.id
          const toggleLabels = () => setLabelsOpenId((cur) => (cur === torrent.id ? null : torrent.id))
          const eta = torrent.eta > 0 ? `${t('card.remaining')} ${formatEtaShort(torrent.eta)}` : ''
          // 已下载大小 = 种子文件里实际持有的字节（含未校验部分）；只下载了一部分就只显示这部分
          const downloadedSize = formatBytes(Math.min(torrent.haveValid + torrent.haveUnchecked, torrent.totalSize))
          // 已完成（含做种中/暂停）：显示分享率；未完成：显示「已下载 / 总大小」
          const isDone = torrent.percentDone >= 1
          const seedingFor =
            isDone && torrent.secondsSeeding > 0 ? `${t('card.seeding')} ${formatDuration(torrent.secondsSeeding)}` : ''
          return (
            <div
              key={torrent.id}
              data-index={vi.index}
              ref={virtualizer.measureElement}
              data-torrent-id={torrent.id}
              // 卡片之间的间距落在行内边距上：绝对定位的行没有 flex gap 可用，
              // 且内边距会被 measureElement 计入行高
              className="absolute top-0 left-0 w-full pb-1.5"
              style={{ transform: `translateY(${vi.start}px)` }}
            >
              <TorrentMenuDropdown items={() => buildTorrentMenu(menuCtx, torrent)} onClick={handleMenuClick(torrent)} trigger="contextMenu" align="start">
                <div
                  role="listitem"
                  // 虚拟化只挂一屏卡片，读屏会把渲染数当总数，这里给出真实序号与总数
                  aria-posinset={vi.index + 1}
                  aria-setsize={torrents.length}
                  // 与表格行同一套键盘语言：Tab 定位到卡片，Enter 开详情、空格切选中；
                  // 卡片内已有按钮/复选框时交给它们自己处理按键。
                  // 吃掉冒泡的理由同行：全局 Space 是暂停/恢复，且动作成功后会清空选中
                  tabIndex={0}
                  onKeyDown={(e) => {
                    if (e.target !== e.currentTarget) return
                    if (e.key === 'Enter') {
                      e.preventDefault()
                      e.stopPropagation()
                      onOpenDetail(torrent)
                    } else if (e.key === ' ') {
                      e.preventDefault()
                      e.stopPropagation()
                      toggleSelect(torrent.id)
                      setSelectAnchor(torrent.id)
                    }
                  }}
                  onClick={(e) => handleSelect(torrent, e)}
                  onDoubleClick={() => onOpenDetail(torrent)}
                  data-selected={selected || undefined}
                  className={cn(
                    'glass-card tm-card tm-row-focusable flex items-start gap-3.5 px-3 py-2 cursor-default select-none group',
                    selected && 'z-[1]',
                  )}
                >
                  <div className="flex-1 min-w-0">
                    {/* 第一层：标题（移动端最多两行换行）+ 标签 + 选择 */}
                    <div className="flex items-center gap-2">
                      <span className="text-card-title font-semibold md:font-medium min-w-0 wrap-anywhere line-clamp-2 text-gray-800 dark:text-gray-100" title={torrent.name}>
                        {hasActiveError(torrent) && (
                        // 「!」此前只是个 span：触屏上没有 hover，读不到原因；读屏也看不见。
                        // 现在是个可点的小按钮，点开在卡片内就地展开原因（不跳详情、不自动消失）。
                        // 外圈 h-8 w-8 把热区撑到 32px、负 margin 抵消布局占位，红点本身仍是 16px
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation()
                            setErrorOpenId((cur) => (cur === torrent.id ? null : torrent.id))
                          }}
                          onPointerDown={(e) => e.stopPropagation()}
                          aria-expanded={errorOpen}
                          aria-label={warning ? t('status.warning') : t('detail.error')}
                          title={errorReason || (warning ? t('status.warning') : t('detail.error'))}
                          className="tm-hug -m-2 shrink-0 inline-flex h-8 w-8 items-center justify-center"
                        >
                          <span className={cn(
                            'inline-flex h-4 w-4 items-center justify-center rounded-full text-caption1 font-semibold leading-none',
                            warning ? 'bg-amber-500/15 text-amber-600 dark:text-amber-400' : 'bg-red-500/15 text-red-500',
                          )}>!</span>
                        </button>
                      )}
                        {renderBreakableName(torrent.name)}
                      </span>
                      {labels.length > 0 && !labelsOpen && (
                        <span className="hidden md:flex items-center gap-1.5 shrink-0 ml-auto">
                          {labels.slice(0, 2).map((l) => {
                            const color = tagColor(l)
                            return (
                              <span
                                key={l}
                                className="tm-chip px-2 py-0.5 rounded-full border text-caption1 font-medium"
                                style={cssVars({ '--chip': color })}
                              >
                                {l}
                              </span>
                            )
                          })}
                          {labels.length > 2 && (
                            <button
                              type="button"
                              onClick={(e) => {
                                e.stopPropagation()
                                toggleLabels()
                              }}
                              onPointerDown={(e) => e.stopPropagation()}
                              title={labels.slice(2).join(', ')}
                              aria-expanded={false}
                              aria-label={`${t('card.expandLabels')}: ${labels.slice(2).join(', ')}`}
                              className="tm-mono px-2 py-0.5 rounded-full text-caption1 bg-gray-100 dark:bg-gray-800 text-gray-500 dark:text-subtle hover:bg-gray-200 dark:hover:bg-gray-700 cursor-pointer"
                            >
                              +{labels.length - 2}
                            </button>
                          )}
                        </span>
                      )}
                      {showCheckboxes && (
                        <span
                          className="shrink-0 tm-reveal-hover"
                          onClick={(e) => e.stopPropagation()}
                          onPointerDown={(e) => e.stopPropagation()}
                        >
                          {/* 触屏：圆形选择圈，与卡片的圆角/⋮ 圆按钮同一设计语言（桌面表格仍用方角） */}
                          <Checkbox
                            checked={selected}
                            aria-label={torrent.name}
                            onCheckedChange={() => { toggleSelect(torrent.id); setSelectAnchor(torrent.id) }}
                            className={cn('border-gray-300 hover:border-gray-400 dark:border-white/25 dark:hover:border-white/40', (isMobile || isCoarse) && 'rounded-full')}
                          />
                        </span>
                      )}
                      {/* ⋮ 菜单（触屏设备显示；鼠标设备用右键菜单） */}
                      <span
                        className="tm-touch-menu shrink-0"
                        onClick={(e) => e.stopPropagation()}
                        onPointerDown={(e) => e.stopPropagation()}
                      >
                        <TorrentMenuDropdown
                          items={() => buildTorrentMenu(menuCtx, torrent)}
                          onClick={handleMenuClick(torrent)}
                          trigger="click"
                          triggerAriaLabel={t('common.moreActions')}
                        >
                          <span className="tm-hug w-8 h-8 rounded-full flex items-center justify-center text-subtle active:text-primary active:bg-primary/10">
                            <MoreVertical className="w-4 h-4" aria-hidden />
                          </span>
                        </TorrentMenuDropdown>
                      </span>
                    </div>

                    {errorOpen && errorReason && (
                      <p className={cn('mt-1 text-caption1 break-words', warning ? 'text-amber-600 dark:text-amber-400' : 'text-red-500')}>{errorReason}</p>
                    )}

                    {/* 第二层：大小（等宽）+ 细进度条 + 明确状态文字。
                        进度条给保底宽度，避免条被挤成一条缝 */}
                    <div className="flex items-center gap-2.5 mt-1.5">
                      <span className="tm-mono shrink-0 text-footnote text-gray-600 dark:text-gray-300">{downloadedSize}</span>
                      <ProgressBar value={pct} error={hasActiveError(torrent) && !warning} warning={warning} className="flex-1 min-w-20" />
                      <StatusTag torrent={torrent} />
                    </div>

                    {/* 第三层：实时速度 + 主指标（移动端标签靠右同列）。
                        宽屏保留完整元信息（分享率 · 归属 · 做种时长 / 剩余）；窄屏只留
                        一个最重要指标：未完成显示 ETA，已完成显示分享率，做种时长与
                        下载器归属收进详情。速度为 0 用中性灰，>0 才上绿/蓝。 */}
                    <div className="flex items-center gap-x-1.5 md:gap-x-2.5 md:flex-nowrap text-caption1 md:text-footnote text-gray-600 dark:text-gray-300 mt-1 min-w-0 tm-glass-label">
                      <span className="shrink-0 inline-flex items-center gap-x-1.5 md:gap-x-2.5">
                        <span className={cn('tm-mono', torrent.rateDownload > 0 ? 'text-green-600 dark:text-green-400' : 'text-gray-600 dark:text-gray-300')}>↓{formatSpeed(torrent.rateDownload)}</span>
                        <span className={cn('tm-mono', torrent.rateUpload > 0 ? 'text-blue-600 dark:text-blue-400' : 'text-gray-600 dark:text-gray-300')}>↑{formatSpeed(torrent.rateUpload)}</span>
                      </span>
                      {/* 桌面完整元信息 */}
                      <span className="hidden md:inline-flex items-center gap-x-2.5 min-w-0 flex-wrap">
                        <Sep />
                        <span className="tm-mono shrink-0">{t('columns.ratio')} {formatRatio(torrent.uploadRatio)}</span>
                        {/* 归属下载器（仅聚合视图有值）：TR/QB 徽标 + 服务器名 */}
                        {(torrent.kind || torrent.serverName) && (
                          <>
                            <Sep />
                            <ServerInline torrent={torrent} />
                          </>
                        )}
                        {seedingFor && (
                          <>
                            <Sep />
                            <span className="text-subtle dark:text-gray-500 truncate min-w-0">{seedingFor}</span>
                          </>
                        )}
                        {eta && (
                          <>
                            <Sep />
                            <span className="tm-mono truncate min-w-0">{eta}</span>
                          </>
                        )}
                      </span>
                      {/* 移动端主指标：未完成 ETA，已完成分享率 */}
                      {!isDone && eta && (
                        <span className="md:hidden inline-flex items-center gap-x-1.5 min-w-0">
                          <Sep />
                          <span className="tm-mono truncate min-w-0">{eta}</span>
                        </span>
                      )}
                      {isDone && (
                        <span className="md:hidden inline-flex items-center gap-x-1.5 min-w-0">
                          <Sep />
                          <span className="tm-mono shrink-0">{t('columns.ratio')} {formatRatio(torrent.uploadRatio)}</span>
                        </span>
                      )}
                      {/* 移动端标签：第三行右侧，最多 2 个，其余收进 +N；空间不足时标签先收缩。
                          点 +N 在卡片内展开全部标签（触屏没有 hover，不能只靠 title） */}
                      {labels.length > 0 && !labelsOpen && (
                        <span className="md:hidden ml-auto flex items-center gap-1 min-w-0 shrink">
                          {labels.slice(0, 2).map((l) => {
                            const color = tagColor(l)
                            return (
                              <span key={l} className="tm-chip border max-w-[4.5rem] min-w-0 truncate px-2 py-0.5 rounded-full text-caption1 font-medium" style={cssVars({ '--chip': color })}>
                                {l}
                              </span>
                            )
                          })}
                          {labels.length > 2 && (
                            <button
                              type="button"
                              onClick={(e) => {
                                e.stopPropagation()
                                toggleLabels()
                              }}
                              onPointerDown={(e) => e.stopPropagation()}
                              title={labels.slice(2).join(', ')}
                              aria-expanded={false}
                              aria-label={`${t('card.expandLabels')}: ${labels.slice(2).join(', ')}`}
                              className="tm-mono shrink-0 px-1.5 py-0.5 rounded-full text-caption1 bg-gray-100 dark:bg-gray-800 text-gray-500 dark:text-subtle cursor-pointer"
                            >
                              +{labels.length - 2}
                            </button>
                          )}
                        </span>
                      )}
                    </div>

                    {/* 展开后的全部标签：卡片内就地换行显示，点「收起」收回 */}
                    {labelsOpen && (
                      <div
                        className="flex flex-wrap items-center gap-1.5 mt-1"
                        onClick={(e) => e.stopPropagation()}
                        onPointerDown={(e) => e.stopPropagation()}
                      >
                        {labels.map((l) => {
                          const color = tagColor(l)
                          return (
                            <span
                              key={l}
                              className="tm-chip max-w-full truncate px-2 py-0.5 rounded-full border text-caption1 font-medium"
                              style={cssVars({ '--chip': color })}
                            >
                              {l}
                            </span>
                          )
                        })}
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation()
                            setLabelsOpenId(null)
                          }}
                          aria-expanded={true}
                          className="tm-mono px-2 py-0.5 rounded-full text-caption1 bg-gray-100 dark:bg-gray-800 text-gray-500 dark:text-subtle hover:bg-gray-200 dark:hover:bg-gray-700 cursor-pointer"
                        >
                          {t('card.collapseLabels')}
                        </button>
                      </div>
                    )}
                  </div>
                </div>
              </TorrentMenuDropdown>
            </div>
          )
        })}
      </div>
      {/* 移动端底部留白：悬浮胶囊静止时浮在列表右下角，最后一张卡片原本会被它压住
          半行信息（速度/主指标）。尾部补一段净空，滚到底时整张卡片仍可读；
          安全区已由 tm-scroll 的 --pad-bottom 收口，这里不再叠加 env(safe-area-*) */}
      {isMobile && <div aria-hidden className="h-20" />}
      <EditModals target={editTarget} onClose={() => setEditTarget(null)} />
      <DeferredDialog open={!!removeIds}>
        <LazyRemoveTorrentDialog open={!!removeIds} ids={removeIds ?? []} onClose={() => setRemoveIds(null)} />
      </DeferredDialog>
      <DeferredDialog open={trackerOpen}>
        <LazyReplaceTrackerDialog open={trackerOpen} onClose={() => setTrackerOpen(false)} />
      </DeferredDialog>
    </div>
  )
}

function formatEtaShort(sec: number): string {
  const h = Math.floor(sec / 3600)
  const m = Math.floor((sec % 3600) / 60)
  const s = Math.floor(sec % 60)
  if (h > 0) return `${h}h${m}m`
  if (m > 0) return `${m}m${s}s`
  return `${s}s`
}
