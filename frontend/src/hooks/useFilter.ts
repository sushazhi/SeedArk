import { useMemo } from 'react'
import type { FilterOptions, Torrent } from '@/types'
import { matchesParsedSearch, normalizeSearch, parseSearchQuery } from '@/utils/searchQuery'
import { hasActiveError } from '@/utils/status'
import { sortTorrents } from '@/utils/torrentSort'

export { statusRank, sortValue } from '@/utils/torrentSort'

// 搜索归一化与语法解析在 utils/searchQuery 里：
// 「一个输入框、四种语法」（包含词 / 排除词 / 短语 / 正则）的解析与既有宽松匹配
// 都收敛在一个纯函数模块里，列表、保种台与将来的日志页共用同一套语义。
// 这里只做 re-export，保持既有 import 路径（PTDialog 等）不变。
export { normalizeSearch }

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

// 过滤 + 排序（按所选 sortField 全局升降序；仅状态列自身按状态优先级排）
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

    return sortTorrents(list, sortField, sortOrder)
  }, [torrents, filters, torrentSites, sortField, sortOrder])
}
