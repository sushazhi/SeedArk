# SeedArk Go → Rust 迁移约定

## 目录
- 原始 Go 最新源码（只读参考）：`/home/user/seedark-reference/backend`
- Rust 工程：`/home/user/SeedArk-rs`
- 前端源码与静态产物：`/home/user/SeedArk-rs/frontend/src`、`frontend/dist`（dist 编译期由 Rust 后端内嵌；本轮已对齐上游 9d85689 并重建）

## 模块映射（单 crate，模块边界严格对应 Go internal 包）
| Go package | Rust module |
|---|---|
| internal/models | `src/models/mod.rs` |
| internal/driver | `src/driver.rs` |
| internal/config | `src/config.rs` |
| internal/platform | `src/platform/mod.rs` |
| internal/middleware | `src/middleware.rs` |
| internal/applog | `src/applog.rs` |
| internal/state | `src/state.rs` |
| internal/torrentcreate | `src/torrentcreate.rs` |
| internal/notify | `src/notify/mod.rs` (+子模块文件) |
| internal/qbmock | `src/qbmock/mod.rs` |
| internal/qbittorrent | `src/qbittorrent/mod.rs` |
| internal/rpc | `src/rpc/mod.rs` |
| internal/automove | `src/automove.rs` |
| internal/seedpolicy | `src/seedpolicy.rs` |
| internal/speedpolicy | `src/speedpolicy.rs` |
| internal/traffic | `src/traffic.rs` |
| internal/pt | `src/pt/mod.rs` |
| internal/mcpserver | `src/mcpserver/mod.rs` |
| internal/api | `src/api/mod.rs` |
| cmd/server | `src/server/mod.rs` + `src/main.rs` |

## 硬性约定
1. **只改自己负责的模块文件**，不要改 `Cargo.toml`、`src/lib.rs` 或其他人的模块。需要共享依赖或改公共签名时，在最终回复中说明，由组织者统一处理。
2. Rust 使用 axum 0.8 + tokio。公开异步函数用 `async fn`；共享状态用 `Arc<...>`，内部可变状态使用 `tokio::sync::{RwLock, Mutex}` 或 `parking_lot::Mutex`（避免跨 await 持锁）。
3. JSON 字段必须与 Go 结构体 tag 完全一致（Go `omitempty` 用 `Option` + `#[serde(skip_serializing_if = "Option::is_none")]`，指针用 `Option`）。结构体字段用 snake_case，配 `#[serde(rename_all = "camelCase")]` 或逐字段 rename，注意缩写与特殊 tag。API 响应统一 `ApiResponse { code, message, data?, errorCode? }`：成功 `code=0,message="success"`；失败 `code=1,message=...[,errorCode=...]`。
4. 等价迁移 Go 的全部对外行为、边界处理、错误文案、状态文件格式（`sa-state.json` 等文件与 Go 原版尽量可互换读写）。不要只写骨架、TODO 或占位实现。
5. 包级函数/类型/方法命名采用 Rust 惯例（snake_case / PascalCase），尽量对齐 Go 导出名，方便其他模块调用。需要公开供其它模块用的类型/函数必须 `pub`。
6. 不引入 `unsafe`（除 Unix socket/chmod 等必须场景）。错误内部用 `anyhow::Result`；跨模块业务错误可自定义。
7. 每个模块完成标准：实现完整、`cargo check` 通过（可只检查自身；若其他模块尚未实现导致失败，先确保自身无错误并说明）。可移植 Go 的关键单元测试为 `#[cfg(test)]`。
8. 不要修改 `/home/user/seedark-reference`（只读参考）。

## 已提供依赖
axum(ws,multipart), tokio(full), tower, tower-http, reqwest(json,rustls,multipart,stream,gzip), serde/serde_json/serde_yaml, include_dir, base64, futures-util, bytes, regex, sha1, sha2, hmac, hex, url, percent-encoding, chrono, rand, libc, encoding_rs, http, httpdate, tracing, tracing-subscriber, async-trait, thiserror, parking_lot, anyhow。请优先复用，不要重复造轮子；确实需要新 crate 先不要改 Cargo.toml，在回报中列出。

## 输出/回报要求
完成后回报：负责文件列表、实现覆盖范围、已知简化/TODO（必须诚实）、`cargo check` 结果、供下游使用的公开 API 摘要。
---

## 交付说明（Rust 迁移版）

### 工程结构
- 单 crate：`seedark-rs`（库 `seedark_rs`），三个可执行文件：
  - `seedark`：主服务（`src/server/` + `src/api/`，内嵌 `frontend/dist`）
  - `trmock`：Transmission RPC 模拟器（`src/trmock/`，`src/bin/trmock.rs`）
  - `qbmock`：qBittorrent WebUI API 模拟器（`src/qbmock/`、`src/bin/qbmock.rs`）
- 模块映射见上表；所有 Go `internal/*` 包均有对应 Rust 模块，`src/` 约 4.8 万行。
- `frontend/dist` 为前端构建产物，编译期由 `include_dir!` 内嵌，构建/运行不能删除。

