package api

import (
	"net/http"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/pt"
)

// PT 数据源（MoviePilot）：
//
// 只做单向只读拉取——本面板不登录站点，站点侧的账号数值由 MoviePilot 采集后
// 经其 REST API 提供。这里的三条接口都不改任何种子、不向 MoviePilot 写东西。
// 令牌只进不出：GET 只回 tokenSet。

// ptSourceStatus GET /pt/source
func (h *Handler) ptSourceStatus(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	respond(c, h.ptSvc.MPSourceStatus())
}

// ptSaveSource POST /pt/source 保存数据源配置
func (h *Handler) ptSaveSource(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	var body pt.MPSourceConfig
	if err := c.ShouldBindJSON(&body); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效: "+err.Error())
		return
	}
	status, err := h.ptSvc.SaveMPSource(body)
	if err != nil {
		respondError(c, http.StatusBadRequest, err.Error())
		return
	}
	respond(c, status)
}

// ptSyncSource POST /pt/source/sync 立即同步一次。
// 走 SyncMPSourceNow：不受「启用自动同步」开关限制（手动点击是明确意图），
// 否则用户不勾复选框时点同步会静默无反应，最容易被误判成「连不上」。
func (h *Handler) ptSyncSource(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	result, err := h.ptSvc.SyncMPSourceNow(c.Request.Context())
	if err != nil {
		// 同步失败时把「读到了几个站、写了几个」一并回给前端（成功 0 条时 Message 可能为空，
		// 此时不要拼出一对空括号）
		msg := err.Error()
		if result.Message != "" {
			msg += "（" + result.Message + "）"
		}
		respondError(c, http.StatusBadGateway, msg)
		return
	}
	respond(c, result)
}
