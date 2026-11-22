# 对标 MoviePilot v3 与插件生态：SeedArk 功能建议（第二批）

> 与仓库里另外两份 MoviePilot 调研的分工：
> - `docs/moviepilot-frontend-ui-research.md` —— **UI/交互**层（改名、布局、组件）；
> - `docs/moviepilot-pt-capabilities-research.md` + `docs/pt-feature-proposal.md` —— **PT/保种**层（台账、日历、档案库、契约、辅种矩阵、预算、刷流安全子集，均已落地或已立项）；
> - **本篇只谈「能力面」**：那些 SeedArk 现在**一个都没有**、而 MoviePilot 生态已经证明有人用的功能，以及「不登录站点」这条自我约束下**仍然可以做**的形态。
>
> 调研对象：`jxxghp/MoviePilot` **v3 分支**（12.1k★，GPL-3.0，Python/FastAPI + Vue3），提交时间 2026-11-20；
> 插件库 `jxxghp/MoviePilot-Plugins`（`main`，当前 **78 个插件目录**）。方法：读 v3 的 `README`、`docs/doctor.md`、`docs/` 目录清单、`skills/` 目录清单与插件库目录树，**未运行 MoviePilot**，未验证项在文中标注。

---

## 0. 结论先行

MoviePilot 是「媒体库自动化」，SeedArk 是「下载器/保种面板」——两者**不该合并**，但有 8 个能力是**下游面板天然该有、而 SeedArk 完全没有**的。按性价比排序：

| # | 建议 | 一句话理由 | 工作量 | 优先级 |
|:--|:--|:--|:--|:--|
| 1 | **自检与健康探针**（doctor + `/healthz` + 安全模式） | 面板打不开时用户当前**零线索**；fnOS 场景尤其致命 | M | **P0** |
| 2 | **种子名解析器**（单文件基础设施） | 剧集维度、洗版建议、规格搜索全靠它；一次投入四处复用 | S | **P0** |
| 3 | **数据备份 / 恢复** | 台账、契约、档案库、站点规则全是本地 JSON，丢一次就没了 | S–M | **P0** |
| 4 | **统一任务中心**（调度台账 + 手动触发 + 失败退避） | 现在 6 个引擎各自 ticker，用户不知道「下次什么时候跑、上次成没成」 | M | **P1** |
| 5 | **通知渠道**（Webhook 优先，Bark/Telegram 次之）+ 事件白名单 | 策略删了 30 颗种子、站点掉线，只有打开面板才知道 | M | **P1** |
| 6 | **把 MoviePilot / IYUU 当「数据源」对接**（不登录站点） | 站点数据现在全靠手抄；这是补齐短板又**不违反**「不登录站点」的唯一路子 | M | **P0** |
| 7 | **RSS 订阅 → 候选池**（默认不自动加种） | 面板最大的功能空白是「不会自己找片」；但自动加种风险高，先进候选池 | L | **P2** |
| 8 | **`skills/` 目录 + 只读诊断 MCP 工具** | MoviePilot 已把「让 AI 会用我」做成了交付物，我们只差一个目录 | S | **P2** |

**读法（2026-11-20 修订）**：第 1–5 条属于「**按需**」，不是默认建议——它们解决的是「运维者的痛苦」，只有当对应前提成立时才值得做（见 §3.10 的「什么时候才值得做」）；**第 6 条是唯一一条让 SeedArk 已有数字本身变准的**，且它可以缩到「一个拉取任务」，因此上调为 P0，准确性明细见 §3.6.1。

**不建议做**：插件运行时、站点登录/签到/邀请、豆瓣榜单与追剧发现、媒体库刮削、AI 识别种子名、多用户账号体系。理由见 §4。

---

## 1. 对标事实（先看对方有什么）

### 1.1 MoviePilot v3 的架构要点（来自 README 与 `docs/doctor.md`）

- 核心流程：**订阅 → 搜索 → 下载 → 整理 → 刮削 → 媒体库刷新 → 消息通知**；前后端分离（FastAPI + Vue3）。
- 有**统一调度器**与**工作流后台服务**，另有 **Agent 定时任务**、**目录监控**、**命令注册**（`doctor.md` 在描述「安全模式跳过什么」时逐项列了出来，这是最可靠的一手证据）。
- **Agent + Skills**：仓库自带 `skills/` 目录（**16 个** Skill，含 `downloader-operation`、`mediaserver-operation`、`organize-files`、`transfer-failed-retry`、`feedback-issue`、`moviepilot-api` 等），并支持 `npx skills add` 让**别的智能体**获得操作能力。
- **MCP 端点** `/api/v1/mcp`，与自身 Agent 共用一套工具。
- **Doctor 自检**：`moviepilot doctor`（离线、只读检查）、`--json`、`--fix`（白名单安全修复）、`start --safe`（安全模式跳过插件/调度器/Agent/目录监控/工作流）。
- **健康探针**：`/health/ready`（迁移+启动完成后 200，否则 503）与 `/health/live`（进程与事件循环可响应），**均无需 token**，且响应只含最小状态、不泄露路径/表名/异常栈。
- 通知渠道由插件提供，**官方插件库 78 个目录**里有 17 个是消息/转发渠道。

> 一句话：MoviePilot 的「产品成熟度」不只体现在功能多，而体现在**它把「自己坏掉时怎么自救」也做成了功能**（doctor / 安全模式 / 双探针）。这一条恰好是 SeedArk 最缺的。