### 构建与运行
```sh
export PATH=/home/user/.cargo/bin:$PATH
cargo build --release --bin seedark --bin trmock --bin qbmock
cargo test --lib            # 单元测试
```
- 前端已构建好时可直接 `cargo build --release`；完整重建前端用 `scripts/build.sh`（需 pnpm）。
- 运行环境变量与 Go 版保持一致：`SA_TYPE`（transmission/qbittorrent）、`SA_URL`、`SA_DATA_DIR`、`SERVER_HOST`、`SERVER_PORT`、`POLL_INTERVAL`、`LOG_LEVEL`、`MCP_ENABLED`、`MCP_PORT`、`MCP_TOKEN`、`MCP_ALLOW_DELETE`、`MCP_ALLOW_DANGEROUS`、`GATEWAY_PREFIX`、`API_TOKEN` 等。
- `trmock`/`qbmock` 同时支持 `-flag` 与 `--flag`、`-flag=value` 和 `-h/--help`。

### 行为对照与验证
- 开发期使用 Go 原版二进制（`.reference-bin/`，不随源码包分发）与同一 mock 实例逐端点对照：
  - REST GET 全端点（Transmission 与 qBittorrent 两套驱动）、写操作场景、PT 写场景与非法参数校验、通知/日志/Geo 等均与 Go 对齐；
  - MCP 工具清单（30 基础 + 5 PT = 35）、Schema、协议细节（initialize/ping/tools/list/tools/call、batch、通知、错误码、SSE/JSON、405、`Mcp-Session-Id`）、payload 与调用结果对齐；
  - WebSocket 快照结构对齐；
  - Gateway 前缀注入、API/MCP 鉴权、静态资源/SPA/404、直连 MCP 端口行为对齐；
  - qBittorrent 驱动同一实例下的 GET/写操作对齐；`trmock`/`qbmock` 的 Rust 二进制与 Go mock 冒烟对照。
- 验证结论以每次重新构建后的实际运行结果为准。本轮审计修复仅完成源码编辑与测试代码编写，**未运行** `cargo build/test/check`；单测通过情况以组织者统一 build/test 结果为准（状态见 `AUDIT-STATUS.md`）。

### 已知差异（均非语义/协议破坏）
1. JSON 数值格式：Go `float64` 整数值输出 `0`/`2`，Rust 输出 `0.0`/`2.0`（JSON 数值语义相同；前端 JS 解析后一致）。
2. JSON 字段顺序与 Go map 迭代顺序（`/api/pt/sites/registry` 的 `unassigned` 等）不同，内容一致。
3. `ShouldBindJSON` 类型错误详细文案：前缀均为 `请求体无效: `，Go 为 `json: cannot unmarshal ...`，Rust 为 `serde` 错误信息。
4. `/api/logs` 条目级 `duration`/`time` 与启动日志内容随运行时刻与实现不同；字段形态一致。
5. mock 生成数据的随机源不同（`trmock`/`qbmock` 种子数据按时间/随机数生成），不保证逐条复现 Go mock 的随机结果。
6. 协议边缘：MCP `DELETE` 会话按 stateless 返回 200 空包（Go SDK 为 405）；MCP 畸形 JSON 的具体解析文案不同；`Server::version()` 在无构建信息时返回 `dev`（Go 为编译期版本字符串）。
7. `body_limit` 仅按 `Content-Length` 预检，不做流式截断。
8. PT 地址等外部抓取场景未做真实站点端到端验证；通知渠道真实推送/第三方 Webhook/宿主 fnOS 专属接口/Unix Socket 部署仅完成接口与 mock 层验证。

## 上游 Go 同步基线

> 机器可读清单：`SYNC-BASELINE.json`（与本节同步维护；用于下一次增量同步）。
> 上游仓库：`https://github.com/sushazhi/seedark.git`；本次核对使用干净 clone `/home/user/seedark-upstream`，未改动只读 `/home/user/seedark-reference`。

### 基线
- **上一个基线（Rust 迁移基线）**：`6c9c6f2d514595bf37df49489df25f256f96d409`（`6c9c6f2`，2026-12-20 22:29:32 +0800，`fix: 系统日志统一使用保种台名称`）。
- **本轮同步后的新基线**：`9d85689a6b641b4ea16a3bca5072d85a2a0bdc7f`（`9d85689`，2026-12-27 22:56:08 +0800，`chore: 新增平台边界检查脚本并接入 CI`）。
- **本轮同步范围**：`6c9c6f2..9d85689`，共 35 个提交（已同步 28、已适配 1、不适用 6）；同步日期 2026-12-28。
- **前端 dist**：来源为 Go 9d85689 的 `frontend/` 源码（已完整同步到 `frontend/`，163 个源文件）；在 VM 上用 node v22.24.0 / pnpm 11.7.0 执行 `pnpm install --frozen-lockfile && pnpm typecheck && pnpm build` 重建 `frontend/dist`（304 个文件，约 4.6MB，含 `heal-cache.js`、`sw.js` 与哈希资源）；`index.html` 无内联脚本且引用 `./heal-cache.js`；未打包任何 Web 字体（保持系统默认字体栈）。

