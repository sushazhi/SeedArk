// tablist 的 roving tabindex 键盘换算：只把方向键/Home/End 映射成目标索引，
// 焦点与选中状态由调用方负责，避免每个 tablist 各写一份键位判断。
export type RovingOrientation = 'vertical' | 'horizontal'

export function rovingTargetIndex(
  key: string,
  index: number,
  count: number,
  orientation: RovingOrientation,
): number | null {
  if (count <= 1) return null
  const nextKey = orientation === 'vertical' ? 'ArrowDown' : 'ArrowRight'
  const prevKey = orientation === 'vertical' ? 'ArrowUp' : 'ArrowLeft'
  if (key === nextKey) return (index + 1) % count
  if (key === prevKey) return (index - 1 + count) % count
  if (key === 'Home') return 0
  if (key === 'End') return count - 1
  return null
}