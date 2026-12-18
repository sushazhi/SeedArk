---
name: seedark-troubleshooting
description: >-
  使用 SeedArk MCP 诊断 Transmission / qBittorrent 连接、Tracker 宣告、
  磁盘空间、聚合服务器与 MoviePilot 数据源问题。
---

# SeedArk 故障诊断

## 诊断顺序

1. `get_diagnostics`：检查下载器连接、版本、聚合服务器、磁盘余量、配置规模、MoviePilot 同步状态与 warnings。
2. `get_torrent(id)`：检查单种状态、错误、文件、Peers 与 Tracker 最近宣告结果。
3. `get_tracker_health`：按主机聚合宣告健康度。
4. `get_torrent_sites`：确认同站其它种子是否受影响。

## Tracker 判读

- `down`：宣告过的种子持续全部失败至少 10 分钟；优先判断为 Tracker 不可达，不要建议删种。
- `rejected`：站点拒绝客户端，常见于白名单、封禁或 UA 不支持；建议核对客户端标识或联系站点。
- `issues`：部分宣告失败或存在种子级未注册；结合 `lastAnnounceResult` 区分主机故障与站点删种。
- `ok`：当前没有可确认的 Tracker 故障，不代表下载一定有速度。
- 备用域从未宣告时不计为故障；暂停种子不应被当成 Tracker 故障。

## 常见问题定位

- 下载器未连接：先检查 `get_diagnostics.downloader`，不要把所有问题归因于网络。
- 聚合数据不完整：查看 `aggregate.errors`，明确指出哪些服务器不可用。
- 磁盘不足：使用 `get_free_space` 核对实际路径；qBittorrent 只提供全局下载目录余量。
- 站点数据缺失：查看 `dataSource` 的 MoviePilot 同步结果与 `warnings`；SeedArk 不登录站点。
- 本地数据错误：结合种子错误信息决定是否调用 `verify_torrents`，执行前先预览影响范围。

## 输出要求

- 引用工具返回的实际错误，不要把未知原因概括成“网络问题”。
- 明确区分单种问题、Tracker 主机问题、下载器连接问题和数据源问题。
- 不根据一次失败推断永久故障；保留工具提供的持续时间与统计口径。
- 所有诊断工具均为只读，不应声称已经修复问题。