### 1.2 78 个官方插件 → 10 个能力聚类（目录名统计，非穷举）

| 聚类 | 插件（目录名） | SeedArk 现状 |
|:--|:--|:--|
| 通知渠道 | `barkmsg` `dingdingmsg` `feishumsg` `gotifymsg` `iyuumsg` `mqttpush` `ntfymsg` `pushdeermsg` `pushplusmsg` `webhook` `workwechatmsg` `wxpushermsg` `dynamicwechat` `messageforward` `mediaservermsg` `apprisemsg` `downloadingmsg` | **无**（只有浏览器内 toast） |
| 站点维护 | `autosignin` `invitessignin` `siterefresh` `sitestatistic` `iyuuauth` `iyuuautoseed` | 站点数据**手工抄录**；无签到（且不建议做） |
| 清理/保种 | `autoclean` `cleaninvalidseed` `torrentremover` `torrenttransfer` `speedlimiter` `contractcheck` | **已有**（做种策略 / 已删种识别 / 档案库 / 搬移 / 分组限速 / 保种契约） |
| 订阅/RSS | `rsssubscribe` `autosubv2` `bestfilmversion` | **无**（最大空白） |
| 媒体侧 | `mediaserverrefresh` `mediasyncdel` `libraryscraper` `ffmpegthumb` `personmeta` `episodegroupmeta` `airecognizerenhancer` `tmdbwallpaper` `chinesesubfinder` | **无，且大部分不该做**（见 §4） |
| 运维/自检 | `autobackup` `configcenter` `ipdetect` `linkmonitor` `mpserverstatus` `diagparamadjust` `cloudflarespeedtest` `alidnsddns` `customhosts` `synccookiecloud` | **几乎全无**（这正是 §3.1/§3.3/§3.4 的来源） |
| 下载器命令 | `qbcommand` `trcommand` | **已有**（MCP 工具集 + `transmission_api_request` 透传） |
| 榜单/发现 | `doubanrank` `doubansync` `bangumicoll` `trendingshow` `vcbanimemonitor` | 无（不该做） |
| 元数据/同步 | `neodbsync` `nastoolsync` `remoteidentifiers` `generate-identifiers` | 无（不该做） |
| 杂项内容 | `dailyword` `playletcategory` `zvideohelper` `categoryeditor` `tmdbwallpaper` | 无（不该做） |

> 结论很清楚：**MoviePilot 强在「站点与媒体两侧的自动化」，SeedArk 强在「下载器与保种视角的数据化」**。交集只有「清理/保种/命令」三块，而这三块 SeedArk 已经做得更深（台账、契约、空间清理、辅种矩阵是 MoviePilot 都没有的）。所以这批建议不碰 PT 台账，只补**运维面与数据面**。

---

## 2. 差距矩阵（12 个能力域）

| 能力域 | MoviePilot | SeedArk | 判定 |
|:--|:--|:--|:--|
| 订阅与自动获取 | 核心功能 | 无 | **空白**（§3.7） |
| 站点搜索/索引器 | 核心功能 | 无（**且不该做**：不登录站点） | 保持不做 |
| 站点数据采集 | 站点 API / 签到 / 统计插件 | 手工快照 | **可外部化**（§3.6） |
| 数据清理与保种 | 插件 | **更强**（台账/契约/空间清理/矩阵） | 已领先 |
| 子任务调度中心 | 统一调度器 + 工作流 | 各引擎独立 ticker | **空白**（§3.4） |
| 通知 | 14+ 渠道 | 浏览器 toast | **空白**（§3.5） |
| 自检/诊断 | doctor + 安全模式 + 双探针 | 仅 `GET /` 健康检查 | **空白**（§3.1） |
| 备份/恢复 | `autobackup` | 无 | **空白**（§3.3） |
| 文件名/发行名解析 | recognizer + `episodegroupmeta` | 仅字符串归一化 | **空白但低成本**（§3.2） |
| AI 操作接口 | Agent + Skills + MCP | **MCP（更细的风险分级）** | 已接近，差 skills（§3.8） |
| 媒体库联动 | 核心功能 | 无 | 可选（§3.9） |
| 多用户/权限 | 有 | 单令牌 | 保持不做（§4） |

---

## 3. 八条建议（可直接开工的那几条给了接口草案）

### 3.1 P0｜自检与健康探针（对标 `moviepilot doctor`）

**对方做法**（`docs/doctor.md`，一手证据）：

- `doctor` **离线**运行、**不调自己的后端 API**，直接查本地配置/运行时文件/进程/端口/日志/依赖/数据库/前端资源/Docker 环境；`--json` 给结构化结果；`--deep` 才做慢检查。
- `--fix` **只做白名单修复**（清理指向已退出进程的 runtime 文件、生成合规 `API_TOKEN`），明确**不**删数据库、不改 compose、不删用户数据。
- `start --safe` 安全模式：跳过插件同步、调度器与 Agent 定时任务、目录监控、命令注册、工作流——用于「插件/任务把后端起不来」时先恢复入口，**不改配置**。
- `/health/ready` 与 `/health/live` **免鉴权**，只返回最小状态，**不带路径、表名、异常栈**；详细原因走本地 doctor 或受控 Agent。

**SeedArk 现状**：`README` 里健康检查就是 `GET /`（Dockerfile HEALTHCHECK），没有任何自检入口。用户遇到「面板白屏 / 连不上下载器 / 设置保存不了」时，只能来提 issue，而 issue 里往往缺最关键的事实。

