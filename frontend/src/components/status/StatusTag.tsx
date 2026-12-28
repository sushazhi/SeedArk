import { useTranslation } from 'react-i18next'
import type { Torrent } from '@/types'
import { hasActiveError, isTrackerWarning, statusColor, statusLabelKey, statusPulses } from '@/utils/status'
import { cn, cssVars } from '@/lib/utils'
import { translateError } from '@/utils/errorText'

// 状态标签（错误优先显示）：浅色玻璃胶囊 + 色点 + 高对比着色文字。
// 色只从 utils/status 来；底、描边与字色由 --status 现算，对比度仍达标，
// 不回到整块高饱和色底。错误提示仍走 title，脉冲只保留给真正在干活的态。
export function StatusTag({ torrent }: { torrent: Torrent }) {
  const { t } = useTranslation()
  const error = hasActiveError(torrent)
  const warning = isTrackerWarning(torrent)
  return (
    <span
      className="tm-status"
      style={cssVars({ '--status': statusColor(torrent) })}
      title={error ? translateError(torrent.errorString, t, torrent.error) || undefined : undefined}
    >
      <span
        className={cn('tm-status-dot', statusPulses(torrent) && 'animate-pulse')}
        style={{ backgroundColor: statusColor(torrent) }}
        aria-hidden
      />
      <span className={cn('tm-status-text', warning ? 'tm-status-text--warning' : error && 'tm-status-text--error')}>
        {t(statusLabelKey(torrent))}
      </span>
    </span>
  )
}

// 纯文本状态
export function StatusText({ torrent }: { torrent: Torrent }) {
  const { t } = useTranslation()
  return t(statusLabelKey(torrent))
}
