import * as React from "react"
import * as DialogPrimitive from "@radix-ui/react-dialog"
import { X } from "lucide-react"
import { useTranslation } from "react-i18next"

import { cn } from "@/lib/utils"
import { useDialogFocusRestore } from "@/hooks/useDialogFocusRestore"

const Dialog = DialogPrimitive.Root

const DialogTrigger = DialogPrimitive.Trigger

const DialogPortal = DialogPrimitive.Portal

const DialogClose = DialogPrimitive.Close

const DialogOverlay = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Overlay>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Overlay>
>(({ className, ...props }, ref) => (
  <DialogPrimitive.Overlay
    ref={ref}
    className={cn(
      "tm-modal-overlay fixed inset-0 z-50 bg-black/35 backdrop-blur-[10px] backdrop-saturate-[.8] data-[state=open]:animate-tm-fade-in data-[state=closed]:animate-tm-fade-out",
      className
    )}
    {...props}
  />
))
DialogOverlay.displayName = DialogPrimitive.Overlay.displayName

const DialogContent = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Content>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Content>
>(({ className, children, onOpenAutoFocus, onCloseAutoFocus, ...props }, ref) => {
  const { t } = useTranslation()
  // 弹窗由外部 state 控制时 Radix 不会返还焦点，这里自己还回触发按钮
  const restoreFocus = useDialogFocusRestore()
  return (
  <DialogPortal>
    <DialogOverlay />
    {/* flex 容器 + my-auto：内容超高时顶部对齐可滚动，否则垂直居中。
        注意：radix 的滚动锁（RemoveScroll）只放行弹窗内容 shard 内部的滚动——它会在
        文档级 wheel/touchmove 上 preventDefault，凡是滚动结果落在这个外层容器上的手势
        一律无效（默认事件被拦，scrollTop 一动不动）。所以「内容比视口高」的弹窗必须
        自己在 DialogContent 里封顶并内部滚动（flex flex-col + max-h-[...] +
        滚动区 flex-1 min-h-0 overflow-y-auto），不能指望这个容器的 overflow-y-auto。 */}
    <div className="pointer-events-none fixed inset-0 z-50 flex justify-center overflow-y-auto p-4 sm:p-6">
      <DialogPrimitive.Content
        ref={ref}
        className={cn(
          "pointer-events-auto relative z-50 grid grid-cols-[minmax(0,1fr)] w-full max-w-lg my-auto gap-4 tm-dialog glass-panel-strong rounded-panel p-6 data-[state=open]:animate-tm-modal-in data-[state=closed]:animate-tm-modal-out",
          className
        )}
        {...props}
        onOpenAutoFocus={(e) => {
          restoreFocus.onOpenAutoFocus()
          onOpenAutoFocus?.(e)
        }}
        onCloseAutoFocus={(e) => {
          restoreFocus.onCloseAutoFocus(e)
          onCloseAutoFocus?.(e)
        }}
      >
      {children}
      {/* 内联定位兜底：部分 WebView 触屏端 .tm-hug 的 position:relative 会压过 absolute 工具类 */}
      <DialogPrimitive.Close
        style={{ position: 'absolute', right: '1rem', top: '1rem' }}
        className="absolute right-4 top-4 tm-hug flex h-9 w-9 items-center justify-center rounded-full opacity-70 ring-offset-background transition-opacity hover:opacity-100 focus:outline-none focus:ring-2 focus:ring-ring focus:ring-offset-2 disabled:pointer-events-none data-[state=open]:bg-accent data-[state=open]:text-muted-foreground"
      >
        <X className="h-4 w-4" />
        <span className="sr-only">{t('common.close')}</span>
      </DialogPrimitive.Close>
      </DialogPrimitive.Content>
    </div>
  </DialogPortal>
  )
})
DialogContent.displayName = DialogPrimitive.Content.displayName

const DialogHeader = ({
  className,
  ...props
}: React.HTMLAttributes<HTMLDivElement>) => (
  <div
    className={cn(
      "flex flex-col space-y-1.5 text-center sm:text-left",
      className
    )}
    {...props}
  />
)
DialogHeader.displayName = "DialogHeader"

const DialogFooter = ({
  className,
  ...props
}: React.HTMLAttributes<HTMLDivElement>) => (
  <div
    className={cn(
      "flex flex-col-reverse sm:flex-row sm:justify-end sm:space-x-2",
      className
    )}
    {...props}
  />
)
DialogFooter.displayName = "DialogFooter"

const DialogTitle = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Title>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Title>
>(({ className, ...props }, ref) => (
  <DialogPrimitive.Title
    ref={ref}
    className={cn(
      "text-title2 font-semibold leading-none tracking-tight",
      className
    )}
    {...props}
  />
))
DialogTitle.displayName = DialogPrimitive.Title.displayName

const DialogDescription = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Description>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Description>
>(({ className, ...props }, ref) => (
  <DialogPrimitive.Description
    ref={ref}
    className={cn("text-body text-muted-foreground", className)}
    {...props}
  />
))
DialogDescription.displayName = DialogPrimitive.Description.displayName

export {
  Dialog,
  DialogPortal,
  DialogOverlay,
  DialogTrigger,
  DialogClose,
  DialogContent,
  DialogHeader,
  DialogFooter,
  DialogTitle,
  DialogDescription,
}