**建议做法**（按投入从低到高）：

1. `GET /healthz`（免鉴权，裸 JSON）：`{ok, version, uptime, downloader: {connected, kind, version}, ws: {clients}, dataDir: {writable}}`，**不含路径与凭据**。
2. `GET /api/diagnostics`（需鉴权）产出「体检卡」：
   - 下载器：连通性 / 驱动类型 / 版本 / RPC 版本 / 认证结果 / 端口测试（TR）；
   - 本机：数据目录可写、`sa-state.json` 可解析、磁盘余量、时区与时钟偏差（偏差 > 2 分钟会让 tracker 全部宣告失败，这是真实且难查的坑）；
   - 依赖资源：GeoLite2 是否就绪、MCP 是否启用与其令牌是否为空、`SERVER_SOCKET` 是否存在但不是 socket；
   - 前端/后端版本是否一致（PWA 缓存旧壳是常见白屏原因）。
3. 前端「设置 → 关于 → 一键体检」：结果按 `ok/warn/fail` 分组，支持**复制为 Markdown** 贴进 issue（doctor 的 `feedback-issue` skill 就是这个思路）。
4. 可选：`/api/diagnostics?fix=1` 只做白名单修复（如重建损坏的 `sa-state.json` 备份、清理陈旧 socket 文件）。

**为什么这条排第一**：它是**唯一一条「不做就永远在给别人擦屁股」的功能**——每个 bug report 都会因此少两轮往返。工作量 M，风险接近零（只读为主）。

### 3.2 P0｜种子名解析器（`parseRelease`）

**对方做法**：recognizer + `episodegroupmeta` + `airecognizerenhancer`（用 AI 兜底识别）。我们用规则就够——**不需要 AI，也不需要联网元数据**。

**SeedArk 现状**：只有 `normalizeSearch`（去标点小写）与「按归一化名称给同内容分组」。所以：
- 台账无法按「剧集」聚合（只能按站点/标签/目录）；
- 无法给「洗版建议」（同一部剧有 2160p 与 1080p 两份时，说不清该留哪份）；
- 搜索只能搜字符串，不能搜 `res:2160p`、`codec:x265`。

**建议做法**：新增 `frontend/src/utils/releaseName.ts`（纯函数）与后端对应实现，输出：

```ts
interface ReleaseInfo {
  title: string          // 主标题（保留中文/日文原样，去掉组名与规格）
  year?: number          // (2024)
  season?: number        // S01 / 第一季
  episode?: number       // E05 / 第05集
  episodeRange?: [number, number]  // S01E01-E12
  resolution?: '2160p'|'1080p'|'720p'|'SD'
  source?: 'BluRay'|'WEB-DL'|'WEBRip'|'HDTV'|'Remux'|'DVDRip'
  codec?: 'x265'|'x264'|'AV1'|'VC-1'
  audio?: 'TrueHD'|'DTS-HD'|'DDP'|'AAC'|'FLAC'
  hdr?: 'DV'|'HDR10'|'HDR10+'|'SDR'
  edition?: 'CC'|'REPACK'|'PROPER'|'Extended'|'Remastered'
  group?: string         // -GROUP 结尾
  isComplete?: boolean   // Complete / 全集 / 全季
  tags?: string[]        // 其余无法归类的 token（中字/国语/简繁…）
}
```

**四处立刻受益**（一次投入，四处复用）：
1. **台账新增「剧集」维度**：按 `title+season` 聚合，一屏看清「这部剧我在 3 个站保了几份、总占用多少」；
2. **洗版建议**：同 `title+season+episode` 下按 `resolution → source → codec → hdr` 排序，标出「更优版本已存在，当前这颗可退役」——**只提示，不删**；
3. **搜索语法扩展**：`res:2160p`、`codec:x265`、`grp:FRDS`、`year:2024`，与刚做完的 `-排除` / `/正则/` 并存；
4. **辅种匹配升级**：现在按「归一化名称」判同内容，遇到 `S01E01` 与 `S01E01-E12` 之类会误判；解析后按「标题+季+集区间」判定，误配大幅下降。

**注意**：解析失败**必须返回原始名称**并标记 `parsed: false`，所有下游（聚合、洗版、搜索）在 `parsed: false` 时退回旧逻辑——不要用「猜」的结果去驱动删种/洗版这类破坏性建议。

### 3.3 P0｜数据备份与恢复（对标 `autobackup`）

**SeedArk 现在会丢什么**（代码核实过的落盘清单，全部没有导出通道）：

| 文件 | 内容 | 丢了会怎样 |
|:--|:--|:--|
| `sa-state.json` | **站点规则 `siteProfiles`**、PT 全局阈值 `ptSettings`、做种策略规则/护栏/日志、分组限速规则、自动归档规则、多服务器配置、引擎已下发限速记录 | 几十个站的 H&R 天数/分享率/时魔参数/等级阶梯要重抄一遍，**几乎不可能复原** |
| `pt/contracts.json` | 保种契约 | 契约提醒与日历标记全失效 |
| `pt/samples.json` | 逐日流量采样（含 `hosts` 站点归属） | 上传量、效率、时魔、站点刷流看板全部归零 |
| `pt/site-snapshots.json` | 站点数据手工快照 | 考核进度与「本地 vs 站点」偏差断档 |
| `pt/vault.json` + `pt/vault/*` | 种子档案与磁力（.torrent） | 删掉的种子无法复活 |
| `traffic/history.json` | 历史流量曲线 | 图表清空 |
| `.env.local` | 界面保存的连接配置（**含密码**） | 要重填；**但它含凭据，默认不该进备份包** |

