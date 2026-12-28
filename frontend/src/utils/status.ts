import type { ElementType } from 'react'
import { Clock, CloudDownload, Download, PauseCircle, RotateCcw, ShieldAlert, Upload } from 'lucide-react'
import type { Torrent } from '@/types'

/**
 * Transmission 状态码 → 图标 / 文案键 / 语义色，全站唯一来源。
 *
 * 色值只在 styles/index.css 的 --color-status-* 里定义，这里只引用变量名。
 * 状态色跨主题恒定，不跟随品牌主题变化——同一种颜色在任何主题下都只代表一种状态。
 * 消费方一律走 style/CSS 变量，不要再来一份十六进制副本。
 */
export const STATUS_META: Record<number, { icon: ElementType; label: string; color: string }> = {
  0: { icon: PauseCircle, label: 'status.0', color: 'var(--color-status-stopped)' },
  1: { icon: RotateCcw, label: 'status.1', color: 'var(--color-status-verifying)' },
  2: { icon: RotateCcw, label: 'status.2', color: 'var(--color-status-verifying)' },
  3: { icon: CloudDownload, label: 'status.3', color: 'var(--color-status-queued-down)' },
  4: { icon: Download, label: 'status.4', color: 'var(--color-status-downloading)' },
  5: { icon: Clock, label: 'status.5', color: 'var(--color-status-queued-seed)' },
  6: { icon: Upload, label: 'status.6', color: 'var(--color-status-seeding)' },
  7: { icon: ShieldAlert, label: 'status.7', color: 'var(--color-status-isolated)' },
}

const FALLBACK = STATUS_META[0]

export const statusMeta = (status: number) => STATUS_META[status] ?? FALLBACK

/** tracker 级错误码：1=警告，2=连接失败（Transmission 枚举，qBittorrent 回填同为 2）；3=本地硬错误 */
const isTrackerLevelError = (code: number) => code === 1 || code === 2

/**
 * 是否存在需要展示与告警的活动错误。
 * 暂停/停止（status=0）的种子不再 announce，tracker 级错误只是暂停前残留的陈旧状态，
 * 不覆盖「已暂停」；本地硬错误（文件缺失等）暂停后仍是真问题，继续显示为错误。
 */
export const hasActiveError = (t: Torrent) =>
  t.error > 0 && !(t.status === 0 && isTrackerLevelError(t.error))

/** Tracker 警告（error=1）：展示与筛选仍归入异常，但语义上不是硬错误 */
export const isTrackerWarning = (t: Torrent) => hasActiveError(t) && t.error === 1

/** 警告优先于状态码，但用黄色警告色；硬错误仍用红色 */
export const statusColor = (t: Torrent) =>
  isTrackerWarning(t)
    ? 'var(--color-status-warning)'
    : hasActiveError(t)
      ? 'var(--color-status-error)'
      : statusMeta(t.status).color

export const statusLabelKey = (t: Torrent) =>
  isTrackerWarning(t) ? 'status.warning' : hasActiveError(t) ? 'status.error' : statusMeta(t.status).label

/** 只让真正在干活的态脉冲：排队和等待是静止的，全脉冲等于没有重点 */
export const statusPulses = (t: Torrent) => !hasActiveError(t) && (t.status === 2 || t.status === 4)
