# 审计状态（AUDIT-STATUS）

> 对应审计汇总：`/home/user/SeedArk-audit/audit-report.md`（60 条发现，逐条明细见该报告第 3 节）。
> 更新日期：2026-12-28（上游 Go 同步验证 + 优化轮 3）；审计基线 2026-12-22。本工程为 Go → Rust 重写，对照参考 `/home/user/seedark-reference/backend`（只读）。

## 1. 验证口径（重要）

- 本轮审计修复仅完成**源码编辑与测试代码编写**，**未运行** `cargo build/test/check`、`go build`、服务/mock/压测或任何重 CPU 命令。
- 下列所有 `fixed` / `partial` 条目状态均为 **已验证（2026-12-22）**：编译正确性、类型/借用检查、依赖可用性与单测通过情况，以组织者统一 build/test 结果为准；
- 集成级行为（真实网络/socket、完整 Service 依赖链、服务装配）未在本轮单测覆盖，缺口清单见 audit-report.md 第 5 节。

## 上游同步验证（2026-12-28，云主机 VM）

- **基线**：Go 上游 `6c9c6f2d514595bf37df49489df25f256f96d409`（2026-12-20）→ `9d85689a6b641b4ea16a3bca5072d85a2a0bdc7f`（2026-12-27），共 **35 提交**：同步 28、适配 1（`9d85689` 平台边界脚本按 Rust 适配为 `scripts/check_platform_boundaries.py`）、不适用 6（Go CHANGELOG/Bug 报告/删除 docs/3 个 GitHub CI workflow）。基线与逐条清单见 `MIGRATION.md`「上游 Go 同步基线」与 `SYNC-BASELINE.json`。
- **领域**：Tracker 错误/健康度/按主机告警及暂停排除；qB/Transmission 驱动与 mock（max_inactive_seeding_time、文件优先级 6/1、Tracker 按条目 60s TTL 并发 8、列表回填错误、LPD/UTP 透传、trmock 单种限速）；`b771785` 参数校验/状态码；`0462a7b` 每种子限速；PT/Geo（下载镜像回退+保留只读 mmap）；MCP 错误分类/脱敏与 `-32601`；Web Push（VAPID ES256 / RFC8291）、通知凭据掩码与 `configured`、ClawBot iLink/队列/超时；fnOS `trimapi` 去写死 + `dirprobe`；前端源码同步 9d85689 并重建 dist（304 文件/4.6MB，无 Web 字体）。
- **构建 / 测试**：`cargo build --release` 退出 0、**0 warning**（`/home/user/SeedArk-opt-round/sync-build3.log`）；`cargo test --release` 退出 0：lib **274 passed**、qbmock 4、trmock 4、sync_probe 1，0 failed（`sync-test3.log`）；边界脚本输出「平台边界检查通过：通用前后端未发现 fnOS 专属实现。」rc=0；最终二进制 `target/release/seedark` sha256 `55096fcc2e65f0c7f8ef84fc46342e1fbbf0a2a3fd3da053001f2edff90338d2`。
- **Go 对照冒烟**：编译 Go 9d85689 二进制（43MB）与 Rust 同行语义对比，**23 PASS / 0 FAIL**（`sync-smoke-final.log`）；覆盖 Transmission/qB 列表、详情、PT 台账、session/servers/overview/settings、通知掩码与 Web Push key、MCP list/未知方法、session LPD/UTP 等。冒烟发现并修复：qB tracker 字段 `num_leeches`、通知 `configured` 仅含 true 键且空 map 省略、Web Push HKDF 原始字节拼接、ClawBot 15s 超时接线等。
- **全量基准复核**：`raw-opt-sync/`（7 阶段，`scripts/run_bench_sync_verify.py`），对比上一优化轮 `raw-opt/`；详见 `/home/user/SeedArk-bench/report-sync-9d85689.md` 与 `/home/user/SeedArk-opt-round/sync-bench-compare.json`。多数用例持平或提升（MCP +34%~+90%、WS +25%~+42%、PT 台账 +28%、qB 详情持平、建种 167ms、解码更快），所有 errors=0。**注意回退项**：无 WS 客户端场景的写接口（`post_write_60` 0.60–0.92×、`post_write_qb_1000` 0.32×）下降，根因是 9d85689 新增「无页面也后台轮询 + 写操作 Bump 立即唤醒全量拉取」，纯 HTTP 基准无客户端时旧版跳过轮询；属上游行为新增开销而非既有优化被破坏，记为后续优化点（无客户端时 bump 去抖/合并）。`get_list_5000` 0.76–0.80×、qB 列表 c=50 0.83× 记录为追踪项；startup 空闲 RSS 更低但就绪时间有抖动（20–212ms），不据此宣称进一步内存优化。
- **遗留/风险**：Web Push/ClawBot 真实外网投递未端到端；fnOS 专属接口未真机；真实 qB/Transmission 未联调；基准客户端/服务端共置 2 vCPU，Go 旧基线跨 CPU；JSON 数值格式等非语义差异；本地 Windows 镜像树未在 VM 验证，以累计 tar 为准。

