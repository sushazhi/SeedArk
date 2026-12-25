package api

import (
	"net/http"
	"strconv"
	"strings"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/notify"
)

func (h *Handler) notifyReady(c *gin.Context) bool {
	if h.notify == nil {
		respondError(c, http.StatusServiceUnavailable, "通知服务未启用")
		return false
	}
	return true
}

// listNotifications 通知列表（filter=all|unread，category 可选，分页）
func (h *Handler) listNotifications(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	limit, _ := strconv.Atoi(c.DefaultQuery("limit", "100"))
	offset, _ := strconv.Atoi(c.DefaultQuery("offset", "0"))
	res := h.notify.List(notify.ListQuery{
		Filter:   c.DefaultQuery("filter", "all"),
		Category: c.Query("category"),
		Limit:    limit,
		Offset:   offset,
	})
	respond(c, res)
}

// notificationSummary 未读摘要（顶栏角标轮询）
func (h *Handler) notificationSummary(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	respond(c, h.notify.Summary())
}

// markNotificationsRead 批量标记已读/未读：{ ids: [...], read?: bool }
func (h *Handler) markNotificationsRead(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	var body struct {
		IDs  []string `json:"ids"`
		Read *bool    `json:"read"`
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求参数错误")
		return
	}
	if len(body.IDs) == 0 {
		respondError(c, http.StatusBadRequest, "缺少通知 ID")
		return
	}
	read := true
	if body.Read != nil {
		read = *body.Read
	}
	updated := h.notify.SetRead(body.IDs, read)
	sum := h.notify.Summary()
	respond(c, gin.H{"updated": updated, "unread": sum.Unread})
}

// markAllNotificationsRead 全部标为已读
func (h *Handler) markAllNotificationsRead(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	updated := h.notify.MarkAllRead()
	respond(c, gin.H{"updated": updated, "unread": 0})
}

// deleteNotification 删除单条通知
func (h *Handler) deleteNotification(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	id := strings.TrimSpace(c.Param("id"))
	if !h.notify.Delete(id) {
		respondError(c, http.StatusNotFound, "通知不存在")
		return
	}
	sum := h.notify.Summary()
	respond(c, gin.H{"deleted": true, "unread": sum.Unread})
}

// clearNotifications 清空通知：scope=read（默认）只清已读，scope=all 全部清空
func (h *Handler) clearNotifications(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	scope := strings.ToLower(strings.TrimSpace(c.DefaultQuery("scope", "read")))
	if scope != "read" && scope != "all" {
		respondError(c, http.StatusBadRequest, "scope 仅支持 read 或 all")
		return
	}
	cleared := h.notify.Clear(scope)
	sum := h.notify.Summary()
	respond(c, gin.H{"cleared": cleared, "unread": sum.Unread})
}

// getNotificationSettings 读取推送渠道设置与最近投递状态
func (h *Handler) getNotificationSettings(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	respond(c, h.notify.Channels())
}

// saveNotificationSettings 保存全部推送渠道设置
func (h *Handler) saveNotificationSettings(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	var body struct {
		Channels []notify.Channel `json:"channels"`
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求参数错误")
		return
	}
	if err := h.notify.SaveChannels(body.Channels); err != nil {
		respondError(c, http.StatusBadRequest, err.Error())
		return
	}
	respond(c, h.notify.Channels())
}

// testNotification 写入一条站内测试通知（同时推送到所有已启用渠道）；
// 指定 channel 时只向该渠道同步发送测试消息，便于逐渠道排查配置。
func (h *Handler) testNotification(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	var body struct {
		Channel string `json:"channel"`
	}
	_ = c.ShouldBindJSON(&body)
	if channel := strings.ToLower(strings.TrimSpace(body.Channel)); channel != "" {
		if err := h.notify.TestChannel(channel); err != nil {
			respondError(c, http.StatusBadRequest, err.Error())
			return
		}
		respond(c, gin.H{"ok": true})
		return
	}
	item := h.notify.Add(notify.Notification{
		Level:    notify.LevelSuccess,
		Category: notify.CategorySystem,
		Event:    "notify.test",
		Title:    "测试通知",
		Message:  "这是一条测试通知，用于验证通知中心与推送渠道是否正常。",
	})
	respond(c, item)
}

