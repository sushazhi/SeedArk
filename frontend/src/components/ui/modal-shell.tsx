import * as React from 'react'
import * as DialogPrimitive from '@radix-ui/react-dialog'
import { X } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { useDialogFocusRestore } from '@/hooks/useDialogFocusRestore'
import { useLayoutStore } from '@/layout/layoutStore'
import { cn } from '@/lib/utils'

export interface ModalShellProps {
  open: boolean
  onClose: () => void
  title: React.ReactNode
  subtitle?: React.ReactNode
  children: React.ReactNode
  /** 固定在外壳底部的操作区（自动加顶部分隔线、flex-wrap、右对齐与间距）。 */
  footer?: React.ReactNode
  /** true（默认）时把 children 放进标准滚动区；false 时直接作为 flex 子项渲染（供 Tabs 外壳自行分栏）。 */
  bodyScroll?: boolean
  bodyClassName?: string
  headerClassName?: string
  /** 桌面 DialogContent 附加类（建议用不带断点前缀的 max-w-[...] / h-[...]，避免被基础 max-w-lg 限制）。 */
  desktopClassName?: string
  mobileClassName?: string
  footerClassName?: string
  /** 移动 Sheet 高度：管理面板用固定 '92dvh'；短表单可传 'auto' 配合 max-height 自适应内容。 */
  mobileHeight?: string
  onOpenAutoFocus?: React.ComponentProps<typeof DialogPrimitive.Content>['onOpenAutoFocus']
  onCloseAutoFocus?: React.ComponentProps<typeof DialogPrimitive.Content>['onCloseAutoFocus']
}

// 底部把手下拉关闭阈值与橡皮筋阻尼（与 ui/sheet.tsx 保持一致）
const DISMISS_DISTANCE = 96
const DISMISS_VELOCITY = 0.55
const RUBBER = 0.7

/**
 * 跨端管理面板统一外壳：抽屉档（移动窄屏）用底部 Sheet 外观，非抽屉档（桌面/窄轨）用居中 Dialog 外观。
 * 两种形态共用同一棵 Radix Dialog 组件树与固定位置的 DOM 子区块，跨断点只切 className/style/把手显隐，
 * Content 与内部 children（Tabs、输入草稿、滚动位置）不会因换根而卸载重挂。
 */