**建议做法**：
1. `GET /api/backup/export?includeSecrets=false` → 单个 `.zip`（或 tar.gz）：上述数据 + `manifest.json`（版本、导出时间、schema 版本、各文件条目数）。**默认不含 `.env.local` 与任何令牌/密码**，需显式 `includeSecrets=true` 才带上（并给出明显警示）——这一条参照 MoviePilot `docs/secrets.md` 的态度：凭据要么不出机，要么明确告知。
2. `POST /api/backup/import`：**先解析校验**（schema 版本、JSON 结构、关键字段），再**整体替换或按域合并**（站点规则按站点名合并、契约按 infoHash 合并、采样按日取并集），最后写盘；失败**回滚**（与现有「写盘失败返回 500 并回滚内存」同一套纪律）；
3. 「设置 → 数据」页：显示各数据文件的**条目数 + 最后写入时间 + 体积**，一键导出/导入，并给出「上次备份距今 N 天」的温和提醒（不主动外发）；
4. 可选：每日自动快照保留 7 份（本地轮转），只保留最近 N 份，避免把 fnOS 的小系统盘写满。

**为什么 P0**：这是**唯一一条「不做就可能造成不可恢复损失」**的功能，且实现路径与已有的 `pt` 存储层高度重合，工作量小。

### 3.4 P1｜统一任务中心（对标调度器 + 工作流）

**SeedArk 现状**（代码事实）：`time.NewTicker` 分散在 **7 个包**里：`api/websocket.go`、`seedpolicy/service.go`、`speedpolicy/service.go`、`automove/service.go`、`pt/service.go`、`traffic/service.go`、`platform/fnos/update_download.go`——每个引擎各跑各的，对外没有统一口径。**用户看不到任何一条的「下次运行时间 / 上次结果 / 是否失败」。**

**建议做法**（不重写引擎，只加一层「任务台账」）：

```go
type Job struct {
    ID          string    // "seedpolicy" / "speedpolicy" / "automove" / "pt.sample" / "traffic.sample" / "update.check"
    Name        string
    Enabled     bool
    Interval    string    // 展示用
    NextRunAt   time.Time
    LastRunAt   time.Time
    LastResult  string    // ok | error
    LastError   string
    LastCounts  map[string]int  // 例如 {"paused":0,"removed":3}
    RunNow      func() error
}
```

- 每个引擎在启动时向 `jobregistry` 注册自己的 Job（**引擎代码零改动**，只在 `main` 装配处注册）；
- `GET /api/jobs` 返回台账，`POST /api/jobs/:id/run` 手动触发一次（复用现有引擎入口，加锁防重入）；
- 前端「设置 → 自动化 → 任务」：一张表 + 每行「立即运行 / 启用开关 / 上次错误」；
- **失败处置**：连续失败 3 次自动退避（间隔 ×2，上限 1 小时），并把 `LastError` 推到通知（见 §3.5）。这一条对标 MoviePilot 的精髓：**自动化最怕静默失败**。

### 3.5 P1｜通知渠道 + 事件白名单 + 聚合

**对方做法**：14+ 渠道插件。**SeedArk 现状**：0。

**建议做法**（不要一次做 14 个渠道）：

1. 先做**一个通用 Webhook 出站**（JSON POST），这已经能覆盖 ntfy / 企业微信机器人 / 飞书 / PushDeer / 自建中转；
2. 再加 **Bark**（iOS 常用）与 **Telegram Bot**（两个简单 HTTP 调用）；
3. **事件白名单**（比渠道更重要）：

| 事件 | 默认 | 说明 |
|:--|:--|:--|
| 做种策略执行（暂停/删除 N 颗） | 开 | 破坏性动作必须外发 |
| tracker 整站不可达 ≥ 30 分钟 | 开 | 与 §2.1 健康度共用判定 |
| 站点已删种（未注册）新增 | 开 | 该退役的种子 |
| 磁盘余量低于阈值 | 开 | |
| 任务连续失败 | 开 | §3.4 |
| 种子添加/完成 | 关 | 太吵，默认关 |
| 速度/流量摘要 | 关 | 可选日报 |

4. **聚合与去重**：同一事件在 5 分钟内合并成一条（「3 个站不可达」而不是 3 条）；同类事件 24 小时内只提醒一次（与健康度横幅的「按这次故障丢弃」同一套思路）。
5. 渠道密钥存储与现有 `MCP_TOKEN` 同级别（`0600`、可在界面改、不写日志）。

### 3.6 P0｜把 MoviePilot / IYUU 当「数据源」对接（**不登录站点**）

这是本轮**唯一让已有数字本身变准**的一条，也是唯一上调为 P0 的一条：SeedArk 的自我约束是「不登录站点」，代价是**站点侧数据全靠手抄**（站点快照、考核目标、魔力值、等级）。MoviePilot 恰好把这些做成了 API——**已通过 `skills/moviepilot-api/api/site.md` 的接口契约核实**（不再是推断）：

