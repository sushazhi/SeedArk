import type { Torrent } from '../types/index.ts'
import { hasActiveError } from './status.ts'
import { siteLabel } from './siteAlias.ts'

/**
 * 种子列表纯排序逻辑（与 React / hook 解耦，便于直接做确定性单测）。
 *
 * 原则：
 * 1. 排序方向只作用于用户选中的 sortField 本身，不再隐式先按状态分组（状态列除外）。
 *    否则点「大小/速度」看到的只是各状态块内部有序，跨块大小乱跳，观感就是没排上。
 * 2. 排序键与单元格展示口径一致：Tracker 按显示的站点别名，ETA/完成时间等显示为「∞/-」
 *    的未知值在升序排末尾（用 Infinity 而非负占位值，比较用 </> 避免 Infinity-Infinity=NaN）。
 * 3. 「队列位置」按真实 queuePosition 排，不再被状态分组打乱，保证拖拽调队列与显示顺序一致。
 */
const torrentCollator = new Intl.Collator(undefined, { numeric: true })

const STATUS_RANK: Record<number, number> = {
  4: 0, // 下载中
  3: 1, // 等待下载
  6: 2, // 做种中
  5: 3, // 等待做种
  1: 4, // 校验中
  2: 5, // 等待校验
  0: 6, // 暂停
}

// 状态优先级权重：下载中 > 等待下载 > 做种中 > 等待做种 > 校验 > 暂停，错误排最后
export function statusRank(t: Torrent): number {
  if (hasActiveError(t)) return 7
  return STATUS_RANK[t.status] ?? 8
}

const STRING_SORT = new Set(['name', 'tracker', 'label', 'downloadDir', 'hashString', 'server', 'error'])

function mainTrackerHost(t: Torrent): string {
  return t.trackerStats?.find((x) => !x.isBackup)?.host ?? t.trackerStats?.[0]?.host ?? ''
}

/** 字符串列排序键（与单元格展示文本口径一致） */
export function sortText(t: Torrent, field: string): string {
  switch (field) {
    case 'name': return t.name ?? ''
    case 'tracker': return siteLabel(mainTrackerHost(t)) || mainTrackerHost(t)
    case 'label': return t.labels?.[0] || ''
    case 'downloadDir': return t.downloadDir || ''
    case 'hashString': return t.hashString || ''
    case 'server': return t.serverName || ''
    case 'error': return hasActiveError(t) ? (t.errorString || '') : ''
    default: return ''
  }
}

export function sortValue(t: Torrent, field: string): number {
  switch (field) {
    case 'size':
      return t.totalSize
    case 'progress':
      return t.percentDone
    case 'status':
      return statusRank(t)
    case 'download':
      return t.rateDownload
    case 'upload':
      return t.rateUpload
    case 'ratio':
      return t.uploadRatio
    case 'secondsSeeding':
      return t.secondsSeeding
    case 'eta':
      // 与 formatEta 一致：<=0 显示为 ∞，升序时放在有限倒计时之后
      return t.eta > 0 ? t.eta : Number.POSITIVE_INFINITY
    case 'peers':
      return t.peersSendingToUs + t.peersGettingFromUs
    case 'uploaded':
      return t.uploadedEver
    case 'downloaded':
      return t.downloadedEver
    case 'added':
      return t.addedDate
    case 'doneDate':
      // 未完成/无完成时间戳在升序时排末尾，不冒充最早完成
      return t.doneDate > 0 ? t.doneDate : Number.POSITIVE_INFINITY
    case 'queuePosition':
      return t.queuePosition
    case 'priority':
      return t.bandwidthPriority ?? 0
    case 'limits':
      // 单元格未限速时显示 ∞
      return t.downloadLimited ? t.downloadLimit : Number.POSITIVE_INFINITY
    case 'fileCount':
      return t.fileCount
    default:
      return 0
  }
}

export function compareTorrents(a: Torrent, b: Torrent, field: string, order: 'asc' | 'desc'): number {
  const direction = order === 'asc' ? 1 : -1

  if (STRING_SORT.has(field)) {
    const cmp = torrentCollator.compare(sortText(a, field), sortText(b, field))
    if (cmp !== 0) return cmp * direction
  } else {
    const ka = sortValue(a, field)
    const kb = sortValue(b, field)
    if (ka !== kb) return (ka < kb ? -1 : 1) * direction
  }

  // 同值次级排序固定按名称升序 + id 兜底：来回切换升降序时同值项不会无规律跳动
  return torrentCollator.compare(a.name ?? '', b.name ?? '') || a.id - b.id
}

export function sortTorrents(list: readonly Torrent[], field: string, order: 'asc' | 'desc'): Torrent[] {
  return list
    .map((torrent, index) => ({ torrent, index }))
    .sort((a, b) => compareTorrents(a.torrent, b.torrent, field, order) || a.index - b.index)
    .map((item) => item.torrent)
}
