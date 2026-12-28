import * as React from 'react'
import * as DialogPrimitive from '@radix-ui/react-dialog'
import { X } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { cn } from '@/lib/utils'
import { useDialogFocusRestore } from '@/hooks/useDialogFocusRestore'

/**
 * iOS 语境下的底部卡片（sheet）。
 *
 * 这里原先用居中 Dialog 充当抽屉：没有拖拽指示条、不能跟手下滑，
 * 在触屏上读起来像 modal 而不是 sheet。位移只由把手区触发，
 * 面板内部仍是普通滚动容器，避免和长列表抢手势。
 */
const Sheet = DialogPrimitive.Root
const SheetTrigger = DialogPrimitive.Trigger
const SheetClose = DialogPrimitive.Close

// 超过该位移或甩动速度即关闭
const DISMISS_DISTANCE = 96
const DISMISS_VELOCITY = 0.55
// 越界拖拽的橡皮筋阻尼
const RUBBER = 0.7

interface SheetContentProps extends React.ComponentPropsWithoutRef<typeof DialogPrimitive.Content> {
  onDismiss?: () => void
  side?: 'bottom' | 'left'
}

const SheetContent = React.forwardRef<React.ElementRef<typeof DialogPrimitive.Content>, SheetContentProps>(
  ({ className, children, style, onDismiss, side = 'bottom', onOpenAutoFocus, onCloseAutoFocus, ...props }, ref) => {
    const { t } = useTranslation()
    // 抽屉由外部 state 打开时 Radix 不会返还焦点，关闭后键盘用户会落到 body
    const restoreFocus = useDialogFocusRestore()
    const [dragY, setDragY] = React.useState(0)
    const [dragging, setDragging] = React.useState(false)
    const dragYRef = React.useRef(0)
    const activeRef = React.useRef(false)
    const startY = React.useRef(0)
    const lastY = React.useRef(0)
    const lastT = React.useRef(0)
    const velocity = React.useRef(0)

    const release = () => {
      if (!activeRef.current) return
      activeRef.current = false
      setDragging(false)
      // 用 ref 里的实时位移判定：pointerup 可能早于 React 把最后一次 move 的 state 刷完
      const shouldDismiss = dragYRef.current > DISMISS_DISTANCE || velocity.current > DISMISS_VELOCITY
      dragYRef.current = 0
      if (shouldDismiss) onDismiss?.()
      else setDragY(0)
    }

    const onHandlePointerDown = (e: React.PointerEvent) => {
      if (e.button !== 0) return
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
      if (!activeRef.current) return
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
      <DialogPrimitive.Portal>
        <DialogPrimitive.Overlay className="tm-modal-overlay fixed inset-0 z-50 bg-black/35 backdrop-blur-[10px] backdrop-saturate-[.8] data-[state=open]:animate-tm-fade-in data-[state=closed]:animate-tm-fade-out" />
        <div
          className={cn(
            'pointer-events-none fixed inset-0 z-50 flex',
            side === 'left' ? 'items-stretch justify-start' : 'items-end justify-center',
          )}
        >
          <DialogPrimitive.Content
            ref={ref}
            onPointerDownOutside={(e) => {
              // 拖拽过程中指针可能落在遮罩上，别让一次下滑顺手把 sheet 关掉
              if (activeRef.current || dragging) e.preventDefault()
            }}
            className={cn(
              'pointer-events-auto relative tm-sheet glass-panel-strong',
              side === 'left'
                ? 'h-full max-h-none w-full max-w-xs rounded-r-dock rounded-t-none pb-[calc(1rem+var(--safe-bottom))] data-[state=open]:animate-tm-drawer-left-in data-[state=closed]:animate-tm-drawer-left-out'
                : 'w-full max-w-lg rounded-t-dock pb-[calc(1rem+var(--safe-bottom))] data-[state=open]:animate-tm-sheet-in data-[state=closed]:animate-tm-sheet-out transition-transform duration-[420ms] [transition-timing-function:var(--ease-spring)]',
              dragging && side === 'bottom' && '!transition-none',
              className,
            )}
            {...props}
            style={{ ...style, ...(side === 'bottom' && dragY > 0 ? { transform: `translateY(${dragY}px)` } : {}) }}
            onOpenAutoFocus={(e) => {
              restoreFocus.onOpenAutoFocus()
              onOpenAutoFocus?.(e)
            }}
            onCloseAutoFocus={(e) => {
              restoreFocus.onCloseAutoFocus(e)
              onCloseAutoFocus?.(e)
            }}
          >
            {/* 拖拽指示条 + 把手热区（仅底部 Sheet） */}
            {side === 'bottom' && (
              <div
                onPointerDown={onHandlePointerDown}
                onPointerMove={onHandlePointerMove}
                onPointerUp={release}
                onPointerCancel={release}
                data-sheet-handle
                aria-hidden="true"
                className="shrink-0 pt-3 pb-2 flex justify-center cursor-grab active:cursor-grabbing touch-none"
              >
                <span className="h-[5px] w-9 rounded-full bg-gray-400/50 dark:bg-gray-500/60" />
              </div>
            )}
            {/* 显式关闭入口：此前移动端只能点遮罩、按 Esc 或下滑关闭，平板和无障碍用户很难发现 */}
            <DialogPrimitive.Close
              type="button"
              aria-label={t('common.close')}
              title={t('common.close')}
              style={{ position: 'absolute' }}
              className="tm-hug absolute right-2 top-2 z-20 grid h-9 w-9 place-items-center rounded-full text-gray-500 hover:bg-black/5 hover:text-gray-800 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring dark:text-gray-400 dark:hover:bg-white/10 dark:hover:text-gray-100"
            >
              <X className="h-4 w-4" />
            </DialogPrimitive.Close>
            {children}
          </DialogPrimitive.Content>
        </div>
      </DialogPrimitive.Portal>
    )
  },
)
SheetContent.displayName = DialogPrimitive.Content.displayName

const SheetHeader = ({ className, ...props }: React.HTMLAttributes<HTMLDivElement>) => (
  <div className={cn('flex flex-col space-y-1.5 px-4 pb-2', className)} {...props} />
)

const SheetTitle = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Title>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Title>
>(({ className, ...props }, ref) => (
  <DialogPrimitive.Title ref={ref} className={cn('text-title2 font-semibold tracking-tight', className)} {...props} />
))
SheetTitle.displayName = DialogPrimitive.Title.displayName

export { Sheet, SheetTrigger, SheetClose, SheetContent, SheetHeader, SheetTitle }
