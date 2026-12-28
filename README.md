<div align="center">

# SeedArk

**基于 Rust + React 的下载器现代化 Web 管理面板**
*Transmission / qBittorrent 双驱动 · 支持多下载器聚合 · 专为飞牛 OS（fnOS）打造 · 前后端一体交付*

<br>

[![Rust](https://img.shields.io/badge/Rust-stable-CE422B?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![React](https://img.shields.io/badge/React-19-61DAFB?style=flat-square&logo=react&logoColor=black)](https://react.dev)
[![PWA](https://img.shields.io/badge/PWA-Ready-5A0FC8?style=flat-square&logo=pwa&logoColor=white)]()
[![fnOS](https://img.shields.io/badge/Optimized%20for-fnOS-FF6B35?style=flat-square)]()
[![License](https://img.shields.io/badge/license-MIT-green?style=flat-square)](./LICENSE)
[![在线预览](https://img.shields.io/badge/在线预览-Demo-8A2BE2?style=flat-square)](https://sushazhi.github.io/SeedArk/)

</div>

---

> **Rust 重写版（`rust` 分支，独立工程 SeedArk-rs）**：后端已由 Go 完整重写为 Rust（axum 0.8 + tokio，单 crate，内嵌 `frontend/dist`），前端源码与界面行为同步上游 Go 版，并做了多轮性能优化。迁移约定、模块映射、与 Go 的已知差异、同步基线（`9d85689`）和基准数据见 [MIGRATION.md](./MIGRATION.md)，逐提交清单见 [SYNC-BASELINE.json](./SYNC-BASELINE.json)。
>
> 本分支为独立历史分支，自带 `Dockerfile`、`docker-compose.yml` 与独立 GitHub Actions 流水线（CI / 多架构镜像 / Release），镜像与发行包统一使用 `rust*` 标签命名，不会覆盖 `master`（Go 版）的镜像与 Release。

## ✨ 核心功能

| | 功能 | 说明 |
|:--|:--|:--|
| 🧲 | **种子管理** | 添加（`.torrent` / 磁力 / 批量）、开始 / 暂停 / 删除、优先级、标签、队列调整，**全操作支持批量**；批量删除**逐条下发并显示 N/M 进度**，失败项留在弹窗里可重试（不随 toast 一起消失） |
| 📁 | **文件操作** | 文件树设优先级、重命名，自动重新校验；按路径添加种子受白名单保护 |
| ⚡ | **实时推送** | WebSocket 推送速度 / 进度 / Peers / Tracker 状态 / 块位图 |
| 🔍 | **模糊搜索** | 忽略大小写、空格与标点，保留字母 / 数字 / 中日韩文字，`m team` 也能命中 `M-Team`；此外支持 `"完整短语"`、`-排除词` 与 `/正则/`（编译失败自动降级为文本），输入 300ms 防抖 |
| 🧰 | **多维筛选 / 排序** | 状态 / 标签 / 站点 / 目录 / 错误状态 / **下载器**（聚合时侧边栏按台分组，显示每台种子数与体积，可点选 / 多选 / 整组隐藏） + 状态优先级 + 二级字段多级排序；**Tracker 健康度**按主机聚合宣告结果（整站不可达 / 拒绝本客户端 / 站点已删种三种语义），顶部横幅给「影响 N 个种子 + 时长」并可一键重新宣告，侧栏站点行同步标点 |
| 🖥️ | **桌面交互** | 鼠标虚拟滚动表格 + 右键菜单 + 拖拽排序 + 可伸缩侧栏（持久化） + 表头右键管理列；列按下载器能力门控（当前驱动给不出的字段整列不出现在表头与列菜单里） |
| 📱 | **触屏交互** | 玻璃卡片列表，长按 / ⋮ 唤出菜单，左右滑切换分类，勾选进入批量，动作条"全选"补齐分组，底部悬浮胶囊承载添加 / 启停 / 清理 |
| 🚦 | **分组限速** | 按站点 / 标签 / 名称把种子归为一组，**整组共享一个总速度上限**（上 / 下行可分别设）；引擎定期把「上限 − 组内已单独限速种子占用」的余量均分给组内正在运行且未单独限速的种子，使整组合计不超上限；规则也支持按每颗种子单独限速 |
| 🌐 | **会话与全局** | 多服务器切换、全局与备用限速（含定时调度）、下载 / 做种队列、轮询间隔、**带宽组管理**（Transmission 4.x） |
| 🔀 | **多下载器聚合** | 支持 **Transmission 与 qBittorrent**（Web API v2，qBittorrent 4.x / 5.x，含 5.2+ API Key）；「设置 → 多服务器管理」启用 2 台及以上即进入聚合视图：种子列表合并展示、每个种子标明所属下载器（**下载器**列，服务器名按类型着色、名字看不出类型时补 TR / QB 徽标；进入聚合视图时自动开启，可表头右键关闭）、批量操作按种子自动路由到所属下载器、统计与站点维度跨服务器汇总 |
| 🛠 | **工具集** | 浏览器端 `.torrent` 创建（bencode + 分片 SHA1）、**服务器路径建种**（后端多线程哈希，大文件秒级完成）、按分享率 / 做种时长批量清理已完成种子 |
| 🤖 | **自动化** | 已完成种子按站点归档；**做种策略**按站点分享率 / 做种天数 / 上传量目标达标后暂停 / 删除 / 删除并清理文件；站点要求（最短做种天数 / 目标分享率）只需在保种台的站点规则里配一次，策略规则可开启「继承站点要求」，不必两处各配一遍 |
| 🗂️ | **保种台** | 保种资产台账（体积 / 分享率 / 上传量 / 上传效率 / 保种分 / **稀缺度** / **时魔·GB（带口径标签）** / **年龄** / H&R 风险 / 连续无上传天数）、**空间清理**（磁盘触发 + 淘汰建议 + 活跃热力图 + 有文件没做种）、**站点数据**（手工快照 + 本地 vs 站点偏差 + 考核进度；手工录入为主，也可接 **MoviePilot 数据源**只读拉取站点侧账号数值并标「自动」——面板本身仍不登录站点）、**站点刷流看板**（站点 × 自然日的实测上传/下载、日均、促销放大系数、单种贡献 Top 3）、释放日历、**保种契约**（承诺保到什么时候 + 违约提醒）、**站点已删种识别**、**采样覆盖率与告警**、**种子档案库与复活**（删除前自动留档元数据与磁力）、多站辅种分布；站点规则可配最短做种天数 / 目标分享率 / H&R 时长 / 保种体积预算 / **时魔引擎**（抄录站点时魔 / NexusPHP 公式估算 / 该站没有，逐站选一次；公式估算下还能选曲线——`atan` 原版有上限、`log` 魔改站无上限；数量项口径可只数「官种 + 最小体积」）。全部为预计值，**不自动删除也不自动上传** |
| 🤝 | **MCP 服务** | 内置 MCP 端点（`/mcp`，工具清单随当前下载器能力自适应），Claude / Qoder 等 AI 客户端可直接查询种子 / 站点 / 会话配置与磁盘空间，执行添加、启停、校验、重宣告、限速、打标签、队列调整等操作；「设置 → 自动化 → MCP 服务」开启，独立接入令牌鉴权，删除与移动 / 重命名 / 立即执行做种策略等高危操作默认关闭 |
| 🔔 | **通知与日志** | 顶栏铃铛打开通知中心：启动、下载器断连/恢复、下载完成、任务出错、做种策略执行、自动归档等事件按级别与分类展示，支持未读筛选、按日期分组、全部已读与清理；可选 **企业微信、微信 ClawBot、QQ 机器人、飞书、Telegram、钉钉机器人、Slack、Discord、Synology Chat、VoceChat、Webhook** 等 11 种单向推送（其中微信 ClawBot、QQ 机器人、飞书、钉钉机器人支持扫码绑定，钉钉扫码后需填写接收目标；各渠道支持按通知分类与最低级别筛选，浏览器桌面通知支持按最低级别筛选）与**浏览器桌面通知**（含后台 Web Push）；内置系统日志页按级别 / 来源 / 关键字筛选，支持自动刷新与导出 |
| 📈 | **图表统计** | 速度历史曲线（实时）+ **历史流量折线图**（上下行，24 小时 / 7 天 / 30 天三档；后端每 60s 采样，5 分钟桶留 7 天、小时桶留 90 天；指针悬停 / 触屏拖动 / 键盘 ←→ 可逐点看该时段的下载与上传量）+ 保种台的「统计」页签（全库累计、状态分布、标签分布） |
| 📲 | **PWA** | 可安装、离线缓存、新版本更新提示、键盘快捷键（`N` / `Space` / `Delete` / `Ctrl+A` / `/` / `Esc` / `Ctrl±`） |
| 🎨 | **外观** | 明 / 暗主题、中 / 英文、**可调玻璃浓度**、**背景壁纸**（作为玻璃折射色源形成色彩流动）、无障碍降级（减弱透明 / 减弱动效 / 增强对比度） |
| 🍃 | **飞牛 OS 深度集成** | 原生文件选择器、主题 / 语言同步、"打开所在文件夹"、问题反馈入口（版本更新由 fnOS 应用中心分发） |
| 🔌 | **宿主平台抽象** | 后端 `src/platform/` + 前端 `frontend/src/platform/`，同一套代码跑通用部署 / fnOS，新宿主零业务改动（fnOS 专属代码只在 `src/platform/fnos/`） |

---

## 📸 预览

### 🌐 在线体验

无需安装，打开即用，数据在浏览器内模拟生成、可完整交互：

| | 地址 | 说明 |
|:--|:--|:--|
| 🖥️ | **[电脑版预览](https://sushazhi.github.io/SeedArk/)** | 桌面布局：虚拟滚动表格、右键菜单、拖拽排序 |
| 📱 | **[移动版预览](https://sushazhi.github.io/SeedArk/mobile.html)** | 手机壳样式的移动版预览；真机打开自动进入应用本体 |

> 在线预览为纯前端演示模式构建（`pnpm build:demo`），不连接任何后端；由 `master` 的 GitHub Pages 工作流自动部署。本分支的完整界面与 Go 版共用同一份 `frontend/` 源码。

---

## 🚀 快速开始

> SeedArk **是一个独立的下载器管理面板**，需要你已有一台运行中的 **Transmission**（已开启 RPC）或 **qBittorrent**（已开启 Web UI）。它通过浏览器提供增强界面；**并非下载器本体，也不通过 `TRANSMISSION_WEB_HOME` 替换 Transmission 自带 Web 界面**。

### ✅ 前置条件

- 一台运行中的下载器：
  - **Transmission**：已开启 RPC（默认 `http://localhost:9091/transmission/rpc`）
  - **qBittorrent**：已开启 Web UI（默认 `http://localhost:8080`，支持 4.x / 5.x，5.2+ 可用 API Key 代替密码）
- 与下载器网络互通（同机 / 局域网 / 容器网络皆可）
- 构建工具链：stable Rust（`cargo`）；仅当需要修改 / 重建前端时才需要 Node + pnpm

### 📦 方式一：源码构建（推荐）

```bash
git clone -b rust https://github.com/sushazhi/SeedArk.git seedark-rs
cd seedark-rs
cargo build --release --bin seedark --bin trmock --bin qbmock
```

- 产物：`target/release/seedark`（Windows 为 `seedark.exe`），以及开发用 `trmock` / `qbmock`
- 仓库已包含 `frontend/dist`，编译期由 `include_dir!` 内嵌进二进制，**不要删除**；只改了后端时直接 `cargo build --release` 即可
- 需要连带重建前端时使用 `./scripts/build.sh`（先 `pnpm install && pnpm build` 再 `cargo build --release`）

#### 2️⃣ 配置连接

任选其一（优先级：**环境变量 > `.env.local` > `.env` > `config.yaml` > 默认值**；`.env` / `.env.local` 同时从当前工作目录与数据目录读取）：

<details>
<summary><b>环境变量</b>（启动前 export）</summary>

```bash
export SA_TYPE=transmission                                  # transmission / qbittorrent
export SA_URL=http://<下载器IP>:9091/transmission/rpc         # qBittorrent 填 WebUI 根地址
export SA_USER=admin
export SA_PASS=password
```
</details>

<details>
<summary><b>配置文件</b>（在工作目录或数据目录放置 <code>config.yaml</code>）</summary>

```yaml
# config.yaml（顶层键，非嵌套）
sa_type: "transmission"     # transmission / qbittorrent
sa_url: "http://<下载器IP>:9091/transmission/rpc"
sa_user: "admin"
sa_pass: "password"         # qBittorrent 5.2+ 可填 API Key

server_port: 8200
poll_interval: "2s"
log_level: "info"
platform: "generic"         # generic（默认） / fnos；留空时自动推断
```
</details>

<details>
<summary><b>界面设置</b>（启动后填写，热更新无需重启）</summary>

「设置」→ 连接配置：选下载器类型、填地址与账号 → 保存（热更新，写入 `.env.local`，无需重启）。多服务器在「设置 → 多服务器管理」里逐台添加，启用 2 台及以上自动进入聚合视图。
</details>

#### 3️⃣ 运行

```bash
./target/release/seedark      # Linux / macOS
.\target\release\seedark.exe  # Windows
```

#### 4️⃣ 访问

浏览器打开 **`http://<服务器IP>:8200`**，连接成功后即可添加 / 管理种子。

#### 🔧 从源码重建前端并嵌入

```bash
cd frontend && pnpm install --frozen-lockfile && pnpm build
cd ..
cargo build --release --bin seedark
```

> 前端产物在 **Rust 编译期** 内嵌：`pnpm build` 之后必须重新 `cargo build --release` 才会进入二进制（无需手动拷贝到任何目录）。

### 🐳 方式二：Docker 部署

```bash
docker build -t seedark-rs .          # 多阶段构建：Node 前端 → Rust 后端 → debian-slim 运行镜像
docker run -d --name seedark \
  -p 8200:8200 \
  -e SA_TYPE=transmission \
  -e SA_URL=http://host.docker.internal:9091/transmission/rpc \
  -e API_TOKEN=change-me \
  -v seedark-data:/data \
  seedark-rs:latest
```

也可以直接用仓库自带的 [`docker-compose.yml`](docker-compose.yml)：

```bash
API_TOKEN=change-me docker compose up -d
```

| 项 | 值 |
|:--|:--|
| 镜像 | `ghcr.io/sushazhi/seedark:rust`（默认） / `jianhuayanyu/seedark:rust`（配置了 Docker Hub secrets 时同步发布） |
| 架构 | `linux/amd64`、`linux/arm64` |
| 标签 | `rust`（rust 分支最新）、`rust-v*`（与 `rust-v*` Git 标签一致）、`rust-<sha>`（提交指纹） |
| 数据卷 | `/data`（即 `SA_DATA_DIR`，存放 `sa-state.json` 与界面保存的连接配置） |
| 健康检查 | `GET /` 每 30s（容器内非 root 用户 uid 10001） |

> ⚠️ 容器内 `SERVER_HOST=0.0.0.0`，**未设置 `API_TOKEN` 时服务会拒绝启动**（防止局域网裸奔）；令牌在浏览器首次访问时粘贴一次即可，之后持久化在本地。
> 镜像由 [Rust Docker 工作流](.github/workflows/rust-docker.yml)构建发布：推送到 `rust` 分支（含非文档变更）发布 `rust` / `rust-<sha>`；推送 `rust-v*` 标签额外发布同名版本标签；PR 只验证不推送。GHCR 使用仓库自带的 `GITHUB_TOKEN`，无需额外配置；Docker Hub 需配置 `DOCKERHUB_USERNAME` / `DOCKERHUB_TOKEN` 两个 secrets（目标仓库固定为 `<username>/seedark`，标签仍为 `rust*`，不影响 Go 版的 `latest` / `v*`）。
> Rust 版镜像基于 debian-slim（glibc 动态链接），与 Go 版的 alpine 镜像相互独立。

### 📦 方式三：预编译二进制（GitHub Release）

推送 `rust-v*` 标签（如 `rust-v0.1.0`）时，[Rust Release 工作流](.github/workflows/rust-release.yml)会构建并上传：

- `seedark-rust-v0.1.0-linux-amd64.tar.gz`
- `seedark-rust-v0.1.0-linux-arm64.tar.gz`
- `checksums-rust-v0.1.0-sha256.txt`

二进制同样内嵌前端产物，解压即用。手动触发该工作流只构建并上传 workflow artifact，不创建 Release。

### ✅ CI 流水线

[`.github/workflows/rust-ci.yml`](.github/workflows/rust-ci.yml) 在推送到 `rust` 分支与 PR 时运行：前端 `pnpm typecheck && pnpm build`、`cargo test --release --locked`、`python3 scripts/check_platform_boundaries.py`。

---

## 🛠 本地开发

分别启动后端与前端开发服务器：

```bash
# 终端 1：后端（默认 127.0.0.1:8200，数据目录 ~/.seedark）
cargo run --release --bin seedark

# 终端 2：前端 Vite（http://localhost:5173，已代理 /api、/mcp、/ws 到 localhost:8200）
cd frontend
pnpm install --frozen-lockfile
pnpm dev
```

| 服务 | 地址 |
|:--|:--|
| 前端（Vite） | http://localhost:5173（已代理 `/api`、`/mcp`、`/ws` 到后端） |
| 后端（Rust） | http://localhost:8200 |

### 🔥 热更新说明

- **前端**：Vite HMR + React Fast Refresh，保存 `.tsx` / `.ts` / CSS 即热替换，尽量保留组件状态；开发时直接访问 5173 端口即可，无需每次 `pnpm build`
- **后端**：Rust 无内置热重载，改完代码后重跑 `cargo run --release --bin seedark`；如需自动重编可自行使用 `cargo watch -x 'run --release --bin seedark'`
- 特殊环境开关（前端开发服务器，环境变量）：
  - `DEV_NO_HMR=1`：关闭前端 HMR（内嵌 WebView 等环境会阻断 WebSocket）
  - `DEV_WATCH_POLL=1`：文件监听改用轮询（网络盘 / 虚拟机共享目录 / WSL 挂载）

### 📂 运行时产物

- 数据目录：`SA_DATA_DIR`（默认 `~/.seedark`），存放 `sa-state.json`、界面保存的 `.env.local`、`mmdb/`、`pt/` 等
- 开发时建议显式指定独立数据目录，避免污染正式数据，例如：
  ```bash
  SA_DATA_DIR=./dev-data cargo run --release --bin seedark
  ```
- 日志输出到标准输出 / 标准错误，级别由 `LOG_LEVEL` 控制

### 🧪 没有可用的下载器？用内置 Mock

仓库自带 Transmission RPC 与 qBittorrent WebAPI v2 两套 mock（Rust 二进制，与 Go 版参数一致），内置覆盖各状态的种子数据并实时推进进度 / 速度：

```bash
# Transmission mock（默认 127.0.0.1:9092）
cargo run --bin trmock
# 常用参数：-seed 60（默认 14）、-addr 127.0.0.1:9092、-user / -pass、-tick 1s、-static、-no-csrf

# qBittorrent mock（默认 127.0.0.1:8080，对齐 5.3.1 / Web API v2.16.2）
cargo run --bin qbmock
# 常用参数：-user / -pass / -api-key、-compat 4.x（验证旧版回退）、-seed、-static、-tick
```

也可以先编译再运行：`cargo build --release --bin trmock --bin qbmock`，然后执行 `./target/release/trmock` / `./target/release/qbmock`。`-h` 可查看完整选项（同时支持 `-flag`、`--flag`、`-flag=value`）。

启动后端连接 mock：

```bash
SA_URL=http://127.0.0.1:9092/transmission/rpc cargo run --release --bin seedark
SA_TYPE=qbittorrent SA_URL=http://127.0.0.1:8080 cargo run --release --bin seedark
```

qBittorrent 驱动有基于 qbmock 的端到端测试（cookie / API Key 登录、5.x 端点与 4.x 回退、限速单位换算等），随 `cargo test --release` 一起运行。

**运行时在 mock 与真实远端之间热切换**（无需重启）：

- 界面切换：设置 → 连接配置，改地址保存即生效
- 启动时指定：`SA_URL=http://127.0.0.1:9092/transmission/rpc`（连 qBittorrent mock 时同时设 `SA_TYPE=qbittorrent`）

> 用 `127.0.0.1` 而非 `localhost`：mock 只监听 IPv4，而部分环境下 `localhost` 会先解析到 IPv6 的 `[::1]`，导致连接被拒。

---

## 📖 使用指南

### 首次连接

1. 浏览器访问 `http://<服务器IP>:8200`（本机 `http://localhost:8200`）
2. 若下载器不在本机或开启了认证，打开「设置」（桌面顶栏右侧头像菜单 / 移动侧滑抽屉底部）选择下载器类型、填写地址与账号并保存；亦可环境变量 / `config.yaml` 预先配置。多台下载器在「设置 → 多服务器管理」里逐台添加
3. 连接成功后主界面实时显示速度、进度与种子列表

### 添加任务

- 点击顶栏「+」（移动端为底部悬浮胶囊的「+」）或按 `N` 打开添加面板
- 拖入 `.torrent` 文件或粘贴磁力链接：自动解析并预览文件列表与体积
- 支持多文件、批量磁力，解析后立即校验

### 日常管理

- **选中**：`Ctrl+A` 或动作条首颗「全选」按钮选中当前筛选结果，`Esc` 取消
- **操作**：`Space` 开始 / 暂停，`Delete` 删除（弹窗含名称列表）
- **桌面**：拖拽行调整队列顺序；拖拽侧边栏调宽（自动持久化）；表头右键管理列显隐 / 顺序
- **移动**：点卡片打开详情，长按或 ⋮ 弹菜单；左右滑切分类；勾选进入批量；底部悬浮胶囊承载添加 / 全部启停 / 清理
- **右键菜单**：强制开始、队列调整、优先级、Tracker 批量替换、打开所在文件夹（飞牛环境）

### 过滤与排序

顶部搜索框（`/` 聚焦）按名称 / 哈希模糊检索，配合状态 / 标签 / 站点 / 下载目录多维组合筛选；支持按状态优先级 + 二级字段（完成时间、上传 / 下载量等）多级排序。

### 会话与全局设置

「设置」面板内可切换多服务器、查看会话统计、配置全局与备用限速（含定时调度）、下载 / 做种队列、轮询间隔，以及清除目录历史。

**分组限速**：「设置 → 自动化 → 分组限速」新建规则，或直接在侧边栏的站点 / 标签分组上右键选「为此分组添加限速规则」——按站点 / 标签 / 名称圈定一组种子，给整组设上 / 下行总上限（0 = 该方向不限），也可按每颗种子单独限速。点「立即应用」可马上跑一轮；关闭「启用引擎」则不再改动任何种子，此前下发过的限速（含「跟随全局限速」标记）会按接管前的状态还原。

下载器设置按当前连接显示：连的是哪个就显示哪个的面板，多服务器时顶部一台一个标签，切换标签即读回该台自己的设置，读写互不影响（只有当前连接那台能改连接地址与执行端口测试）。

- **Transmission**：下载目录、全局限速与定时调度、队列、网络（端口 / 加密 / DHT / PEX）、做种默认值、黑名单、脚本钩子等
- **qBittorrent**：完整对齐官方 WebUI 的偏好项（行为 / 下载 / 连接 / 速度 / BitTorrent / RSS / WebUI / 高级），改完在吸顶条上一次性保存，只提交改动项；只读项与用不上的能力自动隐藏

### 保种台

右上角「保种台」（`Sprout` 图标，桌面与移动端都有）把做种资产集中到一个对话框，8 个页签各管一件事：

- **概览 / 资产台账**：每个种子的体积、分享率、上传量、上传效率（MB/GB·日）、保种分（0-100）、H&R 风险、连续无上传天数、是否已被站点删种、保种契约剩余天数；按站点汇总（含预算占用），支持搜索、站点过滤与多列排序。上传量只统计本地采样的**实测增量**：采样多少天就统计多少天（列头/卡片写明「近 N 天」，上限 30 天），按实际天数算效率，不做折算；采样不足一天时显示「—」而不是 0。
- **统计**：全库累计上下行、全局分享率、活跃种子，状态分布环形图、历史流量折线（24 小时 / 7 天 / 30 天）、最近两分钟速度曲线与标签分布。数字取自本地种子列表的累计计数器，按站点分布见概览的站点表（后端口径）。
- **释放日历**：按月看每天能释放多少（数量与体积），已到期的日子高亮，点某天列出当日到期的种子。日期由站点规则推算（`max(完成时间 + 最短做种天数, 完成时间 + H&R 小时数)`）；规则缺失时显示「待定」，不猜。保种契约到期日是**另一层**，单独标在日历上（它和「可释放」不是同一个概念）。
- **档案库**：删除种子前自动留档名称 / 体积 / 文件清单 / 磁力（`DataDir/pt/`，权限 0600）。档案可搜索、查看文件清单、一键复活（优先原始 `.torrent`，否则用留档磁力重新添加，保存路径沿用删除前），也可手动删档。
- **多站辅种**：按归一化名称把同一份内容在不同站点 / 下载器上的副本归为一组，再按**内容路径**判定「到底省不省盘」——路径全同 = 辅种共用一份数据（删了不释放空间），同一台下载器内路径不同才判「疑似两份独立数据」并给出可省体积，跨机路径不可比则明确写「无法判断」。每组另标出「涉及哪几个站」（这份数据一旦丢，几站同时违约）。**真要省盘请看「空间清理 → 有文件没做种」**。
- **站点规则**：为每个站点填最短做种天数、目标分享率、H&R 小时数与保种体积预算，也可从当前检测到的站点一键生成占位规则（不猜天数）。匹配串对 Tracker 主机名做大小写不敏感子串匹配（带词边界：`m-team` 命中 `tracker.m-team.cc`，不命中 `m-teambition.com`）。
- **站点对照**：一个站的 announce 域名常常不止一个（`m-team.cc` / `tracker.m-team.cc` / `kp.m-team.cc`），站点规则里可以登记一串 `trackers` 域名；站点分布、站点数据（快照/考核）与刷流看板统一按**规范站名**分组，名字对得上的才算同一个站。「站点数据 → 站点对照」把每个站名下的主机与种子数摊成一张表，观察到却没有站认领的主机单列「待归属」，可一键绑定到已有站或新站名。绑定只写站点规则的域名清单：不删种、不暂停、不向站点发请求。

五项围绕「看得明白」的增量能力：

- **今日上传增量**：严格对比**前一自然日**的逐个读数，概览给出总量、站点行给出分台量。没有前一日采样时**不给 `0`**——那看起来像「今天没上传」，实际只是「不可比」；读数回退（计数器重置或换下载器）也不补算、不当负增量。每处都带口径说明（`exact` / `partial` / `unknown` / `rollback`）。
- **保种契约**：给单个种子记一条「承诺保到什么时候」（台账里点一下即可设/改/解除，落在 `DataDir/pt/contracts.json`）。契约只驱动提醒与日历标记，**不会暂停、不会删除、也不上报站点**。
- **采样覆盖率**：概览直接写明「采样覆盖 N 天（自 X 起）」，这也是上传量统计了几天（同一口径，不存在第二套算法）。采样不足 30 天时上传量就是这 N 天的实测增量，不做折算——所以没有 `≈` 要解释，但天数必须写清。
- **站点已删种（无效做种）**：Tracker 宣告明确报「未注册」时把该种子标出来 —— 这类种子占着盘但不会再产生上传，容易被误当成「低价值可清理」。判定带**防误判护栏**：只有该站点下还有别的种子宣告成功时才敢判，否则站点临时关站会诱导你删掉本来正常的种子。
- **站点保种预算**：给站点设做种体积上限，超出时在概览里标出并计入告警。**只提示，不触发任何清理。**

所有释放时间与效率都是**预计 / 估算值**：SeedArk 不会据此自动删种，也不会自动上传站点。

保种台的数据也通过 MCP 暴露给 AI 客户端（只读）：`pt_seed_ledger`、`pt_release_calendar`、`pt_vault_search`、`pt_content_matrix`。数据目录不可写时不注册这些工具。

### 数据源（MoviePilot，可选）

SeedArk **不登录站点**，所以站点侧的账号数值（上传 / 下载 / 魔力 / 等级 / 做种数 / H&R）默认只能手工抄。
如果同一台 NAS 上已经跑着 [MoviePilot](https://github.com/jxxghp/MoviePilot)，可以让它当**只读数据源**：

- 位置：「保种台 → 站点数据 → 数据源（MoviePilot）」，填地址与 MP 的 `API_TOKEN`。默认示例是 **`http://127.0.0.1:3002`**（飞牛原生应用版 MP 的后端回环端口，SeedArk 与它同机时可直接用）；
- 行为：定时（默认 30 分钟）读取 MP 的**站点账号数据**，把每个站点的数值写成一条快照，标 **自动**。端点按版本选：优先 `GET /api/v1/site/userdata/latest`（MP v3 的魔力/上传/下载/做种都在这里），老版本退回 `GET /api/v1/site/statistic`（v2 的它返回的才是账号数据；**v3 的它只剩访问成功率与耗时，没有魔力**，拿它当账号数据解析会一条都写不出来）。快照同时记下 MP 给的域名，站点名与 tracker 主机对不上时靠它归属；
- 鉴权：填 MP 的 `API_TOKEN`。请求优先带 `X-API-KEY`（MP 文档里 REST 集成与 MCP 端点的写法），被 401/403 拒绝时自动改用 `Authorization: Bearer` 再试一次——两种都拒才报错，错误信息里会写明试过哪种；
- 站点名会先过一遍本地站点规则（`MatchSiteProfile`），命中就用规则里的名字——这样自动快照与手工快照落在同一个 key 上，**差值、站点倍率、时魔 Measured 才算得出来**；
- 去重：数值没变且距上次不足 6 小时不重复写；手动连点 10 分钟内只写一条；
- 排查：卡片底部会显示最近一次同步的结果，例如「从 /site/userdata/latest 读取 12 个站点，写入 3 条快照，9 条数值没变未重复写」。写入 0 条、或提示「没有任何可用数值」时，先确认 MP 的版本与站点数据是否采集过（MP 里对站点点一次刷新）；
- 边界：**只拉不写**、只走你自己配的实例、失败只记原因（界面上可见）并退回手工录入。令牌只存在本机 `sa-state.json`（0600），接口永不回传明文。
- **地址怎么填**（取决于 MP 的部署形态）：
  - **同机原生应用**（如飞牛应用中心版 MP，后端只绑 `127.0.0.1:3002`）：SeedArk 也装在同一台 NAS 上时填 `http://127.0.0.1:3002` —— 同机回环共享，不需要给 MP 开端口，也不破坏它的网关安全模型；
  - **Docker / 独立部署且已发布端口**：填 `http://<NAS IP>:<宿主端口>`（`docker ps` 的 PORTS 列就是它）；
  - **SeedArk 在容器里、MP 在宿主机**：用宿主内网 IP 或 `host.docker.internal`，`127.0.0.1` 指的是 SeedArk 自己；
  - **只经 fnOS 统一网关暴露的 MP**（`/app/moviepilot` + unix socket）无法被后端直连：网关按 fnOS 登录态鉴权，未登录一律 307 到登录门户，程序化访问没有可用凭据。

> 接上之后变准的是「站点口径」那几个数：站点倍率、时魔 Measured、本地 vs 站点偏差、考核进度、魔力/等级/H&R。
> 概览「站点分布」的时魔列也会对**没配站点规则**（或公式参数不齐）的站退回快照差分实测值（标「测」，Δ魔力/Δ小时，需两条相隔 ≥1 小时的读数）；读数还不够时列上仍是「—」，悬停会说明卡在哪一步。
> **不会**变准的是本地实测上传增量（本来就是本地采样）、单颗种子的做种人数与稀缺度（来自 tracker scrape）。

### 主题、语言与外观

右上角切换明 / 暗主题与中文 / 英文（偏好持久化）；飞牛 OS 中自动跟随系统主题。

外观（设置 → 外观）：

- **玻璃浓度**：调节玻璃材质的填充通透度。浓度越低，玻璃越通透，模糊与饱和折射同步增强
- **背景壁纸**：可选一张本地图片（自动压缩到长边 1920 的 JPEG，约 200–400KB），铺满全屏作为玻璃的折射色源，形成随玻璃流动的色彩；可读性洗罩层保证文字仍可辨识

### 接入新的下载器

下载器能力收敛在两层，**界面不认识任何具体的下载器**：

- **后端** `src/driver.rs`：定义 `Backend` 接口（trait）、`Kind` 与能力声明，实现后在工厂函数注册；不支持的能力返回未支持错误并在能力声明中标注，界面据此隐藏入口而不是报错
- **设置面板**：驱动用设置 schema 自述分节与字段（键名、类型、范围、单位、枚举、只读/危险），界面按自述**通用渲染**——qBittorrent 的上百个偏好键就是这么接进来的，前端一行 qB 专属代码都没有
- **前端** `frontend/src/components/SettingsModal/downloaders.tsx`：一张注册表，只放界面渲染必须知道的元信息（默认地址、显示名、短标）

具体要做的：

1. 后端实现 `driver::Backend`，在 `driver::Kind` 加常量与工厂分支
2. 想让设置面板自动成形，就提供驱动设置 schema：分节配上语义图标名（如 `speed` / `webui`）与字段类型
3. 前端在 `DOWNLOADERS` 注册表加一条（默认地址、显示名、短标）

**分节与字段的渲染完全由 schema 决定**：只要驱动给了 `schema`，界面就按自述的分节建导航、按 `icon` 取图标、按字段类型出控件，并自动获得草稿 + 吸顶保存条（未保存改动跨节保留）。没给 `schema` 的驱动（如 Transmission）自动回落到内置的通用会话表单，其分节同样按这套语义名取图标（`download` / `seeding` / `queue` / `speed` / `network` / `other`）。

> 判据是**数据特征**（有没有 `schema`），不是下载器类型字符串——所以加第三、第四个下载器都不需要回前端加分支；只有出现全新的控件类型时才需要动渲染层。

### 宿主平台（fnOS / 通用部署）

核心功能不绑定任何系统，飞牛特性全部收敛在「宿主平台」一层：

- **后端** `src/platform/`：平台提供安全策略（iframe 嵌入 / 信任转发头）、本地文件读取白名单，以及自身专属路由（如 fnOS 的语义路径转换接口、目录授权探测）；通用实现在 `generic.rs`，fnOS 专属代码只在 `fnos/` 子目录（`scripts/check_platform_boundaries.py` 会检查通用核心不得引用）
- **前端** `frontend/src/platform/`：平台声明自己具备哪些**能力**（文件选择器、打开目录、语义路径……），UI 只按能力显示入口，不支持时自动隐藏或降级为复制路径

同一套代码可直接跑通用部署（默认 `platform=generic`），飞牛专属入口自动消失，其余功能完全可用。

部署到 fnOS 时（`platform=fnos` 或检测到宿主注入的环境变量自动切换）额外启用：

- 文件选择器选择下载目录
- 在系统文件管理器中定位目录
- 系统主题 / 语言同步
- 问题反馈入口（界面 / 功能问题反馈到 `SeedArk`；fpk 安装等问题反馈到 `fnos-transmission`）

应用版本更新不在应用内检测或下载更新包，统一由 fnOS 应用中心的升级流程分发。

新增一套宿主只需：后端实现 `platform` 的宿主接口并注册，前端实现 `HostPlatform` 接口并声明能力——**业务代码一行都不用改**。

### MCP（AI 客户端接入）

SeedArk 内置 MCP（Model Context Protocol）服务，AI 客户端可通过自然语言管理下载器（Transmission / qBittorrent）。推荐直接在 Web「设置 → 自动化 → MCP 服务」中开启并配置（即时生效，保存后写入 `.env.local`）；也可在配置文件中设置启动初值：

```yaml
mcp_enabled: true          # 启用 MCP 端点 /mcp
mcp_allow_delete: false    # 删除类工具默认关闭，需显式开启
mcp_allow_dangerous: false # 移动 / 重命名 / 立即执行做种策略等其它高危操作，默认关闭
mcp_token: ""              # 接入令牌，留空 = 不启用鉴权
```

客户端接入示例（Claude Desktop / Qoder / Cursor 等支持 streamable HTTP 的 MCP 客户端）：

```json
{
  "mcpServers": {
    "seedark": {
      "url": "http://192.168.1.10:8200/mcp",
      "headers": { "Authorization": "Bearer <你的 MCP 接入令牌>" }
    }
  }
}
```

- **鉴权**：`/mcp` 使用独立接入令牌 `MCP_TOKEN`（与 `API_TOKEN` 互不相干），在 Web「设置 → 自动化 → MCP 服务」中即可配置，修改后即时生效——记得同步更新 AI 客户端配置；留空表示不启用鉴权，此时仅建议在回环 / 内网环境使用。飞牛应用经统一网关访问界面（登录态即鉴权），但外部 AI 客户端无法通过网关鉴权——需直连服务端口
- **直连端口**：`MCP_PORT` 不经过宿主网关的统一认证，因此**必须同时配置 `MCP_TOKEN` 才会启动**（未配置时只记一条错误日志并跳过该端口，界面功能不受影响）；运行期清空令牌后，该端口的所有请求一律被拒绝

**工具清单**（按风险分级，高危工具需在设置界面显式开启）。清单随当前下载器自适应：连接 qBittorrent 时不注册它没有的能力（下表标注「仅 Transmission」的三项），其余工具的描述会附上该下载器下的行为差异：

| 级别 | 工具 | 说明 |
|:--|:--|:--|
| 🔍 只读 | `list_torrents` | 列出种子，支持关键词 / 状态 / 站点过滤与分页（offset / limit） |
| 🔍 只读 | `get_torrent` | 单个种子详情（文件 / Peers / Tracker 状态） |
| 🔍 只读 | `preview_torrent_operation` | 预览批量启停 / 校验 / 重宣告 / 删除的影响范围，不执行操作 |
| 🔍 只读 | `get_torrent_operation_status` | 核对开始 / 暂停 / 删除后的实时状态（不提供百分比进度） |
| 🛠️ 可取消 | `start_torrent_batch_task` | 启动后台批量校验 / 重宣告，返回任务 ID |
| 🔍 只读 | `get_torrent_batch_task` | 查询后台任务进度与失败 ID |
| 🛠️ 可取消 | `cancel_torrent_batch_task` | 取消尚未完成的后台批量任务 |
| 🔍 只读 | `get_stats` | 会话统计：版本、种子数、当前与累计上传 / 下载量 |
| 🔍 只读 | `get_free_space` | 查询目录剩余空间（留空用全局下载目录；qBittorrent 只提供全局值） |
| 🔍 只读 | `get_session_config` | 会话配置摘要：下载目录 / 限速 / 队列 / 黑名单等 |
| 🔍 只读 | `test_port` | 监听端口外网可达性检测（仅 Transmission） |
| 🔍 只读 | `get_torrent_sites` | 站点汇总与种子归属 |
| 🔍 只读 | `get_diagnostics` | 面板自检：下载器连通性与版本、聚合各台状态、会话统计与磁盘余量、配置规模、数据源同步结果、MCP 写权限姿态 + `warnings`（排障第一步；不含令牌明文） |
| 🔍 只读 | `get_tracker_health` | 按 Tracker 主机聚合宣告健康度：`down`（全失败 ≥10 分钟）/ `rejected`（站点拒绝本客户端）/ `issues`（个别失败或站点已删种）/ `ok`，附影响种子数 |
| 🔍 只读 | `get_seed_policy_report` | 做种策略规则 + 已达标种子及依据（只读评估，不执行） |
| 🔍 只读 | `pt_seed_ledger` | 保种台账：体积 / 分享率 / 上传增量 / 效率 / 保种分等，支持按站点筛选 |
| 🔍 只读 | `pt_release_calendar` | 释放日历：每天可释放的数量与体积、H&R 风险数、契约到期数 |
| 🔍 只读 | `pt_vault_search` | 搜索种子档案库（删除时留档的元数据 / 磁力 / 文件清单） |
| 🔍 只读 | `pt_content_matrix` | 多站辅种分组、路径判定（共用/重复/无法判断）与真正的可省体积 |
| ✏️ 写操作 | `add_torrent` | 磁力 / URL / 白名单路径添加，默认以暂停状态添加 |
| ✏️ 写操作 | `start_torrents` / `stop_torrents` | 批量开始 / 暂停 |
| ✏️ 写操作 | `verify_torrents` | 批量触发本地数据校验 |
| ✏️ 写操作 | `reannounce_torrents` | 批量重新宣告 Tracker |
| ✏️ 写操作 | `set_torrent_labels` | 批量设置标签（整体覆盖） |
| ✏️ 写操作 | `set_torrent_limits` | 单种上传 / 下载限速（KB/s）与是否遵循全局限速（qBittorrent 忽略「遵循全局限速」） |
| ✏️ 写操作 | `queue_move` | 队列排序（top / up / down / bottom） |
| ✏️ 写操作 | `update_blocklist` | 更新黑名单规则（仅 Transmission） |
| ✏️ 写操作 | `set_session_config` | 修改会话设置：下载目录（仅影响新添加的种子）、限速（全局 / 备用含定时）、队列、网络（端口 / 加密 / DHT / PEX 等）、做种策略默认值、黑名单、磁盘缓存（qBittorrent 下黑名单 / 脚本钩子等专属项被忽略） |
| ⚠️ 高危 | `remove_torrents` | 批量删除种子，`deleteData=true` 连同本地文件（需开启「允许通过 MCP 删除种子」） |
| ⚠️ 高危 | `move_torrents` | 批量移动数据目录，可实际搬移文件（需开启「允许通过 MCP 执行高危操作」；qBittorrent 只能连同文件一起搬移） |
| ⚠️ 高危 | `rename_file` | 重命名种子内文件 / 目录（需开启「允许通过 MCP 执行高危操作」） |
| ⚠️ 高危 | `execute_seed_policy` | 立即执行一轮做种策略，按规则暂停或删除（需开启「允许通过 MCP 执行高危操作」） |
| 🧩 透传 | `transmission_api_request` | 通用透传：直接调用 Transmission 官方 RPC 白名单方法（含库未封装能力，仅 Transmission）。只读方法直接可用；写方法需开启「允许通过 MCP 执行高危操作」；`session-close` 与脚本类配置永久屏蔽 |

### 进阶

- **PWA 安装**：手机浏览器或桌面 Chrome / Edge 选择「添加到主屏幕 / 安装应用」，可全屏使用并离线缓存，有新版本会提示刷新
- **Peer 地理位置**：启动时后台自动从镜像下载 GeoLite2 数据库到 **`<数据目录>/mmdb/`**（仅首次，约 60MB，不阻塞服务；Rust 版以只读 mmap 方式按需映射，常驻内存不随库大小增长）；也可手动放一份 `mmdb/GeoLite2-City.mmdb` 到**程序工作目录**下（手动放置优先，缺失时优雅降级为空查询）
- **浏览器内做种**：工具集「创建种子」可在本地用 bencode 分片 SHA1 生成 `.torrent`，生成后可一键添加
- **批量清理**：按分享率 / 做种时长过滤，批量清理已完成种子
- **做种策略**：「设置 → 自动化 → 做种策略」按站点设置分享率 / 做种天数 / 上传量目标，达标后自动暂停、删除种子（保留文件）或删除种子及文件；默认只生成待处理清单，需手动开启「自动执行」；下载未完成、本地报错、所有 tracker 都没 announce 成功的种子一律跳过；另有全局最低做种时长与站点 / 标签排除名单；站点匹配口径与「自动文件管理」「侧边栏站点分组」一致——**按站点名或简称（如 `m-team`）匹配，而非 tracker 主机名**

---

## 🌐 环境变量

| 变量 | 默认值 | 说明 |
|:--|:--|:--|
| `SA_TYPE` | `transmission` | 下载器类型：`transmission` / `qbittorrent`（qBittorrent 下 `SA_URL` 填 WebUI 根地址，密码可填 5.2+ API Key） |
| `SA_URL` | `http://localhost:9091/transmission/rpc` | 下载器 RPC 端点 |
| `SA_USER` | 空 | RPC 用户名 |
| `SA_PASS` | 空 | RPC 密码 |
| `SERVER_PORT` | `8200` | 本服务端口 |
| `SERVER_HOST` | `127.0.0.1` | 监听地址（非回环地址需配置 `API_TOKEN`） |
| `API_TOKEN` | 空 | REST 接口访问令牌（不含 `/mcp`）；非空时浏览器首次访问弹出令牌输入框 |
| `POLL_INTERVAL` | `2s` | WebSocket 轮询间隔（无在线页面时后台最短 15s 轮询以生成通知） |
| `LOG_LEVEL` | `info` | 日志级别 |
| `SA_DATA_DIR` | `~/.seedark` | 数据目录：状态文件 `sa-state.json`、界面保存的 `.env.local`、自动下载的 GeoIP 库 `<数据目录>/mmdb/`、保种台数据 `<数据目录>/pt/` |
| `SA_PLATFORM` | 自动推断 | 宿主平台：`generic`（默认） / `fnos` |
| `GATEWAY_PREFIX` | 空 | 宿主网关挂载的 URL 前缀（如 `/app/transmission`） |
| `TORRENT_PATH_ROOTS` | `/vol,/mnt,/media,/volume1` | 「按路径添加种子」允许读取的根目录（逗号分隔；按解析符号链接后的真实路径判定，仅允许普通文件） |
| `PATH_MAPPINGS` | 空 | 远端→本地路径映射（逗号分隔，每项 `远端路径=本地路径`）；Transmission 跑在容器内等路径不一致场景，用于「打开所在文件夹」「复制路径」的展示转换 |
| `SERVER_SOCKET` | 空 | Unix socket 监听路径（宿主网关接入用，非空时不再监听 TCP） |
| `SERVER_SOCKET_MODE` | `0666` | Unix socket 权限（八进制）；确认属主关系后可收紧为 `0660` |
| `MCP_ENABLED` | `false` | 启用 MCP 服务（`/mcp` 端点，供 AI 客户端接入） |
| `MCP_ALLOW_DELETE` | `false` | 允许通过 MCP 删除种子（`deleteData=true` 时连同本地文件） |
| `MCP_ALLOW_DANGEROUS` | `false` | 允许通过 MCP 执行其它高危操作（移动 / 重命名种子文件、立即执行做种策略） |
| `MCP_TOKEN` | 空 | MCP 接入令牌（独立于 `API_TOKEN`，仅作用于 `/mcp`）；留空 = 不启用鉴权（**开启 `MCP_PORT` 时必填**） |
| `MCP_PORT` | 空 | MCP 专用直连端口（1-65535，需重启生效）；该端口不经过宿主网关认证，仅在配置了 `MCP_TOKEN` 时启动 |

配置优先级：**环境变量 > `.env.local` > `.env` > `config.yaml` > 默认值**
在界面「设置」中保存连接会写入 `.env.local` 并热更新，无需重启。

---

## 🧪 测试验证

```bash
# 后端：单元测试 + qbmock / trmock / sync_probe 集成测试
cargo test --release

# 前端类型检查
cd frontend && pnpm install --frozen-lockfile && pnpm typecheck

# 平台边界检查（fnOS 专属代码不得泄漏到通用核心）
python3 scripts/check_platform_boundaries.py
```

当前验证状态（2026-12-28）：`cargo build --release` 0 warning；`cargo test --release` 通过（lib 292 + qbmock 4 + trmock 4 + sync_probe 1，0 failed）；与 Go 基线 `9d85689` 的接口语义冒烟 23/23 通过；新旧 Rust 载荷指纹 72/72 通过。详见 [AUDIT-STATUS.md](./AUDIT-STATUS.md) 与 [MIGRATION.md](./MIGRATION.md)。

---

## ⚡ 性能概览

在云主机（Linux amd64，2 vCPU）上使用内置 `trmock` / `qbmock` 对 Go 版与 Rust 版做同机对照（模拟数据，非真实下载器）：

- **内存**：594 个种子待机 RSS 约 33 MiB（同机 Go 约 38 MiB）；2000 个种子长稳采样 14 秒后稳态约 28 MiB（Go 约 60 MiB）
- **吞吐**：HTTP 列表（60 条）约 5.8k RPS；写操作（qB 1000）在无页面场景下去抖合并后 +151%；保种台账 5000 +22%；MCP 列表 +16–19%；qBittorrent 列表 c=50 +23%
- **实现要点**：API 成功响应直写 JSON 字节、WS 共享 `Bytes`/`Arc` 快照与原生零拷贝帧、GeoIP 只读 mmap、Transmission/qB 响应零拷贝与连接池复用、PT 派生快照 5 秒 TTL、静态资源零拷贝 + 哈希长缓存、jemalloc 编译期调参

完整口径、原始对比数据与遗留弱项见 [MIGRATION.md](./MIGRATION.md) 的「性能优化与并发修复」「基准结果」两节。

---

## 📚 文档与同步基线

| 文档 | 说明 |
|:--|:--|
| [MIGRATION.md](./MIGRATION.md) | Go → Rust 迁移约定、模块映射、上游同步基线（Go `9d85689`，2026-12-27，35 个提交）、已知差异、性能优化与基准、遗留项 |
| [SYNC-BASELINE.json](./SYNC-BASELINE.json) | 上游同步基线清单（机器可读，供下次增量同步使用） |
| [CHANGELOG.md](./CHANGELOG.md) | 面向用户的变更记录 |
| [AUDIT-STATUS.md](./AUDIT-STATUS.md) | 审计与验证状态 |
| [API-CONTRACT.md](./API-CONTRACT.md) | 后端 API 契约说明 |

> 本分支对齐的 Go 上游基线是 `9d85689`（2026-12-27）；`master` 已更新到 v0.1.8（`84caf9f`，比 `9d85689` 更新）。后续如需继续同步上游，可按 `MIGRATION.md` 的「下一次同步标准流程」从新基线继续。

---

## 📁 目录结构

```
seedark-rs/
├── Cargo.toml / Cargo.lock          # 单 crate（seedark-rs），release 开启 LTO / strip
├── .cargo/config.toml               # jemalloc 编译期参数
├── Dockerfile / .dockerignore       # 多阶段构建：Node 前端 → Rust 后端 → debian-slim 运行镜像
├── docker-compose.yml               # 容器部署示例（默认使用 ghcr 的 rust 标签）
├── .github/workflows/
│   ├── rust-ci.yml                  # 前端类型检查/构建 + cargo test + 平台边界检查
│   ├── rust-docker.yml              # linux/amd64 + linux/arm64 镜像构建并发布 GHCR（可选 Docker Hub）
│   └── rust-release.yml             # 推送 rust-v* 标签时构建二进制并创建 GitHub Release
├── scripts/
│   ├── build.sh                     # 先构建前端再编译 Rust 后端
│   └── check_platform_boundaries.py # fnOS 平台边界检查
├── src/
│   ├── main.rs                      # seedark 入口（jemalloc、日志、组装服务）
│   ├── lib.rs
│   ├── bin/
│   │   ├── trmock.rs                # Transmission RPC mock 入口
│   │   └── qbmock.rs                # qBittorrent WebAPI mock 入口
│   ├── server/                      # 启动、优雅退出、静态资源内嵌（static_files.rs）
│   ├── api/                         # REST API、WebSocket Hub、GeoIP、PT API、通知/日志等
│   ├── config.rs                    # 配置加载（环境变量 / .env / config.yaml + 界面回写）
│   ├── middleware.rs                # CORS、安全头、鉴权
│   ├── models/                      # 数据结构与 Tracker 健康度模型
│   ├── platform/                    # 宿主平台抽象：generic / fnos（fnOS 专属只在 fnos/）
│   ├── driver.rs                    # 下载器抽象层（Backend trait、Kind、能力声明）
│   ├── rpc/                         # Transmission 驱动（RPC 封装 + 多服务器路由 + 热更新）
│   ├── qbittorrent/                 # qBittorrent 驱动（Web API v2，4.x / 5.x 兼容）
│   ├── trmock/ / qbmock/            # 内置 Mock（Transmission / qBittorrent）
│   ├── mcpserver/                   # MCP 服务与工具集（清单随驱动能力自适应）
│   ├── notify/                      # 通知渠道、Web Push、ClawBot
│   ├── torrentcreate.rs             # 后端建种（多线程分片 SHA1）
│   ├── automove.rs                  # 自动文件管理（已完成种子按站点归档）
│   ├── seedpolicy.rs / speedpolicy.rs # 做种策略 / 分组限速
│   ├── traffic.rs / applog.rs       # 流量采样 / 系统日志
│   ├── pt/                          # 保种台（台账 / 释放日历 / 档案库 / 同内容）
│   └── state.rs                     # 运行时状态持久化（sa-state.json）
├── tests/sync_probe.rs              # 同步探针
├── frontend/                        # React + TypeScript 前端
│   ├── src/                         # 源码（platform / components / layout / stores / hooks / api / utils / demo / i18n / styles）
│   └── dist/                        # 构建产物，编译期由 include_dir! 内嵌进二进制
├── MIGRATION.md / SYNC-BASELINE.json
├── CHANGELOG.md / AUDIT-STATUS.md / API-CONTRACT.md
├── AGENTS.md / README.md / LICENSE
```

---

## 💬 反馈与支持

- 界面 / 功能问题 → [SeedArk Issues](../../issues)
- 迁移与性能相关问题 → 请附上 [MIGRATION.md](./MIGRATION.md) 中对应的基线与验证信息
- fpk 安装等问题 → 联系飞牛 OS 应用仓库 `fnos-transmission`

---

<div align="center">

**SeedArk** · 一份独立、精致、开箱即用的下载器管理面板（Transmission / qBittorrent）

Made with ❤️ for the **飞牛 OS** community

</div>