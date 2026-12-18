import { useEffect, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { useTorrentActions } from '@/hooks/useTorrentActions'
import { useAppStore } from '@/stores/appStore'
import { confirm } from '@/lib/confirm'

// 键盘快捷键：Delete 删除 / Space 开始暂停 / Ctrl+A 全选（当前过滤结果）/ Esc 取消选择 / N 添加 / / 聚焦搜索
export function useKeyboardShortcuts({ onAdd, onSelectAll }: {
  onAdd: () => void
  onSelectAll?: () => void
}) {
  const actions = useTorrentActions()
  const { t } = useTranslation()
  // 回调与 actions/t 每次渲染都是新对象：放 ref 里，全局监听只绑定一次，
  // 避免 WebSocket 每次刷新列表都反复解绑/重绑 window keydown。
  const onAddRef = useRef(onAdd)
  const onSelectAllRef = useRef(onSelectAll)
  const actionsRef = useRef(actions)
  const tRef = useRef(t)
  onAddRef.current = onAdd
  onSelectAllRef.current = onSelectAll
  actionsRef.current = actions
  tRef.current = t

  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return
      const target = e.target instanceof Element ? e.target : null
      // 弹窗/菜单打开时把按键完全交给浮层自身（Radix 的 Esc、方向键、按钮 Space）
      if (target?.closest('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"], [role="combobox"]')) {
        return
      }
      // 输入框、下拉框内不拦截
      if (
        target?.closest('input, textarea, select, [contenteditable="true"], [contenteditable=""]')
      ) {
        return
      }
      // 焦点在按钮/链接/开关上时，Space/Enter 属于控件本身，不能抢来暂停种子
      const interactive = target?.closest(
        'button, a[href], summary, [role="button"], [role="checkbox"], [role="switch"], [role="tab"], [role="option"], [role="menuitem"]',
      )
      const { selectedIds, torrents, clearSelection, selectAll } = useAppStore.getState()
      const isCtrl = e.ctrlKey || e.metaKey

      if (interactive && (e.key === ' ' || e.key === 'Enter')) return

      if (isCtrl && e.key.toLowerCase() === 'a') {
        e.preventDefault()
        if (onSelectAllRef.current) onSelectAllRef.current()
        else selectAll()
        return
      }
      // 字体大小调节：Ctrl+= / Ctrl+-
      if (isCtrl && (e.key === '=' || e.key === '+')) {
        e.preventDefault()
        const { fontSize, setFontSize } = useAppStore.getState()
        setFontSize(Math.min(20, fontSize + 1))
        return
      }
      if (isCtrl && e.key === '-') {
        e.preventDefault()
        const { fontSize, setFontSize } = useAppStore.getState()
        setFontSize(Math.max(12, fontSize - 1))
        return
      }
      if (e.key === 'Escape') {
        clearSelection()
        return
      }
      if (e.key === 'Delete' || e.key === 'Backspace') {
        if (selectedIds.length > 0) {
          e.preventDefault()
          void confirm({
            title: tRef.current('confirm.removeTitle'),
            content: tRef.current('confirm.removeContent'),
            danger: true,
          }).then((ok) => {
            if (ok) void actionsRef.current.remove(selectedIds)
          })
        }
        return
      }
      if (e.key === ' ') {
        if (selectedIds.length > 0) {
          e.preventDefault()
          const anyActive = selectedIds.some((id) => {
            const t2 = torrents.find((x) => x.id === id)
            return t2 && (t2.status === 4 || t2.status === 6)
          })
          if (anyActive) void actionsRef.current.stop(selectedIds)
          else void actionsRef.current.start(selectedIds)
        }
        return
      }
      if (e.key.toLowerCase() === 'n' && !e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey) {
        onAddRef.current()
        return
      }
      if (e.key === '/' && !e.ctrlKey && !e.metaKey) {
        e.preventDefault()
        document.getElementById('search-input')?.focus()
        return
      }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  }, [])
}
