import type { Torrent, TrackerStat } from '@/types'
import { siteLabel } from './siteAlias'

// tracker 健康度（纯逻辑，无 React、无 DOM）。React 层见 hooks/useTrackerHealth。
//
// 目的不是「显示一个红点」，而是把「这个站连不上」拆成三种处置完全不同的情况：
//
//   ok        已宣告且成功
//   rejected  客户端被拒（白名单 / 被封 / UA 不受支持）→ 换客户端标识或找管理员
//   torrent   种子级失败（未注册 / 找不到种子）→ 这是「站点已删种」，该退役种子
//   tracker   主机级失败（超时 / DNS / 5xx）→ 等，或换 announce 域
//
// 混成一个红点等于没有信息量，所以分类是做这件事的前提。

export type TrackerFailure = 'ok' | 'tracker' | 'torrent' | 'rejected'

/** 判定某 tracker 曾经尝试过宣告（qBittorrent 的成功态不给时间戳，只能看状态码） */
export function hasAnnounced(ts: TrackerStat): boolean {
  return (ts.announceState ?? 0) > 0 || (ts.lastAnnounceTime ?? 0) > 0
}

/** 失败归类：只对「尝试过且未成功」的 tracker 有意义 */
export function classifyAnnounce(ts: TrackerStat): TrackerFailure {
  if (!hasAnnounced(ts) || ts.lastAnnounceSucceeded) return 'ok'
  const r = (ts.lastAnnounceResult ?? '').toLowerCase()
  if (/whitelist|banned|client.*(reject|not allowed|unsupported)|user.?agent|banned client/.test(r)) {
    return 'rejected'
  }
  if (/unregistered|not registered|not found|not exist|unknown torrent|torrent not found|no such torrent/.test(r)) {
    return 'torrent'
  }
  return 'tracker'
}

/**
 * 一个种子「真在用」的 tracker。
 * 一个 tracker 从没宣告过、而同种的兄弟 tracker 宣告过，它只是备用域，从没被需要过；
 * 它的失败不能算作故障，否则侧栏天天误报。
 * 暂停/停止的种子由调用方先用 trackerActive 过滤，不进入聚合。
 */
export function usedTrackers(t: Torrent): TrackerStat[] {
  const stats = t.trackerStats ?? []
  if (stats.length === 0) return stats
  const anyAnnounced = stats.some(hasAnnounced)
  return anyAnnounced ? stats.filter(hasAnnounced) : stats
}

/**
 * 该种子当前是否会向 tracker 宣告。
 * 暂停/停止（status 0）的种子不再宣告，trackerStats 里保留的只是暂停前（含
 * Transmission 停止时的 stopped 收尾宣告）的最后结果，不能当成站点正在故障来统计。
 * 与后端 models.TrackerActive / ActiveError 的暂停口径保持一致。
 */
export function trackerActive(t: Torrent): boolean {
  return t.status !== 0
}

// 严重度排序：主机级 > 被拒 > 种子级。主机级意味着整站不可达，影响面最大；
// 种子级（站点已删种）只关乎这一个种子，最轻。
const FAILURE_RANK: Record<TrackerFailure, number> = { ok: 0, torrent: 1, rejected: 2, tracker: 3 }

/** 该种子内最严重的 tracker 故障（供侧栏站点行标点）；暂停的种子不计 */
export function worstFailure(t: Torrent): TrackerFailure {
  if (!trackerActive(t)) return 'ok'
  let worst: TrackerFailure = 'ok'
  for (const ts of usedTrackers(t)) {
    const c = classifyAnnounce(ts)
    if (FAILURE_RANK[c] > FAILURE_RANK[worst]) worst = c
    if (worst === 'tracker') return worst
  }
  return worst
}