### 本轮提交逐条清单
| 提交 | 时间（+0800） | 标题 | 状态 | 对应说明 |
| --- | --- | --- | --- | --- |
| `31802f5` | 2026-12-22 19:25:50 | fix: 修复 Tracker 连接失败未计入错误与告警横幅计时异常 | 已同步 | Tracker 错误口径/聚合模型、Transmission/qB 驱动与 RPC 映射、trmock/qbmock 数据、WS tracker 告警事件与前端展示联动已同步；保留 Rust 零拷贝与共享 Bytes 优化。 |
| `964e20e` | 2026-12-22 19:46:52 | feat: 顶栏新增限速与自动化快捷入口 | 已同步 | 前端源码已同步并由最新源码重建 dist（顶栏限速/自动化入口）。 |
| `1d95d13` | 2026-12-22 20:23:05 | fix: 暂停种子的 tracker 错误不再标错 | 已同步 | 暂停/停止种子 tracker 级错误不计活动错误：models::tracker::active_error 复用到 qB/RPC 映射、做种策略、PT 规则、MCP 工具与 WS 事件。 |
| `3cac868` | 2026-12-22 20:55:56 | fix: Tracker 故障通知按站点聚合并跳过逐种子错误通知 | 已同步 | 新增 models::tracker_health 按主机聚合与 api::tracker_alerts 故障/拒绝告警状态机，WS 轮询调用并广播 tracker 事件；MCP 诊断委托同一模型口径。 |
| `6d0c0d7` | 2026-12-22 22:41:52 | fix: 修正 qBittorrent 会话空闲做种与加密映射并透传 Transmission LPD/UTP 开关 | 已同步 | qBittorrent 空闲做种改 max_inactive_seeding_time*、加密映射修正；API session 透传 Transmission LPD/UTP；文件优先级回读闭环。 |
| `b771785` | 2026-12-22 22:41:53 | fix: 补齐核心 API 参数校验与状态码并规范自动归档规则匹配 | 已同步 | 核心 API 参数校验/状态码（torrent 404/502 映射、location/user 校验、automove/group/seedpolicy 校验）与自动归档双向子串匹配规则已同步，保留直写响应优化。 |
| `1a931e6` | 2026-12-22 22:41:53 | fix: 修复保种台快照编辑覆盖元数据与数据源保存清空地址 | 已同步 | 保种台快照编辑改为合并更新保留未提交元数据，数据源保存空地址沿用旧值，恢复 404/502 区分；补充单测。 |
| `390129b` | 2026-12-22 22:41:53 | fix: 收敛 MCP 断连错误并补齐参数校验与 JSON-RPC 错误响应 | 已同步 | MCP 断连错误收敛到通用提示、rpc/sanitize 连接错误分类、未知方法 JSON-RPC -32601、session 配置范围校验与错误脱敏。 |
| `4f8a5b0` | 2026-12-22 22:41:54 | fix: 通知凭据掩码回显并修复 CSP 阻断前端缓存自愈脚本 | 已同步 | 通知渠道敏感凭据掩码回显/configured 标记/保存沿用旧值；前端索引改为外部 heal-cache.js 并重建 dist（满足 CSP script-src self）。 |
| `aa7f140` | 2026-12-22 22:41:54 | fix: 修复本地建种多文件路径、时间字段与进度百分比 | 已同步 | 前端本地建种多文件路径/时间字段/进度百分比修复随前端源码与 dist 同步；Go 后端该提交无改动，Rust torrentcreate 保持既有实现。 |
| `b1d0d54` | 2026-12-22 22:41:54 | docs: 更新 CHANGELOG 未发布修复条目 | 不适用 | 仅 Go 仓库 CHANGELOG 文档；Rust 用户侧变更由本仓库 CHANGELOG 独立记录。 |
| `bf9f070` | 2026-12-22 22:41:55 | docs: 新增功能性 Bug 排查报告 | 不适用 | 仅 Go 仓库临时 Bug 排查报告文档，不属于可执行实现。 |
| `f4a09e0` | 2026-12-23 20:14:58 | docs: 清理过时的设计调研文档 | 不适用 | 仅删除 Go 仓库过期设计调研文档/mockup，不涉及运行代码。 |
| `4f31bc6` | 2026-12-23 20:15:02 | style: 统一系统字体栈与字重刻度 | 已同步 | 前端系统字体栈与字重刻度随前端源码与 dist 同步；dist 无 Web 字体文件（保持默认系统字体栈）。 |
| `3f6f317` | 2026-12-23 21:23:05 | style: 收敛玻璃视觉并优化桌面与移动布局 | 已同步 | 前端玻璃视觉/桌面移动布局调整随前端源码与 dist 同步。 |
| `6993814` | 2026-12-23 22:38:50 | fix: 恢复顶栏溢出菜单并修复移动端折行与微信 ClawBot 发送 | 已同步 | 微信 ClawBot 发送修复（会话/协议）及顶栏溢出/移动端折行前端修复均已同步并重建 dist。 |
| `cf3c762` | 2026-12-23 22:56:03 | fix: 对齐微信 ClawBot 发送协议并加固状态落盘 | 已同步 | ClawBot iLink 协议字段/会话过期/串行合并队列与状态落盘加固同步，通知渠道掩码联动。 |
| `fde3a94` | 2026-12-23 23:00:38 | fix: 卡片标签 +N 支持悬停查看与点击展开 | 已同步 | 前端卡片标签 +N 悬停/展开随前端源码与 dist 同步。 |
| `7c31052` | 2026-12-24 20:36:27 | feat: 统一桌面与移动端 UI 风格及管理弹层 | 已同步 | 统一桌面/移动 UI 与管理弹层随前端源码与 dist 同步。 |
| `1b07979` | 2026-12-24 21:07:33 | fix: 模拟器按单种上传限速约束速率 | 已同步 | trmock 下载中/做种上传速率按单种 uploadLimit 约束，并补充限速单测。 |
| `4669ed3` | 2026-12-24 21:07:34 | fix: 表格勾选列完整显示并修正全局排序 | 已同步 | 表格勾选列与全局排序前端修复随前端源码与 dist 同步。 |
| `fd22ade` | 2026-12-24 21:28:16 | fix: 收口跨端弹层触控与详情右栏回归 | 已同步 | 跨端弹层触控与详情右栏前端修复随前端源码与 dist 同步。 |
| `24ca1df` | 2026-12-24 21:39:12 | ci: 升级 GitHub Actions 至 Node 24 运行时版本 | 不适用 | 仅 Go 仓库 GitHub Actions Node 24 运行时升级；Rust 仓库无对应 GitHub workflow。 |
| `0bc34fd` | 2026-12-24 21:42:51 | ci: 修正性能对比工作流的默认对比引用 | 不适用 | 仅 Go 仓库性能对比 workflow 默认引用修正。 |
| `eb111d9` | 2026-12-24 21:45:48 | fix: GeoIP 数据库下载支持镜像回退 | 已同步 | GeoIP 下载支持 GitHub 直连→ghproxy 镜像顺序回退与分层超时；保留 Reader<maxminddb::Mmap> 只读 mmap 内存优化，不回退整库 Vec。 |
| `a98f0bb` | 2026-12-24 21:57:15 | ci: 将性能对比改为仅手动按需触发 | 不适用 | 仅 Go 仓库性能对比 workflow 触发方式调整。 |
| `9c60795` | 2026-12-25 19:22:41 | fix: 修复浏览器通知在应用后台时不发送 | 已同步 | 浏览器 Web Push（VAPID ES256/订阅持久化/RFC8291 aes128gcm/投递清理）与前端通知/推送源码、dist 同步；新增 p256 依赖。 |
| `0462a7b` | 2026-12-25 19:25:41 | feat: 分组限速支持按每个种子限速 | 已同步 | SpeedPolicyRule 新增 perTorrent（旧状态缺省 false 兼容），按每种子封顶与共享均分并存；前端分组限速配置同步并重建 dist。 |
| `d6e5a95` | 2026-12-25 22:50:01 | fix: 提升微信 ClawBot 通知投递稳定性 | 已同步 | ClawBot 串行合并队列、retryable 错误分类、15s 发送超时/会话过期与节奏参数同步。 |
| `bf57e53` | 2026-12-26 18:29:44 | fix: 修复界面未打开时不产生通知推送 | 已同步 | 界面未打开时 WS 轮询退到 15s 后台间隔仍生成通知，仅在线客户端广播；通知/告警生成不依赖页面，前端通知源码同步。 |
| `9024327` | 2026-12-26 19:31:43 | fix: 暂停种子不计入 Tracker 健康度与告警 | 已同步 | 暂停/停止种子不计入 tracker 健康度聚合、告警、MCP 诊断与错误筛选；保留驱动/RPC 已同步口径。 |
| `0c9b5f6` | 2026-12-26 21:06:49 | test: 修复 ClawBot 投递测试改写全局节奏参数导致的数据竞争 | 已同步 | ClawBot 投递节奏改为实例状态并修复并发测试数据竞争，合并队列/重试逻辑同步。 |
| `b520e0f` | 2026-12-27 19:12:54 | fix: 修复飞牛语义路径因应用改名始终失效 | 已同步 | fnOS 适配层 trimapi 从 TRIM_APPNAME/TRIM_APP_NAME/网关前缀推导应用名，不写死 transmission，无 app 信息不发请求。 |
| `c213405` | 2026-12-27 22:56:04 | fix: 修复飞牛升级后下载目录授权失效 | 已同步 | fnOS 专属 GET /session/check-dir 目录可写探测收敛到 src/platform/fnos/dirprobe.rs，通用平台不注册；前端 authorize 目录修复随源码与 dist 同步。 |
| `9d85689` | 2026-12-27 22:56:08 | chore: 新增平台边界检查脚本并接入 CI | 已适配 | 平台边界脚本适配到 Rust 源码路径与白名单并纳入本仓库 scripts/check_platform_boundaries.py；Rust 仓库无 Go GitHub workflow，故 CI 接入仅记录为不适用；边界检查在 VM 通过。 |

