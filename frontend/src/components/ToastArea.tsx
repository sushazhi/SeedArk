import { useTranslation } from 'react-i18next'
import { X } from 'lucide-react'
import { Toaster, useSonner } from 'sonner'
import { toast } from '@/lib/toast'

/**
 * 通知层：Sonner 的 Toaster 加上「一键清除错误」。
 *
 * 批量操作或接口异常时，错误 toast 往往一次来一串，只能逐条等自动消失或逐条划掉。
 * 这里在通知栈上方挂一个汇总按钮，只清掉 error 类型，保留成功、警告等其它反馈；
 * 按钮出现时整栈下移，由 CSS 变量 --tm-toast-clear-offset 统一控制间距。
 */
export function ToastArea() {
  const { t } = useTranslation()
  const { toasts } = useSonner()
  // delete 表示已进入退场动画，不再计入，避免按钮上的条数短暂多 1
  const errorIds = toasts.filter((item) => item.type === 'error' && !item.delete).map((item) => item.id)
  const hasErrors = errorIds.length > 0

  return (
    <div className="tm-toast-area" data-has-errors={hasErrors ? 'true' : 'false'}>
      {hasErrors && (
        <button
          type="button"
          className="tm-toast-clear"
          onClick={() => errorIds.forEach((id) => toast.dismiss(id))}
          aria-label={t('toast.clearErrorsLabel', { count: errorIds.length })}
        >
          <X size={14} strokeWidth={2.5} aria-hidden="true" />
          <span>{t('toast.clearErrors', { count: errorIds.length })}</span>
        </button>
      )}
      {/* Toaster 必须挂在 .tm-shell 之外：shell 是 z-index:1 的层叠上下文，
          弹窗遮罩是 body 级 z-50 portal，留在 shell 里所有 toast 都会被弹窗盖住（如复制反馈） */}
      <Toaster
        position="top-center"
        offset={{ top: 'calc(var(--pad-top) + 8px + var(--tm-toast-clear-offset))' }}
        mobileOffset={{ top: 'calc(var(--pad-top) + 8px + var(--tm-toast-clear-offset))' }}
        toastOptions={{ classNames: { toast: 'tm-toast' } }}
      />
    </div>
  )
}
