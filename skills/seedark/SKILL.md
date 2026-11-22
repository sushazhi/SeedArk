---
name: seedark
description: >-
  用 SeedArk 的 MCP 工具管理 Transmission / qBittorrent 下载器与保种台账：
  查种子与文件、看会话与磁盘、排「为什么没速度」（诊断 + tracker 健康度）、
  做种策略与分组限速报告、保种资产台账/释放日历/档案库/辅种矩阵、
  以及添加/启停/校验/重宣告/打标签/限速/队列等写操作。
  删除、移动、重命名、立即执行策略属于高危，需服务端显式开启。
  不用于：登录 PT 站点、抓取站点页面、媒体库刮削、下载器本体的安装与配置文件编辑。
---

# SeedArk 操作技能

> 适用对象：已经通过 `/mcp`（streamable HTTP）接上 SeedArk 的智能体。
> 本文件只描述**怎么用**，权限与开关由服务端决定——工具不存在就是没开，不要试图绕过。

## 0. 三条硬规则

1. **先诊断，再下结论。** 任何「种子/面板不好使」的问题，第一步调 `get_diagnostics`。
   它给出下载器连通性、聚合服务器状态、磁盘余量、配置规模、数据源同步结果与 `warnings`；
   很多「种子没速度」的根因根本不在种子上（连不上、磁盘满、站点规则没配、数据源同步失败）。
2. **只读优先，写操作先确认影响面。** 工具按风险分级（见 §2）。执行任何写操作前，
   先用 `list_torrents` / `get_torrent` 确认目标 ID 与数量；批量写操作要把「影响几颗」说出来。
3. **不臆造数字。** 保种台账里的上传量、效率、时魔全是**估算或实测增量**，
   工具返回值里带 `windowDays`、`bonusPerHourMeasured` 之类口径字段时必须一并转述；
   字段为 0 或缺失表示「算不出」，不是「等于 0」。

## 1. 工具全景（按用途）

| 用途 | 工具 |
|:--|:--|
| 排障入口 | `get_diagnostics`、`get_tracker_health`、`get_stats`、`get_session_config` |
| 看种子 | `list_torrents`（关键词/状态/站点过滤）、`get_torrent`（文件/Peers/Tracker）、`get_torrent_sites` |
| 看资源 | `get_free_space`、`test_port`（仅 Transmission） |
| 保种（只读） | `pt_seed_ledger`、`pt_release_calendar`、`pt_vault_search`、`pt_content_matrix`、`pt_site_registry`、`get_seed_policy_report` |
| 添加 | `add_torrent`（磁力 / http(s) .torrent / 下载器主机上的 .torrent 路径） |
| 批量启停 | `start_torrents`、`stop_torrents`、`verify_torrents`、`reannounce_torrents` |
| 属性 | `set_torrent_labels`、`set_torrent_limits`、`queue_move`、`set_session_config`、`update_blocklist` |
| 高危（默认关） | `remove_torrents`、`move_torrents`、`rename_file`、`execute_seed_policy` |
| 透传（仅 TR） | `transmission_api_request`（白名单方法；写方法需高危开关） |

> 清单随当前下载器自适应：qBittorrent 下不会出现 `test_port` / `update_blocklist` /
> `transmission_api_request`，`get_free_space` 只给全局剩余空间。**工具不存在 = 该下载器没有这个能力**，
> 不要换个名字重试。

## 2. 风险分级与开关

| 级别 | 含义 | 服务端开关 |
|:--|:--|:--|
| 只读 | 不改任何状态 | 无 |
| 写 | 启停/校验/重宣告/标签/限速/队列/会话配置 | 默认开放 |
| 高危 | 删除（可连带删数据）、移动数据目录、重命名文件、立即执行做种策略 | `MCP_ALLOW_DELETE` / `MCP_ALLOW_DANGEROUS`，默认 **false** |

调用高危工具被拒时，**不要重试、不要用透传或其它工具绕过**：直接告诉用户去
「设置 → 自动化 → MCP 服务」开启对应开关，并说明这一步会造成什么。

## 3. 典型工作流

### 3.1 「这个种子为什么没速度？」

