// 应用更新提醒的「防打扰记忆」：忽略版本 / 稍后提醒 / 检查结果缓存。
//
// 单独成模块，是为了让两处提醒共用同一份状态：
//   - AppUpdatePrompt：打开 UI 时自动检查并弹窗
//   - 设置 → 关于：手动点「检查更新」后在关于面板里就地展示
// 以前忽略/稍后只写 localStorage、只有弹窗读得到，导致「忽略此版本」之后
// 在关于里再查一次仍然提示有新版本，看起来像忽略按钮没生效。
// 参考实现 fnos-qbittorrent 的 update-check.js 也只是弹窗内部记忆，
// 这里额外让关于面板的徽标跟随忽略状态，并在面板里提供「取消忽略」的出口。

export const DAY_MS = 24 * 60 * 60 * 1000

const CACHE_KEY = 'tm_update_cache'
const IGNORED_KEY = 'tm_update_ignored'
const CLOSED_KEY = 'tm_update_closed_at'

function lsGet(key: string): string | null {
  try {
    return window.localStorage.getItem(key)
  } catch {
    return null
  }
}

function lsSet(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value)
  } catch {
    // 无痕模式等场景下存不下，仅影响防打扰记忆，不阻断提醒
  }
}

function lsRemove(key: string): void {
  try {
    window.localStorage.removeItem(key)
  } catch {
    // 同上：清不掉旧记忆最多多弹一次，不应抛错
  }
}

/** 被「忽略此版本」记下的版本号；空串表示没有忽略任何版本 */
export function ignoredVersion(): string {
  return lsGet(IGNORED_KEY) || ''
}

export function ignoreVersion(version: string): void {
  if (!version) return
  lsSet(IGNORED_KEY, version)
}

/** 取消忽略：关于面板里提供一个出口，否则忽略后就再也弹不出提醒 */
export function clearIgnoredVersion(): void {
  lsRemove(IGNORED_KEY)
}

/** 「稍后提醒」时间戳（毫秒） */
export function closedAt(): number {
  return Number(lsGet(CLOSED_KEY) || 0)
}

export function snoozePrompt(): void {
  lsSet(CLOSED_KEY, String(Date.now()))
}

export function isSnoozed(now: number = Date.now()): boolean {
  const at = closedAt()
  return at > 0 && now - at < DAY_MS
}

export interface CachedCheck<T> {
  timestamp: number
  data: T
}

export function readCachedCheck<T>(): CachedCheck<T> | null {
  const raw = lsGet(CACHE_KEY)
  if (!raw) return null
  try {
    const parsed = JSON.parse(raw) as CachedCheck<T>
    if (parsed && typeof parsed.timestamp === 'number' && parsed.data) return parsed
    return null
  } catch {
    return null
  }
}

export function writeCachedCheck<T>(data: T, now: number = Date.now()): void {
  lsSet(CACHE_KEY, JSON.stringify({ timestamp: now, data } satisfies CachedCheck<T>))
}

export function clearCachedCheck(): void {
  lsRemove(CACHE_KEY)
}

/** 是否应对该结果视为「用户已忽略」 */
export function isIgnoredVersion(latestVersion: string): boolean {
  const ignored = ignoredVersion()
  return !!ignored && ignored === latestVersion
}
