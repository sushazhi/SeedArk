import type { Capability, FeedbackLink, HostEnv, HostPlatform, PickOptions } from './types'
import { startDirPermissionRepair } from './fnosDirRepair'
import { APP_BASE } from './appBase'

/** 飞牛 fnOS 宿主提供的能力全集（探测成功后整体启用） */
const CAPABILITIES: readonly Capability[] = [
  'fs.pickFiles',
  'fs.pickFolder',
  'fs.authorizePath',
  'fs.revealPath',
  'auth.passwordless',
  'paths.semantic',
]

// 共享空间路径必须走 authorizeSharedFile 通道；用户空间路径走 authorizeUserFile。
const SHARED_PATH_RE = /\/(?:@appshare|@team|@timemachine)\//i

// @trimjs/web-app 实际暴露的 API 子集（只导出 TrimApp 类，方法均为实例方法）
interface TrimAppInstance {
  getPlatformConfig(): Promise<unknown>
  openFileManager(path: string): Promise<unknown>
  pickUserFile(params?: Record<string, unknown>): Promise<{ data?: string[] } | undefined>
  authorizeUserFile(path: string): Promise<{ code?: number; msg?: string; data?: unknown } | undefined>
  authorizeSharedFile(path: string): Promise<{ code?: number; msg?: string; data?: unknown } | undefined>
}

type TrimAppCtor = new () => TrimAppInstance

/**
 * 读取打包渠道注入的额外问题反馈入口（后端 /api/platform/feedback）。
 * 未注入、接口不可用或数据不合法时返回空列表，界面只显示 SeedArk UI 仓库。
 */
async function loadFeedbackLinks(): Promise<FeedbackLink[]> {
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), 3000)
  try {
    const resp = await fetch(`${APP_BASE}/api/platform/feedback`, {
      headers: { Accept: 'application/json' },
      signal: controller.signal,
    })
    if (!resp.ok) return []
    const body = (await resp.json()) as { data?: { links?: unknown } } | null
    const raw = body?.data?.links
    if (!Array.isArray(raw)) return []
    const out: FeedbackLink[] = []
    const seen = new Set<string>()
    for (const item of raw) {
      if (!item || typeof item !== 'object') continue
      const rec = item as Record<string, unknown>
      const url = typeof rec.url === 'string' ? rec.url.trim() : ''
      const label = typeof rec.label === 'string' ? rec.label.trim() : ''
      const labelEn = typeof rec.labelEn === 'string' ? rec.labelEn.trim() : ''
      if ((!label && !labelEn) || url === '' || seen.has(url)) continue
      try {
        const parsed = new URL(url)
        if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') continue
      } catch {
        continue
      }
      seen.add(url)
      out.push({ label: label || labelEn, labelEn: labelEn || label, url })
    }
    return out
  } catch {
    return []
  } finally {
    clearTimeout(timer)
  }
}

// 动态加载宿主 SDK：非 fnOS 环境既加载不到，也不该被打进主包
async function loadTrimApp(): Promise<TrimAppCtor | null> {
  try {
    const mod = (await import('@trimjs/web-app')) as unknown as { TrimApp: TrimAppCtor }
    return mod.TrimApp ?? null
  } catch {
    return null
  }
}

/**
 * 构造 fnOS 平台。
 *
 * 构造本身不做探测，需调用 init()：只有真正跑在飞牛壳内时
 * getPlatformConfig() 才会成功，否则平台保持「零能力」，
 * 调用方据此回退到通用行为。
 */
export async function createFnOSPlatform(): Promise<HostPlatform> {
  const caps = new Set<Capability>()
  let env: HostEnv = {}
  let feedbackLinks: FeedbackLink[] = []
  let ctor: TrimAppCtor | null = null
  let loaded = false

  const app = async (): Promise<TrimAppCtor | null> => {
    if (!loaded) {
      ctor = await loadTrimApp()
      loaded = true
    }
    return ctor
  }

  const platform: HostPlatform = {
    id: 'fnos',
    capabilities: caps,
    get feedbackLinks() {
      return feedbackLinks
    },

    async init() {
      const Ctor = await app()
      if (!Ctor) return
      try {
        const cfg = (await new Ctor().getPlatformConfig()) as HostEnv | null
        if (!cfg) return
        CAPABILITIES.forEach((c) => caps.add(c))
        env = cfg
        // 仅确认在飞牛壳内后才请求打包渠道信息；普通 Web 部署不发这个请求
        feedbackLinks = await loadFeedbackLinks()
      } catch {
        // 非 fnOS 环境：保持零能力，由调用方回退到通用平台
      }
    },

    can: (c) => caps.has(c),

    start() {
      // 仅 fnOS 宿主：包名/账号变更后旧下载目录 ACL 可能未授权给新账号，
      // 在宿主内通过官方授权通道自动补授权。Docker/Web 平台不会加载本模块。
      if (caps.has('fs.authorizePath')) {
        startDirPermissionRepair((path) => platform.authorizePath(path))
      }
    },

    async pickFiles(opts?: PickOptions) {
      const Ctor = await app()
      if (!Ctor) return null
      try {
        const res = await new Ctor().pickUserFile({
          directory: opts?.directory ?? false,
          multiple: opts?.multiple ?? true,
        })
        return res?.data ?? null
      } catch {
        return null
      }
    },

    async pickFolder() {
      const files = await platform.pickFiles({ directory: true, multiple: false })
      return files?.[0] ?? null
    },

    async authorizePath(path: string) {
      const Ctor = await app()
      if (!Ctor || !path) return false
      try {
        const inst = new Ctor()
        const shared = SHARED_PATH_RE.test(path) || /^\/share\//i.test(path)
        const res = shared ? await inst.authorizeSharedFile(path) : await inst.authorizeUserFile(path)
        if (!res) return false
        return typeof res.code !== 'number' || res.code === 0
      } catch {
        return false
      }
    },

    async revealPath(path: string) {
      const Ctor = await app()
      if (!Ctor) return false
      try {
        await new Ctor().openFileManager(path)
        return true
      } catch {
        return false
      }
    },

    get env() {
      return env
    },
  }

  return platform
}
