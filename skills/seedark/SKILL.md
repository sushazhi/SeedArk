---
name: seedark
description: >-
  SeedArk MCP 总入口技能：管理 Transmission / qBittorrent 下载器与 PT 保种台。
  根据任务分派到故障诊断、种子操作、保种分析三个专项技能。
---

# SeedArk MCP 总入口

适用前提：已通过 streamable HTTP 连接 SeedArk 的 `/mcp` 端点。服务端决定工具权限；
**工具不存在或权限拒绝时，不得尝试透传、替代工具或其它方式绕过。**

## 通用规则

1. 排障先调 `get_diagnostics`，涉及 Tracker 再调 `get_tracker_health`。
2. 任何写操作先确认目标 ID、数量和影响范围；批量种子操作单次最多 100 个。
3. 批量启停、校验、重宣告、删除前先调用 `preview_torrent_operation`，将命中数量、缺失 ID 和涉及体积告诉用户。
4. 删除、移动、重命名、立即执行做种策略属于高危操作；必须先取得用户明确同意，并受服务端开关控制。
5. 添加种子默认暂停；路径添加受服务端白名单约束。不要将估算数据描述成实测值。

## 专项技能

- **故障诊断**：`seedark-troubleshooting` — 下载器连通性、Tracker、磁盘与数据源问题。
- **种子操作**：`seedark-operations` — 查询、添加、批量操作、预览与高危操作边界。
- **保种分析**：`seedark-pt-analytics` — 台账、释放日历、档案、跨站重复与站点对照。

## 工具路由

| 任务 | 首选工具 |
|:--|:--|
| 故障排查 | `get_diagnostics`、`get_tracker_health`、`get_torrent` |
| 查找种子 | `list_torrents`、`get_torrent`、`get_torrent_sites` |
| 批量操作 | `preview_torrent_operation`、`get_torrent_operation_status`、`start_torrent_batch_task`、`get_torrent_batch_task`、`cancel_torrent_batch_task` |
| 保种资产分析 | `pt_seed_ledger`、`pt_release_calendar`、`pt_content_matrix` |
| 删除档案与恢复线索 | `pt_vault_search` |
| 站点归属核对 | `pt_site_registry` |

## 数据边界

- SeedArk 不登录 PT 站点、不抓取站点页面；站点侧数据来自手工登记或 MoviePilot 只读同步。
- 台账上传量是本地采样增量，必须同时说明 `uploadedWindowDays` / coverage。
- 释放日期与内容名称分组属于估算或近似匹配，必须提示不确定性。
- qBittorrent 不支持的 Transmission 专属工具不会注册；不要换名字重试。
