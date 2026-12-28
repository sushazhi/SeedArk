import type { ColumnConfig, FilterOptions } from '@/types'

// 默认列配置（label 为 i18n key）
//
// 宽度是「表头文字 + 排序图标 + 单元格内边距」与「典型数值长度」的较大者，
// 不是拍脑袋的余额分配：4 字中文表头（下载速度/做种时间…）连图标与内边距就吃掉 82px，
// 数值侧在 formatBytes 收敛到 3~4 位有效数字后 84px 才够用（1023 KB/s 这类最坏串要 88px）。
// 速度两列额外给到 88px：68px 的最坏值串（1023 KB/s）贴着 84px 列的内容盒 68px 零余量，
// 字体换一套就会溢出。Tracker 列给 110px 是为了放下 15 个字符内的常见站点域名
// （private-hd.club ≈ 91px、open-mirror.net ≈ 94px），更长的域名仍会截断，但单元格带 title。
// 默认 9 列合计 950px（加勾选框列约 982px），1600px 窗口（内容区 1276px）不出现横向滚动。
// 做种时间、标签、优先级默认隐藏，需要时在表头右键或右端列菜单中重新开启。
export const defaultColumns: ColumnConfig[] = [
  { key: 'name', label: 'columns.name', visible: true, width: 240 },
  { key: 'size', label: 'columns.size', visible: true, width: 80 },
  { key: 'progress', label: 'columns.progress', visible: true, width: 104 },
  { key: 'status', label: 'columns.status', visible: true, width: 84 },
  { key: 'download', label: 'columns.download', visible: true, width: 88 },
  { key: 'upload', label: 'columns.upload', visible: true, width: 88 },
  { key: 'ratio', label: 'columns.ratio', visible: true, width: 72 },
  { key: 'secondsSeeding', label: 'columns.secondsSeeding', visible: false, width: 84 },
  { key: 'eta', label: 'columns.eta', visible: true, width: 84 },
  { key: 'tracker', label: 'columns.tracker', visible: true, width: 110 },
  { key: 'peers', label: 'columns.peers', visible: false, width: 80 },
  { key: 'uploaded', label: 'columns.uploaded', visible: false, width: 100 },
  { key: 'downloaded', label: 'columns.downloaded', visible: false, width: 100 },
  { key: 'added', label: 'columns.added', visible: false, width: 130 },
  { key: 'doneDate', label: 'columns.doneDate', visible: false, width: 130 },
  { key: 'label', label: 'columns.label', visible: false, width: 84 },
  { key: 'queuePosition', label: 'columns.queuePosition', visible: false, width: 60 },
  { key: 'error', label: 'columns.error', visible: false, width: 160 },
  // 附加列（默认隐藏，表头右键开启）
  //
  // requires 是「列的可用性门控」：当前下载器给不出这个字段时列直接不出现。
  // 判据来自后端 Capabilities 与各驱动的映射实现（不是猜的）：
  //   - priority：只有 Transmission 报 bandwidthPriority，qBittorrent 驱动不映射该字段
  //   - limits：只有支持「每种子限速 + 遵循全局限速」语义的驱动才给出这两项，
  //     qBittorrent 的 Capabilities.perTorrentLimits 为 false
  { key: 'priority', label: 'columns.priority', visible: false, width: 72, requires: { driver: 'transmission' } },
  { key: 'limits', label: 'columns.limits', visible: false, width: 110, requires: { cap: 'perTorrentLimits' } },
  { key: 'fileCount', label: 'columns.fileCount', visible: false, width: 70 },
  { key: 'downloadDir', label: 'columns.downloadDir', visible: false, width: 180 },
  { key: 'hashString', label: 'columns.hashString', visible: false, width: 210 },
  // 归属服务器：默认隐藏（单服务器部署下这一列没有信息量），
  // 聚合视图里由 useFilter 自动开启一次，见 appStore 的 ensureServerColumn
  { key: 'server', label: 'columns.server', visible: false, width: 140 },
]

// v1 迁移用：收紧前的默认列宽。只重写"仍等于旧默认值"的列——
// 用户自己拖过的列一律不碰，不能拿一次默认值调整覆盖用户的调整。
export const OLD_DEFAULT_WIDTHS: Record<string, number> = {
  name: 320, size: 100, progress: 160, status: 110, download: 100, upload: 100,
  ratio: 80, secondsSeeding: 90, eta: 90, tracker: 150, label: 110, priority: 70,
}

export const defaultFilters: FilterOptions = {
  status: ['all'],
  labels: [],
  sites: [],
  downloadDirs: [],
  error: [],
  servers: [],
  search: '',
  sortBy: 'name',
  sortOrder: 'asc',
}

// 列表是否处于某一分组内：状态（非 all）/ 标签 / 站点 / 目录 / 错误 / 下载器任一命中即算。
// 搜索不算分组——它是叠加在任何分组之上的临时条件，清空分组时列表未必回到全部。
// 与 useFilter 的判定保持一致：status 为空数组同样视为不过滤。
export function inGroup(f: FilterOptions): boolean {
  return (
    (f.status[0] != null && f.status[0] !== 'all') ||
    f.labels.length > 0 ||
    f.sites.length > 0 ||
    f.downloadDirs.length > 0 ||
    f.error.length > 0 ||
    f.servers.length > 0
  )
}

// 是否存在会改变列表结果的筛选条件（搜索也算，它同样会把列表过滤空）。
// 空列表时用它区分「确实没有种子」与「被筛选条件过滤掉了」：
// 后者必须给出清除入口，否则用户只会看到「暂无数据」而无从下手。
export function hasFilterConditions(f: FilterOptions): boolean {
  return inGroup(f) || !!f.search
}