> 状态说明：「已同步」= 行为/源码已进入 Rust 或前端源码与 dist；「已适配」= 语义保留但按 Rust 项目结构改写到适配位置；「不适用」= 纯 Go 仓库 CI/docs，不影响实现。

### 下一次同步标准流程
1. **拉取上游并确认新基线**：
   ```sh
   git -C /home/user/seedark-upstream fetch origin --tags
   git -C /home/user/seedark-upstream log -1 --format="%H %cI %s" origin/HEAD
   ```
2. **查看增量差异**（以上一次基线 `<old_base>` 到 `<new_head>`）：
   ```sh
   git -C /home/user/seedark-upstream log --reverse --format="%H %cI %s" <old_base>..<new_head>
   git -C /home/user/seedark-upstream diff --stat <old_base>..<new_head> -- backend scripts frontend
   git -C /home/user/seedark-upstream diff <old_base>..<new_head> -- backend/internal/<模块>
   ```
   同时查看后端/前端对应测试文件（`*_test.go`）作为语义验收依据；纯 CI/docs 提交在 `SYNC-BASELINE.json` 标 `not_applicable` 并写原因。
3. **按模块同步**：先同步 `src/models` 的共享模型与诊断口径，再按驱动（`qbittorrent`/`rpc`/`trmock`/`qbmock`）、API/服务、PT、MCP、通知/WS、平台与前端拆分；只改各自文件以免冲突。**禁止把既有 Rust 性能优化改回旧实现**（响应直写、qB Bytes 零拷贝、WS 原生零拷贝帧/full 缓存、GeoIP mmap、jemalloc 参数等）。
4. **平台边界**：fnOS 专属代码只能落在 `src/platform/fnos/**`（前端 `frontend/src/platform/fnos*`），通用核心不得引用；必要时同步调整 `scripts/check_platform_boundaries.py` 白名单并运行：
   ```sh
   python3 scripts/check_platform_boundaries.py
   ```