| MP 操作 | 端点 | 返回 |
|:--|:--|:--|
| `site.statistics` | `GET /api/v1/site/statistic` | 所有已配置站点的**最新账号与流量统计** |
| `site.statistic` | `GET /api/v1/site/statistic/{site_url}` | 单个站点同上 |
| `site.userdata.latest` | `GET /api/v1/site/userdata/latest` | 每站最近一次采集的账号统计 |
| `site.userdata` | `GET /api/v1/site/userdata/{site_id}?workdate=` | **按历史日期**的账号统计 + `latest_seeding_only` 做种明细 |
| `site.list` | `GET /api/v1/site/agent` | 站点清单（域名/名称/优先级） |

> 字段级说明：契约文档只给了「账号与流量统计」的语义，**未列出响应字段清单**；但 `site.userdata` 支持 `workdate`（历史）与 `latest_seeding_only`（做种明细），说明它正是「站点侧上传/下载/分享率/做种」这一类数据。**接之前必须先拉一次真实响应核对字段名**，这一步约半小时。

**建议做法**：

1. **MoviePilot 作为可选数据源**：
   - 新增「数据源 → MoviePilot」配置：`baseURL` + `API_TOKEN`（MP 的 token 走 `Authorization` 请求头）；
   - 拉取：`site.statistics`（全站一次拿全）+ `site.userdata.latest`（历史/做种明细按需）；
   - 写入：**只为 `site-snapshots.json` 追加一条来源为 `auto` 的快照**，不改任何规则与台账口径；
   - 边界：只读、只走用户自己配的实例、失败静默退化为手工（面板上标「数据源不可达」）。
2. **IYUU 辅种候选**（`iyuuauth` / `iyuuautoseed` 两个插件证明这条路可行；IYUU 有公开 API，**端点与鉴权未验证**）：
   - 在「多站辅种」里加一列「IYUU 候选」，只展示「本机已有内容 + 目标站可能可辅」的配对；
   - **仍由用户手动确认**，不自动加种；
   - 注意：IYUU 提升的是**辅种矩阵的完整性**，**不提升任何数字精度**（它不提供统计）。
3. **反向**：SeedArk 暴露一个**只读**的 `GET /api/pt/ledger?format=json` 与 MCP 工具（已有），让 MoviePilot 的 Agent 或用户自己的脚本能取「保种台账」——形成互补而不是竞争。

> 这条的价值：把「我不登录站点」从**功能缺陷**变成**架构选择**——站点数据由专业工具采集，SeedArk 只负责「下载器侧真相 + 交叉核对」。

#### 3.6.1 接上之后，哪些数据变准了（逐项对代码口径）

SeedArk 现有的「站点侧数字」全部来自 `SiteSnapshot`（`internal/pt/snapstore.go`，字段：`uploaded` / `downloaded` / `ratio` / `bonus` / `seedBonus` / `levelName` / `seedingCount` / `seedingSize` / `hnrUnsatisfied` / `hnrPreWarning`），**且只能人手工登记**。接上 MP 之后：

| 指标 | 现在怎么来的（代码事实） | 接上之后 | 提升性质 |
|:--|:--|:--|:--|
| **站点倍率**（刷流看板的「站方倍率」） | `farm.go`：只能用**两条手工快照**的 Δ上传 ÷ 本地采样 Δ上传；要求 ≥2 条、间隔 ≥ 半天、读数不能下降，否则明确「算不出」 | 每天（甚至每几小时）自动一条 → 真正的时间序列，倍率从「偶尔能算」变成「一直有」 | **从缺到有** |
| **时魔 Measured**（Δ魔力 / Δ小时） | 同上，依赖两条手工快照的魔力差 | 自动序列 → 连续可算 | **从缺到有**，且这是**唯一对魔改站成立**的口径 |
| **时魔公式参数校准**（B0/T0/N0/L/加成） | 靠人对着站点页反推，CHANGELOG 里那套「对账步骤」就是干这个 | 站点侧每小时魔力/做种积分给锚点 → 从「对账」变「校准」 | **精度提升**（一步到位） |
| **本地 vs 站点偏差**（`SnapshotDiff`） | 有快照才有比值，且是点对点 | 连续序列 → 能算出「本地漏计多少」（别的客户端/别的机器/计数器重置） | **从点到线** |
| 站点上传 / 下载 / 分享率 | 手工抄 | 自动 | 从缺到有 |
| 魔力 / 做种积分 | 手工抄 | 自动（`bonus` / `seedBonus`） | 从缺到有 |
| 等级 / 做种数 / 做种体积 | 手工抄 | 自动 | 从缺到有 |
| H&R 未满足数 / 预警数 | 手工抄 | 自动 | 从缺到有 |
| 考核进度 / 离降级差额 | 手工录目标 | 若 `site.statistics` 含考核字段则可自动（**字段待验证**） | 可能从缺到有 |

**不会变准的（别抱期待）**：

- **本地实测上传增量**——那是我们自己按 60s 采样得到的，本来就准，与 MP 无关；
- **单颗种子的做种人数 / 稀缺度**——来自 TR/qB 的 tracker scrape；MP 的 `site.*` 是**账号级**统计，不含单个种子；
- **「站点已删种」判定**——tracker 宣告「未注册」最及时；MP 反而不一定知道；
- **年龄（`dateCreated`）**——TR 给，qB 能解析才给，否则退化为本地添加时间。MP 的 `pubdate` 只出现在**搜索结果**（`TorrentInfo`）里，拿不到「我库里已有种子」的发布时间。

