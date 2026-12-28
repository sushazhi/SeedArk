import { useEffect, useRef, useState, type RefObject } from 'react'
import { Eraser, FilePlus2, Pause, Play, Plus, Sprout } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { useAppStore } from '@/stores/appStore'
import { useHideOnScroll } from '@/hooks/useHideOnScroll'
import { useTorrentActions } from '@/hooks/useTorrentActions'
import { cn } from '@/lib/utils'

interface Props {
  isMobile?: boolean
  onOpenAdd: () => void
  /** 创建种子：从本地文件打包 .torrent，与「添加任务」同属新建语义，并入胶囊 */
  onOpenCreate: () => void
  onOpenClean: () => void
  /** 保种台：移动端顶栏不再放这颗入口，统一收进胶囊 */
  onOpenPT: () => void
  /** 主内容列：其中任何滚动发生都暂时收起胶囊 */
  scrollHost?: RefObject<HTMLElement | null>
}

/**
 * 底部悬浮胶囊（液态玻璃 · float 材质档）
 *
 * 只放首页拿不到、且高频的操作：添加任务、创建种子、保种台、全部启停、清理已完成。
 * 刷新 / 统计已在分类标题行常驻；打开下载目录、设置这类低频入口移回左侧抽屉，
 * 免得胶囊展开后被挤到贴边甚至超出屏宽（5 项 + 手柄在小屏上刚好铺满一行）。
 *
 * 定位在右下角（服从 --safe-right 与 --shell-gap），展开时手柄留在最右、
 * 操作项向左生长，不遮住卡片中部。让位靠 useHideOnScroll——滑动期间整块
 * 玻璃下滑出屏，静止时才浮在列表上。
 */
export function FloatingBar({ isMobile, onOpenAdd, onOpenCreate, onOpenClean, onOpenPT, scrollHost }: Props) {
  const { t } = useTranslation()
  const torrents = useAppStore((s) => s.torrents)
  const actions = useTorrentActions()
  const [expanded, setExpanded] = useState(false)
  const rootRef = useRef<HTMLDivElement>(null)
  const hidden = useHideOnScroll(scrollHost)

  // 有活动任务（排队/下载/做种中）时显示暂停，否则显示开始
  const hasActive = torrents.some((x) => x.status >= 3 && x.status <= 6)
  const hasCompleted = torrents.some((x) => x.percentDone >= 1)

  // 展开态：点击胶囊外部或按 Esc 收起
  useEffect(() => {
    if (!expanded) return
    const onPointerDown = (e: PointerEvent) => {
      if (!rootRef.current?.contains(e.target as Node)) setExpanded(false)
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setExpanded(false)
    }
    document.addEventListener('pointerdown', onPointerDown)
    document.addEventListener('keydown', onKeyDown)
    return () => {
      document.removeEventListener('pointerdown', onPointerDown)
      document.removeEventListener('keydown', onKeyDown)
    }
  }, [expanded])

  // 滑走时一并收起，回来才是干净的一颗 +
  useEffect(() => {
    if (hidden) setExpanded(false)
  }, [hidden])

  const size = isMobile ? 'h-11' : 'h-10'
  const items = [
    // 「添加」一律用 Plus：与胶囊收起态的圆钮、顶栏的「添加任务」保持同一语义。
    // 曾用 Sprout，与保种台入口撞成同一个图标（移动端两处同时可见，看起来像重复）。
    { key: 'add', label: t('topbar.addTask'), icon: Plus, run: onOpenAdd },
    { key: 'create', label: t('createTorrent.title'), icon: FilePlus2, run: onOpenCreate },
    // 保种台（原顶栏右上角那颗）：移动端顶栏放不下又一屏两处入口，统一收到这里，
    // Sprout 这一枚图标从此只属于保种台
    { key: 'pt', label: t('pt.title'), icon: Sprout, run: onOpenPT },
    {
      key: 'toggleAll',
      label: hasActive ? t('action.pauseAll') : t('action.startAll'),
      icon: hasActive ? Pause : Play,
      run: () => void (hasActive ? actions.pauseAll() : actions.startAll()),
    },
    { key: 'clean', label: t('batchClean.title'), icon: Eraser, run: onOpenClean, disabled: !hasCompleted },
  ]

  return (
    <div
      ref={rootRef}
      role="toolbar"
      aria-expanded={expanded}
      aria-label={t('floatingBar.label')}
      inert={hidden || undefined}
      className={cn(
        // 停靠边界取自实测：状态栏高度随字号设置变化，写死像素会让胶囊压上去；
        // 右缘避让横屏安全区 + shell 间距
        'fixed z-40 right-[calc(var(--safe-right)+var(--shell-gap))] bottom-[calc(var(--pad-bottom)-var(--shell-gap)+12px)]',
        // 玻璃胶囊：float 档材质 + 完全圆角，内层按钮同为圆角构成同心关系。
        // row-reverse 让手柄留在最右，展开项向左生长，不遮住卡片中部
        'tm-dock glass-panel-strong flex flex-row-reverse items-center rounded-full p-1.5',
        expanded ? 'gap-1' : 'gap-0',
        'transition-[transform,translate,opacity] duration-[350ms] [transition-timing-function:var(--ease-spring)]',
        // fixed 元素不受 shell 的 overflow 裁切，位移量必须覆盖"自身高 + 到视口底的偏移"
        hidden && 'translate-y-[calc(100%+var(--pad-bottom)+12px)] opacity-0',
      )}
    >
      {/* 展开手柄：+ 旋转 45° 读作 ×，同一控件承担开与合 */}
      <button
        onClick={() => setExpanded((v) => !v)}
        aria-label={expanded ? t('floatingBar.collapse') : t('floatingBar.expand')}
        className={cn(
          size, 'w-11 shrink-0 rounded-full tm-press flex items-center justify-center text-brand-foreground',
          'bg-[linear-gradient(135deg,var(--brand-grad-from),var(--brand-grad-to))]',
          // 发光阴影收敛一档：float 玻璃材质本身已承担浮层感，避免在卡片上压出重投影
          'shadow-[0_4px_16px_color-mix(in_srgb,var(--color-primary)_34%,transparent)]',
        )}
      >
        <Plus
          className={cn('w-5 h-5 transition-transform duration-[350ms] [transition-timing-function:var(--ease-spring)]', expanded && 'rotate-45')}
          strokeWidth={2.2}
        />
      </button>

      {items.map((item, i) => {
        const Icon = item.icon
        const collapsed = !expanded
        return (
          <button
            key={item.key}
            title={item.label}
            aria-label={item.label}
            inert={collapsed || undefined}
            tabIndex={collapsed ? -1 : 0}
            disabled={item.disabled}
            onClick={item.run}
            style={{
              // 展开时由内向外依次长出，收起时反向——避免整排"啪"地跳变
              transitionDelay: collapsed ? `${(items.length - i) * 22}ms` : `${60 + i * 40}ms`,
            }}
            className={cn(
              size,
              'overflow-hidden rounded-full tm-press flex items-center justify-center shrink-0',
              'transition-[width,opacity,transform,scale] duration-[350ms] [transition-timing-function:var(--ease-spring)]',
              collapsed
                ? 'w-0 opacity-0 scale-75 pointer-events-none'
                : 'w-11 opacity-100 scale-100',
              item.disabled
                ? 'text-gray-300 dark:text-gray-600 cursor-not-allowed'
                : 'text-gray-600 dark:text-gray-300 hover:text-primary hover:bg-primary/10',
            )}
          >
            <Icon className="w-5 h-5 shrink-0" strokeWidth={1.75} />
          </button>
        )
      })}
    </div>
  )
}
