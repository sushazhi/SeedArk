package main

import (
	"context"
	"fmt"
	"io/fs"
	"log/slog"
	"net"
	"net/http"
	"os"
	"os/signal"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/api"
	"github.com/sushazhi/seedark/backend/internal/automove"
	"github.com/sushazhi/seedark/backend/internal/config"
	"github.com/sushazhi/seedark/backend/internal/driver"
	"github.com/sushazhi/seedark/backend/internal/mcpserver"
	"github.com/sushazhi/seedark/backend/internal/middleware"
	"github.com/sushazhi/seedark/backend/internal/platform"
	// 空导入即完成 fnOS 平台注册；不导入时服务自动降级为通用部署
	_ "github.com/sushazhi/seedark/backend/internal/platform/fnos"
	"github.com/sushazhi/seedark/backend/internal/pt"
	"github.com/sushazhi/seedark/backend/internal/rpc"
	"github.com/sushazhi/seedark/backend/internal/seedpolicy"
	"github.com/sushazhi/seedark/backend/internal/speedpolicy"
	"github.com/sushazhi/seedark/backend/internal/state"
	"github.com/sushazhi/seedark/backend/internal/traffic"
)

func main() {
	// 加载配置
	cfg, err := config.Load()
	if err != nil {
		slog.Error("加载配置失败", "err", err)
		os.Exit(1)
	}
	setupLogLevel(cfg.LogLevel)

	// 创建下载器管理器（支持运行期热更新连接与多服务器聚合）
	kind := driver.NormalizeKind(cfg.TransmissionType)
	manager, err := rpc.NewManager(rpc.Credentials{
		Type: kind,
		URL:  cfg.TransmissionURL,
		User: cfg.User,
		Pass: cfg.Password,
	})
	if err != nil {
		slog.Error("初始化下载器客户端失败", "kind", kind, "err", err)
		os.Exit(1)
	}

	ctx, cancelCtx := context.WithCancel(context.Background())
	defer cancelCtx()
	var backgroundWG sync.WaitGroup
	startBackground := func(run func()) {
		backgroundWG.Add(1)
		go func() {
			defer backgroundWG.Done()
			run()
		}()
	}

	// 启动时检测连接
	if version, err := manager.Ping(ctx); err != nil {
		slog.Warn("下载器连接失败，请检查 SA_TYPE/SA_URL/SA_USER/SA_PASS", "kind", kind, "err", err)
	} else {
		slog.Info("已连接下载器", "kind", kind, "version", version)
	}

	// 宿主平台：把网关前缀、安全策略、文件访问白名单等环境差异收敛到一处。
	// 未显式指定时按 GATEWAY_PREFIX / 宿主注入的环境变量推断，默认通用部署。
	gatewayPrefix := cfg.GatewayPrefix
	if gatewayPrefix != "" && !gatewayPrefixRe.MatchString(gatewayPrefix) {
		slog.Error("GATEWAY_PREFIX 非法：必须是以 / 开头的纯路径段", "value", gatewayPrefix)
		os.Exit(1)
	}
	plat := platform.Detect(cfg.Platform, platform.Config{
		GatewayPrefix: gatewayPrefix,
		// 「按路径添加种子」允许读取的根目录：配置项 + 数据目录
		FileAllowedPrefixes: append(append([]string{}, cfg.TorrentPathRoots...), cfg.DataDir),
		// 平台落盘（缓存/快照等）统一放数据目录，避免系统临时目录被预置软链
		DataDir: cfg.DataDir,
	})
	slog.Info("宿主平台已就绪", "platform", plat.ID(),
		"gatewayPrefix", gatewayPrefix, "registered", strings.Join(platform.Registered(), ","))

	// Gin 引擎
	if os.Getenv("GIN_MODE") == "" {
		gin.SetMode(gin.ReleaseMode)
	}
	r := gin.New()
	// 仅信任本机回环代理（fnOS 网关/反向代理均从回环接入）：直连部署下
	// 客户端伪造 X-Forwarded-For 即可污染审计日志中的客户端 IP
	_ = r.SetTrustedProxies([]string{"127.0.0.1", "::1"})
	r.Use(gin.Recovery(), middleware.Logger(), middleware.SecurityHeaders(plat), middleware.CORS(plat))

	// GeoIP 服务：优先加载手动放置的 mmdb/GeoLite2-City.mmdb；缺失时后台自动
	// 下载到数据目录（仅首次，约 60MB），下载完成前归属地显示为 -
	geo := api.NewGeoService("mmdb/GeoLite2-City.mmdb")
	startBackground(func() { geo.EnsureAvailable(ctx, filepath.Join(cfg.DataDir, "mmdb", "GeoLite2-City.mmdb")) })

	// 持久化状态（多服务器/自动文件管理/做种策略）
	store, err := state.Load(state.DefaultStatePath(cfg.DataDir))
	if err != nil {
		slog.Error("加载状态文件失败", "err", err)
		os.Exit(1)
	}

	// 注册 API 与 WebSocket
	hub := api.NewHub(manager, cfg.PollInterval, plat)
	moveSvc := automove.New(manager, store)
	policySvc := seedpolicy.New(manager, store)
	speedSvc := speedpolicy.New(manager, store)
	// PT 中心：资产台账/释放日历/档案库/同内容。数据目录不可写等异常时
	// 降级为 nil（面板其余功能不受影响），相关接口返回 503 而不是整体启动失败。
	ptSvc, ptErr := pt.New(manager, store, cfg.DataDir)
	if ptErr != nil {
		slog.Warn("PT 中心服务初始化失败，相关接口将不可用", "err", ptErr)
		ptSvc = nil
	}
	// 做种策略删种前先留档：批量的自动删种恰恰最需要「后悔药」。
	// pt 服务不可用时留档能力为 nil，策略照常工作（只是不留档）。
	if ptSvc != nil {
		policySvc.SetArchiver(ptSvc)
	}
	// 历史流量（统计面板的上下行折线图）：与 PT 中心同样的降级方式，
	// 数据目录不可写时置 nil、接口回 503，不影响其余功能
	trafficSvc, trafficErr := traffic.New(manager, cfg.DataDir)
	if trafficErr != nil {
		slog.Warn("流量历史服务初始化失败，相关接口将不可用", "err", trafficErr)
		trafficSvc = nil
	}
	// MCP 运行期开关：设置界面修改后即时生效，下次启动的初值来自配置
	mcpCtl := &api.McpControl{}
	mcpCtl.Enabled.Store(cfg.MCPEnabled)
	mcpCtl.AllowDelete.Store(cfg.MCPAllowDelete)
	mcpCtl.AllowDangerous.Store(cfg.MCPAllowDangerous)
	if cfg.MCPToken != "" {
		t := cfg.MCPToken
		mcpCtl.Token.Store(&t)
	}
	handler := api.NewHandler(manager, hub, geo, store, moveSvc, policySvc, speedSvc, cfg, plat, mcpCtl, ptSvc, trafficSvc)
	handler.Register(r, gatewayPrefix)
	// 按持久化的服务器列表建立聚合成员：配置了 2 台以上启用服务器时，
	// 面板进入聚合视图，Transmission 与 qBittorrent 可同时被管理
	handler.SyncAggregateTargets()
	hub.Start(ctx)
	startBackground(func() { moveSvc.Run(ctx) })
	startBackground(func() { policySvc.Run(ctx) })
	startBackground(func() { speedSvc.Run(ctx) })
	if ptSvc != nil {
		startBackground(func() { ptSvc.Run(ctx) })
		// 数据源（MoviePilot）同步循环：未配置或未启用时每轮直接跳过，
		// 因此常驻启动不会产生任何网络请求
		startBackground(func() { ptSvc.RunMPSource(ctx) })
	}
	if trafficSvc != nil {
		startBackground(func() { trafficSvc.Run(ctx) })
	}

	// MCP：把种子管理能力以工具形式暴露给 AI 客户端（streamable HTTP + 令牌鉴权）。
	// 路由常驻注册，gate 在鉴权之前拦截关闭状态——按 404 处理，不暴露端点存在性；
	// 接入令牌与 API_TOKEN 相互独立，仅作用于 /mcp，可在设置界面热更新
	mcpHandler := mcpserver.New(manager, policySvc, store, plat, &mcpCtl.AllowDelete, &mcpCtl.AllowDangerous, hub.Bump, ptSvc).Handler()
	mcpGuards := []gin.HandlerFunc{func(c *gin.Context) {
		if !mcpCtl.Enabled.Load() {
			c.AbortWithStatus(http.StatusNotFound)
			return
		}
		c.Next()
	}, middleware.SameOriginWriteGuard(plat), middleware.DynamicAuth(func() string {
		if t := mcpCtl.Token.Load(); t != nil {
			return *t
		}
		return ""
	})}
	r.Any(gatewayPrefix+"/mcp", append(mcpGuards, gin.WrapH(mcpHandler))...)
	if cfg.MCPEnabled {
		slog.Info("MCP 服务已启用", "endpoint", gatewayPrefix+"/mcp",
			"tokenAuth", cfg.MCPToken != "", "allowDelete", cfg.MCPAllowDelete,
			"allowDangerous", cfg.MCPAllowDangerous)
	}
	if cfg.MCPToken == "" && cfg.MCPEnabled {
		slog.Warn("MCP 未启用令牌鉴权，任何可达本服务的客户端均可通过 MCP 工具控制 Transmission")
	}

	// 内嵌前端静态资源（SPA）
	serveStatic(r, plat.GatewayPrefix())

	// HTTP 服务：默认 TCP 监听（SERVER_HOST/SERVER_PORT 控制）；
	// 网关模式通过 SERVER_SOCKET 指定 Unix socket（fnOS 统一网关入口）
	socketPath := os.Getenv("SERVER_SOCKET")
	srv := &http.Server{
		Handler:           r,
		ReadHeaderTimeout: 10 * time.Second,
		// 只收紧 keep-alive 空闲连接；不设 ReadTimeout/WriteTimeout——
		// WebSocket 升级 hijack 连接后，残留的读写 deadline 会掐断长连接
		IdleTimeout: 120 * time.Second,
	}
	if socketPath != "" {
		_ = os.Remove(socketPath)
		ln, err := net.Listen("unix", socketPath)
		if err != nil {
			slog.Error("Unix socket 监听失败", "err", err)
			os.Exit(1)
		}
		// socket 权限：默认沿用 0666 以免网关以其它身份接入时断连，
		// 确认过属主/组关系后可用 SERVER_SOCKET_MODE=0660 收紧
		mode := socketMode()
		if mode&0o077 != 0 {
			slog.Warn("Unix socket 权限过宽，本机任意用户均可调用管理接口", "sock", socketPath, "mode", fmt.Sprintf("%04o", mode))
		}
		if err := os.Chmod(socketPath, mode); err != nil {
			slog.Warn("设置 socket 权限失败", "sock", socketPath, "err", err)
		}
		go func() {
			if err := srv.Serve(ln); err != nil && err != http.ErrServerClosed {
				slog.Error("HTTP 服务启动失败", "err", err)
				os.Exit(1)
			}
		}()
		slog.Info("服务已启动", "sock", socketPath)
	} else {
		host := cfg.Host
		if !middleware.IsLoopback(host) && cfg.APIToken == "" && os.Getenv("ALLOW_INSECURE_REMOTE") != "1" {
			slog.Error("拒绝在非回环地址上无鉴权监听",
				"host", host,
				"hint", "本服务默认可被任意调用；如需对外暴露，请设置 API_TOKEN 启用令牌鉴权，或显式设置 ALLOW_INSECURE_REMOTE=1 确认自担风险")
			os.Exit(1)
		}
		if cfg.APIToken == "" {
			slog.Warn("未启用令牌鉴权，任何可达本端口的客户端均可完整控制 Transmission", "host", host)
		}
		srv.Addr = net.JoinHostPort(host, cfg.Port)
		go func() {
			if err := srv.ListenAndServe(); err != nil && err != http.ErrServerClosed {
				slog.Error("HTTP 服务启动失败", "err", err)
				os.Exit(1)
			}
		}()
		slog.Info("服务已启动", "addr", srv.Addr)
	}

	// MCP 专用直连端口：socket 部署下服务不监听 TCP，外部 AI 客户端又无法经宿主网关
	// 访问 /mcp；该端口单独暴露 MCP 端点（复用同一套开关与令牌守卫），不扩大界面 API 的暴露面
	var mcpSrv *http.Server
	if cfg.MCPPort != "" && cfg.MCPPort != "0" {
		if port, err := strconv.Atoi(cfg.MCPPort); err != nil || port < 1 || port > 65535 {
			slog.Error("MCP_PORT 非法：必须是 1-65535 的端口号", "value", cfg.MCPPort)
			os.Exit(1)
		}
		// 直连端口不经过宿主网关统一认证，其唯一边界就是接入令牌。
		// 无令牌时不监听该端口（而不是拒绝启动整个服务，避免把面板一起锁死），
		// 仅记错误日志给出指引，界面仍可用以便用户去补配令牌
		if mcpCtl.Token.Load() == nil {
			slog.Error("MCP 直连端口未开启：该端口必须配合令牌鉴权",
				"addr", net.JoinHostPort(cfg.Host, cfg.MCPPort),
				"hint", "请先在「设置 → 自动化 → MCP 服务」配置接入令牌，或清空 MCP_PORT")
		} else {
			mcpRouter := gin.New()
			mcpRouter.Use(gin.Recovery(), middleware.Logger())
			// 令牌可在设置界面被清空，故每次请求都要求令牌非空（而非仅在启动时检查一次）
			directGuards := make([]gin.HandlerFunc, 0, len(mcpGuards)+1)
			directGuards = append(directGuards, func(c *gin.Context) {
				if t := mcpCtl.Token.Load(); t == nil || strings.TrimSpace(*t) == "" {
					c.AbortWithStatus(http.StatusForbidden)
					return
				}
				c.Next()
			})
			directGuards = append(directGuards, mcpGuards...)
			mcpRouter.Any("/mcp", append(directGuards, gin.WrapH(mcpHandler))...)
			mcpSrv = &http.Server{Handler: mcpRouter, ReadHeaderTimeout: 10 * time.Second, IdleTimeout: 120 * time.Second}
			mcpAddr := net.JoinHostPort(cfg.Host, cfg.MCPPort)
			mcpLn, err := net.Listen("tcp", mcpAddr)
			if err != nil {
				slog.Error("MCP 端口监听失败", "addr", mcpAddr, "err", err)
				os.Exit(1)
			}
			go func() {
				if err := mcpSrv.Serve(mcpLn); err != nil && err != http.ErrServerClosed {
					slog.Error("MCP 直连服务启动失败", "err", err)
				}
			}()
			slog.Info("MCP 直连端口已开启（强制令牌鉴权）", "addr", mcpLn.Addr().String())
		}
	}

	// 优雅退出
	quit := make(chan os.Signal, 1)
	signal.Notify(quit, syscall.SIGINT, syscall.SIGTERM)
	<-quit
	slog.Info("正在关闭服务...")
	// 通知后台任务停止（WS 轮询 / 自动文件管理 / 做种策略）
	cancelCtx()
	shutdownCtx, cancelShutdown := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancelShutdown()
	_ = srv.Shutdown(shutdownCtx)
	if mcpSrv != nil {
		_ = mcpSrv.Shutdown(shutdownCtx)
	}
	// 后台服务和 Hub 的循环都必须在退出前完成；超时后交由进程退出兜底，
	// 避免下载器或外部数据源不可用时无限卡住关机。
	waitDone := make(chan struct{})
	go func() {
		backgroundWG.Wait()
		hub.Wait()
		close(waitDone)
	}()
	select {
	case <-waitDone:
		slog.Info("后台任务已全部退出")
	case <-shutdownCtx.Done():
		slog.Warn("等待后台任务退出超时", "err", shutdownCtx.Err())
	}
}

