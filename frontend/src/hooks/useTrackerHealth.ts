import { useEffect, useMemo } from 'react'
import type { Torrent } from '@/types'
import {
  affectedByHost,
  computeTrackerHealth,
  type FailureMemoryEntry,
  type TrackerHealth,
} from '@/utils/trackerHealth'

// tracker 健康度的 React 层：只负责「记忆的持久化」与「派生结果的缓存」，
// 判定与聚合全在 utils/trackerHealth（纯函数，可单测）。

// 「本轮连续故障首次被确认」的记忆（localStorage 持久化，理由见 utils/trackerHealth）。
// 新格式：{ [host]: { since, seenAt } }；旧版 [host, since] 数组存的是历史最小时间戳，
// 会把旧故障时长带进新故障，加载时直接忽略。
const TRKFAIL_KEY = 'tm-trkfail'
const failureMemory = new Map<string, FailureMemoryEntry>(loadFailureMemory())

function loadFailureMemory(): Array<[string, FailureMemoryEntry]> {
  try {
    const raw = localStorage.getItem(TRKFAIL_KEY)
    if (!raw) return []
    const parsed = JSON.parse(raw) as unknown
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return []
    const out: Array<[string, FailureMemoryEntry]> = []
    for (const [host, value] of Object.entries(parsed as Record<string, unknown>)) {
      const e = value as Partial<FailureMemoryEntry> | null
      if (e && typeof e.since === 'number' && typeof e.seenAt === 'number') {
        out.push([host, { since: e.since, seenAt: e.seenAt }])
      }
    }
    return out
  } catch {
    return []
  }
}

function saveFailureMemory() {
  try {
    localStorage.setItem(TRKFAIL_KEY, JSON.stringify(Object.fromEntries(failureMemory)))
  } catch {
    // 隐私模式 / 配额满：健康度只是提示，存储失败不影响功能
  }
}

/**
 * 全库 tracker 健康度。派生自完整种子列表（不是筛选后的），
 * 否则「筛掉之后告警就消失」——那正是最需要看到它的时候。
 */
export function useTrackerHealth(torrents: Torrent[]) {
  const computed = useMemo(() => computeTrackerHealth(torrents, failureMemory), [torrents])

  // 计时记忆的落盘放在渲染之后：render 期间写 localStorage 在 StrictMode 下会写两遍
  useEffect(() => {
    if (computed.dirty) saveFailureMemory()
  }, [computed])

  const problems = useMemo(
    () => computed.list.filter((h) => h.state === 'down' || h.state === 'rejected'),
    [computed.list],
  )

  const affectedIds = useMemo(() => affectedByHost(torrents), [torrents])

  return { health: computed.list, problems, affectedIds }
}

// ========== 告警的丢弃粒度 ==========
//
// tm-trkdismiss 存 { [host]: dismissedThrough }：dismissedThrough 是关闭时那次故障的起点。
// 当前故障起点 since <= dismissedThrough 视为同一场故障，一直隐藏（重宣告刷新时间也不重现）；
// 恢复后再次失败会产生更晚的 since，于是重新提示。这里不依赖浏览器本地时钟与下载器时钟同步。

const DISMISS_KEY = 'tm-trkdismiss'

export type DismissRecords = Record<string, number>

export function loadDismissed(): DismissRecords {
  try {
    const raw = localStorage.getItem(DISMISS_KEY)
    if (!raw) return {}
    const parsed = JSON.parse(raw) as unknown
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {}
    const out: DismissRecords = {}
    for (const [host, at] of Object.entries(parsed as Record<string, unknown>)) {
      if (typeof at === 'number' && Number.isFinite(at)) out[host] = at
    }
    return out
  } catch {
    return {}
  }
}

export function saveDismissed(records: DismissRecords) {
  try {
    localStorage.setItem(DISMISS_KEY, JSON.stringify(records))
  } catch {
    // 同上：只是提示，不影响功能
  }
}

/** 这场故障是否已被关闭：只有起点晚于关闭记录的「新故障」才重新提醒 */
export function isDismissed(h: TrackerHealth, records: DismissRecords): boolean {
  const through = records[h.host]
  return through != null && Math.floor(h.since) <= through
}