5. **重建前端 dist**（如果 `frontend/` 或 `frontend/dist` 变化）：
   ```sh
   cd /home/user/SeedArk-rs/frontend
   pnpm install --frozen-lockfile
   pnpm typecheck
   pnpm build
   ```
   验收：`dist/index.html` 无内联脚本、`./heal-cache.js` 存在、`sw.js` 占位符已替换、无 Web 字体文件/外链字体 CSS。
6. **统一构建与测试（VM）**：
   ```sh
   export PATH="$HOME/.cargo/bin:$PATH"
   cd /home/user/SeedArk-rs
   cargo build --release
   cargo test --release
   ```
   对照新 Go 版构建二进制做接口语义冒烟（列表/详情/PT/通知/MCP/WebSocket/fnOS 边界接口），修改热路径后重跑关键基准（`scripts/run_bench_rust_only.py` 或项目基准脚本）确认吞吐/延迟/RSS 未回退。
7. **文档与交付**：更新本节的基线/提交清单与 `SYNC-BASELINE.json`（机器可读），同步更新 `CHANGELOG.md`（面向用户表述）、`AUDIT-STATUS.md`、验证记录，并重新打包累计改动 tar（含最新报告与改动清单）。

### 已知有意差异与注意事项
- **性能优化不得回退**：Rust 已做直写 JSON 响应、Transmission 去深拷贝、PT 缓存与快照批量化、qB 零拷贝/并发/单锁、WebSocket 原生零拷贝帧与 full 缓存、GeoIP 只读 mmap、jemalloc 编译期参数；同步 Go 新逻辑时在这些结构上增量修改，而不是照搬 Go 旧实现。
- **平台边界**：fnOS 专属路径（应用名推导、`/session/check-dir` 目录授权探测）只在 `src/platform/fnos/**`；通用 `Docker/Web` 核心不得出现 fnOS 专属分支；边界脚本后端口径为 `src/**/*.rs`，前端口径为 `frontend/src/**/*.{ts,tsx,js,jsx}`，白名单仅 `src/platform/fnos/` 与装配入口 `src/server/mod.rs`、`frontend/src/platform/fnos*`。
- **纯 CI/docs**：Rust 仓库没有 Go 的 `.github/workflows` 与历史 `docs/mockups`；对应提交保持不适用，不复制 Go CHANGELOG（Rust 用自己的 `CHANGELOG.md`）。
- **已知非语义差异**：JSON 数值格式（如整数与小数的表示）、字段/映射顺序、错误文案细节、mock 随机源、MCP SDK 资源/提示方法的透传差异见上文「已知差异」；新功能（Web Push、ClawBot 实际外网投递、fnOS 实机授权探测）在 VM 仅完成单测/协议/mock 验证，真实环境需另行冒烟。
- **后台轮询与无客户端写基准**：9d85689 起无论有无在线页面均后台轮询（无页面最短 15s），写接口 `hub.bump()` 会立即唤醒一次全量拉取；旧实现无客户端且已有数据时跳过。纯 HTTP 无 WS 客户端压力测试中写接口吞吐下降属于该新增行为的开销，不应为追平旧基准而直接关闭后台轮询（否则关闭页面后无法生成通知）。后续优化方向：无客户端时为 bump 增加短去抖/合并（同时保留有客户端实时更新与 15s 上限），或在通知检测路径复用更轻量的快照；改动需复测并对照 Go 冒烟。
- **本轮验证（2026-12-28）**：`cargo build --release` 0 warning；`cargo test --release` 274+4+4+1 passed；平台边界脚本通过；Go 9d85689 vs Rust 冒烟 23/23 PASS；全 7 阶段 Rust-only 基准 `raw-opt-sync/` 对比 `raw-opt/`，详细异常与归因见 `/home/user/SeedArk-bench/report-sync-9d85689.md`。


## 性能优化与并发修复（审计后）

> 以下条目对应 `/home/user/SeedArk-audit/audit-report.md`；修复验证状态统一为「已验证（2026-12-22）」，以组织者统一 build/test 为准。

