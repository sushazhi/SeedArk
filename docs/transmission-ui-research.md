# Transmission / qBittorrent Web UI 项目借鉴调研

> 目的：把「同类下载器 Web 面板」里**已经被人踩过坑**的做法挑出来，判断哪些值得搬进 SeedArk、哪些我们其实已经做得更好、哪些明确不该学。
> 方法：浅克隆源码逐个读（`git clone --depth 1`），**未运行任何对方应用**；结论区分「读源码确认」与「按 README/元数据推断（未验证）」。
> 对照对象：SeedArk `frontend/src`（React 19 + Vite + Tailwind 4 + Radix + zustand + i18next）与 `backend/internal`（Go，driver 抽象 + schema 驱动设置）。
> 调研时间：2026-11-19。

---

## 0. 调研范围

| 仓库 | ★ | 许可证 | 技术栈 | 定位 | 本次深度 |
|:--|--:|:--|:--|:--|:--|
| [`jesec/flood`](https://github.com/jesec/flood) | 2871 | GPL-3.0 | React + TS + MobX + Panda CSS，Node 后端 | 多客户端（TR/qB/rTorrent）现代 UI，事实上的「最像 SeedArk」 | **通读**（列表/筛选/详情/设置/实时通道） |
| [`VueTorrent/VueTorrent`](https://github.com/VueTorrent/VueTorrent) | 7055 | GPL-3.0 | Vue 3 + Vuetify + Pinia | qBittorrent 最流行第三方 UI，功能面最全 | **通读**（列表/筛选/详情/设置/日志/RSS/搜索） |
| [`trick77/transmission-ui`](https://github.com/trick77/transmission-ui) | 2 | MIT | React 19 + Go 反代 | 小而精：tracker 健康度、目录视角、孤儿文件 | **通读**（model/trackers/store/List） |
| [`mkbula/qbitwebui`](https://github.com/mkbula/qbitwebui) | 602 | MIT | React 19 + Hono + Bun + SQLite | 多实例 + cross-seed + 自带 BFF | 中度（列表/列/视图/cross-seed/PWA） |
| [`hisproc/transmission-next-ui`](https://github.com/hisproc/transmission-next-ui) | 281 | MIT | React 19 + shadcn/ui + Vite | 轻量 TR UI，中文作者 | 中度（列注册表/字段裁剪/RPC 客户端/批量弹窗） |
| [`ronggang/transmission-web-control`](https://github.com/ronggang/transmission-web-control) | 4709 | MIT | 纯前端 CSS/JS，**已归档** | 中文社区十年事实标准 | 仅元数据（未深入，见 §5） |
| [`killemov/Shift`](https://github.com/killemov/Shift) | 288 | 无 license 文件 | 单文件 JS + prototype.js | 极简/终端风 TR UI | 仅文件结构（未深入，见 §5） |
| [`Arkmind/shadmission`](https://github.com/Arkmind/shadmission) | 5 | MIT | monorepo + shadcn | 新项目，成熟度低 | 仅元数据 |
| [`transmission/transmission`](https://github.com/transmission/transmission) | 15436 | — | C++ 自带 web/ | 官方 UI | 未纳入比对（官方 UI 已由各家大幅超越） |

---

## 1. 结论速览

**一句话**：SeedArk 在「列表机制、列自定义、驱动抽象、多下载器聚合、保种台」这几块**已经领先于上述所有项目**；真正值得抄的是**「把黑盒变可解释」和「把轮询做成地基」两类能力**，而不是视觉或表格实现。

### 1.1 值得抄（按性价比排序）

| # | 借鉴点 | 出处 | SeedArk 落点 | 改动量 | 优先级 |
|:--|:--|:--|:--|:--|:--|
| 1 | **按 tracker 聚合的健康度 + 故障横幅**（区分「host 挂了 / 站点拒了客户端 / 种子被删」三种） | trick77 `ui/src/lib/model.ts` | 新增 tracker 健康派生 + 列表顶部横幅；侧栏站点分组上带状态点 | M | **P0** |
| 2 | **Tracker 域名 → 站点名归一张表**（后缀逐级匹配，一个站点多个 announce 域） | trick77 `ui/src/lib/trackers.ts` | 抽成 `siteAlias` 工具，复用到列表站点列 / 侧栏分组 / PT 站点规则匹配 | S | **P0** |
| 3 | **搜索语法扩到 4 种**（`-排除` / `"引号成组"` / `/正则/` / 子串，含 NFD 去变音符 + 300ms 防抖） | VueTorrent `composables/SearchQuery.ts` + `TorrentSearchbar.vue` | `hooks/useFilter.ts` 的 `normalizeSearch` 之上加一层 tokenizer（不替换原宽松匹配） | S | **P0** |
| 4 | **运行日志页**（游标增量、级别过滤、上限裁剪、跟随到底） | qbitwebui `LogViewer.tsx`、VueTorrent `stores/logs.ts` | 新增 `/api/logs` + 面板；SeedArk 目前**完全没有**日志入口 | M | **P0** |
| 5 | **批量删除的逐条进度 + 失败留存** | trick77 `state/store.ts` 的 `Removing` / `removeSequence` | 批量删除/移动时按条下发并展示进度，失败项留在屏幕上 | M | **P0** |
| 6 | **列注册表 + 版本门控**（每列声明所需字段与最低版本，驱动不支持就不出现） | VueTorrent `constants/vuetorrent/DashboardDefaults.ts`（`propsData`/`propsMetadata` + `isFeatureAvailable`）、next-ui `lib/columns.ts`（`rpcFields`） | `appStore.defaultColumns` 升级为带 `requires` 的注册表；qB 4.x/5.x 与 TR 4.x 差异列自动隐藏 | M | **P1** |
| 7 | **只请求可见列需要的 RPC 字段** | next-ui `lib/columns.ts#getRequiredRpcFields` | 后端 `torrent-get` 的 `fields` 按可见列裁剪（聚合视图下收益翻倍） | M | **P1** |
| 8 | **筛选预设 / 自定义视图**（存「当前生效」的条件 + 排序 + 列集合，chip 一点切换） | VueTorrent `stores/filterPresets.ts` + `Dashboard/QuickFilters.vue`、qbitwebui `utils/customViews.ts` | 顶部胶囊区加视图预设；解决「保种/刷流/下载三套视角来回切」 | M | **P1** |
| 9 | **每维度「静音开关」**（保留条件但临时不生效） | VueTorrent `stores/torrents.ts` 的 `isXFilterActive` | 侧栏每类筛选一个闭眼图标；避免每次都要清空再重建 | S | **P1** |
| 10 | **轮询通用化三件套**（重入丢弃 + 页面隐藏暂停 + 恢复补跑一次） | VueTorrent `composables/Timer.ts` | 抽 `usePolling`；现有 WS 之外的兜底数据（磁盘空间、站点快照）都该走它 | S | **P1** |
| 11 | **目录树计数一次遍历分发给所有祖先** | trick77 `ui/src/lib/model.ts#folderTree` | 侧栏目录分组若做嵌套层级，计数不必每层重扫 | S | **P1** |
| 12 | **密度档位同时切换列集合**（紧凑档不是「变矮」，而是「换一列」） | trick77 `ui/src/list/List.tsx` 的 `COLS_ONE` / `COLS_TWO` | 现在 `singleLine` 只改行高（`DesktopTable.tsx` `rowHeight = singleLine ? 40 : 56`），可扩成预设列集 | S | **P2** |
| 13 | **通知中心**（分页 + 全部清空 + 未读角标） | flood `components/sidebar/NotificationsButton.tsx` | 把 toast 之外的重要事件（策略执行、站点告警）落成可回看列表 | M | **P2** |
| 14 | **列表内联「故障原因」解释**（tracker 结果原文截断 + 影响种子数 + 一键重宣告/过滤到这批） | trick77 `ui/src/list/List.tsx` 的 health 横幅 | 与 #1 同批做 | S | **P2** |

### 1.2 SeedArk 已有、不必再抄（避免重复投入）

依据本仓库现状核实（不是猜）：

| 能力 | SeedArk 现状证据 | 对应竞品做法 |
|:--|:--|:--|
| 虚拟滚动 | `components/TorrentList/DesktopTable.tsx` 用 `@tanstack/react-virtual`，行高 `singleLine ? 40 : 56` | flood 用 `react-window`（30/70）；VueTorrent 用 `v-data-table` 分页；qbitwebui 分页 |
| 列显隐 / 顺序 / **拖拽改宽** + 持久化 | `stores/appStore.ts` `defaultColumns` + `setColumnWidth` + `toggleColumn`；`DesktopTable.tsx` `startColResize`（60–900px） | VueTorrent `useTableResize`（最小 36px、双击复位）；flood `TableHeading`（最小 20px） |
| Shift 连选 + 选区自动修剪 | `appStore.ts` `selectAnchorId` + `pruneSelection` | VueTorrent 锚点 + 两处修剪（等价） |
| 全选 = 当前筛选结果 | `App.tsx` `onSelectAll` → `filteredRef.current.map(id)` | flood `selectAllTorrents()` 取 `filteredTorrents`；VueTorrent 取 `processedTorrents`（三家一致） |
| 模糊搜索归一化 | `hooks/useFilter.ts#normalizeSearch`（去空格标点、保留字母数字中日韩） | flood `termMatch`（正则 + 词与词 AND）、VueTorrent `normalize`（NFD） |
| 多级排序（状态优先级 + 二级字段） | `useFilter.ts#statusRank` + `sortValue` | flood 单列排序 + 特例；VueTorrent 多 `sortCriterias`；trick77 `rank()` 问题优先 |
| 详情页签 + 块位图 + 速度历史 | `components/TorrentDetail/index.tsx`（files/peers/trackers/pieces/history） | VueTorrent 同构 + pixi.js 画块；flood 模态分文件 |
| 移动端卡片 / 手势 / 底部胶囊 | `TorrentList/GridView.tsx`、`hooks/useSwipeGesture.ts`、`FloatingBar` | VueTorrent `isMobile` 单套组件；qbitwebui `src/mobile/` 另一套 |
| 设置面板 schema 驱动 | 后端 `driver.SettingsSchema()` + 前端 `SettingsModal/controls.tsx` 通用渲染 | VueTorrent 手写 10 个 tab；flood 手写 7 个 tab；**SeedArk 更先进** |
| 多下载器聚合 | `internal/rpc/router.go` + `ServerCell` 归属列 + 侧栏按台分组 | flood 支持多客户端但**不做同视图聚合** |
| 唯一独有 | 保种台（台账/释放日历/档案库/辅种矩阵）、分组限速、MCP、做种策略 | **上述竞品一个都没有** |

### 1.3 明确不该学

| 不学 | 为什么 |
|:--|:--|
| VueTorrent 的**分面计数基于全库** | 它 `statusCounts` 对全量 `torrents` 做 reduce，多选后计数与列表条数对不上；SeedArk 侧栏计数与 `matchesStatus` 同源，本来是对的，别反向改 |
| VueTorrent 的 `logs` 数组**无上限** | 只增不减，长跑页面内存持续上涨（我们抄它的分页与游标，但必须加上限裁剪） |
| flood 的 **MobX + Panda/styled-system** 全套 | 与 zustand + Tailwind 4 体系冲突；它的「样式对象即类名」可读性代价大 |
| flood 把**右键菜单项做成可见性配置** | 配置项爆炸（20+ 个开关），用户根本不会去调；SeedArk 的做法（场景化菜单）更好 |
| qbitwebui 自建 **BFF + SQLite + 账号体系** | SeedArk 已有 Go 后端与 `API_TOKEN`/fnOS 网关；再叠一层账号是重复造轮子 |
| trick77 强制**反代 TLS + 表单登录** | 同上，宿主鉴权归平台层（我们已有 `middleware` + fnOS 网关），不该在面板里自建 |
| Shift / transmission-web-control 的**DOM 操作时代实现** | jQuery/prototype 风格、2013 年视觉；只有「终端风低配渲染」这一个思路值得记住（未深入验证） |
| 「无限滚动 = 一次全量渲染」 | VueTorrent 用 `pageSize = -1` 把分页器关掉，本质是全量进 DOM；我们已有真虚拟滚动，不需要 |

---

## 2. 逐项做法细节（可直接落地）

### 2.1 tracker 健康度（trick77，最值得抄的一块）

它的价值不在「显示一个红点」，而在**把 tracker 故障分成三种语义**，因为三种的处置方式完全不同：

```text
classifyAnnounce(trackerStat) →
  ok        已宣告且成功
  rejected  客户端被拒：白名单 / 被封 / UA 不支持  → 处置：换客户端标识、找管理员
  torrent   种子级：未注册 / 找不到种子 / 未知 torrent → 处置：这是「站点已删种」，种子该退役
  tracker   host 级：其余失败（超时、DNS、5xx）      → 处置：等，或换 announce 域
```

关键细节（`ui/src/lib/model.ts`，逐条读出来的）：

- **只统计「真在用的 tracker」**：`usedTrackers(t)` —— 一个 tracker 从没宣告过、而同种的兄弟 tracker 宣告过，那它只是「备用域，从没被需要」，它的失败不能算作故障，否则侧栏天天误报。停止的种子一个都不宣告，于是**保留全部 tracker**，否则 daemon 重启后侧栏会瞬间清空。
- **`down` 要持续 10 分钟**：`DOWN_AFTER_S = 10 * 60`；只有「宣告过的全在失败」且持续超过 10 分钟才升级为 `down`，否则只是 `issues`。防抖是必需的——单次失败太常见。
- **重宣告不会重置计时**：用 `firstFailing` 持久表（写 localStorage，键是 host）记住「第一次看到失败的时刻」，因为重宣告会刷新 `last_announce_time`；同时用 `Math.min(h.since, firstFailing.get(host))` 取更早者。
- **故障横幅可以按「这次故障」丢弃**：`dismissed` 集合的键是 `` `${host}@${Math.floor(h.since)}` `` —— 同一次故障丢一次就够，下次新故障会重新出现。这是「可关闭告警」的正确粒度。
- **侧栏与列表共用同一个计算结果**：`trackerHealth()` 里缓存 `{torrents, out}`，同一个数组引用不重算。
- **列表横幅文案带处置信息**：`<站点名> has been unreachable for <时长> · N torrents affected`，并在 DHT 开启时补一句「DHT/PEX 仍在找 peer」——一句话把「要不要慌」说清。
- 还有 `TRACKER_NAMES`（见 2.2）用于把 `stackoverflow.tech` 显示成 `IPTorrents`。

**SeedArk 落点**：所需的原始字段我们**已经全有**——`types/index.ts` 的 `TrackerStat` 含 `host` / `announce` / `announceState` / `isBackup` / `lastAnnounceResult` / `lastAnnounceSucceeded` / `lastAnnounceTimedOut` / `lastAnnounceTime` / `lastScrape*`。只差两处适配：trick77 的 `has_announced` 用 `announceState > 0 || lastAnnounceTime > 0` 近似；`isBackup` 可直接替代它「没宣告过的备用域不算故障」的判断（我们比它多一个显式标志，更准）。缺的是「聚合 + 分类 + 抑制」这层派生逻辑。实现为 `hooks/useTrackerHealth.ts` + 列表顶部一条横幅 + 侧栏站点分组的状态点；文案里给「影响 N 个种子 / 一键重宣告 / 只看这批」。

### 2.2 Tracker 域名 → 站点名归一张表（trick77）

`TRACKER_NAMES: Record<host, 站点名>`，**按注册域后缀逐级回退匹配**：

```text
trackerName(host):
  h = host 小写、去尾点
  while h 含 ".": 命中 TRACKER_NAMES 就返回；否则 h = h 去掉最左一段
  未命中返回原 host
```

这样 `tracker.x.net` / `t.x.net` / `x.net` 一条配置全命中；并且允许多个键映射到同一个名字（IPTorrents 有三个互不相关的 announce 域，但侧栏仍是三行，各自独立计数）。注释明说名字只取公开来源（qbit_manage 的配置样例、公开 announce 域报告）。

**SeedArk 落点**：SeedArk 现在的站点匹配用「站点名或简称对 tracker 主机名做大小写不敏感子串匹配」（README 已写），这在 `m-team` vs `kp.m-team.cc` 上能用，但遇到「一个站多个域」和「多站共用 CDN 域」会错。建议抽一个 `siteAlias.ts`：**显式别名表优先，子串匹配兜底**，PT 站点规则、侧栏站点分组、列表站点列三处共用一份。

### 2.3 搜索语法（VueTorrent `useSearchQuery`）

一条 ~120 行的 composable，支撑四处（种子、日志、RSS、搜索引擎）复用。语义：

| 输入 | 行为 |
|:--|:--|
| `abc def` | 空格/逗号分词，**每个 token 都要命中**（AND），子串匹配 |
| `"the matrix"` | 引号内整体作为一个 token（成组短语） |
| `-hdr` | 排除：命中即淘汰 |
| `/^S\d+E\d+/` | 仅当**整串**以 `/` 开头且以 `/` 结尾才走正则；`new RegExp` 抛错时**静默降级为文本搜索**，并把模式本身当关键词 |
| 空查询 | 直接 `items.slice()` 返回，避免下游误判 |

- 归一化：小写 + `NFD` + 去变音符号，所以 `café` 能匹配 `cafe`；分词与匹配两处都用同一归一化。
- 多字段 OR：`getter` 可返回数组（名称 / hash / 下载路径 / 保存路径），数组内任一命中即可。
- 防抖只有一处，**300ms**，在输入框上（`TorrentSearchbar.vue` 用 `lodash.debounce`）；composable 内部 `watchEffect` 是即时重算的。
- 正则生效时搜索框图标换成 `mdi-regex`，用户知道当前是哪种模式。

**SeedArk 落点**：`normalizeSearch` 现在把「非字母数字」全删掉，等于**主动吃掉了 `-` 和 `/`**，所以语法扩展必须先分词再归一化。实现顺序：tokenize（识别引号/排除/正则）→ 普通 token 走现有 `normalizeSearch` 子串匹配 → 排除 token 取反 → 正则 token 走 `new RegExp`（失败降级）。别替换旧行为，做成叠加层，`m team` 命中 `M-Team` 的既有能力必须保住。

### 2.4 两个「字段级」工程做法（next-ui + VueTorrent）

1. **只请求可见列需要的字段**（next-ui `getRequiredRpcFields`）：`BASE_RPC_FIELDS` ∪ 每个可见列的 `rpcFields`；切到 grid 模式再 ∪ `GRID_MODE_RPC_FIELDS`。收益：`torrent-get` 的 payload 与后端序列化成本随列数线性下降；**多下载器聚合时是乘以台数**。
2. **列注册表带版本门控**（VueTorrent）：`propsData`（每列默认 `active`/`order`）与 `propsMetadata`（`type` / `titleKey` / `value(t)` / `sortKey` / `qbitVersion`）分开；渲染前用 `appStore.isFeatureAvailable(ppt.qbitVersion)` 过滤，比如 `root_path` 需要 qB 5.1.0。设置页里拖拽整表一次提交重排 `order`。

**SeedArk 落点**：`defaultColumns` 目前是 `{key,label,visible,width}` 四字段。加两个字段即可获得上面两者：`requires?: { driver?: 'transmission'|'qbittorrent'; minVersion?: string }` 与 `rpcFields?: string[]`。前者让 qB 5.x 专属列（如 API Key 相关、`root_path`）在 4.x 上自动消失，后者喂给后端做字段裁剪。

### 2.5 批量破坏性操作的「进度即反馈」（trick77）

它对 Transmission 的一个真实脾气的处理值得抄：

> `torrent-remove` 是 session 线程上的**同步**处理器，它在 unlink 期间不响应任何其它请求，它的 200 是「完成信号」而不是「受理 ack」。

于是客户端**主动把一次批量删除拆成逐条 `torrent-remove`**，自己维护 `Removing { ids, done, failed[], active, stopped }`，UI 上显示「正在删第 N/M 个」；并且 `failed` **跨运行保留**（「没删掉的必须留在屏幕上，否则这个功能要解决的沉默会以更糟的形式回来」）。

**SeedArk 落点**：`useTorrentActions.remove(ids)` 现在是一次批量调用 + 单条 toast。改成串行逐条 + 进度条 + 失败清单（失败项可重试），对 TR 驱动尤其必要。同一套 `Removing` 结构可复用于「批量移动」（`move_torrents` 同样可能很慢）。

### 2.6 轮询地基（VueTorrent `useTimer`）

三件事，缺一件都会在真实使用中暴露：

1. **重入丢弃**：回调包在 `useTask(...).drop()` 里，任务未完成时新触发被丢弃 —— 慢请求不会堆积。
2. **隐藏页暂停 + 恢复补跑**：`document.visibilityState === 'hidden'` 暂停并记 `performance.now()`；变可见时恢复，并且**若已停超过 30s 且不是 `immediateCallback` 模式，立刻补跑一次**；用 `pausedByVisibility` 把「用户手动暂停」与「可见性暂停」分开，两者互不覆盖。
3. **间隔是 getter**：`interval` 支持 `MaybeRefOrGetter`，可以随设置热改。

配套的主数据策略：间隔默认 **2000ms**，`rid` 增量协议（`full_update` 才整体替换，否则按 `torrents/categories/tags/trackers` 分别 merge + `*_removed` 删除），`403` 视为掉登录直接跳登录页；`shallowRef<Map<hash, torrent>>` + 手动 `triggerRef` 控制重渲染粒度。

**SeedArk 落点**：我们主链路是 WebSocket（`hooks/useWebSocket.ts`），不需要轮询主数据；但 **磁盘空间、站点快照、GeoIP 状态这类「低频兜底」目前散落各处**，统一走一个 `usePolling` 能一次性拿到「重入保护 + 后台暂停 + 补跑」。注意我们已有 `poll_interval` 配置，语义要对齐。

### 2.7 视图预设（VueTorrent filterPresets / qbitwebui customViews）

两家的共性做法，细节都对：

- **只存「当前生效」的条件**：停用的维度存空值，绝不把「用户已闭眼的条件」一起复活（VueTorrent 注释明写这是设计取舍）。
- **集合比较判命中，顺序无关**；`filterType` 仅当相关维度非空时才参与比较。
- 「再次点击当前预设 = 清空」；chip 上有删除按钮，且删除要二次确认。
- 预设可选**是否带排序**（`includeSort`）。
- qbitwebui 更进一步：`customViews` 存 `sortKey/sortAsc/visibleColumns/columnOrder/columnWidths/filter/category/tag/tracker/search` 一整套，即「把当前视图原样存下来」，并做**已知列清理**（读盘时过滤掉已不存在的列 id，缺失的按默认顺序补齐）。

**SeedArk 落点**：zustand 里已有 `filters/sortField/sortOrder/columns/viewMode`，把它们打包成一个 `views: ViewPreset[]` 切片 + 顶部 chip 区即可。清理逻辑必须抄（列 id 会随版本变化）。

### 2.8 日志页（两家都做了，我们完全没有）

| 项 | qbitwebui `LogViewer.tsx` / VueTorrent `stores/logs.ts` |
|:--|:--|
| 取数 | VueTorrent 固定 **15000ms** 轮询 qB `/log`，用 `logs.at(-1)?.id` 做**游标增量**，只取新增 |
| 分页 | 每页 **30** 条（VueTorrent 硬编码） |
| 过滤 | 级别多选（`NORMAL/INFO/WARNING/CRITICAL` 默认全开）+ 消息全文搜索（复用 2.3 的搜索语法） |
| 脏读保护 | `cleanFetchLock`：清空重取期间拒绝二次进入 |
| 上限 | **无**（这是它的 bug，我们必须加 `MAX_LINES` 裁剪） |
| 额外 | 从日志正文正则抽 IPv4/IPv6 外网地址，按地址族各留最新一条 |

**SeedArk 落点**：后端已有结构化日志（`LOG_LEVEL`），加 `GET /api/logs?cursor=`（环形缓冲 + 上限，比如 2000 行）→ 前端一个面板：级别筛选 / 搜索 / 跟随到底（距底 ≤32px 视为在底，用户上滚则停止跟随并给「N 条新」按钮）。这条是**排障刚需**，优先级给到 P0。

### 2.9 一条被多数人忽略的排序细节（trick77）

- **问题优先**：`rank()` 把「有 daemon 错误 → 0」「tracker 有问题 → 1」「校验中 → 2」…「停止 → 7」排序，于是「需要处理的东西永远在最上面」。SeedArk 的 `statusRank` 把 error 排到**最后**（`if (t.error > 0) return 7`）——这是相反的选择。两种都有道理，但配合 2.1 的健康度视图后，**建议至少给一个「需要处理优先」的可选排序**，或在筛选层提供「有问题的」聚合入口。
- **缺失值排两端**：文本列（tracker / 路径）缺失时**两个方向都排最后**（「缺失不是一个小值」）；而未知 ETA 相反，当作最大值处理（「那是个真实的极值」）。
- **每行缓存**：`perRow()` 用 `WeakMap<TorrentSummary, V>` 缓存派生值，并且依赖「轮询只替换变了的行对象」这个前提 —— 未变的行下次排序零成本。这个思路可平移到我们的 `useFilter`（对 `Torrent` 对象做 WeakMap 派生缓存，配合 WS 增量更新只替换变化项）。

### 2.10 其他零散但可直接用的做法

- **目录树计数一次分发**（trick77 `folderTree`）：先按目录数一次，再把每个目录的计数沿路径前缀分发给所有祖先（`within` map），避免「每个文件夹重扫全表」。
- **侧栏宽度的 clamp 与持久化分离**：存「用户偏好值」，显示值由 CSS `clamp(180px, pref, min(420px, 40vw))` 决定 —— 窄窗口不会把你存的数字改小（iPad 旋转一次偏好就丢的经典坑）。
- **密度驱动列集合**（trick77）：`compact` 档换成 6 列（name/size/progress/seeds/ratio/uploaded/added），`comfortable` 档是 9 列；注释写着「第二行原本承载状态文本与路径，现在它们各占一列，Down/Up/ETA 让位」。
- **右键菜单虚拟滚动**（VueTorrent `RightClickMenu.vue`）：`v-virtual-scroll item-height="48"`，并且**按住 Ctrl 时菜单点击不自动关闭**（连续操作）。
- **列宽双击复位**（VueTorrent `TableResize.ts`）：先把 `table-layout` 切 `auto`、清掉 inline width，量出自然宽，再切回 `fixed` 写回，同时删除持久化项 —— 比「固定回默认值」更符合直觉。
- **列宽实现与组件解耦**：只认 `th[data-resizable-key]`，用 `<colgroup>` 承载宽度，`requestAnimationFrame` 合并重绘，`MutationObserver` 监视表头变化（i18n 换语言后重挂把手）。
- **RPC 客户端的 409 重试**（next-ui `rpc-client.ts`）：Transmission 的 CSRF 会话 id 过期返回 409，**只重试一次**拿到新 `X-Transmission-Session-Id`；`result !== 'success'` 抛出 `RPC Error: <result>`，便于 UI 直接展示站点原文。
- **添加面板的「上次用什么」记忆**（flood `util/userPreferences.ts`）：记住上次的 tab / 目的地 / 标签 / 是否 start，下次打开直接落在那页 —— 每天加种的人体感差别很大。

---

## 3. 许可证与合规

| 仓库 | 许可证 | 可借鉴范围 |
|:--|:--|:--|
| flood / VueTorrent | **GPL-3.0** | **只借鉴做法、数值、交互结论**，不要复制源码；SeedArk 是 MIT，混入 GPL 代码会污染授权 |
| trick77 / next-ui / qbitwebui / twc | MIT | 实现层面可参考，仍建议重写而非粘贴（风格与栈都不同） |
| Shift | 无 license 文件 | 视为「保留所有权利」，只看思路 |

本文所有条目均为「读源码后用自己的话复述做法 + 数值」，未摘抄大段实现。

---

## 4. 数值速查表

| 场景 | 值 | 出处 |
|:--|:--|:--|
| 主数据轮询（qB） | 2000ms | VueTorrent `stores/vuetorrent.ts`；qbitwebui `useSyncMaindata`（TanStack `refetchInterval: 2000`） |
| 种子详情-文件/块位图刷新 | 5000ms | VueTorrent `fileContentInterval` |
| 详情-Trackers 刷新 | 5000ms | VueTorrent `Trackers.vue` |
| 详情-Peers 刷新 | 2000ms | VueTorrent `Peers.vue` |
| 日志轮询 | 15000ms / 每页 30 条 | VueTorrent `stores/logs.ts` |
| RSS 刷新（空闲/加载中） | 60000ms / 2000ms | VueTorrent `stores/rss.ts` |
| 搜索输入防抖 | 300ms | VueTorrent `TorrentSearchbar.vue` |
| tracker 判「down」阈值 | 10 分钟 | trick77 `model.ts` `DOWN_AFTER_S` |
| 页面隐藏后恢复补跑阈值 | 30s | VueTorrent `Timer.ts` |
| 列表行高（紧凑/舒适） | 30 / 70（flood）、默认 36（VueTorrent 表）、40 / 56（SeedArk） | 各家 |
| 最小可拖列宽 | 20（flood）、36（VueTorrent）、60（SeedArk，上限 900） | 各家 |
| 侧栏宽度 | 180–420，默认 224，视口上限 40vw | trick77 `state/store.ts` |
| 分页可选档 | -1(无限)/5/15/30/50/100/250/500，默认 15 | VueTorrent |
| 通知分页 | 每页 10 条 | flood `NotificationsButton.tsx` |
| 收入流式通道 | EventSource `/api/activity-stream`（带可见性超时） | flood `actions/FloodActions.ts` |

---

## 5. 未覆盖 / 待验证

- **transmission-web-control**（4709★，已归档）：仅取了仓库元数据。它代表中文社区十年的交互习惯（状态文案、限速与队列 UI、目录与标签概念），若要做「老用户迁移」可以单独调研一轮。
- **Shift**（288★）：只看过文件构成（`shift.js` / `shift_gear.js` / `touch.css` / `terminal.css` / `labels.css`），它的「终端风 / 触屏 / 标签色」三套 CSS 是否值得借鉴**未验证**。
- **shadmission**（5★）：monorepo 结构，代码量小、成熟度低，本次未深入。
- **官方 `transmission/web`**：未纳入（各家已大幅超越）。
- **未做**：任何一家都没有实机运行；跨项目对比只基于源码阅读。VueTorrent 的 clone 提交为 `8da9da2`（`latest_nightly`），flood / trick77 / next-ui / qbitwebui 为浅克隆 HEAD。

---

## 6. 建议的落地顺序

1. **第一批（1–2 天，收益立刻可见）**：2.3 搜索语法、2.1 tracker 健康度 + 2.2 站点别名表、4 里的日志页骨架（后端缓冲 + 前端面板）。
2. **第二批（一周内）**：2.5 批量操作进度、2.8 视图预设 + 每维度静音开关、2.4 列注册表 `requires` + 字段裁剪。
3. **第三批（有余力）**：2.6 统一轮询、2.9 「需要处理优先」排序开关、2.10 的零散细节（双击复位列宽、目录计数一次分发、添加面板记忆上次选项）。

---

## 7. 实施记录（2026-11-19）

已落地 5 条（编号对应 §1.1）：

| # | 项 | 落点 |
|:--|:--|:--|
| 1 | tracker 健康度 + 故障横幅 | 纯逻辑 `utils/trackerHealth.ts`（分类 / 有效 tracker 口径 / 聚合 / 10 分钟阈值 / 首次失败记忆）；React 层 `hooks/useTrackerHealth.ts`（记忆落盘 + 派生缓存）；UI `components/TorrentList/TrackerHealthBanner.tsx`（挂在 `DesktopTable` 表头下与 `GridView` 顶部）、侧栏站点行标点（`components/Sidebar/index.tsx` 的 `siteStats.health`） |
| 2 | 站点别名表 | `utils/siteAlias.ts`（后缀逐级回退）；显示层接入侧栏站点行与列表 Tracker 列；**筛选/策略匹配键不变** |
| 3 | 搜索四语法 | `utils/searchQuery.ts`（纯函数：分词 / 短语 / 排除 / 正则 + 编译失败降级）；`hooks/useFilter.ts` 接入并 re-export `normalizeSearch`；`components/TopBar/index.tsx` 加 300ms 防抖与模式指示 |
| 4 | 批量删除进度与失败留存 | `stores/appStore.ts`（`RemoveJob`）、`hooks/useTorrentActions.ts`（逐条下发 + 连续失败熔断 + 汇总 + toast 动作）、`components/ToolsDialogs.tsx`（进度条 / 失败清单 / 重试）；`api/client.ts` 支持 `silent` 抑制逐条 toast |
| 5 | 列注册表 + 能力门控 | `types/index.ts`（`ColumnRequirement`）、`utils/columns.ts`、`appStore.defaultColumns` 的 `requires`、`DesktopTable` 渲染与列菜单过滤 |

**实施中补的两个防护**（原始调研没提，但这里不做就会踩）：

- **连续失败熔断**：批量删除连续 3 颗失败即中止，剩余条目标「未尝试」而不是逐条等 30s 超时（50 颗就是 25 分钟）。判据是「连续」而非「累计」——偶发失败不该中止整批。
- **关窗即停**：循环每轮检查 `removeJob` 是否已被清空，避免弹窗关掉后后台还在删（那时既无进度也无失败清单）。

**关于第 5 条的「只请求可见列 RPC 字段」：本次未实施，理由记录在此避免后人重复踩**。
后端 `internal/rpc/client.go` 的 `listTorrentFields` **已经**只请求列表字段（不含 `files`/`peers`/`pieces`/`trackers` 等重字段，详情走单独接口），可再裁的只剩十余个标量；
而这些字段里有 `trackerStats`（健康度横幅）、`labels`（侧栏标签分组）、`errorString`（错误分布）、`downloadDir`（目录分组）、`serverName`（聚合归属）等**与「列是否可见」无关**的必需项。
若按可见列裁剪，就必须维护一份「可见列 ∪ 常驻派生字段」的并集，收益（十几个标量）与「某个隐藏列导致派生功能失效」的风险不成比例。
因此改为：**前端先声明 `rpcFields`，等将来真出现一个大字段（如 `comment`/`magnetLink` 这类长文本）进入列表时再启用裁剪**。

验证：`tsc --noEmit` 通过；`vite build` 与 `vite build --mode demo` 通过；两套纯函数行为用本地脚本逐项跑过——
`dev/check-borrowed.mjs`（搜索语法 22 条 + 站点别名 14 条，36 条断言）、`dev/check-tracker-health.mjs`（分类 / 备用域排除 / 停止种子不误报 / 10 分钟阈值 / 重宣告不重置计时 / 恢复遗忘 / 被拒优先 / 影响面聚合，31 条断言）。
两者都靠 `dev/ts-resolve.mjs` + `dev/register-ts-resolve.mjs` 用 `node --experimental-strip-types` 直接跑项目里的 TS 模块（`dev/` 已在 .gitignore 内，不进仓库）。