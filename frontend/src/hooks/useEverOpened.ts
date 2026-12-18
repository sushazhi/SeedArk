import { useEffect, useState } from 'react'

// 弹窗打开过一次后保持挂载：关闭时仍能播放退出动画，也避免每次开关都重建表单状态。
// 配合 lazy 组件使用时，未打开前完全不渲染，chunk 也就不会被拉取。
export function useEverOpened(open: boolean) {
  const [opened, setOpened] = useState(false)
  useEffect(() => {
    if (open) setOpened(true)
  }, [open])
  return opened
}