// 种子文件信息
export interface FileInfo {
  bytesCompleted: number
  length: number
  name: string
}

// 种子文件统计
export interface FileStat {
  bytesCompleted: number
  wanted: boolean
  priority: number
}

// Tracker 基础信息
export interface Tracker {
  announce: string
  id: number
  scrape: string
  sitename: string
  tier: number
}

// Tracker 状态
export interface TrackerStat {
  id: number
  host: string
  announce: string
  announceState: number
  tier: number
  isBackup: boolean
  lastAnnounceResult: string
  lastAnnounceSucceeded: boolean
  lastAnnounceTimedOut: boolean
  lastAnnounceTime: number
  // 后端兜底的近似时间（qBittorrent 不返回真实 announce 时间），不可当作故障起点
  lastAnnounceTimeEstimated?: boolean
  lastAnnouncePeerCount: number
  nextAnnounceTime: number
  scrapeState: number
  lastScrapeResult: string
  lastScrapeSucceeded: boolean
  lastScrapeTime: number
  nextScrapeTime: number
  seederCount: number
  leecherCount: number
  downloadCount: number
}

// Peer 信息
export interface Peer {
  address: string
  clientName: string
  flagStr: string
  progress: number
  rateToClient: number
  rateToPeer: number
  isDownloadingFrom: boolean
  isUploadingTo: boolean
  isEncrypted: boolean
  isIncoming: boolean
  isUTP: boolean
  port: number
}

// 种子数据
export interface Torrent {
  id: number
  name: string
  hashString: string
  creator: string
  totalSize: number
  sizeWhenDone: number
  percentDone: number
  status: number
  rateDownload: number
  rateUpload: number
  eta: number
  uploadedEver: number
  downloadedEver: number
  uploadRatio: number
  secondsSeeding: number
  error: number
  errorString: string
  labels: string[]
  queuePosition: number
  peersConnected: number
  peersSendingToUs: number
  peersGettingFromUs: number
  downloadDir: string
  addedDate: number
  doneDate: number
  activityDate: number
  isFinished: boolean
  isStalled: boolean
  isPrivate: boolean
  magnetLink: string
  fileCount: number
  haveValid: number
  haveUnchecked: number
  leftUntilDone: number
  comment: string
  peerLimit: number
  seedIdleLimit: number
  seedIdleMode: number
  seedRatioLimit: number
  seedRatioMode: number
  bandwidthPriority: number
  sequentialDownload: boolean
  // 带宽组（Transmission 4.x）
  groups?: string[]
  honorsSessionLimits: boolean
  downloadLimited: boolean
  downloadLimit: number
  uploadLimited: boolean
  uploadLimit: number
  files?: FileInfo[]
  fileStats?: FileStat[]
  trackers?: Tracker[]
  trackerStats?: TrackerStat[]
  peers?: Peer[]
  // 块位图（详情接口返回，base64 编码）
  pieces?: string
  pieceCount?: number
  pieceSize?: number
  // 归属服务器（多下载器聚合视图）：单服务器 / .env 直连时全部缺省
  serverIndex?: number
  serverName?: string
  kind?: DownloaderKind
}

// 下载器类型
export type DownloaderKind = 'transmission' | 'qbittorrent'

// 下载器能力自述：界面据此隐藏当前下载器不支持的入口
export interface DownloaderCaps {
  bandwidthGroups: boolean
  blocklist: boolean
  freeSpace: boolean
  portTest: boolean
  sequentialDownload: boolean
  queueMove: boolean
  renameFile: boolean
  systemCommand: boolean
  altSpeedSchedule: boolean
  trackerReplace: boolean
  pieceBitmap: boolean
  incompleteDir: boolean
  scriptHooks: boolean
  globalSeedRatio: boolean
  queueStalled: boolean
  peerLimit: boolean
  perTorrentLimits: boolean
  // 「遵循全局限速」标记：没有该语义的下载器不能启用分组限速
  honorsSessionLimits: boolean
  fileHandling: boolean
  utpToggle: boolean
  // 添加种子对话框的专属选项（目前仅 qBittorrent 支持）
  addSequential?: boolean
  addFirstLastPiece?: boolean
  addSkipHashCheck?: boolean
  addContentLayout?: boolean
  addSpeedLimit?: boolean
  addCategory?: boolean
  addRename?: boolean
  addAutoTMM?: boolean
  addDownloadPath?: boolean
  addStopCondition?: boolean
  addQueueTop?: boolean
  addForced?: boolean
  addShareLimits?: boolean
  // 添加后立即校验（Transmission）；qBittorrent 为 false
  addVerifyAfterAdd?: boolean
}

// 设置项控件类型（与后端 models.Setting* 一致）
export type SettingFieldType = 'bool' | 'int' | 'float' | 'string' | 'select' | 'text' | 'time' | 'path'

