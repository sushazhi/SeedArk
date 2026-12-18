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

## 2. 在线 HTTP 压测

在 backend 目录编译或直接运行：

```bash
cd backend
go run ./cmd/perf --mode http --url http://127.0.0.1:8080/api/health --concurrency 50 --duration 60s
```

可重复传入请求头，例如 `--header 'Authorization: Bearer TOKEN'`。支持 `--method`、`--body`、`--timeout`。统计吞吐量、p50/p90/p95/p99、最大延迟和错误数；出现请求错误或 HTTP 4xx/5xx 时返回非零退出码。

## 3. WebSocket 连接压测

```bash
cd backend
go run ./cmd/perf --mode ws --url ws://127.0.0.1:8080/api/ws --header 'Authorization: Bearer TOKEN' --concurrency 100 --duration 60s
```

每个 worker 建立一条连接并统计收到的消息数及消息间隔。WebSocket 握手参数、认证方式需按实际部署配置。

## 4. 对比原则

优化前后必须使用同一台机器、同一 Go 版本、相同数据规模、并发数和持续时间。建议保存两次输出并比较 ns/op、B/op、allocs/op、吞吐量和延迟分位数。不要把不同机器或不同负载的结果直接换算成性能提升百分比。

在线压测只建议指向隔离的测试实例；不要对生产环境执行高并发压测。当前在线压测工具只发起用户指定的 HTTP 请求或建立 WebSocket 连接，不会主动调用下载器写操作。