## 优化轮 3（C1/C2/C3/C4/C7 + 同步回退点，2026-12-28，云主机 VM）

- **范围**：按 `/home/user/SeedArk-opt-round/optimization-candidates.md` 与确认范围实施 C1 PT 短 TTL 派生快照（5s + 种子列表 Arc 身份，10 端点复用，`snapshots` 去二次 resolve/bonus 与二次 all/latest；16 个 Service 写路径 + API 站点规则/PT 设置/tracker 绑定/复活失效）、C2 Transmission `LIST_FIELDS` 并入 `sequential_download`/`group` 合并第二次 RPC、C3 MCP 列表/PT 台账/诊断改 typed struct 直接序列化、C4 `Store::snapshot` 定向读去 14 处整状态深拷贝、C7 静态资源 `Bytes::from_static` 零拷贝 + `/assets/` immutable 缓存头，以及无 WS 客户端 `hub.bump()` 500ms 去抖（有客户端实时、15s 通知上限不变）。未改 C5/C6/C8/C9/C10/C11/C12/N1/N3/N4；Tracker 告警口径、Web Push/ClawBot、MP 防重入、MCP 错误响应、fnOS 边界均保持。
- **构建/测试**：`cargo check --all-targets` 与 `cargo build --release` 退出 0、**0 warning**（`/home/user/SeedArk-opt-round/round3-check6.log`、`round3-build-final.log`）；`cargo test --release` 退出 0：lib **292 passed**（274 基线 + 18 新增）、qbmock 4、trmock 4、sync_probe 1，0 failed（`round3-test2.log`）；平台边界脚本通过 rc=0。最终二进制 sha256 `c7ec2cb3d6984210771e90aec46e68010a2e105f596dfcf1db3d2ee2dae9880e`。
- **行为验证**：旧同步后 Rust vs 本轮 Rust 语义/载荷指纹对照 **72 PASS / 0 FAIL**（Transmission 60/1000/5000 各端点、PT sample 写后刷新、qB 200、11 个 MCP 工具、静态页面/哈希 JS 缓存头；仅归一化时间字段与 HashMap 顺序，`/home/user/SeedArk-opt-round/round3-semantic-final.log`）；Go 9d85689 vs Rust 冒烟仍 **23 PASS / 0 FAIL**（`round3-go-smoke.log`）。
- **基准（`raw-opt-round3/` vs `raw-opt-sync/`，全部 errors=0）**：PT 台账 5000 +22%；MCP list_torrents 60 +16–19%，search 持平/微增；HTTP get_list 60 +6–11%、get_single +5–15%；`post_write_60` +11–47%（P95 下降）、`post_write_qb_1000` **+151%**（1440→3617 ops/s，P95 33.3→4.6ms，RSS 39.0→28.4MiB）；qB 列表 c=50 +23%；Transmission 列表 1000 持平（0.99–1.02×）、5000 c=10 +10% / c=50 0.98×；WS 持平到 +7%；静态 JS +7–10%（c=100 0.93× 抖动）。startup 与 MCP search RSS 存在单轮波动，未据此宣称收益；完整数据与归因见 `/home/user/SeedArk-bench/report-opt-round3.md`、对比 JSON `/home/user/SeedArk-opt-round/round3-bench-compare.json`。
- **遗留弱项**：`get_list_5000` c=50 0.98× 与旧优化轮差距仍受同步新增 Tracker 回填/映射与宿主噪声影响；C2 RPC 合并吞吐收益有限（mock 瓶颈不在 RPC 往返）；无客户端 500ms 去抖窗口内最终通知有 ≤500ms 延迟；C1 5s TTL 对新外部写入路径有陈旧上界；startup/部分 RSS 单轮波动未多轮复测；前轮 Web Push/ClawBot/fnOS/真实下载器未端到端遗留不变。