### 快照与序列化
- **Arc 共享快照**：WebSocket 轮询的当前模型快照 `cur_torrents` 与上一轮模型 `prev_models` 以 `Arc<Vec<models::Torrent>>` 共享，新客户端接入全量补发与事件比对复用同一份只读快照，避免每轮深拷贝模型集合（`src/api/websocket.rs:66-71`）。
- **WS 字节复用 / 去除中间 `serde_json::Value`**：上一轮每种子的 JSON 字节缓存为 `Arc<[u8]>`；本轮模型与基准一致时直接复用缓存字节，零重新序列化。full/diff 信封按 JSON 字节直接拼接（`marshal_full_envelope_bytes` / `marshal_diff_envelope_bytes`），不再走「字节 → `Value` → 信封」双次 JSON 转换（`src/api/websocket.rs:249-287,560-626`）。

### 分配器与连接池
- **分配器**：release 构建使用 `tikv-jemallocator`（`src/main.rs:4`，依赖见 `Cargo.toml`）。
- **连接池空闲上限**：qBittorrent 与 Transmission 客户端均设置 `pool_max_idle_per_host(8)`，对齐 Go 每主机空闲连接口径（`src/qbittorrent/client.rs:85`、`src/rpc/transmission.rs:182`）。
- **MCP 搜索**：大小写不敏感匹配所需的 `needle_lower` 由调用方先 `to_lowercase()`，匹配函数内不重复分配；列表在进程内按 status/search/site 内存过滤，默认 limit 50、上限 500，语义与 Go 等价（`src/mcpserver/tools.rs:553-595,664-697`）。

### qB 同步语义
- `sync/maindata` 请求 `rid` 固定为 `0`（全量同步），与 Go 参考实现一致，不做增量 rid 递增（`src/qbittorrent/session.rs:305,320`；Go `internal/qbittorrent/session.go:347,364`）。

### WS 注册与退出汇合
- 新客户端注册经 `register_tx.send(client).await` 汇合；服务退出时 `hub.shutdown()` 排空连接、取消 run/poll 后台任务并在时限内 join 句柄（`src/api/websocket.rs:143-159,170-197,471`；调用点 `src/server/mod.rs` 退出流程）。

### 优化轮 2（第二轮，构建/测试与基准已回填）
- **摘要**：API 成功响应由 `ApiResponseBody` 直写信封、去掉 `serde_json::Value` 中间树；Transmission 响应 `mem::take` 去整包深拷贝、Manager 归属标签整批预算单锁解析；PT 台账去掉整表 clone 与整 State 深拷贝、baseline30 批量快照，站点归属 / SiteMatcher / 日期解析结果缓存；qBittorrent 响应 `bytes::Bytes` 零拷贝、预构造 header/URL 前缀、Flight 单锁、详情端点并发、ID 预解析；WS 广播帧改用共享 `bytes::Bytes`、模型 `Arc` 共享；`.cargo/config.toml` 编译期设置 jemalloc `narenas:2` 与脏页 1s decay。对应基准采样与对比结论见下方「基准结果」节。

### 内存专项（第三轮，构建/测试与基准已回填）
- **GeoIP**：`GeoService` 改 `Reader<maxminddb::Mmap>` 只读 mmap（`Cargo.toml` 启用 `maxminddb` `mmap` feature），避免自动下载的 49MiB 数据库整库读入 `Vec<u8>`；下载/回滚/查询降级不变（`src/api/geo.rs`）。
- **WebSocket**：`/ws` 改手写 RFC6455 握手 + 原生零拷贝帧写出（`hyper::upgrade::on` / `TokioIo`，帧头栈上拼接，正文用共享 `Bytes` 切片 `write_vectored`），去除 tungstenite 每连接 `out_buffer` 整帧复制；新增按当前快照 `Arc::ptr_eq` 的 full 信封缓存，保留同源校验/超时/Ping-Pong/4096 入站上限/慢客户端语义（`src/api/websocket.rs`）。

### 优化轮 3（C1/C2/C3/C4/C7 + 同步回退点，2026-12-28 回填）