// 枚举项
export interface SettingsOption {
  value: string
  label: string
  labelEn: string
}

// 一个设置项。key 为下载器的原生键名（qBittorrent 即 app/preferences 的
// snake_case 键），前端原样读写，驱动侧负责键名、枚举与单位
export interface SettingsField {
  key: string
  type: SettingFieldType
  label: string
  labelEn: string
  hint?: string
  hintEn?: string
  // 数值单位（MiB / KiB / 秒 / 分钟 / 个 …）
  unit?: string
  min?: number
  max?: number
  // 界面值与原生值的换算系数：界面值 = 原生值 ÷ scale
  scale?: number
  options?: SettingsOption[]
  // 枚举值的传输类型："int" 表示该枚举在上游 JSON 里是整数
  valueType?: 'int' | 'string'
  readOnly?: boolean
  // 只写字段（密码等）：读取时不返回，界面显示为「留空即不改」
  writeOnly?: boolean
  secret?: boolean
  // 修改后可能断开当前面板连接（如 WebUI 端口 / 账号密码）
  danger?: boolean
}

// 设置分节（驱动自述，界面按类型通用渲染）
export interface SettingsSection {
  key: string
  label: string
  labelEn: string
  // 语义图标名（behavior / speed / webui …），由驱动声明、界面映射成图形。
  // 留空回落通用图标。用它替掉前端硬编码的「qB 节名 → 图标」对照表
  icon?: string
  fields: SettingsField[]
}

// 会话信息
export interface Session {
  version: string
  type?: DownloaderKind
  caps?: DownloaderCaps
  // 当前下载器的设置字段自述；为空表示该驱动未提供（回退到通用会话字段）
  schema?: SettingsSection[]
  rpcVersion: number
  downloadDir: string
  speedLimitDown: number
  speedLimitDownOn: boolean
  speedLimitUp: number
  speedLimitUpOn: boolean
  altSpeedDown: number
  altSpeedUp: number
  altSpeedEnabled: boolean
  peerLimitGlobal: number
  peerPort: number
  peerPortRandomOnStart: boolean
  pexEnabled: boolean
  dhtEnabled: boolean
  lpdEnabled: boolean
  utpEnabled: boolean
  encryption: string
  seedRatioLimit: number
  startAdded: boolean
  incompleteDir: string
  downloadQueueSize: number
  downloadQueueEnabled: boolean
  seedQueueSize: number
  seedQueueEnabled: boolean
  queueStalledEnabled: boolean
  queueStalledMinutes: number
  blocklistEnabled: boolean
  blocklistUrl: string
  blocklistSize: number
  portForwardingEnabled: boolean
  incompleteDirEnabled: boolean
  cacheSizeMB: number
  altSpeedTimeEnabled: boolean
  altSpeedTimeBegin: number
  altSpeedTimeEnd: number
  altSpeedTimeDay: number
  scriptTorrentAddedEnabled: boolean
  scriptTorrentAddedFilename: string
  scriptTorrentDoneEnabled: boolean
  scriptTorrentDoneFilename: string
  scriptTorrentDoneSeedingEnabled: boolean
  scriptTorrentDoneSeedingFilename: string
  defaultTrackers: string[]
  renamePartialFiles: boolean
  trashOriginalTorrentFiles: boolean
  idleSeedingLimitEnabled: boolean
  idleSeedingLimit: number
  // 该驱动的原生偏好键值对（Schema 里字段的取值来源）：键名对齐各下载器自己的
  // 配置接口，qBittorrent 即 app/preferences 的 snake_case 键
  prefs?: Record<string, unknown>
}

// 指定服务器的会话响应（设置面板按服务器标签各读各的）
export interface ServerSessionResponse {
  index: number
  name: string
  // 该服务器是否就是当前连接的那台（状态索引与实际连接可能不同步，故由服务端判定）
  active: boolean
  session: Session
}

// 连接状态
export interface SessionStatus {
  connected: boolean
  version?: string
  type?: DownloaderKind
  caps?: DownloaderCaps
  error?: string
  // 聚合视图：同时管理多台下载器（tr + qb 混合）
  aggregate?: boolean
  aggregateErrors?: string[]
}

// 会话统计
export interface SessionStats {
  activeTorrentCount: number
  downloadSpeed: number
  pausedTorrentCount: number
  torrentCount: number
  uploadSpeed: number
  cumulative: SessionStatsDetails
  current: SessionStatsDetails
}

export interface SessionStatsDetails {
  downloadedBytes: number
  filesAdded: number
  secondsActive: number
  sessionCount: number
  uploadedBytes: number
}