**一个必须写清的边界**：MP 的这些数字**也是它抓站点抓来的**（页面/API 显示值，可能含四舍五入与更新延迟）。所以它给的是**「站点口径」**，不是绝对真值。但这恰好是 SeedArk 现在完全缺失的那一半——我们只有「下载器口径」。两个口径同时存在、并标清来源，比争论谁更准有用得多。

**为什么成本被我高估了**：不需要做「MP 完整对接」，只需要**一个 adapter（拉 `site.statistics`）+ 一个定时任务 + 一个 `source: auto|manual` 标记**，往已有的 `site-snapshots.json` 追加记录。字段几乎一一对应，估 1–2 人日。UI 上给每条快照标「自动 / 手工」，冲突时取同一天内更晚的一条即可。

#### 3.6.2 实施记录（2026-11-20，已完成）

| 层 | 落点 |
|:--|:--|
| 配置 | `state.State.MoviePilot`（`enabled` / `baseUrl` / `token` / `intervalMinutes` / `lastSyncAt` / `lastError` / `lastCount`） |
| 拉取 | `internal/pt/mpsource.go`：`GET {base}/api/v1/site/statistic?page=1&count=500`，`Authorization: Bearer`；401/403/404 分别给出可读原因；响应包装与数组两种形态都吃，嵌套 `userdata` 会拍平 |
| 字段容错 | 别名表（`uploaded` / `upload` / `total_upload` …、`bonus` / `magic` / `points` …），并解析 `1.5 TB`、`800 GiB`、`8,400` 这类人类可读串；**命不中就当字段缺失，不猜不补 0** |
| 站点归一 | 先过 `MatchSiteProfile`，命中用规则名——否则自动条目与手工条目落在不同 key 上，差值永远算不出来 |
| 去重 | 数值未变且距上一条 < 6 小时 → 不写（心跳保证差值有时间轴）；数值变了但 < 10 分钟 → 不写（防手动连点） |
| 落盘 | 追加进 `pt/site-snapshots.json`，`source=auto`；保留策略沿用既有（每站 400 条 / 180 天） |
| 接口 | `GET /api/pt/source`、`POST /api/pt/source`、`POST /api/pt/source/sync`（令牌只进不出，只回 `tokenSet`） |
| 前端 | 「保种台 → 站点数据」新增数据源卡片（启用 / 地址 / 令牌 / 间隔 / 立即同步 / 上次结果），快照行加「自动」标记，同步成功后快照列表自动刷新 |
| 默认值 | 间隔 30 分钟（可 5–1440）；URL 里粘进 `/api/v1/site/statistic` 也会被归一掉 |

测试：`internal/pt/mpsource_test.go` 5 组（URL 归一、别名/单位解析与嵌套 userdata、去重规则、httptest 端到端含鉴权头与规则名归一、401/0 站点/令牌保留），已随 `go test ./...` 通过。

### 3.7 P2｜RSS 订阅 → 候选池（默认不自动加种）

**对方做法**：`rsssubscribe`（RSS 订阅）+ `autosubv2`（自动追剧）+ `bestfilmversion`（洗版）。

**SeedArk 的边界**：不搜索站点、不登录站点。但**用户自己的 RSS URL**（PT 站给的个人 RSS，带 passkey）不需要登录，只是 HTTP GET。这条能做，但必须**默认保守**：

1. 订阅配置：URL + 轮询间隔（**默认 ≥ 15 分钟**，与 MoviePilot 的站点压力默认值同量级）+ 启用开关；
2. 规则（本地纯规则，不联网）：`include`/`exclude` 关键词、`res:`/`codec:`/`grp:`（复用 §3.2 解析器）、体积区间、免费/折扣优先、`seasons`/`episodes` 范围；
3. **命中后默认进「候选池」**（新页签：待确认列表，显示命中原因、体积、站点、免费状态），用户勾选后一次性加种并打标签；
4. 「自动加种」作为**显式二次开关**，且强制要求：命中数 ≤ N/天、必须带标签、必须「暂停添加」（加完不自动开始）；
5. 全部动作**留痕**（谁触发、哪条规则、哪颗种子），进 §3.4 的任务台账。

**风险提示（必须写在界面上）**：RSS 里可能含「转载限制」内容；不同站对 RSS 拉取频率有不成文规矩；自动加种会让保种义务失控。所以默认「候选池 + 人工确认」不是保守，而是**正确的默认**。

### 3.8 P2｜`skills/` 目录 + 只读诊断 MCP 工具（对标 Skills + `/api/v1/mcp`）

**对方做法**：仓库自带 `skills/`（14 个），别的智能体 `npx skills add` 就能获得操作能力；MCP 与 Agent 共用工具。

**SeedArk 现状**：MCP 工具集已经很完整（含风险分级、`transmission_api_request` 透传、只读 PT 工具），**差的是「怎么让 AI 会用」的说明书**。

**建议做法**：

1. 仓库加 `skills/seedark/SKILL.md`（或 `docs/agent-skills/`）：写清「面板能做什么 / 高危工具怎么开 / 典型工作流」（例如「查为什么这个种子没速度」= `get_torrent` → `get_torrent_sites` → `list_torrents` 过滤同站 → 读 tracker 结果）。
2. MCP 侧补 2 个**只读诊断工具**（与 §3.1 复用同一实现）：
   - `get_diagnostics`：返回体检结果（脱敏）；
   - `get_tracker_health`：返回 §2.1 的健康度聚合（哪些 host 挂了、影响哪些种子）。
