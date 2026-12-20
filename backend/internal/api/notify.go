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

// getNotificationSettings 读取 Webhook 通知设置与最近投递状态
func (h *Handler) getNotificationSettings(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	respond(c, gin.H{"webhook": h.notify.WebhookSettings()})
}

// saveNotificationSettings 保存 Webhook 通知设置
func (h *Handler) saveNotificationSettings(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	var body struct {
		Enabled bool   `json:"enabled"`
		URL     string `json:"url"`
		Secret  string `json:"secret"`
	}
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求参数错误")
		return
	}
	err := h.notify.SaveWebhook(notify.WebhookConfig{
		Enabled: body.Enabled,
		URL:     body.URL,
		Secret:  body.Secret,
	})
	if err != nil {
		respondError(c, http.StatusBadRequest, err.Error())
		return
	}
	respond(c, gin.H{"webhook": h.notify.WebhookSettings()})
}

// testNotification 写入一条测试通知（同时触发 Webhook 推送）
func (h *Handler) testNotification(c *gin.Context) {
	if !h.notifyReady(c) {
		return
	}
	item := h.notify.Add(notify.Notification{
		Level:    notify.LevelSuccess,
		Category: notify.CategorySystem,
		Event:    "notify.test",
		Title:    "测试通知",
		Message:  "这是一条测试通知，用于验证通知中心与 Webhook 推送是否正常。",
	})
	respond(c, item)
}
