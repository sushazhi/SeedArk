package api

import (
	"net/http"
	"strconv"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/applog"
)

func (h *Handler) logsReady(c *gin.Context) bool {
	if h.logs == nil {
		respondError(c, http.StatusServiceUnavailable, "日志服务未启用")
		return false
	}
	return true
}

// listLogs 系统日志查询（level/source/q 过滤，分页，最新在前）
func (h *Handler) listLogs(c *gin.Context) {
	if !h.logsReady(c) {
		return
	}
	limit, _ := strconv.Atoi(c.DefaultQuery("limit", "200"))
	offset, _ := strconv.Atoi(c.DefaultQuery("offset", "0"))
	res := h.logs.Query(applog.Query{
		Level:  c.Query("level"),
		Source: c.Query("source"),
		Search: c.Query("q"),
		Limit:  limit,
		Offset: offset,
	})
	respond(c, res)
}

// clearLogs 清空系统日志
func (h *Handler) clearLogs(c *gin.Context) {
	if !h.logsReady(c) {
		return
	}
	h.logs.Clear()
	respond(c, gin.H{"cleared": true})
}