3. 这样「AI 排障」才有据可依：现在 AI 能读种子，但读不到「下载器连不上 / 时钟偏差 / GeoIP 缺失」这类根因。

**实施记录（2026-11-20，已完成）**：
- `skills/seedark/SKILL.md` + `skills/README.md`（工具全景、风险分级、4 条工作流、输出约定、不做清单）；
- MCP 工具 `get_diagnostics`（下载器/聚合/会话/磁盘/配置规模/数据源状态/MCP 权限姿态 + `warnings`）与
  `get_tracker_health`（按 host 聚合 `down`/`rejected`/`issues`/`ok`，口径与前端 `utils/trackerHealth.ts` 对齐：
  备用域不计、暂停种子不误报、≥10 分钟才判 down）。两者均注册在两种下载器下（`tools_test.go` 已断言）。
  **与 §3.1 的关系**：工具已落地（只读、不泄露凭据），但独立的「体检页面 / CLI」仍未做——那是 §3.1 的 UI 部分。

### 3.9 P2（可选）｜媒体服务器刷新 webhook（对标 `mediaserverrefresh`）

`auto-move` 完成归档后，出一发 `POST` 给 Emby/Jellyfin/Plex 的库刷新接口，或直接调 MoviePilot 的「整理完成」钩子。**只做「出站通知」，不做刮削、不做元数据、不做库管理**——那是 MoviePilot 的活。工作量 S，价值取决于用户是否有媒体库（fnOS 用户大概率有）。

### 3.10 关于第 1–5 条：它们解决的是「运维者的痛苦」，按需才做

这五条**不会让面板里的任何一个数字变准**，它们只降低「出事时的排查成本」。所以判据不是「好不好」，而是**对应前提是否成立**：

| # | 只有当你满足这个前提时，才值得做 | 不满足时，代价是什么 |
|:--|:--|:--|
| 1 自检/体检 | 你会给别人远程排障，或面板曾因配置损坏/版本不一致白屏过 | 多一个要维护的面；出问题时你本来就是 SSH 进去看日志 |
| 2 种子名解析器 | 你确实想要「按剧集看台账」「洗版建议」或 `res:2160p` 这类搜索 | 纯负债：多一套需要持续维护的正则，而它服务的那三个功能你并不用 |
| 3 备份/恢复 | `/data` 卷**没有**被 NAS 快照 / rsync / 云备份覆盖 | 若整卷已备份，站内备份只是重复劳动；真正缺的只剩「跨版本导入校验」 |
| 4 任务中心 | 你长期开着做种策略/限速/归档的**自动执行**，需要知道「上次跑成功没有」 | 已有「立即执行」按钮与执行日志时，台账只是锦上添花 |
| 5 通知渠道 | 你**离开面板**时代仍有破坏性自动化在跑（自动删种、自动限速） | 你人就在面板边上刷，通知渠道等于给自己发骚扰；可缩成「一条 Webhook + 只推破坏性动作」 |

一句话：**这五条是给「运维一个长期无人值守的自动化系统」准备的；只当个人面板用时，它们确实没必要。** 相比之下第 6 条不一样——它是让「已经在用的四个指标」从「要你手抄才存在」变成「不开面板也在积累」。

---

## 4. 明确不做（以及为什么）

| 不做 | 理由 |
|:--|:--|
| **插件运行时**（Python 动态加载） | SeedArk 是 Go 单二进制 + 内嵌前端，为「可扩展」引入动态执行环境会把「一个二进制扔进 fnOS」这个最大优势打掉。扩展点走 **Webhook 出站 + MCP**，足够 |
| **站点登录 / 签到 / 邀请 / 站点搜索** | 封号风险、cookie 维护成本、与「不登录站点」的定位冲突。需要这些的人本来就在用 MoviePilot——**对接它**（§3.6）比复刻它更划算 |
| **豆瓣榜单 / 追剧发现 / 榜单同步** | 属于「内容发现」，与「下载器面板」无关；且依赖不稳定的第三方数据源 |
| **媒体库刮削 / 元数据 / 字幕 / 缩略图** | 全是 MoviePilot / chinesesubfinder 的地盘，做一半反而是负担 |
| **AI 识别种子名** | 规则解析（§3.2）能覆盖 95%，AI 只会引入不确定性与调用成本；识别失败的场景应该是「退回旧逻辑」，不是「再猜一次」 |
| **多用户账号体系** | 单用户 + 令牌 + 平台网关鉴权（fnOS）已够；多用户会把「每个用户看自己的站点」这套复杂度全引进来。若确需区分，做**只读令牌**（MCP 只读工具集已有基础）即可 |
| **刷流（自动下载刷上传）** | 已在第一批调研里给出「安全子集」结论：只做只读看板 + 建议，不做自动化 |

---

## 5. 建议实施顺序

| 批次 | 内容 | 预估 | 交付判定 |
|:--|:--|:--|:--|
| 第一批 | **§3.6 MP 站点统计 → 快照自动填充**（只做 `site.statistics` 拉到 `site-snapshots.json`，带 `source: auto` 标记） | **1–2 人日** | 站点数据页不再需要手抄；倍率与 Measured 时魔**每天自动有值** |
| 第二批 | §3.2 解析器（**仅当确实要剧集维度/洗版**）+ §3.8 skills 与只读诊断 MCP 工具 | 2–3 人日 | 台账能按剧集聚合；AI 能直接读诊断 |
| 第三批 | §3.3 备份导出/导入（**仅当 `/data` 没被整卷备份**） | 2–3 人日 | 站点规则可导出再导入不变样 |
| 按需 | §3.1 体检卡、§3.4 任务台账、§3.5 Webhook 通知 | 各 2–4 人日 | 前提不成立就别做，见 §3.10 |
| 按需 | §3.7 RSS → 候选池、§3.9 媒体库刷新、§3.6 的 IYUU 辅种候选 | 各 3–6 人日 | 默认不自动加种；默认不刮削 |

