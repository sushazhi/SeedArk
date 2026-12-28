import { cn } from '@/lib/utils'
import { formatPercent } from '@/utils/format'

interface Props {
  /** 进度 0~1 */
  value: number
  error?: boolean
  warning?: boolean
  className?: string
}

/**
 * 进度条：细轨道 + 独立等宽百分比数字。
 *
 * 填充走 transform: scaleX()（GPU 合成，不触发布局），而不是 width —— 列表里
 * 每张卡片都在 WebSocket 推流下持续变化，width 过渡每帧都会引发 layout + paint。
 * 完成态（value >= 1）压淡填充、数字转中性灰；错误态保留语义红、不加外发光；
 * 0% 仍保留细轨道。
 */
export function ProgressBar({ value, error, warning, className }: Props) {
  const clamped = Math.min(1, Math.max(0, value))
  const done = clamped >= 1
  const label = formatPercent(clamped, 0)
  return (
    <div
      className={cn(
        'tm-progress',
        done && 'tm-progress--done',
        error && 'tm-progress--error',
        warning && 'tm-progress--warning',
        className,
      )}
      role="progressbar"
      aria-valuenow={Math.round(clamped * 100)}
      aria-valuemin={0}
      aria-valuemax={100}
    >
      <div className="tm-progress-track">
        <div
          className={cn(
            'tm-progress-fill',
            done && 'tm-progress-fill--done',
            error && 'tm-progress-fill--error',
            warning && 'tm-progress-fill--warning',
          )}
          style={{ transform: `scaleX(${clamped})` }}
        />
      </div>
      <span className="tm-progress-label">{label}</span>
    </div>
  )
}