## 2. 状态总览

| 状态 | 条数 | 含义 |
| --- | --- | --- |
| fixed | 57 | 已按方案修改，已验证（2026-12-22） |
| partial | 1 | 部分修复，另有 deferred 子项（SRV-001 panic 恢复层） |
| deferred | 2 | 本轮不修复，附原因与后续建议 |

按严重级别：High 4 ｜ Medium 18 ｜ Low 38（沿用审计原始标注）。

## 3. Deferred / 部分修复清单

| ID | 模块 | 级别 | 状态 | 原因与后续建议 |
| --- | --- | --- | --- | --- |
| SRV-001 | MCP / 平台 / 配置 | Low | deferred | 未配置 Go 口径的 ReadHeaderTimeout 10s / IdleTimeout 120s。axum 0.8 的 `axum::Serve` 未暴露 read-header/idle 超时；底层 `hyper-util` Builder 超时需自定义 accept 循环，且 `hyper-util` 未在 `[dependencies]` 声明。后续可加 `hyper-util`，用 `auto::Builder` 设置 `http1.header_read_timeout` / `http1.idle_timeout`，复用现有 `with_graceful_shutdown` 退出信号。 |
| PT-FIND-008 | PT 站点同步 | Low | deferred（部分修复） | pt 内 async 路径可达的目录遍历与 `.torrent` 读取已包入 `spawn_blocking`；`vault_torrent_bytes/vault_detail/vault_list/vault_remove` 为同步方法被同步 handler 直接调用，`store.rs::write_json`/`snap.rs::save_data` 落盘写为临时文件+rename 短操作且锁在同步方法内部，整体搬迁需把持锁闭包一并迁移、改变锁模型。建议后续跨层评估是否将快照/档案落盘收口到阻塞线程池。 |
| SRV-001（RPC 侧记） | RPC / 状态 / WS / 中间件 | Low | partial | panic 恢复层已 fixed：请求在独立 `tokio::spawn` 任务内执行，panic 被 `JoinError` 捕获后记日志并回 500，对齐 Go `gin.Recovery()`；超时项同上一条 deferred。已知限制：release profile 为 `panic = "abort"`，该策略下 panic 仍会中止进程，恢复层仅在 debug/非 abort 策略下生效；修改 `Cargo.toml` 超出本轮范围。 |

> 两条 SRV-001 为同一超时项的 MCP 侧记与 RPC 侧记，audit-report.md 合并为一条，不重复计为新缺陷。

## 4. 本轮已落地的优化与修复（已验证（2026-12-22））

