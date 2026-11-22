import { useTranslation } from 'react-i18next'
import { torrentApi } from '@/api/torrent'
import { useAppStore, type RemoveJob } from '@/stores/appStore'
import { toast } from '@/lib/toast'

// 从 axios 错误里取一句能看的话：优先后端 message（服务端已经把原因写清楚了）
function errorText(e: unknown): string {
  const err = e as { response?: { data?: { message?: string } }; message?: string }
  return err?.response?.data?.message || err?.message || 'unknown'
}

// 种子操作封装：统一错误提示与选中状态清理
export function useTorrentActions() {
  const { t } = useTranslation()
  const clearSelection = useAppStore((s) => s.clearSelection)

  // run 统一处理提示与选中清理，并显式返回成败：
  // true = 成功，false = 失败。调用方（如删除确认框）据此决定是否关闭弹窗，
  // 不要依赖 "undefined 即成功" 的隐式约定。
  const run = async (fn: () => Promise<unknown>, successKey: string): Promise<boolean> => {
    try {
      await fn()
      toast.success(t(successKey))
      clearSelection()
      return true
    } catch {
      // 错误提示已由拦截器处理
      return false
    }
  }

  /**
   * 删除种子。批量时**逐条下发**并把进度写进 store（见 appStore 的 RemoveJob 注释）：
   *
   * - 进度可见：N/M 与当前正在删的那颗，不再「点完就没反应」；
   * - 失败留存：失败项留在弹窗里可重试，不会随 toast 一起消失；
   * - 单条仍走原来的批量接口路径，行为不变。
   *
   * 返回 true 表示**全部**成功（调用方可据此关闭弹窗）。
   */
  const remove = async (ids: number[], deleteData = false): Promise<boolean> => {
    if (ids.length === 0) return true
    if (ids.length === 1) return run(() => torrentApi.remove(ids[0], deleteData), 'toast.removed')

    const state = useAppStore.getState()
    const nameOf = new Map(state.torrents.map((tt) => [tt.id, tt.name]))
    const setRemoveJob = state.setRemoveJob
    const failed: RemoveJob['failed'] = []

    setRemoveJob({ total: ids.length, done: 0, failed: [], activeId: null, deleteData })
    let consecutiveFailures = 0
    for (let i = 0; i < ids.length; i++) {
      // 用户点了「关闭」：停止后续条目。否则关掉弹窗之后后台还在继续删，
      // 而那时既没有进度也没有失败清单，等于失控
      if (useAppStore.getState().removeJob == null) return false
      const id = ids[i]
      setRemoveJob({ total: ids.length, done: i, failed: [...failed], activeId: id, deleteData })
      try {
        // silent：失败不逐条弹 toast，最后统一汇总（否则 50 条失败就是 50 条 toast）
        await torrentApi.remove(id, deleteData, true)
        consecutiveFailures = 0
      } catch (e) {
        failed.push({ id, name: nameOf.get(id) ?? `#${id}`, error: errorText(e) })
        consecutiveFailures++
        // 连续 3 颗都失败基本是下载器不可达 / 被网关拦掉，再逐条重试只是把
        // 30s 超时乘以剩余条数（50 颗就是 25 分钟）。中止，并把剩余条目如实标成「未尝试」
        if (consecutiveFailures >= 3 && i + 1 < ids.length) {
          for (const rest of ids.slice(i + 1)) {
            failed.push({ id: rest, name: nameOf.get(rest) ?? `#${rest}`, error: t('confirm.removeSkipped') })
          }
          setRemoveJob({ total: ids.length, done: ids.length, failed: [...failed], activeId: null, deleteData })
          break
        }
      }
      setRemoveJob({ total: ids.length, done: i + 1, failed: [...failed], activeId: null, deleteData })
    }

    if (failed.length === 0) {
      toast.success(t('toast.removed'))
      setRemoveJob(null)
      clearSelection()
      return true
    }

    // 部分失败：列表里失败的那些还在，选中它们，用户点「重试」就能直接补一遍。
    // toast 上再挂一个动作：即使弹窗已经关掉，失败也仍有入口可以补救——
    // 失败项没人看见就等于没提示（这正是「批量删除必须有失败留存」的原因）。
    useAppStore.getState().setSelection(failed.map((f) => f.id))
    toast.error(t('toast.removePartial', { ok: ids.length - failed.length, fail: failed.length }), {
      description: failed.slice(0, 5).map((f) => f.name).join('\n') + (failed.length > 5 ? '\n…' : ''),
      action: {
        label: t('confirm.retryFailed', { n: failed.length }),
        onClick: () => {
          void (async () => {
            const job = useAppStore.getState().removeJob
            if (!job) return
            await remove(job.failed.map((f) => f.id), job.deleteData)
          })()
        },
      },
    })
    return false
  }

  /** 重试上一轮失败的删除（失败项还在 removeJob 里） */
  const retryRemove = async (): Promise<boolean> => {
    const job = useAppStore.getState().removeJob
    if (!job || job.failed.length === 0) return true
    return remove(job.failed.map((f) => f.id), job.deleteData)
  }

  const dismissRemove = () => useAppStore.getState().setRemoveJob(null)

  return {
    start: (ids: number[]) => run(() => torrentApi.startMany(ids), 'toast.started'),
    startNow: (ids: number[]) => run(() => torrentApi.startNowMany(ids), 'toast.started'),
    stop: (ids: number[]) => run(() => torrentApi.stopMany(ids), 'toast.stopped'),
    remove,
    retryRemove,
    dismissRemove,
    verify: (id: number) => run(() => torrentApi.verify(id), 'toast.verifyStarted'),
    reannounce: (id: number) => run(() => torrentApi.reannounce(id), 'toast.reannounced'),
    queue: (id: number, direction: 'top' | 'up' | 'down' | 'bottom') =>
      run(() => torrentApi.queue(id, direction), 'toast.queueMoved'),
    update: (id: number, body: Record<string, unknown>) =>
      run(() => torrentApi.update(id, body), 'toast.updated'),
    singleStart: (id: number) => run(() => torrentApi.start(id), 'toast.started'),
    singleStartNow: (id: number) => run(() => torrentApi.startNow(id), 'toast.started'),
    singleStop: (id: number) => run(() => torrentApi.stop(id), 'toast.stopped'),
    singleRemove: (id: number, deleteData = false) => run(() => torrentApi.remove(id, deleteData), 'toast.removed'),
    // 全部操作
    startAll: () => run(() => torrentApi.startAll(), 'toast.started'),
    pauseAll: () => run(() => torrentApi.pauseAll(), 'toast.stopped'),
    reannounceAll: () => run(() => torrentApi.reannounceAll(), 'toast.reannouncedAll'),
  }
}