**验收指标**（可量化，避免「做完了但没用」）：
- **接上 MP 后，任意一天的站点倍率与 Measured 时魔无需手工登记即有值**，且与站点页面读数误差可比（口径差异要写明）；
- 体检报告能让 ≥ 80% 的 issue 在第一轮就带上环境事实（对比现状：几乎都要追问）；
- 备份导入后站点规则/契约/采样**逐条一致**（用导出文件做回归样本）；
- 任务台账上线后，「策略没生效」类问题从「猜」变成「看上次运行结果」；
- 解析器在自建样本集（≥ 200 条真实种子名，含中文、动漫、合集、多版本）上 `title/season/episode/resolution` 字段准确率 ≥ 95%，失败一律 `parsed: false` 而非错值。

---

## 6. 与现有文档的边界（防止重复立项）

| 已有文档 | 已覆盖 | 本篇不重复 |
|:--|:--|:--|
| `moviepilot-frontend-ui-research.md` | 改名省略、诊断面板（搜索/策略命中解释）、日志流、可拖拽仪表板、PWA 能力 | 本篇不谈 UI 组件 |
| `moviepilot-pt-capabilities-research.md` | 站点管理/签到/统计、保种、H&R、刷流、发种、订阅搜索、通知、插件体系（**能力盘点**） | 本篇只取其中的「调度器/doctor/skills」做落地设计 |
| `pt-feature-proposal.md` | 台账、释放日历、档案库、发种台、同内容矩阵、候选池（**已落地 MVP**） | 本篇的「候选池」只作为 §3.7 的落点引用 |

---

## 7. 一句话总结

MoviePilot 值得学的不是「它有多少功能」，而是两件事：**（a）它把「自动化系统怎么不静默坏掉」当成了产品的一部分**（doctor、安全模式、双探针、任务台账、通知）——这部分按需；**（b）它把「站点侧口径」做成了可被别的程序读取的接口**（`site.statistic(s)` / `site.userdata`）——这一部分对 SeedArk 是**直接补数据**，优先级最高。

换句话说：先接数据（让数字变准），再谈运维（让人少受罪）。

---

## 8. 信源

- `jxxghp/MoviePilot` v3 `README.md`（架构、Agent/Skills、MCP `/api/v1/mcp`、REST API 指向 api.movie-pilot.org）
- `jxxghp/MoviePilot` v3 `docs/doctor.md`（doctor 只读检查项、`--fix` 白名单、`--safe` 安全模式、`/health/live` `/health/ready`、`API_WORKERS=1` 约束）
- `jxxghp/MoviePilot` v3 `docs/` 目录清单（`agent-execution.md`、`architecture-overview.md`、`subscribe-lifecycle.md`、`mcp-api.md`、`site-api-integration.md`、`widgets.md` 等）
- `jxxghp/MoviePilot` v3 `skills/moviepilot-api/SKILL.md`（操作白名单：`site.statistics`、`site.userdata`、`scheduler.*`、`database.backups.*` 等，见 §3.6 表格）
- **`jxxghp/MoviePilot` v3 `skills/moviepilot-api/api/site.md`（站点接口契约：`site.list` / `site.statistics` / `site.userdata` / `site.userdata.latest` / `site.userdata.refresh` 的端点、鉴权范围与分页语义；`TorrentInfo` 的 `pubdate`/`seeders`/`volume_factor`/`hit_and_run` 字段）**
- `jxxghp/MoviePilot` v3 `skills/` 目录清单（16 个 Skill：`downloader-operation`、`mediaserver-operation`、`organize-files`、`transfer-failed-retry`、`feedback-issue`、`moviepilot-api` 等）
- `jxxghp/MoviePilot-Plugins` `plugins/` 目录树（78 个插件，能力聚类见 §1.2）
- SeedArk 本仓库代码事实：`internal/pt/snapstore.go` 的 `SiteSnapshot` 字段与 `SnapshotDiff` 注释、`internal/pt/farm.go` 的倍率计算与「算不出」的三种前置条件、`internal/pt/service.go` 的站点分享率口径注释；`time.NewTicker` 分布在 7 个包（`api/websocket.go`、`seedpolicy/service.go`、`speedpolicy/service.go`、`automove/service.go`、`pt/service.go`、`traffic/service.go`、`platform/fnos/update_download.go`）；`grep` 结果：无 telegram/webhook/bark 等通知渠道、无 healthz/diagnostics 端点、无发行名解析、落盘文件为 `sa-state.json` + `pt/{contracts,samples,site-snapshots,vault,state}.json` + `traffic/history.json`

> 仍标注**未验证**的一处：`site.statistics` / `site.userdata` 的**响应字段清单**（契约文档只给了语义「账号与流量统计」，未列字段名），以及是否包含「每小时魔力 / 考核进度」。接之前先拉一次真实响应核对，约半小时。IYUU 的公开 API 端点与鉴权同样未验证（仅由 `iyuuauth` / `iyuuautoseed` 两个官方插件目录名推断可行）。