### 性能优化
- **Arc 共享快照**：WS 当前模型快照与上一轮模型以 `Arc<Vec<models::Torrent>>` 共享，避免每轮深拷贝模型集合（`src/api/websocket.rs:66-71`）。
- **WS 字节复用 / 去除中间 `serde_json::Value`**：上一轮每种子字节缓存为 `Arc<[u8]>`，模型一致时零重新序列化；full/diff 信封按 JSON 字节直接拼接，不再做「字节 → Value → 信封」双次转换（`src/api/websocket.rs:249-287,560-626`）。
- **jemalloc 分配器**：release 使用 `tikv-jemallocator`（`src/main.rs:4`）。
- **MCP 零分配搜索**：匹配所需小写串由调用方先 `to_lowercase()`，匹配函数内不重复分配；进程内内存过滤，默认 limit 50、上限 500（`src/mcpserver/tools.rs:553-595,664-697`）。
- **连接池空闲上限**：qB 与 Transmission 客户端均 `pool_max_idle_per_host(8)`（`src/qbittorrent/client.rs:85`、`src/rpc/transmission.rs:182`）。
- **qB rid 语义**：`sync/maindata` 的 `rid` 固定 `0`（全量同步），与 Go 一致，不做增量 rid 递增（`src/qbittorrent/session.rs:305,320`）。

### 性能优化（第二轮，构建/测试与基准已回填）

- **API 信封直写序列化**：成功响应由 `ApiResponseBody` 直接 `serde_json::to_vec` 成信封体，去掉 `serde_json::Value` 中间树与二次遍历，大列表/台账响应不再分配 Value 树（`src/models/mod.rs:166`、`src/api/util.rs:23-59`）。
- **Transmission 响应去深拷贝**：整包响应 Value 用 `mem::take` 取出，避免整包深拷贝；Manager 归属标签整批预算并走单锁解析，标签结果按版本缓存（`src/rpc/transmission.rs:286,314`、`src/rpc/manager.rs:108,436-477`）。
- **PT 台账减负**：去掉整表 clone 与整 State 深拷贝；baseline30 批量快照；站点归属 / SiteMatcher / 日期解析结果缓存复用（`src/pt/mod.rs:243`、`src/pt/rules.rs:82-101`）。
- **qBittorrent 零拷贝与并发**：响应持有 reqwest 返回的 `bytes::Bytes`，不再整包 `to_vec` 拷贝；预构造 origin/referer header 与 URL 前缀；Flight 结果单锁；详情端点并发；ID 预解析（`src/qbittorrent/mod.rs:103-104`、`src/qbittorrent/client.rs:241,270`）。
- **GeoIP 只读 mmap**：`GeoService` 由 `Reader::open_readfile`（整库 49MiB 读入 `Vec<u8>` 常驻）改为 `Reader<maxminddb::Mmap>` 只读映射，仅触碰查询页；自动下载/临时文件/失败回滚/降级语义不变（`src/api/geo.rs`、`Cargo.toml` 启用 `maxminddb` 的 `mmap` feature 引入 `memmap2`）。
- **WS 原生零拷贝帧写出**：`/ws` 改手写 RFC6455 握手与读写循环（`hyper::upgrade::on` + `TokioIo`），帧头仅在栈上拼 10 字节，正文直接用共享 `bytes::Bytes` 切片 `write_vectored` 写出，不再经 tungstenite 每连接 `out_buffer` 整帧复制；新增按当前快照 `Arc::ptr_eq` 校验的 full 信封缓存；保留 Origin/同源校验、读/写超时、Ping/Pong、入站 4096 上限、慢客户端队列语义（`src/api/websocket.rs`）。
- **jemalloc 编译期参数**：`.cargo/config.toml` 经 `JEMALLOC_SYS_WITH_MALLOC_CONF` 编入 `narenas:2`、脏页/muzzy 页 1s decay，降低 arena 碎片与空闲 RSS（`.cargo/config.toml`）。
- **验证（2026-12-27，云主机 VM）**：`cargo build --release` 0；`cargo test --release` 通过（lib 186 passed、qbmock 4、trmock 4、sync_probe 1，0 failed）；版本对比 smoke（轮1 vs 本轮，60/1000 条 Transmission 与 qB 200 条）14/14 PASS，WS loadgen c=1/10/50 errors=0；优化后二进制 sha256 `7bcdd198205b1763339b876c4bb3e0c6925ca1eed23c56f116e6a8ec0ed543e7`。

