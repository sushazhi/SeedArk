# SeedArk CLI 性能测试

## 1. Go 微基准

在仓库根目录运行：

```bash
bash scripts/perf/run-benchmarks.sh
```

默认每项运行 5 轮、每轮至少 2 秒，结果写入 `perf-results/<UTC时间>.txt`。可通过环境变量调整：

```bash
PERF_COUNT=10 PERF_BENCHTIME=5s bash scripts/perf/run-benchmarks.sh
```

覆盖 PT 历史分组、WebSocket 种子 JSON 复用（10k/50k）、聚合刷新和 qBittorrent 列表刷新；输出包含 ns/op、B/op、allocs/op。

## 2. 前端筛选排序基准

```bash
cd frontend
pnpm install --frozen-lockfile
pnpm exec node scripts/benchmark-filter.mjs
```

通过 Vite SSR 加载项目实际的 `useFilter` 实现，测量 10k/50k 种子数据的筛选和排序耗时，输出 median / p95。可用 `PERF_ITERATIONS=50` 增加采样轮数。

## 3. 在线 HTTP 压测

在 backend 目录编译或直接运行：

```bash
cd backend
go run ./cmd/perf --mode http --url http://127.0.0.1:8080/api/health --concurrency 50 --duration 60s
```

可重复传入请求头，例如 `--header 'Authorization: Bearer TOKEN'`。支持 `--method`、`--body`、`--timeout`。统计吞吐量、p50/p90/p95/p99、最大延迟和错误数；出现请求错误或 HTTP 4xx/5xx 时返回非零退出码。

## 4. WebSocket 连接压测

```bash
cd backend
go run ./cmd/perf --mode ws --url ws://127.0.0.1:8080/api/ws --header 'Authorization: Bearer TOKEN' --concurrency 100 --duration 60s
```

每个 worker 建立一条连接并统计连接成功数、握手耗时、收到的消息数及消息间隔。`connect_latency` 是握手耗时；`message_interval` 是服务端推送间隔，不是网络往返延迟。WebSocket 握手参数、认证方式需按实际部署配置。

## 5. 手动 CI 与对比原则

GitHub Actions → Performance benchmarks → Run workflow 可运行 Go 与前端基准，并将完整报告作为 Artifact 保存。

优化前后必须使用同一台机器、同一 Go / Node 版本、相同数据规模、并发数和持续时间。建议保存两次输出并比较 ns/op、B/op、allocs/op、吞吐量和延迟分位数。不要把不同机器或不同负载的结果直接换算成性能提升百分比。

master 上的 Performance comparison 工作流也支持可选黑盒压测：手动运行时填写 baseline / optimized 的 HTTP URL、WebSocket URL、并发数和持续时间。需要鉴权时，在仓库 Actions Secrets 中配置 `PERF_BASELINE_HEADERS` 与 `PERF_OPTIMIZED_HEADERS`，每行一个完整请求头（例如 `Authorization: Bearer ...`）；不要把令牌填入 workflow inputs。HTTP 与 WebSocket 分别比较吞吐量、错误数和延迟分位数。

黑盒压测只能测到服务端对外响应，不能从 GitHub Runner 可靠测量远端服务的 CPU / 内存；这两项需要在两台服务所在主机同步采集，或在同一主机隔离容器后测量。当前 master 的 Performance comparison 工作流会在 GitHub Runner 上分别构建 baseline 与 optimized 两个版本，并使用相同的本地 Transmission mock（默认 5000 个合成种子）启动服务；随后对 `GET /api/torrents` 和 `/ws` 执行相同并发与持续时间的压力测试，同时从 /proc 采集服务进程 CPU 与 RSS。可在 workflow_dispatch 中调整 `seed_count`、`load_concurrency` 和 `load_duration`。这是可重复的服务端黑盒对比，不会连接真实下载器，也不会执行写操作。

WebSocket 使用配置的 `poll_interval` 强制拉取最新快照；每次新快照同时更新下载器侧 TTL 缓存，因此 REST 读取可复用结果，但不会因 REST 缓存 TTL 而降低 WebSocket 推送频率。

工作流另保留可选的远程 HTTP / WebSocket URL 输入，适合对隔离的部署实例复测。远程服务的 CPU / 内存无法从 GitHub Runner 可靠采集，需在服务主机侧另行监控。不要对生产环境执行高并发压测。
