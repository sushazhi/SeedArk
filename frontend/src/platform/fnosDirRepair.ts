import { client } from '@/api/client'
import i18n from '@/i18n'
import { toast } from '@/lib/toast'
import { useAppStore } from '@/stores/appStore'
import type { ApiResponse } from '@/types'

interface DirProbe {
  path: string
  exists: boolean
  writable: boolean
  reason?: string
}

const ATTEMPT_PREFIX = 'tm:dir-auth-attempted:'

async function probeDir(path: string): Promise<DirProbe> {
  const resp = await client.get<ApiResponse<DirProbe>>('/session/check-dir', { params: { path } })
  const body = resp.data
  if (!body || body.code !== 0 || !body.data) throw new Error('probe failed')
  return body.data
}

/**
 * fnOS 专属：升级 / 包名变更后应用运行账号会换人，旧下载目录的 ACL 仍只授权给旧账号，
 * 下载器会报 Permission denied。生命周期脚本以应用用户身份运行，没法 chown/改 ACL，
 * 唯一可靠的修复途径是走宿主官方授权通道（authorizeUserFile / authorizeSharedFile）
 * 把当前下载目录重新授权给本应用。
 *
 * 由 fnOS 平台在就绪后启动：监听 store 里的 downloadDir，首次出现时真实写一次目录；
 * 写不进去就自动申请授权并复检。每个目录每个页面会话只自动尝试一次，避免反复弹窗。
 * Docker/Web 平台不会加载本文件。
 */
export function startDirPermissionRepair(authorizePath: (path: string) => Promise<boolean>) {
  let lastDir = ''
  let inFlight = ''

  const repair = async (dir: string) => {
    if (!dir || inFlight === dir) return
    const attemptKey = ATTEMPT_PREFIX + dir
    try {
      if (window.sessionStorage.getItem(attemptKey)) return
    } catch {
      // sessionStorage 不可用时仍然尝试一次
    }
    inFlight = dir
    const zh = i18n.language.startsWith('zh')
    try {
      const probe = await probeDir(dir)
      if (!probe.exists || probe.writable) return
      try {
        window.sessionStorage.setItem(attemptKey, '1')
      } catch {
        // ignore
      }
      const ok = await authorizePath(dir)
      if (!ok) {
        toast.warning(
          zh
            ? '下载目录尚未授权给当前应用，请到 系统设置 → 应用 → 访问权限 手动添加该文件夹'
            : 'The download folder is not authorized. Add it in Settings → Apps → File access.',
        )
        return
      }
      const after = await probeDir(dir)
      if (after.writable) {
        toast.success(zh ? '已重新授权下载目录，现在可以正常写入' : 'Download folder re-authorized and writable')
      } else {
        toast.warning(
          zh
            ? '已提交授权，但下载目录仍不可写，请到 系统设置 → 应用 → 访问权限 检查'
            : 'Authorization was submitted, but the download folder is still not writable. Check Settings → Apps → File access.',
        )
      }
    } catch {
      // 探测失败不打断使用；生命周期脚本仍会打印原有告警
    } finally {
      inFlight = ''
    }
  }

  const onDir = (dir: string) => {
    if (!dir || dir === lastDir) return
    lastDir = dir
    void repair(dir)
  }

  useAppStore.subscribe((state) => {
    onDir(state.session?.downloadDir ?? '')
  })
  onDir(useAppStore.getState().session?.downloadDir ?? '')
}