import { useEffect, useMemo } from 'react'
import type { Torrent } from '@/types'
import {
  affectedByHost,
  computeTrackerHealth,
  type TrackerHealth,
} from '@/utils/trackerHealth'

// tracker 健康度的 React 层：只负责「记忆的持久化」与「派生结果的缓存」，
// 判定与聚合全在 utils/trackerHealth（纯函数，可单测）。

// 「第一次看到这个 host 失败」的记忆（localStorage 持久化，理由见 utils/trackerHealth）
const TRKFAIL_KEY = 'tm-trkfail'
const firstFailing = new Map<string, number>(loadFirstFailing())

function loadFirstFailing(): Array<[string, number]> {
  try {
    const raw = localStorage.getItem(TRKFAIL_KEY)
    if (!raw) return []
    const arr = JSON.parse(raw) as Array<[string, number]>
    return Array.isArray(arr) ? arr.filter((x) => Array.isArray(x) && typeof x[0] === 'string') : []
  } catch {
    return []
  }
}

function saveFirstFailing() {
  try {
    localStorage.setItem(TRKFAIL_KEY, JSON.stringify([...firstFailing]))
  } catch {
    // 隐私模式 / 配额满：健康度只是提示，存储失败不影响功能
  }
}

/**
 * 全库 tracker 健康度。派生自完整种子列表（不是筛选后的），
 * 否则「筛掉之后告警就消失」——那正是最需要看到它的时候。
 */
export function useTrackerHealth(torrents: Torrent[]) {
  const computed = useMemo(() => computeTrackerHealth(torrents, firstFailing), [torrents])

  // 计时记忆的落盘放在渲染之后：render 期间写 localStorage 在 StrictMode 下会写两遍
  useEffect(() => {
    if (computed.dirty) saveFirstFailing()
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
// 键是 `host@故障起始时刻`：同一次故障丢一次就够，下次新故障会重新出现。
// 若只按 host 记「已读」，一个站第二次挂掉就再也不提醒了。

const DISMISS_KEY = 'tm-trkdismiss'

export function loadDismissed(): Set<string> {
  try {
    const raw = localStorage.getItem(DISMISS_KEY)
    if (!raw) return new Set()
    const arr = JSON.parse(raw) as string[]
    return new Set(Array.isArray(arr) ? arr.filter((x) => typeof x === 'string') : [])
  } catch {
    return new Set()
  }
}

export function saveDismissed(set: Set<string>) {
  try {
    localStorage.setItem(DISMISS_KEY, JSON.stringify([...set]))
  } catch {
    // 同上：只是提示，不影响功能
  }
}

/** 一次故障的稳定标识：host + 起始时刻 */
export function dismissalKey(h: TrackerHealth): string {
  return `${h.host}@${Math.floor(h.since)}`
}