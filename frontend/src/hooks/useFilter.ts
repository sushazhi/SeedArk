import { useMemo } from 'react'
import type { FilterOptions, Torrent } from '@/types'
import { matchesParsedSearch, normalizeSearch, parseSearchQuery } from '@/utils/searchQuery'
import { hasActiveError } from '@/utils/status'

const torrentCollator = new Intl.Collator(undefined, { numeric: true })

// 搜索归一化与语法解析在 utils/searchQuery 里：
// 「一个输入框、四种语法」（包含词 / 排除词 / 短语 / 正则）的解析与既有宽松匹配
// 都收敛在一个纯函数模块里，列表、保种台与将来的日志页共用同一套语义。
// 这里只做 re-export，保持既有 import 路径（PTDialog 等）不变。
export { normalizeSearch }

// 状态优先级（多级排序的第一级：下载中 > 做种中 > 暂停等）
const STATUS_RANK: Record<number, number> = {
  4: 0, // 下载中
  3: 1, // 等待下载
  6: 2, // 做种中
  5: 3, // 等待做种
  1: 4, // 校验中
  2: 5, // 等待校验
  0: 6, // 暂停
}

// 状态优先排序权重（错误状态排最后）
export function statusRank(t: Torrent): number {
  if (hasActiveError(t)) return 7
  return STATUS_RANK[t.status] ?? 8
}

// 二级排序字段取值（多级排序的第二级）
export function sortValue(t: Torrent, field: string): number {
  switch (field) {
    case 'name':
      return 0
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
      return t.eta
    case 'peers':
      return t.peersSendingToUs + t.peersGettingFromUs
    case 'uploaded':
      return t.uploadedEver
    case 'downloaded':
      return t.downloadedEver
    case 'added':
      return t.addedDate
    case 'doneDate':
      return t.doneDate
    case 'tracker':
      return 0
    case 'label':
      return 0
    case 'queuePosition':
      return t.queuePosition
    case 'error':
      return t.error
    case 'priority':
      return t.bandwidthPriority ?? 0
    case 'limits':
      return t.downloadLimited ? t.downloadLimit : -1
    case 'fileCount':
      return t.fileCount
    default:
      return 0
  }
}

// 搜索规范化：小写并去掉空格/标点，保留字母、数字与中日韩文字
// （实现与导出均迁至 utils/searchQuery，见文件头）

// 活跃 = 实际有传输流量（下载或上传），处于下载/做种状态但没有流量的种子不算
export function isActiveTorrent(t: Torrent): boolean {
  return t.rateDownload > 0 || t.rateUpload > 0
}

// 状态过滤匹配
export function matchesStatus(t: Torrent, s: string): boolean {
  switch (s) {
    case 'all':
      return true
    case 'active':
      return isActiveTorrent(t)
    case 'downloading':
      return t.status === 3 || t.status === 4
    case 'seeding':
      return t.status === 6
    case 'waiting-seed':
      return t.status === 5
    case 'completed':
      return t.percentDone >= 1
    case 'paused':
      return t.status === 0
    case 'error':
      return hasActiveError(t)
    case 'verifying':
      return t.status === 1 || t.status === 2
    default:
      return true
  }
}

// 过滤 + 排序（多级排序：先按状态优先级，再按 sortField 二级排序）
export function useFilter(
  torrents: Torrent[],
  filters: FilterOptions,
  torrentSites: Record<number, string[]>,
  sortField = 'name',
  sortOrder: 'asc' | 'desc' = 'asc',
) {
  return useMemo(() => {
    let list = torrents
    const selectedStatus = new Set(filters.status)
    const selectedLabels = new Set(filters.labels)
    const selectedSites = new Set(filters.sites)
    const selectedDirs = new Set(filters.downloadDirs)
    const selectedErrors = new Set(filters.error)
    const selectedServers = new Set(filters.servers)

    if (filters.status.length > 0 && !selectedStatus.has('all')) {
      list = list.filter((t) => filters.status.some((s) => matchesStatus(t, s)))
    }
    if (filters.labels.length > 0) {
      list = list.filter((t) => {
        if (selectedLabels.has('__none__') && (!t.labels || t.labels.length === 0)) return true
        return t.labels?.some((label) => label !== '__none__' && selectedLabels.has(label)) ?? false
      })
    }
    if (filters.sites.length > 0) {
      list = list.filter((t) => {
        const sites = torrentSites[t.id] ?? []
        if (selectedSites.has('__other__') && sites.length === 0) return true
        return sites.some((site) => site !== '__other__' && selectedSites.has(site))
      })
    }
    if (filters.downloadDirs.length > 0) list = list.filter((t) => selectedDirs.has(t.downloadDir))
    if (filters.error.length > 0) list = list.filter((t) => hasActiveError(t) && selectedErrors.has(t.errorString))
    if (filters.servers.length > 0) {
      list = list.filter((t) => t.serverName != null && selectedServers.has(t.serverName))
    }

    const parsedSearch = parseSearchQuery(filters.search)
    if (!parsedSearch.isEmpty) {
      list = list.filter((t) => matchesParsedSearch([t.name, t.hashString], parsedSearch))
    }

    const stringSort = ['name', 'tracker', 'label', 'downloadDir', 'hashString', 'server'].includes(sortField)
    const sortKey = (t: Torrent): string | number => {
      if (!stringSort) return sortValue(t, sortField)
      switch (sortField) {
        case 'name': return t.name
        case 'tracker': return t.trackerStats?.find((x) => !x.isBackup)?.host ?? t.trackerStats?.[0]?.host ?? ''
        case 'label': return t.labels?.[0] || ''
        case 'downloadDir': return t.downloadDir
        case 'server': return t.serverName || ''
        default: return t.hashString
      }
    }
    const direction = sortOrder === 'asc' ? 1 : -1
    const sorted = list.map((torrent) => ({
      torrent,
      rank: statusRank(torrent),
      key: sortKey(torrent),
    }))
    sorted.sort((a, b) => {
      const rankDiff = a.rank - b.rank
      if (rankDiff !== 0) return rankDiff * direction
      const keyDiff = stringSort
        ? torrentCollator.compare(a.key as string, b.key as string)
        : (a.key as number) - (b.key as number)
      return keyDiff * direction
    })
    return sorted.map((item) => item.torrent)
  }, [torrents, filters, torrentSites, sortField, sortOrder])
}
