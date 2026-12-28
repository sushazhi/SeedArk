// 低频批量弹窗的统一按需加载入口。
// 之前 App 已把 ToolsDialogs 标成 dynamic import，但 TopBar / 表格 / 网格仍静态引入同名模块，
// 整块代码因此留在首屏主包（构建报 INEFFECTIVE_DYNAMIC_IMPORT）。这里把导入全部改成 lazy，
// 并统一用 DeferredDialog 控制挂载时机。
import { lazy, Suspense, type ReactNode } from 'react'
import { useEverOpened } from '@/hooks/useEverOpened'

const load = () => import('@/components/ToolsDialogs')

export const LazyBatchCleanDialog = lazy(() => load().then((m) => ({ default: m.BatchCleanDialog })))
export const LazyBatchLimitDialog = lazy(() => load().then((m) => ({ default: m.BatchLimitDialog })))
export const LazyBatchMoveDialog = lazy(() => load().then((m) => ({ default: m.BatchMoveDialog })))
export const LazyRemoveTorrentDialog = lazy(() => load().then((m) => ({ default: m.RemoveTorrentDialog })))
export const LazyReplaceTrackerDialog = lazy(() => load().then((m) => ({ default: m.ReplaceTrackerDialog })))

/** 首次打开才挂载子节点；关闭后保留挂载以播放退出动画。 */
export function DeferredDialog({ open, children }: { open: boolean; children: ReactNode }) {
  const mounted = useEverOpened(open)
  if (!mounted) return null
  return <Suspense fallback={null}>{children}</Suspense>
}