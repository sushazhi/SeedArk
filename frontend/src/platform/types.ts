/**
 * 宿主平台抽象。
 *
 * 核心功能只依赖本文件定义的接口：默认实现（web）不具备任何宿主能力，
 * UI 在能力缺失时自动隐藏对应入口，因此同一套代码可以直接跑在浏览器、
 * 飞牛 fnOS 或任何未来的宿主里，无需在各组件里判断「当前是不是某系统」。
 */

/** 宿主能力：UI 只问「支不支持某项能力」，不关心底层是哪个宿主 */
export type Capability =
  /** 从宿主文件选择器挑文件（如 NAS 上的种子文件） */
  | 'fs.pickFiles'
  /** 从宿主文件选择器挑目录 */
  | 'fs.pickFolder'
  /** 向宿主申请把某个已知路径授权给当前应用（fnOS 允许访问的文件夹） */
  | 'fs.authorizePath'
  /** 在宿主文件管理器中定位目录 */
  | 'fs.revealPath'
  /** 由宿主统一认证，无需本机登录 */
  | 'auth.passwordless'
  /** 把内部路径（/vol1/...）批量转成宿主语义展示路径 */
  | 'paths.semantic'

export interface PickOptions {
  directory?: boolean
  multiple?: boolean
}

/** 宿主提供的运行环境信息（主题 / 语言同步） */
export interface HostEnv {
  theme?: string
  language?: string
  [key: string]: unknown
}

/** 分发渠道注入的额外问题反馈入口（如应用打包仓库的 Issues） */
export interface FeedbackLink {
  /** 中文界面名称 */
  label: string
  /** 英文界面名称；缺省回退 label */
  labelEn?: string
  /** 仅 http(s) 外链 */
  url: string
}

export interface HostPlatform {
  /** 平台标识：web | fnos | ... */
  readonly id: string
  /** 该平台实际具备的宿主能力（init 后填充） */
  readonly capabilities: ReadonlySet<Capability>
  /** 分发渠道注入的额外反馈入口；未注入时为空，通用界面只显示自身 UI 仓库 */
  readonly feedbackLinks: readonly FeedbackLink[]
  /** 探测宿主能力；可重复调用 */
  init(): Promise<void>
  /**
   * 平台探测完成后的宿主专属启动逻辑（可选）。
   * 由 PlatformProvider 在确认当前平台后调用一次；通用/Web 平台不实现。
   */
  start?(): void
  /** 是否具备某项能力 */
  can(c: Capability): boolean
  /** 从宿主选择文件，返回路径列表；不支持或用户取消时返回 null */
  pickFiles(opts?: PickOptions): Promise<string[] | null>
  /** 从宿主选择单个目录，返回路径；不支持或用户取消时返回 null */
  pickFolder(): Promise<string | null>
  /** 请求宿主把已知路径授权给当前应用；成功返回 true */
  authorizePath(path: string): Promise<boolean>
  /** 在宿主文件管理器中定位目录，成功返回 true */
  revealPath(path: string): Promise<boolean>
  /** 宿主环境信息（主题 / 语言），通用平台为空对象 */
  readonly env: HostEnv
}