### 并发 / 行为修复
- **WS 注册与退出汇合**：新客户端注册经 `register_tx.send(client).await`；退出时 `hub.shutdown()` 排空连接、取消后台任务并 join 句柄（`src/api/websocket.rs:143-159,170-197,471`）。
- **WS 读/写超时与帧上限**：60s 读超时（Pong/入站帧复位死线）、4096 入站帧上限、10s 写超时（`src/api/websocket.rs:446-535`）。
- **RPC flight**：leader 独立任务、错误非破坏性共享、迟到等待者不挂起（`src/rpc/manager.rs`、`src/rpc/transmission.rs`）。
- **状态丢更新**：`Store::update` 全程持写锁完成 clone→fn→落盘→发布（`src/state.rs:809-820`）。
- **其余模块对齐**：API 头值/参数解析、qB 驱动 bencode 边界与添加判定、MCP 协议边界与配置解析、通知渠道归一化与轮询退出、建种/策略/限速/自动移动取消透传、PT 防重入/时区/翻页/流式截断等，明细见 audit-report.md 第 3 节。

## 5. 遗留 / 未覆盖项

1. **RPC 取消透传**：Manager 方法尚未接收取消参数，在途 RPC 无法提前中断；边界已响应取消，RPC 层 ctx 透传留待跨层改造。
2. **PT 阻塞 IO 跨层收口**：见 PT-FIND-008（deferred）。
3. **服务超时**：见 SRV-001（deferred）。
4. **panic=abort 限制**：恢复层在 release abort 策略下不生效。
5. **真实环境未验证**：真实下载器与外站 PT、第三方通知推送、Web Push 浏览器端点、ClawBot 实际账号、宿主 fnOS 专属接口、Unix Socket 部署仅完成接口与 mock 层验证；前端源码已同步 9d85689 并在 VM 重建 `frontend/dist`，未做前后端联合压测。
6. **已知非语义差异**：JSON 整数值格式（Go `0`/`2` vs Rust `0.0`/`2.0`）、JSON 字段顺序、类型错误文案、mock 随机源、MCP DELETE 会话边缘行为等，见 `MIGRATION.md` 已知差异。

## 6. 基准结果（已回填）

> 本节保留优化轮 1 的对比口径与异常说明；优化轮 2 采样与结果见下方小节。

| 占位项 | 位置 | 口径 |
| --- | --- | --- |
| Go / Rust 优化前 / Rust 优化后吞吐（req/s、msg/s、bytes/s） | `/home/user/SeedArk-bench/report-opt.md`、`report-opt.json` | 各用例各并发档位，中位数；比值 后/前、后/Go、前/Go |
| P50 / P95 / P99 延迟与 RSS 峰值中位数 | 同上 | 与基线 `raw/summary.json|csv|md` 同口径 |
| 基线对照结论与异常说明 | `/home/user/SeedArk-bench/report.md` | 已如实保留：qb 单条详情 sample2 双侧对称 404；Rust create `processed=0` 口径异常；decode 基准仅用 Go encoding/json 解析两侧载荷；两侧 JSON 非逐字节一致（约 4 字节/条） |

- 基线原始数据：`/home/user/SeedArk-bench/raw/`；优化轮输出目录：`/home/user/SeedArk-bench/raw-opt/`；重跑与对比脚本：`scripts/run_bench_rust_only.py`、`scripts/compare_opt.py`。
- Go 基线为同日同机既有采样，优化轮**未重跑 Go**；对比时需在报告中标注该口径。

### 优化轮 2（含内存专项，最终回填 2026-12-27）

