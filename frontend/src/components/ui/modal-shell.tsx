import type { ComponentProps, ReactNode } from 'react'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Sheet, SheetContent, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { useLayoutStore } from '@/layout/layoutStore'
import { cn } from '@/lib/utils'

export interface ModalShellProps {
  open: boolean
  onClose: () => void
  title: ReactNode
  subtitle?: ReactNode
  children: ReactNode
  /** 固定在外壳底部的操作区（自动加顶部分隔线、flex-wrap、右对齐与间距）。 */
  footer?: ReactNode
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
  onOpenAutoFocus?: ComponentProps<typeof DialogContent>['onOpenAutoFocus']
}

/**
 * 跨端管理面板统一外壳：抽屉档（移动窄屏）用底部 Sheet，非抽屉档（桌面/窄轨）用 Dialog。
 * 断点直接读全局 layoutStore 的 sidebarForm，与 App 的 isCompactLayout 同源，避免内层弹窗
 * 各自使用不同 viewport 断点导致 720–767px 出现两套布局。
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
}: ModalShellProps) {
  const isMobile = useLayoutStore((s) => s.decision.sidebarForm === 'drawer')

  const body = bodyScroll ? (
    <div className={cn('min-h-0 flex-1 space-y-4 overflow-y-auto overscroll-contain px-4 py-3', bodyClassName)}>
      {children}
    </div>
  ) : (
    children
  )

  const footerNode = footer === undefined ? null : (
    <div
      className={cn(
        'flex shrink-0 flex-wrap items-center justify-end gap-2 border-t border-white/50 px-4 py-3 dark:border-white/10',
        footerClassName,
      )}
    >
      {footer}
    </div>
  )

  if (isMobile) {
    return (
      <Sheet open={open} onOpenChange={(v) => { if (!v) onClose() }}>
        <SheetContent
          onDismiss={onClose}
          onOpenAutoFocus={onOpenAutoFocus}
          style={{ height: mobileHeight, maxHeight: mobileHeight === 'auto' ? '92dvh' : undefined }}
          className={cn('flex w-full max-w-none flex-col gap-0 overflow-hidden px-0 pt-0', mobileClassName)}
        >
          <SheetHeader className={cn('shrink-0 space-y-1 px-4 pb-3 pr-12 text-left', headerClassName)}>
            <SheetTitle className="leading-snug">{title}</SheetTitle>
            {subtitle ? <p className="text-caption1 text-gray-500 dark:text-gray-400">{subtitle}</p> : null}
          </SheetHeader>
          {body}
          {footerNode}
        </SheetContent>
      </Sheet>
    )
  }

  return (
    <Dialog open={open} onOpenChange={(v) => { if (!v) onClose() }}>
      <DialogContent
        onOpenAutoFocus={onOpenAutoFocus}
        className={cn('flex max-h-[88dvh] w-full max-w-lg flex-col gap-0 overflow-hidden p-0', desktopClassName)}
      >
        <DialogHeader
          className={cn(
            'shrink-0 space-y-1 border-b border-white/50 px-4 pb-3 pt-4 pr-12 text-left dark:border-white/10',
            headerClassName,
          )}
        >
          <DialogTitle className="leading-snug">{title}</DialogTitle>
          {subtitle ? <p className="text-caption1 text-gray-500 dark:text-gray-400">{subtitle}</p> : null}
        </DialogHeader>
        {body}
        {footerNode}
      </DialogContent>
    </Dialog>
  )
}
