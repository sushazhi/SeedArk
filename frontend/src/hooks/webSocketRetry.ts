// WebSocket 重连策略集中在纯函数中，连接生命周期只负责调用和调度。

// 首次连接阶段快速判断运行环境是否支持 WebSocket；成功连接过后，
// 放宽重试上限以容忍后端重启和短暂网络中断。
const MAX_INITIAL_RETRIES = 5
const MAX_RETRIES_AFTER_SUCCESS = 30
const MAX_RETRY_DELAY_MS = 30_000

export function retryLimit(everConnected: boolean): number {
  return everConnected ? MAX_RETRIES_AFTER_SUCCESS : MAX_INITIAL_RETRIES
}

// 保持既有线性退避节奏并限制最大等待时间，避免重连过于频繁。
export function retryDelayMs(retries: number): number {
  return Math.min(1000 * Math.max(1, retries), MAX_RETRY_DELAY_MS)
}