- 报告与原始数据：`/home/user/SeedArk-bench/report-opt.md`、`report-opt.json`；全阶段重跑 `raw-opt/`（7 阶段完整）；同机 Go 内存基线补测 `raw-go-current/`（只读 `raw/` 未改动）；脚本 `scripts/run_bench_rust_only.py`、`scripts/compare_opt.py`、`/home/user/SeedArk-opt-round/run_go_current.py`。
- **口径**：当前机 CPU 实测 `Intel(R) Xeon(R) Platinum 8260 @ 2.40GHz`（旧 `raw/` 为 AMD EPYC 9Y24）。为内存指标公平性，在当前机用未改动的 Go 二进制补测 `startup` 与 `ws`；其余阶段仍对比既有 Go `raw/`。全量重跑期间 2 vCPU 宿主 `run_delay` 偏高，HTTP/列表吞吐低于上一轮采样（如 HTTP60 列表 5.1–5.3k RPS），但相对 Go 基线仍全面领先；内存与同机补测结果见下。
- **内存（同机 Go 当前 / Rust 轮1 / Rust 本轮，中位数）**：
  - 空闲 RSS（MiB，startup 60/1000/5000）：Go 27.50/44.38/116.74，轮1 65.25/80.62/138.42，本轮 **26.68/40.25/102.22**；对同机 Go 为 0.97×/0.91×/0.88×（全部反超），较轮1 分别降 59%/50%/26%。
  - WS 峰值 RSS（MiB，c=1/10/50）：同机 Go 48.02/56.04/60.35，轮1 99.36/115.02/215.64，本轮 **56.75/56.15/57.36**；c=50 对 Go 0.95×、较轮1 降 73%；c=10 与 Go 基本持平（1.00×）；c=1 仍高（1.18×）。
  - 其他阶段 RSS 同步大幅下降并反超旧 Go 基线：HTTP60 25–28MiB（Go 29–59）、qB 31–37MiB（Go 74–178）、大列表 42–122MiB（Go 86–315）、5000 台账 128MiB（Go 1053）。
- **吞吐 / 延迟 / 就绪（对 Go 基线）**：`get_list_60` 2.82–3.16×、`get_list_5000` 1.34–1.75×、`get_pt_ledger_5000` 1.11×、qB 列表 3.29–4.21×、qB 详情 2.66×、MCP 2.63–4.72×、WS c=1/10/50 1.11×/1.02×/1.17×（旧 raw Go；同机 Go WS c50 159.89 vs 151.16 = 1.06×）；优化后所有用例 errors=0，无吞吐或 P95 低于 Go 的细项。启动 HTTP 就绪 55.1/192.0/777.9ms，均快于同机 Go 151.9/308.6/998.7ms（0.36×/0.62×/0.78×）。
- **建种 / 解码**：128MiB 建种 418.4ms（Go 747.8ms）；5000 条响应 Go JSON 解码 P50 181.1ms（Go 179.3ms、P95 248.7 vs 419.2ms）。
- **行为一致性**：轮1 vs 本轮二进制在同 mock/配置下对 60/1000 条 Transmission（list/single/ledger/session/servers/overview）与 qB 200 条（list/single）14/14 PASS（状态码、Content-Type、语义、字节长度一致）；WS 零拷贝帧经 loadgen c=1/10/50 验证 errors=0。
- **遗留**：WS c=1 峰值 RSS 仍略高于同机 Go（56.75 vs 48.02MiB），c=10 基本持平；全量重跑存在宿主 CPU 争用（`run_delay`），非内存阶段吞吐以轮1无争用采样为上限参考；基线 qb 单条详情 404 与 create `processed` 历史异常说明保留在报告第 8 节。

## 7. 关联文件

- 审计汇总：`/home/user/SeedArk-audit/audit-report.md`
- 发现原始记录：`/home/user/SeedArk-audit/findings/audit-*.json`（同名 `.md` 叙述版）
- 修复记录：`/home/user/SeedArk-audit/fixes/*.md`
- 迁移约定与已知差异：`/home/user/SeedArk-rs/MIGRATION.md`
- 用户侧变更记录：`/home/user/SeedArk-rs/CHANGELOG.md`
- 基准侧记：`/home/user/SeedArk-bench/raw/go-side.json`、`raw/rust-side.json`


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
