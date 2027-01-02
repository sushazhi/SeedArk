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
	"regexp"
	"runtime/debug"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/applog"
	"github.com/sushazhi/seedark/backend/internal/config"
	"github.com/sushazhi/seedark/backend/internal/driver"
	"github.com/sushazhi/seedark/backend/internal/mcpserver"
	"github.com/sushazhi/seedark/backend/internal/middleware"
	"github.com/sushazhi/seedark/backend/internal/notify"
	"github.com/sushazhi/seedark/backend/internal/platform"
	// 空导入即完成 fnOS 平台注册；不导入时服务自动降级为通用部署
	_ "github.com/sushazhi/seedark/backend/internal/platform/fnos"
	"github.com/sushazhi/seedark/backend/internal/rpc"
)

func main() {
	// 加载配置
	cfg, err := config.Load()
	if err != nil {
		slog.Error("加载配置失败", "err", err)
		os.Exit(1)
	}
	setupLogLevel(cfg.LogLevel)

	// 捕获后端日志供「通知与日志」页查询；初始化失败只降级日志页，不影响主服务。
	logStore, logErr := applog.Open(cfg.DataDir, applog.DefaultCapacity)
	if logErr != nil {
		slog.Warn("日志存储初始化失败，日志页将不可用", "err", logErr)
		logStore = nil
	} else {
		slog.SetDefault(slog.New(applog.NewHandler(slog.Default().Handler(), logStore)))
		defer func() { _ = logStore.Close() }()
	}

	// 内存软上限：未通过 GOMEMLIMIT 显式指定时给一个宽松默认值。
	// Go 只在堆增长逼近上限时才更积极回收，正常工况不增加 CPU 开销；
	// 它是软限制（存活数据超过上限时仍会继续分配，GC 会更频繁），不是硬上限。
	// 需要调整或关闭：设置 GOMEMLIMIT（原生语法，如 GOMEMLIMIT=128MiB / off）即可覆盖。
	if os.Getenv("GOMEMLIMIT") == "" {
		const defaultMemoryLimit = 256 << 20
		debug.SetMemoryLimit(defaultMemoryLimit)
		slog.Info("已设置默认内存软上限（可用 GOMEMLIMIT 覆盖）", "limitMiB", defaultMemoryLimit>>20)
	}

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

	// 启动时检测连接；地址为空表示尚未配置下载器（等待用户在界面中添加），不算连接失败
	if strings.TrimSpace(cfg.TransmissionURL) == "" {
		slog.Info("尚未配置下载器，等待在界面中手动添加或确认自动检测结果")
	} else if version, err := manager.Ping(ctx); err != nil {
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
		// 分发渠道（打包方）注入的额外问题反馈入口，未注入时关于页只显示 UI 仓库
		FeedbackLinks: cfg.FeedbackLinks,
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

	services, err := newRuntimeServices(ctx, cfg, plat, manager, startBackground, logStore)
	if err != nil {
		slog.Error("初始化应用服务失败", "err", err)
		os.Exit(1)
	}
	if services.notify != nil {
		services.notify.Add(notify.Notification{
			Level:    notify.LevelInfo,
			Category: notify.CategorySystem,
			Event:    "system.started",
			Title:    "SeedArk 服务已启动",
			Message:  "SeedArk 服务已启动，后台任务正在运行。",
		})
	}
	services.handler.Register(r, gatewayPrefix)
	// 按持久化的服务器列表建立聚合成员：配置了 2 台以上启用服务器时，
	// 面板进入聚合视图，Transmission 与 qBittorrent 可同时被管理
	services.handler.SyncAggregateTargets()
	services.hub.Start(ctx)
	startBackground(func() { services.move.Run(ctx) })
	startBackground(func() { services.policy.Run(ctx) })
	startBackground(func() { services.speed.Run(ctx) })
	if services.pt != nil {
		startBackground(func() { services.pt.Run(ctx) })
		// 数据源（MoviePilot）同步循环：未配置或未启用时每轮直接跳过，
		// 因此常驻启动不会产生任何网络请求
		startBackground(func() { services.pt.RunMPSource(ctx) })
	}
	if services.traffic != nil {
		startBackground(func() { services.traffic.Run(ctx) })
	}

	// MCP：把种子管理能力以工具形式暴露给 AI 客户端（streamable HTTP + 令牌鉴权）。
	// 路由常驻注册，gate 在鉴权之前拦截关闭状态——按 404 处理，不暴露端点存在性；
	// 接入令牌与 API_TOKEN 相互独立，仅作用于 /mcp，可在设置界面热更新
	mcpHandler := mcpserver.New(manager, services.policy, services.store, plat, &services.mcpControl.AllowDelete, &services.mcpControl.AllowDangerous, services.hub.Bump, services.pt).Handler()
	mcpGuards := []gin.HandlerFunc{func(c *gin.Context) {
		if !services.mcpControl.Enabled.Load() {
			c.AbortWithStatus(http.StatusNotFound)
			return
		}
		c.Next()
	}, middleware.SameOriginWriteGuard(plat), middleware.DynamicAuth(func() string {
		if t := services.mcpControl.Token.Load(); t != nil {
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
		if services.mcpControl.Token.Load() == nil {
			slog.Error("MCP 直连端口未开启：该端口必须配合令牌鉴权",
				"addr", net.JoinHostPort(cfg.Host, cfg.MCPPort),
				"hint", "请先在「设置 → 自动化 → MCP 服务」配置接入令牌，或清空 MCP_PORT")
		} else {
			mcpRouter := gin.New()
			mcpRouter.Use(gin.Recovery(), middleware.Logger())
			// 令牌可在设置界面被清空，故每次请求都要求令牌非空（而非仅在启动时检查一次）
			directGuards := make([]gin.HandlerFunc, 0, len(mcpGuards)+1)
			directGuards = append(directGuards, func(c *gin.Context) {
				if t := services.mcpControl.Token.Load(); t == nil || strings.TrimSpace(*t) == "" {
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
	serverShutdownCtx, cancelServerShutdown := context.WithTimeout(context.Background(), 5*time.Second)
	if err := srv.Shutdown(serverShutdownCtx); err != nil {
		slog.Warn("HTTP 服务关闭未能在时限内完成", "err", err)
	}
	if mcpSrv != nil {
		if err := mcpSrv.Shutdown(serverShutdownCtx); err != nil {
			slog.Warn("MCP 服务关闭未能在时限内完成", "err", err)
		}
	}
	cancelServerShutdown()

	// 服务监听器关闭与后台任务退出使用独立时限，避免 HTTP Shutdown 消耗完
	// 共享 deadline 后，后台任务没有任何收尾时间。
	waitCtx, cancelWait := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancelWait()
	waitDone := make(chan struct{})
	go func() {
		backgroundWG.Wait()
		services.hub.Wait()
		close(waitDone)
	}()
	select {
	case <-waitDone:
		slog.Info("后台任务已全部退出")
	case <-waitCtx.Done():
		slog.Warn("等待后台任务退出超时", "err", waitCtx.Err())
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
