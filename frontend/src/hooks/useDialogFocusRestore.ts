import { useRef } from 'react'

/**
 * 弹窗与抽屉几乎都由外部 state 打开（没有 DialogTrigger），Radix 找不到「返还焦点」的目标，
 * 关闭后焦点会落到 body——键盘用户等于被扔回页面开头，得重新 Tab 一圈才能回到原按钮。
 * 这里在打开时记住当时的焦点，关闭时还回去；目标已被卸载则交回 Radix 的默认处理。
 */
export function useDialogFocusRestore() {
  const targetRef = useRef<HTMLElement | null>(null)

  const onOpenAutoFocus = () => {
    const el = document.activeElement
    targetRef.current = el instanceof HTMLElement && el !== document.body ? el : null
  }

  const onCloseAutoFocus = (event: Event) => {
    const el = targetRef.current
    targetRef.current = null
    if (!el || !el.isConnected) return
    event.preventDefault()
    el.focus({ preventScroll: true })
  }

  return { onOpenAutoFocus, onCloseAutoFocus }
}