// 统一 API 响应
export interface ApiResponse<T = unknown> {
  code: number
  message: string
  /** 稳定的机器可读错误码（见 utils/errors.ts 的码表）；界面按它出当前语言 */
  errorCode?: string
  data: T
}

// WebSocket 消息：全量快照（full/update）与增量推送（diff）两种
export interface WsFullMessage {
  type: 'full' | 'update' | 'ping'
  data?: Torrent[]
  timestamp: number
}

// 增量推送：仅包含变化的种子（added/updated 为完整种子对象，removed 为 id 列表）
export interface WsDiffMessage {
  type: 'diff'
  added: Torrent[]
  updated: Torrent[]
  removed: number[]
  timestamp: number
}

// 新通知事件：后端通知服务写入新通知后广播，前端据此立即刷新未读与弹窗
export interface WsNotifyMessage {
  type: 'notify'
  data: NotificationItem
  timestamp: number
}

export type WsMessage = WsFullMessage | WsDiffMessage | WsNotifyMessage

// 带宽组（Transmission 4.x）
export interface BandwidthGroup {
  name: string
  downKB: number
  upKB: number
  downEnabled: boolean
  upEnabled: boolean
  honorsSessionLimits: boolean
}

// 后端建种任务状态
export interface CreateTorrentJobStatus {
  status: 'running' | 'done' | 'error'
  processed: number
  total: number
  name: string
  error: string
  autoAdded: boolean
}

// 后端建种请求参数
export interface CreateTorrentServerOptions {
  path: string
  announce?: string
  announceList?: string[]
  comment?: string
  private?: boolean
  pieceLength?: number
  webSeeds?: string[]
  autoAdd?: boolean
  downloadDir?: string
  paused?: boolean
  labels?: string[]
}

// 路径映射（远端 Transmission 路径 → 宿主本地路径）
export interface PathMapping {
  from: string
  to: string
}

// 列的可用性要求：三项同时满足才算可用，缺省即「任何下载器都能用」
export interface ColumnRequirement {
  // 需要下载器具备的能力（对应 DownloaderCaps 的键）
  cap?: keyof DownloaderCaps
  // 只在某种下载器下存在（驱动差异导致的字段缺失）
  driver?: DownloaderKind
  // 需要的最低下载器版本（如 '5.1.0'）
  minVersion?: string
}

// 表格列配置
export interface ColumnConfig {
  key: string
  label: string
  visible: boolean
  width?: number
  requires?: ColumnRequirement
}

// 侧边栏分组显隐（右键菜单控制）。servers 只在多服务器聚合时才有对应分组
export interface SidebarMenuVisible {
  status: boolean
  labels: boolean
  dirs: boolean
  sites: boolean
  error: boolean
  servers: boolean
}

// 侧边栏分组折叠状态（labels / dirs / sites / error / servers）
export interface SidebarCollapsed {
  labels: boolean
  dirs: boolean
  sites: boolean
  error: boolean
  servers: boolean
}

// 过滤选项
export interface FilterOptions {
  status: string[]
  labels: string[]
  sites: string[]
  downloadDirs: string[]
  error: string[]
  // 归属下载器筛选（多服务器聚合时才有意义）：存服务器名字。
  // 用名字而不是索引：索引会随服务器列表增删重排，而筛选条件是被持久化的，
  // 重排后旧索引会指到另一台，静默筛错。
  servers: string[]
  search: string
  sortBy: string
  sortOrder: 'asc' | 'desc'
}

// 多服务器
export interface ServerInfo {
  id?: string
  index?: number
  name: string
  // 下载器类型：transmission（默认）| qbittorrent
  type: DownloaderKind
  url: string
  user: string
  pass?: string
  hasPass?: boolean
  enabled: boolean
  // 该盘总容量（字节，界面按 GB 录入）。0 或未填表示未知：下载器自己报不出总容量
  // （qBittorrent Web API 只给剩余空间）时，手填它侧栏才能显示占比环
  diskTotal?: number
}

// 后端自动探测到的本机下载器
export interface DetectedDownloader {
  type: DownloaderKind
  // 可直接填入服务器配置的连接地址（Transmission 为 RPC 地址，qBittorrent 为 WebUI 根地址）
  url: string
  host: string
  port: number
  // 该下载器开启了认证，添加时需要填写用户名/密码
  authRequired: boolean
  version?: string
}

// 自动文件管理规则
export interface AutoMoveRule {
  id: string
  name: string
  enabled: boolean
  sites: string[]
  labels: string[]
  nameMatch: string
  targetDir: string
}

// 做种策略达标后的动作：暂停、删除（保留文件）、删除并连带删文件
export type SeedPolicyAction = 'pause' | 'delete' | 'deleteData'