export interface TrackerHealth {
  host: string
  /** 展示名（站点别名表命中则用品牌名） */
  label: string
  /** 用到该 host 的种子数 */
  count: number
  announced: number
  failing: number
  rejected: number
  /** 种子级失败的个数（站点已删种） */
  torrentLevel: number
  state: 'ok' | 'issues' | 'down' | 'rejected'
  /** 首次看到失败的时刻（epoch 秒）；重宣告不会重置它 */
  since: number
  /** 代表性错误原文（已截断） */
  result: string
}

// 只有「宣告过的全在失败」且持续超过这个时长才升级为 down。
// 单次宣告失败太常见（站点例行维护、临时 5xx），不做时间防抖就会天天报警。
export const DOWN_AFTER_S = 10 * 60

export function hostOf(announce: string, fallback: string): string {
  const raw = announce || fallback || ''
  if (!raw) return ''
  try {
    return new URL(raw.includes('://') ? raw : `http://${raw}`).hostname
  } catch {
    return raw
  }
}

function shortResult(r: string): string {
  const s = (r ?? '').replace(/^Tracker gave (an? )?/i, '').replace(/\s*\(.*\)$/, '').trim()
  return s.length > 28 ? `${s.slice(0, 27)}…` : s
}

export interface FailureMemoryEntry {
  /** 本轮连续故障首次被确认的时刻（epoch 秒） */
  since: number
  /** 最近一次确认该 host 仍全员失败的观察时刻（epoch 秒） */
  seenAt: number
}

/** 失败记忆超过该时长未被确认即视为陈旧（页面关闭期间 tracker 可能已恢复并再次失败） */
export const FAILURE_MEMORY_STALE_S = 90

/** 刷新失败记忆的最小间隔：避免每次列表更新都写一次 localStorage */
const SEE_N_UPDATE_INTERVAL_S = 5

export interface ComputedHealth {
  list: TrackerHealth[]
  /** 计时记忆是否有变化（由调用方负责落盘） */
  dirty: boolean
}

/**
 * 聚合全库 tracker 健康度。
 *
 * `memory` 由调用方持有并持久化，记录「本轮连续故障」首次被确认的时刻：
 * 重宣告会刷新 lastAnnounceTime，若每次都用它算「已持续多久」，计时会被反复清零，
 * 一个长期挂掉的站点永远升不到 down；所以同一轮持续故障内要沿用首次观察时间。
 *
 * 但记忆只在「当前快照仍全员失败」且「最近仍在刷新周期内确认过（seenAt 足够新）」时才可信：
 * - 当前快照该 host 不再全员失败（恢复 / 部分成功）→ 立即删除，下次故障重新计时；
 * - 页面关闭期间从未确认过（seenAt 陈旧）→ 丢弃，只用当前快照的时间，避免把历史故障的
 *   起始时间带入新的故障里（表现为刚重开就显示「已连续数小时」）。
 *
 * 注意：本函数会**就地**更新 `memory`，返回值用 dirty 告知是否需要落盘。
 *
 * 暂停/停止（status 0）的种子不参与聚合：它们不再宣告，trackerStats 里的失败
 * 只是暂停前的残留，计入会让站点一直标红/告警。
 */
