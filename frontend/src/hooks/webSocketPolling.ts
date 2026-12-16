// WebSocket 断线时 REST 兜底轮询的间隔策略。
// 独立于 React Hook，便于连接生命周期代码只关注调度。
const DEFAULT_FALLBACK_POLL_MS = 5000
const MIN_FALLBACK_POLL_MS = 1000

// parseIntervalMs 解析 Go duration 风格的轮询间隔（如 "2s" / "500ms" / "1m"）。
// 解析失败返回 0，由调用方回退到默认值。
export function parseIntervalMs(raw: string): number {
  const m = /^(\\d+(?:\\.\\d+)?)(ms|s|m|h)$/.exec((raw ?? '').trim())
  if (!m) return 0
  const n = Number(m[1])
  if (!Number.isFinite(n) || n <= 0) return 0
  switch (m[2]) {
    case 'ms':
      return n
    case 's':
      return n * 1000
    case 'm':
      return n * 60_000
    default:
      return n * 3_600_000
  }
}

// fallbackPollMs 当前应使用的兜底轮询间隔。
export function fallbackPollMs(raw: string): number {
  const parsed = parseIntervalMs(raw)
  return parsed > 0 ? Math.max(MIN_FALLBACK_POLL_MS, parsed) : DEFAULT_FALLBACK_POLL_MS
}