```
get_torrent(id)                     → 看 status / error / 各 tracker 的 lastAnnounceResult
get_tracker_health                  → 该 host 是不是整站不可达（down）或被站点拒绝（rejected）
get_diagnostics                     → 下载器连得上吗？磁盘满了吗？聚合里是不是另一台在报错
get_torrent_sites                   → 同站的其它种子是否也没速度（区分「这个种」还是「整个站」）
```

判读要点：
- `state=down` 且 `since` 早于 10 分钟 → 站点侧问题，建议等或换 announce 域，**不要**删种；
- `state=rejected` → 客户端被站点拒绝（白名单/封禁/UA），提示用户换客户端标识或联系管理员；
- `torrentLevel>0`（结果含 unregistered / not found）→ **站点已删种**，这才是「该退役」的信号；
- `error != 0` 且无 tracker 故障 → 本地问题（路径不存在、数据损坏），建议 `verify_torrents`。

### 3.2 「哪些种子能删 / 什么时候能腾出空间？」

```
pt_seed_ledger           → 逐颗：体积 / 分享率 / 近 N 天上传 / 保种分 / 连续无上传 / 是否站点已删种 / 契约剩余天数
pt_release_calendar      → 每天可释放的数量与体积、当日 H&R 风险与契约到期
get_seed_policy_report   → 已达标但未处理的种子 + 达标依据（只读评估）
```
回答时必须区分「**建议**」与「**已执行**」：这三个工具都不会改状态。
真要删除，走 `remove_torrents`（高危，需用户明确同意并说清是否连带删数据）。

### 3.3 「这部片我在几个站有？占了多少盘？」

```
pt_content_matrix   → 按归一化名称把同一内容的多份副本分组，给出总占用与可省体积
```
注意工具的固有局限：分组按**名称近似**匹配，`1080p` 与 `2160p` 不会被合并，
跨下载器路径不可比时会明确写「无法判断」——这些都要原样转述，不要替用户下结论。

### 3.4 「m-team 和 tracker.m-team.cc 是同一个站吗？」

```
pt_site_registry        → 每个站名下的 announce 主机（source=rule/observed/both）与种子数
pt_site_registry(pending=true) → 只列没有站认领的主机
```
按站点汇总之前先对齐归属：同一个站的多个 announce 域如果各算一行，某个站的量与义务会被算成两半。
工具只读；真要绑定域名，让用户去「保种台 → 站点数据 → 站点对照」点，不要自行改站点规则。

### 3.5 「添个种子」

1. `get_free_space(path?)` 先看盘够不够；
2. `add_torrent` 默认**以暂停状态**添加（安全默认），确认后再 `start_torrents`；
3. 按路径添加受服务端文件白名单限制（`TORRENT_PATH_ROOTS`），越界会被拒绝——这是设计而非 bug。

### 3.6 「站点数据从哪来？」

SeedArk **不登录站点**。站点侧的上传/下载/魔力/等级/做种数/H&R 来自
「设置 → 保种台 → 站点数据」里的手工登记，或由 **MoviePilot 数据源**只读拉取后写入
（快照上标 `自动`）。所以：

- 台账里「近 N 天上传」是**本地采样增量**，是站点统计的**下界**；
- 「站方倍率」「时魔 Measured」只有在站点快照足够时才存在，缺数据时应说「还在积累」；
- 不要建议用户「让 SeedArk 去登录站点」——那不是它做的事。

## 4. 输出约定

- 数字带单位与口径：`12.3 GB（本地实测，近 7 天）`，`3.2/h（快照差分实测，跨度 5.2h）`。
- 批量操作先报影响面：`将暂停 12 颗（其中 3 颗正在下载）`。
- 失败要贴原始原因（工具返回的 `error` / tracker 的 `lastAnnounceResult`），不要改写成「网络问题」。
- 无法判断时明确写「无法判断 + 原因」，不要给一个看起来合理的估计值。

## 5. 明确不做

| 不做 | 原因 |
|:--|:--|
| 登录 / 抓取 PT 站点 | 面板定位如此；需要站点数据就用 MoviePilot 数据源 |
| 编辑下载器配置文件、装插件、改容器 | MCP 只操作运行中的下载器 API，不碰宿主 |
| 用 `transmission_api_request` 绕过高危开关 | 写方法同样受 `MCP_ALLOW_DANGEROUS` 约束 |
| 自动删种/自动洗版 | 台账与洗版建议都只提示；执行必须由人确认 |
| 把估算值当事实汇报 | 见 §0.3 |