// gatewayPrefixRe 网关前缀白名单：以 / 开头的纯路径段。
// 该值会被写入 index.html 的属性与重写后的资源 URL，故禁止引号、尖括号、空白与控制字符。
var gatewayPrefixRe = regexp.MustCompile(`^/[A-Za-z0-9._~/-]*$`)

// setupLogLevel 按 LOG_LEVEL 配置全局 slog（此前该配置项无人消费）
func setupLogLevel(level string) {
	var lvl slog.Level
	switch strings.ToLower(strings.TrimSpace(level)) {
	case "debug":
		lvl = slog.LevelDebug
	case "warn":
		lvl = slog.LevelWarn
	case "error":
		lvl = slog.LevelError
	case "", "info":
		lvl = slog.LevelInfo
	default:
		slog.Warn("LOG_LEVEL 无法识别，按 info 处理", "value", level)
		lvl = slog.LevelInfo
	}
	slog.SetDefault(slog.New(slog.NewTextHandler(os.Stderr, &slog.HandlerOptions{Level: lvl})))
}

// socketMode 解析 SERVER_SOCKET_MODE（八进制），缺省 0666 以兼容既有网关部署
func socketMode() fs.FileMode {
	raw := strings.TrimSpace(os.Getenv("SERVER_SOCKET_MODE"))
	if raw == "" {
		return 0o666
	}
	v, err := strconv.ParseUint(raw, 8, 32)
	if err != nil || v > 0o777 {
		slog.Warn("SERVER_SOCKET_MODE 非法，按默认值 0666 处理", "value", raw)
		return 0o666
	}
	return fs.FileMode(v)
}
