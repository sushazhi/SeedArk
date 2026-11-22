import type { ColumnConfig, DownloaderCaps, DownloaderKind, Session } from '@/types'

// 列注册表的可用性判定。
//
// 「一张常量表同时驱动表头、单元格、排序字段与设置页」的前提是：**当前下载器不支持
// 的列根本不该出现**。否则切到 qBittorrent 会看到一列恒为 0 的「带宽优先级」，
// 用户只会以为是 bug。所以在列的元信息里声明它需要什么，渲染前统一过滤。

/** 语义化版本比较：非法版本一律视为「不满足」，宁可隐藏也不要显示可疑数据 */
export function versionAtLeast(version: string | undefined, min: string): boolean {
  if (!version) return false
  const parse = (v: string) => v.split(/[.+-]/).slice(0, 3).map((x) => parseInt(x, 10) || 0)
  const a = parse(version)
  const b = parse(min)
  for (let i = 0; i < 3; i++) {
    if ((a[i] ?? 0) !== (b[i] ?? 0)) return (a[i] ?? 0) > (b[i] ?? 0)
  }
  return true
}

/**
 * 该列在当前会话下是否可用。
 * `requires` 缺省 = 任何下载器都能用；三项条件同时满足才算可用。
 */
export function columnAvailable(col: ColumnConfig, session: Session | null): boolean {
  const req = col.requires
  if (!req) return true
  // 会话还没拉到（首屏）：不做判断，避免闪一下列再出现
  if (!session) return true
  if (req.driver && session.type && req.driver !== session.type) return false
  if (req.minVersion && !versionAtLeast(session.version, req.minVersion)) return false
  if (req.cap) {
    const caps = session.caps as Partial<DownloaderCaps> | undefined
    // 能力自述缺失（旧后端）时按「支持」处理：宁可多显示一列，也不要因为
    // 后端没上报 caps 就把用户正在用的列全部藏起来
    if (caps && caps[req.cap] === false) return false
  }
  return true
}

/** 当前会话下可用的列（保留用户顺序与宽度） */
export function availableColumns(columns: ColumnConfig[], session: Session | null): ColumnConfig[] {
  return columns.filter((c) => columnAvailable(c, session))
}

/** 可用的可见列 */
export function visibleColumns(columns: ColumnConfig[], session: Session | null): ColumnConfig[] {
  return availableColumns(columns, session).filter((c) => c.visible)
}

/** 该列在当前下载器下为何不可用（供列菜单给出解释，而不是默默消失） */
export function columnUnavailableReason(
  col: ColumnConfig,
  session: Session | null,
  driverLabel: (k: DownloaderKind) => string,
): string | null {
  if (columnAvailable(col, session)) return null
  const req = col.requires
  if (!req) return null
  if (req.driver && session?.type && req.driver !== session.type) return driverLabel(req.driver)
  if (req.minVersion) return `≥ ${req.minVersion}`
  return null
}