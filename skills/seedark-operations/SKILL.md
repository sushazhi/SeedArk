---
name: seedark-operations
description: >-
  使用 SeedArk MCP 查询、添加、启停、校验、重宣告、修改种子属性，
  并在执行批量或高危操作前预览影响范围。
---

# SeedArk 种子操作

## 查询与分页

- `list_torrents` 支持 search/status/site 过滤，默认 limit=50、最大 500。
- 使用 `offset` 分页；返回 `nextOffset` 时继续查询，直到没有下一页。
- `get_torrent(id)` 用于核对目标详情；不要猜测或复用未经确认的 ID。

## 写操作流程

1. 先调用 `list_torrents` / `get_torrent` 核对目标。
2. 对批量启停、校验、重宣告、删除调用 `preview_torrent_operation`。
3. 向用户说明命中数量、缺失 ID、总涉及体积，以及是否会删除数据。
4. 取得用户明确确认后，调用对应写工具。
5. 对开始 / 暂停 / 删除操作，可调用 `get_torrent_operation_status` 对照下载器实时状态核验。
6. 对耗时的批量校验 / 重宣告，优先使用 `start_torrent_batch_task`，再轮询 `get_torrent_batch_task`；用户要求停止时调用 `cancel_torrent_batch_task`。
7. 汇报工具实际返回的结果；失败或部分失败不得描述为全部成功。

单次批量种子操作最多 100 个 ID；服务端会拒绝非正整数 ID、超量输入，并对重复 ID 去重。

## 添加种子

- 添加前调用 `get_free_space(path?)` 查看磁盘余量。
- `add_torrent` 支持磁力、HTTP(S) .torrent URL 或下载器主机上的白名单路径。
- 默认以暂停状态添加；用户确认后再调用 `start_torrents`。
- 路径添加受 `TORRENT_PATH_ROOTS` 白名单约束；被拒绝时不要尝试 Transmission 透传绕过。

## 高危操作

- `get_torrent_operation_status`：核对 start / stop / remove 的实时结果。
- 后台批量任务仅支持 verify / reannounce，提供进度、失败 ID 与取消；任务仅保存在当前进程内，SeedArk 重启后任务记录会消失。
- `remove_torrents`：删除种子；`deleteData=true` 会同时删除本地数据。
- `move_torrents`：可能搬移本地文件。
- `rename_file`：改变种子内文件或目录名称，可能破坏做种完整性。
- `execute_seed_policy`：可能按规则暂停或删除种子。
- 上述操作受服务端开关控制。被拒绝时停止，不要使用其它工具绕过。
- 删除、移动、重命名或执行策略前，必须向用户明确说明后果并取得确认。

## 下载器差异

- 工具清单按当前驱动能力注册。qBittorrent 不会提供 Transmission 专属的端口测试、黑名单更新和 RPC 透传。
- qBittorrent 的 `get_free_space` 只返回全局下载目录余量。
- 不支持的字段会按工具描述被忽略；必须在结果中说明相关限制。