export function ModalShell({
  open,
  onClose,
  title,
  subtitle,
  children,
  footer,
  bodyScroll = true,
  bodyClassName,
  headerClassName,
  desktopClassName,
  mobileClassName,
  footerClassName,
  mobileHeight = '92dvh',
  onOpenAutoFocus,
  onCloseAutoFocus,
}: ModalShellProps) {
  const { t } = useTranslation()
  const isMobile = useLayoutStore((s) => s.decision.sidebarForm === 'drawer')
  const restoreFocus = useDialogFocusRestore()

  const [dragY, setDragY] = React.useState(0)
  const [dragging, setDragging] = React.useState(false)
  const dragYRef = React.useRef(0)
  const activeRef = React.useRef(false)
  const startY = React.useRef(0)
  const lastY = React.useRef(0)
  const lastT = React.useRef(0)
  const velocity = React.useRef(0)

  React.useEffect(() => {
    if (!isMobile || !open) {
      activeRef.current = false
      dragYRef.current = 0
      velocity.current = 0
      setDragging(false)
      setDragY(0)
    }
  }, [isMobile, open])

  const release = () => {
    if (!activeRef.current) return
    activeRef.current = false
    setDragging(false)
    // 用 ref 里的实时位移判定：pointerup 可能早于 React 把最后一次 move 的 state 刷完
    const shouldDismiss = dragYRef.current > DISMISS_DISTANCE || velocity.current > DISMISS_VELOCITY
    dragYRef.current = 0
    setDragY(0)
    if (shouldDismiss) onClose()
  }

  const onHandlePointerDown = (e: React.PointerEvent) => {
    if (!isMobile || e.button !== 0) return
    e.currentTarget.setPointerCapture(e.pointerId)
    activeRef.current = true
    dragYRef.current = 0
    startY.current = e.clientY
    lastY.current = e.clientY
    lastT.current = e.timeStamp
    velocity.current = 0
    setDragging(true)
  }
  const onHandlePointerMove = (e: React.PointerEvent) => {
    if (!activeRef.current || !isMobile) return
    const raw = e.clientY - startY.current
    // 只允许向下拉，向上回弹交给内容区滚动
    const next = raw > 0 ? raw * RUBBER : 0
    velocity.current = (e.clientY - lastY.current) / Math.max(1, e.timeStamp - lastT.current)
    lastY.current = e.clientY
    lastT.current = e.timeStamp
    dragYRef.current = next
    setDragY(next)
  }

  return (
    <DialogPrimitive.Root open={open} onOpenChange={(v) => { if (!v) onClose() }}>
      <DialogPrimitive.Portal>
        <DialogPrimitive.Overlay className="tm-modal-overlay fixed inset-0 z-50 bg-black/35 backdrop-blur-[10px] backdrop-saturate-[.8] data-[state=open]:animate-tm-fade-in data-[state=closed]:animate-tm-fade-out" />
        {/* flex 容器只负责定位；弹窗超高时必须在 Content 内封顶并由 body 内部滚动（Radix 滚动锁会拦外层滚动） */}
        <div
          className={cn(
            'pointer-events-none fixed inset-0 z-50 flex',
            isMobile ? 'items-end justify-center' : 'justify-center overflow-y-auto p-4 sm:p-6',
          )}
        >
          <DialogPrimitive.Content
            data-modal-mode={isMobile ? 'sheet' : 'dialog'}
            onPointerDownOutside={(e) => {
              // 拖拽过程中指针可能落在遮罩上，别让一次下滑顺手把 sheet 关掉
              if (isMobile && (activeRef.current || dragging)) e.preventDefault()
            }}
            className={cn(
              'tm-modal-content pointer-events-auto relative z-50 flex flex-col gap-0 overflow-hidden glass-panel-strong',
              isMobile
                ? 'tm-sheet w-full max-w-none rounded-t-dock pb-[calc(1rem+var(--safe-bottom))] data-[state=open]:animate-tm-sheet-in data-[state=closed]:animate-tm-sheet-out transition-transform duration-[420ms] [transition-timing-function:var(--ease-spring)]'
                : 'tm-dialog my-auto max-h-[88dvh] w-full max-w-lg rounded-panel data-[state=open]:animate-tm-modal-in data-[state=closed]:animate-tm-modal-out',
              isMobile && dragging && '!transition-none',
              isMobile ? mobileClassName : desktopClassName,
            )}
            style={{
              ...(isMobile
                ? { height: mobileHeight, maxHeight: mobileHeight === 'auto' ? '92dvh' : undefined }
                : {}),
              ...(isMobile && dragY > 0 ? { transform: `translateY(${dragY}px)` } : {}),
            }}
            onOpenAutoFocus={(e) => {
              restoreFocus.onOpenAutoFocus()
              onOpenAutoFocus?.(e)
            }}
            onCloseAutoFocus={(e) => {
              restoreFocus.onCloseAutoFocus(e)
              onCloseAutoFocus?.(e)
            }}
          >
            {/* 固定索引 0：把手外层容器与指示条常驻，非移动档仅 display:none，避免后续兄弟节点索引偏移 */}
            <div
              onPointerDown={onHandlePointerDown}
              onPointerMove={onHandlePointerMove}
              onPointerUp={release}
              onPointerCancel={release}
              data-sheet-handle
              aria-hidden="true"
              className={cn(
                'shrink-0 touch-none items-center justify-center',
                isMobile ? 'flex cursor-grab pt-3 pb-2 active:cursor-grabbing' : 'hidden h-0',
              )}
            >
              <span className="h-[5px] w-9 rounded-full bg-gray-400/50 dark:bg-gray-500/60" />
            </div>

            {/* 固定索引 1：显式关闭入口 */}
            <DialogPrimitive.Close
              type="button"
              aria-label={t('common.close')}
              title={t('common.close')}
              style={{ position: 'absolute' }}
              className="tm-hug absolute right-3 top-3 z-20 grid h-9 w-9 place-items-center rounded-full text-gray-500 hover:bg-black/5 hover:text-gray-800 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring dark:text-gray-400 dark:hover:bg-white/10 dark:hover:text-gray-100"
            >
              <X className="h-4 w-4" />
            </DialogPrimitive.Close>

            {/* 固定索引 2：Header（普通 div + 恒定 DialogPrimitive.Title） */}
            <div
              className={cn(
                'shrink-0 space-y-1 pr-14 text-left',
                isMobile ? 'px-4 pb-3' : 'border-b border-white/50 px-4 pt-4 pb-3 dark:border-white/10',
                headerClassName,
              )}
            >
              <DialogPrimitive.Title className="text-title2 leading-snug font-semibold tracking-tight">
                {title}
              </DialogPrimitive.Title>
              <p className={cn('text-caption1 text-gray-500 dark:text-gray-400', !subtitle && 'hidden')}>
                {subtitle ?? null}
              </p>
            </div>

            {/* 固定索引 3：Body */}
            <div
              className={cn(
                bodyScroll
                  ? 'min-h-0 flex-1 space-y-4 overflow-y-auto overscroll-contain px-4 py-3'
                  : 'flex min-h-0 flex-1 flex-col',
                bodyScroll && bodyClassName,
              )}
            >
              {children}
            </div>

            {/* 固定索引 4：Footer（无 footer 时保留空节点占位，避免兄弟索引漂移） */}
            <div
              className={cn(
                'tm-modal-footer flex shrink-0 flex-wrap items-center justify-end gap-2 border-t border-white/50 px-4 py-3 dark:border-white/10',
                footer === undefined && 'hidden',
                footerClassName,
              )}
            >
              {footer ?? null}
            </div>
          </DialogPrimitive.Content>
        </div>
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  )
}