// pushPublicKey 返回 Web Push 的 VAPID 公钥，前端用作 applicationServerKey。
func (h *Handler) pushPublicKey(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	respond(c, gin.H{"publicKey": h.notify.WebPushPublicKey()})
}

// savePushSubscription 保存或更新当前浏览器的 Web Push 订阅（按 endpoint 去重）。
func (h *Handler) savePushSubscription(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	var body notify.PushSubscription
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求参数错误")
		return
	}
	if err := h.notify.SavePushSubscription(body); err != nil {
		respondError(c, http.StatusBadRequest, err.Error())
		return
	}
	respond(c, gin.H{"ok": true})
}

// deletePushSubscription 移除当前浏览器的 Web Push 订阅。
func (h *Handler) deletePushSubscription(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	var body struct {
		Endpoint string `json:"endpoint"`
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求参数错误")
		return
	}
	if err := h.notify.DeletePushSubscription(body.Endpoint); err != nil {
		respondError(c, http.StatusBadRequest, err.Error())
		return
	}
	respond(c, gin.H{"ok": true})
}

// clawBotStatus 微信 ClawBot 扫码登录与接收目标状态。
// 默认会向 iLink 刷新扫码结果，传 refresh=0 时只读取本地状态。
func (h *Handler) clawBotStatus(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	refresh := c.DefaultQuery("refresh", "1") != "0"
	respond(c, h.notify.ClawBotStatus(refresh))
}

// clawBotQRCode 生成微信 ClawBot 登录二维码
func (h *Handler) clawBotQRCode(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	status, err := h.notify.ClawBotRefreshQRCode()
	if err != nil {
		respondError(c, http.StatusBadRequest, err.Error())
		return
	}
	respond(c, status)
}

// clawBotLogout 退出微信 ClawBot 登录
func (h *Handler) clawBotLogout(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	respond(c, h.notify.ClawBotLogout())
}

// qqBotStatus QQ 机器人扫码绑定状态
func (h *Handler) qqBotStatus(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	refresh := c.DefaultQuery("refresh", "1") != "0"
	respond(c, h.notify.QQBotStatus(refresh))
}

// qqBotQRCode 生成 QQ 机器人扫码绑定二维码
func (h *Handler) qqBotQRCode(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	status, err := h.notify.QQBotRefreshQRCode()
	if err != nil {
		respondError(c, http.StatusBadRequest, err.Error())
		return
	}
	respond(c, status)
}

// qqBotLogout 解除 QQ 机器人扫码绑定
func (h *Handler) qqBotLogout(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	respond(c, h.notify.QQBotLogout())
}

// feishuAuthStatus 飞书扫码创建机器人状态
func (h *Handler) feishuAuthStatus(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	refresh := c.DefaultQuery("refresh", "1") != "0"
	respond(c, h.notify.FeishuAuthStatus(refresh))
}

// feishuAuthQRCode 生成飞书扫码创建机器人二维码
func (h *Handler) feishuAuthQRCode(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	status, err := h.notify.FeishuAuthRefreshQRCode()
	if err != nil {
		respondError(c, http.StatusBadRequest, err.Error())
		return
	}
	respond(c, status)
}

// feishuAuthLogout 解除飞书扫码绑定
func (h *Handler) feishuAuthLogout(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	respond(c, h.notify.FeishuAuthLogout())
}

// dingtalkAuthStatus 钉钉扫码创建应用机器人状态
func (h *Handler) dingtalkAuthStatus(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	refresh := c.DefaultQuery("refresh", "1") != "0"
	respond(c, h.notify.DingTalkAuthStatus(refresh))
}

// dingtalkAuthQRCode 生成钉钉扫码创建应用机器人二维码
func (h *Handler) dingtalkAuthQRCode(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	status, err := h.notify.DingTalkAuthRefreshQRCode()
	if err != nil {
		respondError(c, http.StatusBadRequest, err.Error())
		return
	}
	respond(c, status)
}

// dingtalkAuthLogout 解除钉钉应用机器人绑定
func (h *Handler) dingtalkAuthLogout(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	respond(c, h.notify.DingTalkAuthLogout())
}