// 做种策略规则：按站点 / 标签 / 名称圈定范围，达标条件全部满足后执行动作
export interface SeedPolicyRule {
  id: string
  name: string
  enabled: boolean
  sites: string[]
  labels: string[]
  nameMatch: string
  minRatio: number
  minSeedDays: number
  minUploadGB: number
  /** 开启后，留 0 的阈值字段取该种子所属站点的站点规则值（规则自身填了值的仍以规则为准） */
  inheritSite: boolean
  action: SeedPolicyAction
}

// 做种策略全局安全保护，对所有规则生效
export interface SeedPolicyGuard {
  // enforce 关闭时引擎只写预览记录，不会真的暂停 / 删除种子
  enforce: boolean
  minSeedHours: number
  excludeSites: string[]
  excludeLabels: string[]
}

// 达标依据的结构化片段，界面按语言渲染成文案
export interface SeedPolicyReasonPart {
  kind: 'ratio' | 'days' | 'upload'
  actual: number
  target: number
}

// 做种策略执行记录
export interface SeedPolicyLog {
  time: number
  rule: string
  torrent: string
  site: string
  action: string
  reason?: SeedPolicyReasonPart[]
  dryRun: boolean
}

// 做种策略单轮执行统计
export interface SeedPolicyResult {
  matched: number
  paused: number
  deleted: number
  previewed: number
  failed: number
  /** 已处理标记未能写入磁盘（重启后可能重复执行动作） */
  persistFailed?: boolean
}

// 分组限速规则：命中站点 / 标签 / 名称的一组种子；
// 默认整组共享总速度上限（perTorrent=false），开启 perTorrent 后上限按组内每个种子生效。
// 下载与上传可同时设置，0 = 该方向不限制
export interface SpeedPolicyRule {
  id: string
  name: string
  enabled: boolean
  downLimit: number // KB/s，组内下载总上限 / 单种下载上限；0 = 不限
  upLimit: number // KB/s，组内上传总上限 / 单种上传上限；0 = 不限
  perTorrent: boolean // true = 按每个种子分别限速，false = 整组共享总上限
  sites: string[]
  labels: string[]
  nameMatch: string
}

// 组内总限速引擎开关
export interface SpeedPolicyGuard {
  enforce: boolean
}

// 组内总限速单轮执行统计
export interface SpeedPolicyResult {
  enabled: boolean
  matched: number
  applied: number
  released: number
  failed: number
  /** 接管记录未能写入磁盘（重启后可能重复下发或漏释放） */
  persistFailed?: boolean
}

// 站内通知
export interface NotificationItem {
  id: string
  time: number // Unix 秒
  level: 'info' | 'success' | 'warning' | 'error'
  category: string
  event?: string
  params?: Record<string, string>
  title: string
  message: string
  read: boolean
}

export interface NotificationList {
  items: NotificationItem[]
  total: number
  unread: number
}

export interface NotificationSummary {
  unread: number
  total: number
}

export type NotificationChannelType =
  | 'wechat'
  | 'wechatclawbot'
  | 'qqbot'
  | 'feishu'
  | 'telegram'
  | 'dingtalk'
  | 'slack'
  | 'discord'
  | 'synologychat'
  | 'vocechat'
  | 'webhook'

export interface NotificationChannel {
  type: string
  enabled: boolean
  config?: Record<string, string>
  categories?: string[]
  minLevel?: string
}

export interface NotificationChannelStatus {
  type: string
  enabled: boolean
  config: Record<string, string>
  configured?: Record<string, boolean>
  categories?: string[]
  minLevel?: string
  lastDeliveredAt: number
  lastError: string
}

export interface NotificationSettings {
  channels: NotificationChannelStatus[]
}

export interface ClawBotTarget {
  userId: string
  username?: string
  lastActive: number
}

export interface ClawBotStatus {
  connected: boolean
  accountId?: string
  qrcode?: string
  qrcodeUrl?: string
  qrcodeStatus?: string
  qrcodeUpdatedAt?: number
  knownTargets: ClawBotTarget[]
  defaultTarget?: string
  baseUrl: string
  message?: string
}

// 扫码绑定型机器人渠道（QQ 机器人、飞书）的登录状态（不返回 AppSecret）
export interface BotQRAuthStatus {
  connected: boolean
  accountId?: string
  appId?: string
  clientId?: string
  userId?: string
  openConversationId?: string
  openId?: string
  qrcode?: string
  qrcodeUrl?: string
  qrcodeStatus?: string
  qrcodeUpdatedAt?: number
  message?: string
}

// 系统日志（后端 slog 捕获）
export interface LogEntry {
  time: number // Unix 毫秒
  level: 'debug' | 'info' | 'warn' | 'error' | string
  source: string
  message: string
  fields?: Record<string, string>
}

export interface LogList {
  items: LogEntry[]
  total: number
  counts: Record<string, number>
  capacity: number
}
