package main

import (
	"context"
	"log/slog"
	"path/filepath"

	"github.com/sushazhi/seedark/backend/internal/api"
	"github.com/sushazhi/seedark/backend/internal/applog"
	"github.com/sushazhi/seedark/backend/internal/automove"
	"github.com/sushazhi/seedark/backend/internal/config"
	"github.com/sushazhi/seedark/backend/internal/notify"
	"github.com/sushazhi/seedark/backend/internal/platform"
	"github.com/sushazhi/seedark/backend/internal/pt"
	"github.com/sushazhi/seedark/backend/internal/rpc"
	"github.com/sushazhi/seedark/backend/internal/seedpolicy"
	"github.com/sushazhi/seedark/backend/internal/speedpolicy"
	"github.com/sushazhi/seedark/backend/internal/state"
	"github.com/sushazhi/seedark/backend/internal/traffic"
)

// runtimeServices 汇总应用级服务及其共享依赖。
// 入口只负责启动顺序与进程生命周期，具体服务装配集中在这里。
type runtimeServices struct {
	store      *state.Store
	hub        *api.Hub
	geo        *api.GeoService
	move       *automove.Service
	policy     *seedpolicy.Service
	speed      *speedpolicy.Service
	pt         *pt.Service
	traffic    *traffic.Service
	notify     *notify.Service
	mcpControl *api.McpControl
	handler    *api.Handler
}

// newRuntimeServices 构造应用服务。PT/流量服务初始化失败时按原有策略降级，
// 状态文件等核心依赖初始化失败则返回错误，交由进程入口决定退出策略。
func newRuntimeServices(
	ctx context.Context,
	cfg *config.Config,
	plat platform.Platform,
	manager *rpc.Manager,
	startBackground func(func()),
	logStore *applog.Store,
) (*runtimeServices, error) {
	geo := api.NewGeoService("mmdb/GeoLite2-City.mmdb")
	startBackground(func() {
		geo.EnsureAvailable(ctx, filepath.Join(cfg.DataDir, "mmdb", "GeoLite2-City.mmdb"))
	})

	store, err := state.Load(state.DefaultStatePath(cfg.DataDir))
	if err != nil {
		return nil, err
	}

	hub := api.NewHub(manager, cfg.PollInterval, plat)
	moveSvc := automove.New(manager, store)
	policySvc := seedpolicy.New(manager, store)
	speedSvc := speedpolicy.New(manager, store)

	ptSvc, err := pt.New(manager, store, cfg.DataDir)
	if err != nil {
		slog.Warn("保种台服务初始化失败，相关接口将不可用", "err", err)
		ptSvc = nil
	}
	if ptSvc != nil {
		policySvc.SetArchiver(ptSvc)
	}

	trafficSvc, err := traffic.New(manager, cfg.DataDir)
	if err != nil {
		slog.Warn("流量历史服务初始化失败，相关接口将不可用", "err", err)
		trafficSvc = nil
	}

	notifySvc, err := notify.New(cfg.DataDir)
	if err != nil {
		slog.Warn("通知服务初始化失败，相关接口将不可用", "err", err)
		notifySvc = nil
	}
	if notifySvc != nil {
		hub.SetNotifier(notifySvc)
		// 新通知通过 WebSocket 即时通知在线页面（后台标签页定时器会被浏览器节流）
		notifySvc.SetOnAdd(hub.BroadcastNotify)
		moveSvc.SetNotifier(notifySvc)
		policySvc.SetNotifier(notifySvc)
		notifySvc.StartClawBotPolling()
	}

	mcpControl := &api.McpControl{}
	mcpControl.Enabled.Store(cfg.MCPEnabled)
	mcpControl.AllowDelete.Store(cfg.MCPAllowDelete)
	mcpControl.AllowDangerous.Store(cfg.MCPAllowDangerous)
	if cfg.MCPToken != "" {
		token := cfg.MCPToken
		mcpControl.Token.Store(&token)
	}

	handler := api.NewHandler(manager, hub, geo, store, moveSvc, policySvc, speedSvc, cfg, plat, mcpControl, ptSvc, trafficSvc, notifySvc, logStore)
	return &runtimeServices{
		store: store, hub: hub, geo: geo, move: moveSvc, policy: policySvc,
		speed: speedSvc, pt: ptSvc, traffic: trafficSvc, notify: notifySvc,
		mcpControl: mcpControl, handler: handler,
	}, nil
}