export function computeTrackerHealth(
  torrents: Torrent[],
  memory: Map<string, FailureMemoryEntry>,
  nowSec?: number,
): ComputedHealth {
  const now = nowSec ?? Math.floor(Date.now() / 1000)
  const byHost = new Map<
    string,
    { count: number; announced: number; failing: number; rejected: number; torrentLevel: number; since: number; result: string }
  >()

  for (const t of torrents) {
    if (!trackerActive(t)) continue
    const seen = new Set<string>()
    for (const ts of usedTrackers(t)) {
      const host = hostOf(ts.announce, ts.host)
      if (!host || seen.has(host)) continue
      seen.add(host)
      const h = byHost.get(host) ?? {
        count: 0,
        announced: 0,
        failing: 0,
        rejected: 0,
        torrentLevel: 0,
        since: Infinity,
        result: '',
      }
      h.count++
      if (hasAnnounced(ts)) h.announced++
      const c = classifyAnnounce(ts)
      if (c === 'tracker' || c === 'rejected') {
        h.failing++
        if (c === 'rejected') h.rejected++
        // 失败时间：优先 announce 时间；qBittorrent 不返回 announcement 时间戳，
        // 后端兜底填的是种子活动/添加时间并标记 estimated——该时间可能远早于本次
        // 故障，拿它当起点会让刚失败就显示成「已连续数小时」。这类只能以当前观察
        // 时刻为快照起点，连续计时交给 memory 保留首次观察时间。
        const at = ts.lastAnnounceTimeEstimated ? now : ts.lastAnnounceTime || t.activityDate || now
        h.since = Math.min(h.since, at)
        if (ts.lastScrapeTime && !ts.lastScrapeSucceeded) h.since = Math.min(h.since, ts.lastScrapeTime)
        h.result = h.result || ts.lastAnnounceResult
      } else if (c === 'torrent') {
        h.torrentLevel++
        h.result = h.result || ts.lastAnnounceResult
      }
      byHost.set(host, h)
    }
  }

  // 已经不再「全员失败」的 host（恢复 / 部分成功 / 已无任何种子在用）：
  // 没有正在持续的故障要计时，直接忘掉记忆。空列表时不清（那是「还没拉到数据」）。
  let dirty = false
  const allFailingHosts = new Set<string>()
  for (const [host, h] of byHost) {
    if (h.announced > 0 && h.failing === h.announced) allFailingHosts.add(host)
  }
  if (torrents.length > 0) {
    for (const host of [...memory.keys()]) {
      if (!allFailingHosts.has(host)) {
        memory.delete(host)
        dirty = true
      }
    }
  }

  const list: TrackerHealth[] = [...byHost.entries()]
    .map(([host, h]) => {
      const allFailing = h.announced > 0 && h.failing === h.announced
      let since = h.since
      if (allFailing) {
        const cur = memory.get(host)
        const fresh = cur != null && now - cur.seenAt <= FAILURE_MEMORY_STALE_S
        // 本轮故障起点只取当前快照与仍在有效期内的记忆中的最早值，
        // 绝不跨会话带回历史最小值（那会让旧故障时长直接判成 down）
        const first = fresh && cur ? Math.min(cur.since, h.since) : h.since
        since = first
        if (!fresh || !cur || cur.since !== first || now - cur.seenAt >= SEE_N_UPDATE_INTERVAL_S) {
          memory.set(host, { since: first, seenAt: now })
          dirty = true
        }
      }
      let state: TrackerHealth['state'] = 'ok'
      if (h.rejected > 0 && h.rejected === h.announced) state = 'rejected'
      else if (allFailing && now - since >= DOWN_AFTER_S) state = 'down'
      else if (h.failing > 0 || h.torrentLevel > 0) state = 'issues'
      return {
        host,
        label: siteLabel(host),
        count: h.count,
        announced: h.announced,
        failing: h.failing + h.torrentLevel,
        rejected: h.rejected,
        torrentLevel: h.torrentLevel,
        state,
        since: Number.isFinite(since) ? since : now,
        result: shortResult(h.result),
      }
    })
    .sort((a, b) => b.count - a.count || a.label.localeCompare(b.label))

  return { list, dirty }
}

/** 受影响种子：按 host 反查（用「真在用的 tracker」口径，与健康度一致）；暂停的种子不计 */
export function affectedByHost(torrents: Torrent[]): Map<string, number[]> {
  const map = new Map<string, number[]>()
  for (const t of torrents) {
    if (!trackerActive(t)) continue
    const seen = new Set<string>()
    for (const ts of usedTrackers(t)) {
      const host = hostOf(ts.announce, ts.host)
      if (!host || seen.has(host)) continue
      seen.add(host)
      const arr = map.get(host)
      if (arr) arr.push(t.id)
      else map.set(host, [t.id])
    }
  }
  return map
}