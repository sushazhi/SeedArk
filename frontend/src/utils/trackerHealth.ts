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
 * 它的失败不能算作故障，否则侧栏天天误报。停止的种子一个都不宣告，于是保留全部
 * tracker —— 否则下载器重启后健康度列表会瞬间清空。
 */
export function usedTrackers(t: Torrent): TrackerStat[] {
  const stats = t.trackerStats ?? []
  if (stats.length === 0) return stats
  const anyAnnounced = stats.some(hasAnnounced)
  return anyAnnounced ? stats.filter(hasAnnounced) : stats
}

// 严重度排序：主机级 > 被拒 > 种子级。主机级意味着整站不可达，影响面最大；
// 种子级（站点已删种）只关乎这一个种子，最轻。
const FAILURE_RANK: Record<TrackerFailure, number> = { ok: 0, torrent: 1, rejected: 2, tracker: 3 }

/** 该种子内最严重的 tracker 故障（供侧栏站点行标点） */
export function worstFailure(t: Torrent): TrackerFailure {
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

export interface ComputedHealth {
  list: TrackerHealth[]
  /** 计时记忆是否有变化（由调用方负责落盘） */
  dirty: boolean
}

/**
 * 聚合全库 tracker 健康度。
 *
 * `firstFailing` 由调用方持有并持久化：它记住「第一次看到这个 host 失败」的时刻。
 * 必须持久化，因为重宣告会刷新 lastAnnounceTime——若每次都用它算「已持续多久」，
 * 计时会被反复清零，一个长期挂掉的站点永远升不到 down。
 *
 * 注意：本函数会**就地**更新 `firstFailing`（remember / forget），这是刻意为之：
 * 记忆是跨调用的状态，返回值用 dirty 告知是否需要落盘。
 */
export function computeTrackerHealth(torrents: Torrent[], firstFailing: Map<string, number>): ComputedHealth {
  const byHost = new Map<
    string,
    { count: number; announced: number; failing: number; rejected: number; torrentLevel: number; since: number; result: string }
  >()

  for (const t of torrents) {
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
        // 失败时间：优先 announce 时间；qBittorrent 不给成功时间戳，
        // 失败时后端填的是种子活动时间，仍然合理
        const at = ts.lastAnnounceTime || t.activityDate || Math.floor(Date.now() / 1000)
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

  // 已经没有任何种子在用的 host：没有正在发生的故障要计时，直接忘掉。
  // 空列表时不清（那是「还没拉到数据」，不是「没有 tracker」）。
  let dirty = false
  if (torrents.length > 0) {
    for (const host of [...firstFailing.keys()]) {
      if (!byHost.has(host)) {
        firstFailing.delete(host)
        dirty = true
      }
    }
  }

  const now = Math.floor(Date.now() / 1000)
  const list: TrackerHealth[] = [...byHost.entries()]
    .map(([host, h]) => {
      const allFailing = h.announced > 0 && h.failing === h.announced
      if (allFailing) {
        const cur = firstFailing.get(host)
        if (cur == null || h.since < cur) {
          firstFailing.set(host, h.since)
          dirty = true
        }
      } else if (firstFailing.delete(host)) {
        dirty = true
      }
      const since = Math.min(h.since, firstFailing.get(host) ?? Infinity)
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

/** 受影响种子：按 host 反查（用「真在用的 tracker」口径，与健康度一致） */
export function affectedByHost(torrents: Torrent[]): Map<string, number[]> {
  const map = new Map<string, number[]>()
  for (const t of torrents) {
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