- **C1 PT 派生快照**：`Service` 增加 5 秒 TTL + 种子列表 `Arc::ptr_eq` 身份绑定的 `RefMemo`（refs / profiles / CalcCtx 含 bonus 缓存）；`overview / ledger / calendar / matrix / detected_sites / site_registry / eviction / snapshots / exams / farm_traffic_range` 复用，排序/裁剪只在副本做；`snapshots()` 消除二次 `resolve_all/bonus_ctx_by_site` 与第二次 `snaps.all()/latest()`。16 个 Service 写路径与 API 的站点规则增删改/批量建规则/PT 设置/tracker 绑定解绑/档案复活均 `invalidate_refs()`（`src/pt/mod.rs`、`src/api/pt.rs`、`src/api/pt_v3.rs`）。
- **C2 Transmission 列表**：`LIST_FIELDS` 并入 `sequential_download`、`group`，`map_torrent` 直接解析；删除列表/详情的第二次 `get_torrent_raw_fields` 二次 RPC 与 `apply_raw_torrent`；保留分组/顺序下载/LPD/UTP/Tracker/列表缓存/flight 语义（`src/rpc/transmission.rs`、`src/rpc/mapper.rs`）。
- **C3 MCP typed 出参**：`list_torrents`、PT 台账/日历/档案/矩阵/注册表、`get_diagnostics`/`get_tracker_health` 改为 typed struct（`serde::Serialize`），不再逐行构建 `Value` 树；key、可选字段省略、空串/空数组、`note`/`nextOffset`、诊断字段与错误脱敏不变（`src/mcpserver/{tools,pt_tools,diagnostics}.rs`）。
- **C4 State 定向读**：新增 `Store::snapshot(|st| …)`（单次读守卫取所需子结构），14 处只读 API 处理器去掉整份 `state.get()` 深拷贝；同一响应多片数据一次守卫取一致快照，RPC `.await` 前释放读锁；写路径与 `Store::update` 不变（`src/state.rs` 及 `src/api/*.rs`）。
- **C7 静态资源**：嵌入文件 `Bytes::from_static(file.contents())` 零拷贝；`/assets/` 哈希 JS/CSS/SVG `public, max-age=31536000, immutable`；HTML/SPA 回退 `no-cache`；SVG 图标等不误标长缓存；404/SPA/网关前缀/HEAD 不变（`src/server/static_files.rs`）。
- **同步回退点**：`poll_loop` 记录 `last_poll`，无 WS 客户端时 `bump()` 触发 500ms 去抖合并（容量 1 signal 合并多次写，不丢最后一次唤醒）；有客户端仍立即唤醒，15s 后台轮询与通知检测上界不变。qB `load_trackers` Arc 化未改（跨模块、条目少、收益有限）；`post_write` 与 qB 列表经去抖收敛后复测提升（`src/api/websocket.rs`）。
- **验证与基准**：`cargo build --release` 0 warning；`cargo test --release` lib 292 + qbmock 4 + trmock 4 + sync_probe 1 全通过；平台边界脚本通过；Go 9d85689 vs Rust 冒烟 23/23 PASS；旧/新 Rust 语义指纹 72/72 PASS；全 7 阶段基准 `raw-opt-round3/` 对比 `raw-opt-sync/`：PT 台账 +22%、MCP 列表 +16–19%、HTTP 写 +11–47%、qB 写 +151%（P95 33.3→4.6ms）、qB 列表 c=50 +23%，全部 errors=0。完整报告 `/home/user/SeedArk-bench/report-opt-round3.md`，对比 JSON `/home/user/SeedArk-opt-round/round3-bench-compare.json`。

## 遗留 / 未覆盖项

- **RPC 取消透传**：`rpc::Manager` 方法尚未接收取消参数，在途 RPC 无法被提前中断；本轮在边界（排队、返回后、循环开头）响应取消并丢弃结果，RPC 层 ctx 透传留待后续跨层改造。
- **PT 阻塞 IO 跨层收口（deferred）**：pt 内 async 路径可达的目录遍历与 `.torrent` 读取已包入 `spawn_blocking`；`vault_*` 同步方法与 `store.rs`/`snap.rs` 落盘写仍为同步签名，整体搬迁需改变锁模型，见 audit-report.md PT-FIND-008。
- **服务超时（deferred）**：未配置 Go 口径的 ReadHeaderTimeout 10s / IdleTimeout 120s；axum 0.8 的 `Serve` 未暴露超时配置，需引入 `hyper-util` 自定义 accept 循环，见 audit-report.md SRV-001。
- **panic 恢复限制**：release profile 为 `panic = "abort"`，该策略下 panic 仍会中止进程；恢复层在 debug/非 abort 策略下生效。
- **未做真实环境验证**：真实下载器与外站 PT、第三方通知推送、Web Push 浏览器端点、ClawBot 实际账号、宿主 fnOS 专属接口、Unix Socket 部署仅完成接口与 mock 层验证；前端源码已同步 Go 9d85689 并在 VM 重建 `frontend/dist`，未做前后端联合压测。

## 基准结果（已回填）

- Go / Rust 优化前 / Rust 优化轮 2 的吞吐、P50/P95/P99、RSS 对比数据已回填（优化轮 1 与优化轮 2 见下方历史记录及本节）：
  - 基准工作区 `/home/user/SeedArk-bench/`：原始数据 `raw/`、基线汇总 `raw/summary.json|csv|md`、基线报告 `report.md`；三方对比 `report-opt.md` / `report-opt.json`。
  - 已知基准异常（qb 单条详情 sample2 双侧对称 404、Rust create `processed=0` 口径、decode 基准单侧解析、两侧 JSON 非逐字节一致）在基准报告中如实保留。

