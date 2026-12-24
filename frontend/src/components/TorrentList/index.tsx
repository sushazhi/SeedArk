import { useEffect, useMemo, useRef, useState } from 'react'
import type { Torrent } from '@/types'
import { useAppStore } from '@/stores/appStore'
import { useResponsive } from '@/hooks/useResponsive'
import { availableColumns } from '@/utils/columns'
import { fitColumns, MIN_TABLE_COLUMNS, type Tier } from '@/layout/breakpoints'
import { DesktopTable, tableColumnBudget } from './DesktopTable'
import { GridView } from './GridView'

// 桌面端支持表格/网格双视图；移动端同样使用图一玻璃卡片列表
export function TorrentList({
  torrents,
  isMobile,
  onOpenDetail,
  onOpenBatchClean,
  allowTable = true,
  layoutTier,
  rowHeightPx,
  singleClickOpensDetail = false,
}: {
  torrents: Torrent[]
  isMobile: boolean
  onOpenDetail: (t: Torrent) => void
  onOpenBatchClean?: () => void
  allowTable?: boolean
  layoutTier?: Tier
  rowHeightPx?: number
  singleClickOpensDetail?: boolean
}) {
  const viewMode = useAppStore((s) => s.viewMode)
  const columns = useAppStore((s) => s.columns)
  const session = useAppStore((s) => s.session)
  const showCheckboxes = useAppStore((s) => s.showCheckboxes)
  const { isCoarse } = useResponsive()
  // 表格的列宽/列序与行拖拽全部建立在鼠标事件上，平板视口够宽却用的是手指，
  // 按宽度判定会发一张操作不了的表；粗指针一律退回卡片视图
  const wantTable = !isMobile && allowTable && !isCoarse && viewMode === 'table'

  // 极窄异常场景下预算后列数过少（< MIN_TABLE_COLUMNS）时回退卡片视图，避免渲染残废表格
  const tableWrapRef = useRef<HTMLDivElement>(null)
  const [tableWidth, setTableWidth] = useState(0)
  useEffect(() => {
    const el = tableWrapRef.current
    if (!wantTable || !el) return
    const update = () => setTableWidth(el.getBoundingClientRect().width)
    update()
    const ro = new ResizeObserver(update)
    ro.observe(el)
    return () => ro.disconnect()
  }, [wantTable])

  const fittedCount = useMemo(() => {
    const usable = availableColumns(columns, session)
    const budget = tableWidth > 0 ? tableColumnBudget(tableWidth, showCheckboxes) : Number.POSITIVE_INFINITY
    return fitColumns(usable, layoutTier ?? 'lg', budget).length
  }, [columns, session, tableWidth, showCheckboxes, layoutTier])

  if (wantTable && !(tableWidth > 0 && fittedCount < MIN_TABLE_COLUMNS)) {
    return (
      <div ref={tableWrapRef} className="h-full">
        <DesktopTable
          torrents={torrents}
          onOpenDetail={onOpenDetail}
          onOpenBatchClean={onOpenBatchClean}
          layoutTier={layoutTier}
          rowHeightPx={rowHeightPx}
          singleClickOpensDetail={singleClickOpensDetail}
        />
      </div>
    )
  }
  return <GridView torrents={torrents} onOpenDetail={onOpenDetail} isMobile={isMobile} onOpenBatchClean={onOpenBatchClean} />
}