### 优化轮 2（含内存专项，最终回填 2026-12-27）
- **验证**：云主机 VM 上 `cargo build --release` 通过；`cargo test --release` 通过（lib 186、qbmock 4、trmock 4、sync_probe 1，0 failed）；轮1 vs 本轮语义 smoke 14/14 PASS，WS loadgen c=1/10/50 errors=0；优化后二进制 sha256 `7bcdd198205b1763339b876c4bb3e0c6925ca1eed23c56f116e6a8ec0ed543e7`。
- **内存（同机 Go 当前机补测 / Rust 轮1 / 本轮）**：startup 空闲 RSS 60/1000/5000 为 Go 27.50/44.38/116.74、轮1 65.25/80.62/138.42、本轮 **26.68/40.25/102.22** MiB（对同机 Go 0.97×/0.91×/0.88×）；WS c=1/10/50 峰值 RSS 为 Go 48.02/56.04/60.35、轮1 99.36/115.02/215.64、本轮 **56.75/56.15/57.36** MiB（c50 对 Go 0.95×、较轮1 降 73%；c10 基本持平；c1 仍高 1.18×）。其他阶段 RSS 同步下降：HTTP60 25–28、qB 31–37、大列表 42–122、5000 台账 128 MiB，均低于旧 Go 基线。
- **竞态口径**：当前机 CPU 为 Intel Xeon Platinum 8260（旧 `raw/` 为 AMD EPYC 9Y24）；Go 的 startup/ws 已在同机补测至 `raw-go-current/`（只读 `raw/` 未改）。全量重跑期间宿主 `run_delay` 偏高，非内存吞吐低于轮1采样但仍全面高于 Go 基线（get_list_60 2.82–3.16×、get_list_5000 1.34–1.75×、pt_ledger 1.11×、qB 列表 3.29–4.21×、MCP 2.63–4.72×、WS 1.02–1.17×；同机 Go WS c50 159.9 vs 151.2 = 1.06×）；启动 HTTP 就绪 55.1/192.0/777.9ms 均快于同机 Go 151.9/308.6/998.7ms。
- **遗留**：WS c=1 峰值 RSS 仍略高于同机 Go（56.75 vs 48.02 MiB）；宿主 CPU 争用影响非内存吞吐绝对值；基线 qb 单条详情 404、create `processed` 历史异常详见报告第 8 节。

## 最终验证结果（2026-12-22 回填）

- `cargo build --release`：退出 0，**0 warning**（日志 `/home/user/seedark-release-build.log`）。
- `cargo test`：退出 0，lib **181 passed**；集成/其他测试 4 + 0 + 4 + 1 + 0 passed，0 failed（日志 `/home/user/seedark-test.log`）。
- 行为对照 smoke：`/api/torrents`、`/api/torrents/1`、`/api/torrents?status=seeding`、`/api/torrents?search=test` 解析后 60 条数据逐行一致；`/api/pt/overview` 去除生成时间字段后结构完全一致；MCP `list_torrents` 语义一致（JSON 字段顺序差异为已知非语义差异）；WS 首帧 `type=full`、60 条 data 与 Go 深度相等，随后 `start` 触发 diff `updated=1`，第二客户端补发 full 60 条。
- 最终复审发现并修复：WS 注册/注销 `.await`；WS 首轮空列表后误判 full、字节缓存缺失 panic；qB 详情子端点参数名 `hashes`→`hash`；mock 时长参数解析加固；通知品牌/open_id 归一化与轮询退出。均补单测。
- 优化后二进制 sha256：`b96913f18f58dd2a618ae3b41be905892266406de3a9a6a9cc5b0806ba053256`。

## 基准结果（回填）

- 三方对比报告：`/home/user/SeedArk-bench/report-opt.md`、`report-opt.json`；原始数据 `raw/`（Go 基线 + Rust 优化前）与 `raw-opt/`（Rust 优化后）。
- **口径**：Go 基线为同日同机既有采样，优化轮**未重跑 Go**；Go/mock 二进制 sha256 与静态环境校验通过（仅 `seedark-rs` 指纹按预期变化）。各指标取 sample 中位数，errors 合计。
- 关键中位数结论（详见报告）：
  - HTTP60 列表：优化后 RPS 为优化前 1.40–1.87×，对 Go 1.13–1.27×；单条/写/静态对 Go 1.95–4.04×。
  - MCP：list_60 对 Go 4.40–5.58×；search_1000 优化后 4530.9 RPS（优化前 538.6、Go 756.5）；search_5000 1574.2 RPS（优化前 79.7、Go 276.2）。
  - 大列表：1k 列表 173.8/179.4 RPS 对 Go 1.22–1.24×（优化前 0.24–0.26×）；5k 列表 14.1/15.8 RPS 仍低于 Go 0.49–0.59×；PT ledger 7.2 vs Go 22.0（0.33×）。
  - qB：1k 列表 173.1/167.4 RPS 对 Go 1.30/0.99×（优化前 0.21/0.19×）；单条 847.8 RPS 2.63× Go 且 0 错误；写 3187.2 RPS 2.62× Go。
  - WS：c=1 3.5 msg/s、c=10 35.0、c=50 174.9 msg/s，均高于 Go（2.7/29.4/136.3）与优化前（2.5/25.0/72.1）；RSS 仍高于 Go（c=50 263416 vs 64368 KiB）。
  - 启动：HTTP 就绪 60/1000/5000 为 55.60/271.38/1103.19 ms，均快于优化前，5000 与 Go 1095.32 ms 接近；空闲 RSS Rust 68.75/99.66/220.98 MiB 仍高于 Go 25.88/42.12/111.94。
  - 建种：优化后 185.03 ms（Go 747.80、优化前 354.04），processed 与 Go 一致为 134217728。
- 异常/未覆盖如实保留在报告第 8 节：基线 qb sample2 404（优化后为 0）、载荷指纹为不同时刻采样、decode 仅 Go 单侧解析、未覆盖真实下载器/外站/通知。
