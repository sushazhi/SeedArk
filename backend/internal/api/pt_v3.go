package api

import (
	"encoding/json"
	"net/http"
	"strconv"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/pt"
	"github.com/sushazhi/seedark/backend/internal/state"
)

// v3 的 PT 接口：淘汰建议、站点快照、考核目标、PT 全局阈值。
//
// 全是「只读输出建议」或「记录用户录入」两类，没有一条会删种、暂停或上站。

// ptEviction 淘汰建议：磁盘紧张时先放哪几颗。
// 参数 freeGb 可覆盖设置里的释放目标；limit 默认 50。
func (h *Handler) ptEviction(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	freeGb, _ := strconv.ParseFloat(c.Query("freeGb"), 64)
	limit, _ := strconv.Atoi(c.Query("limit"))
	out, err := h.ptSvc.Eviction(c.Request.Context(), freeGb, limit)
	if err != nil {
		respondError(c, http.StatusBadGateway, "计算淘汰建议失败: "+err.Error())
		return
	}
	respond(c, out)
}

// ptActivity 活跃热力图（7×24，近 14 天）
func (h *Handler) ptActivity(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	out, err := h.ptSvc.Activity(c.Request.Context())
	if err != nil {
		respondError(c, http.StatusBadGateway, "计算活跃热力图失败: "+err.Error())
		return
	}
	respond(c, out)
}

// ptLone 下载目录里「有文件但没在做种」的条目（只读提示，不删）
func (h *Handler) ptLone(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	out, err := h.ptSvc.Lone(c.Request.Context())
	if err != nil {
		respondError(c, http.StatusBadGateway, "扫描未做种内容失败: "+err.Error())
		return
	}
	respond(c, out)
}

// ptSnapshots 站点侧快照列表与「本地 vs 站点」偏差
func (h *Handler) ptSnapshots(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	respond(c, h.ptSvc.Snapshots(c.Request.Context()))
}

// ptAddSnapshot 手工登记一条站点快照
func (h *Handler) ptAddSnapshot(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	var snap pt.SiteSnapshot
	if err := c.ShouldBindJSON(&snap); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效: "+err.Error())
		return
	}
	saved, err := h.ptSvc.AddSnapshot(snap)
	if err != nil {
		snapshotError(c, err)
		return
	}
	respond(c, saved)
}

// ptUpdateSnapshot 编辑单条快照
func (h *Handler) ptUpdateSnapshot(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	var upd pt.SnapshotUpdate
	if err := c.ShouldBindJSON(&upd); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效: "+err.Error())
		return
	}
	saved, err := h.ptSvc.UpdateSnapshot(c.Param("id"), upd)
	if err != nil {
		snapshotError(c, err)
		return
	}
	respond(c, saved)
}

// ptDeleteSnapshot 删除单条快照
func (h *Handler) ptDeleteSnapshot(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	ok, err := h.ptSvc.DeleteSnapshot(c.Param("id"))
	if err != nil {
		snapshotError(c, err)
		return
	}
	if !ok {
		respondError(c, http.StatusNotFound, "快照不存在")
		return
	}
	respond(c, gin.H{"deleted": true})
}

// ptImportSnapshots 批量导入，支持 {"items":[...]} 或直接数组
func (h *Handler) ptImportSnapshots(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	raw, err := c.GetRawData()
	if err != nil {
		respondError(c, http.StatusBadRequest, "读取请求体失败")
		return
	}
	var body struct {
		Items []pt.SiteSnapshot `json:"items"`
	}
	if err := json.Unmarshal(raw, &body); err != nil {
		var items []pt.SiteSnapshot
		if err2 := json.Unmarshal(raw, &items); err2 != nil {
			respondError(c, http.StatusBadRequest, "导入文件格式无效，应为 JSON 数组或 {items:[]}")
			return
		}
		body.Items = items
	}
	n, err := h.ptSvc.ImportSnapshots(body.Items)
	if err != nil {
		snapshotError(c, err)
		return
	}
	respond(c, gin.H{"imported": n})
}

func snapshotError(c *gin.Context, err error) {
	status := http.StatusBadRequest
	switch {
	case pt.IsNotFound(err):
		// 快照不存在：与删除路径口径一致，统一返回 404。
		status = http.StatusNotFound
	case pt.IsSnapshotSaveError(err):
		status = http.StatusInternalServerError
	}
	respondError(c, status, err.Error())
}

// ptDeleteSnapshots 清空某站快照历史
func (h *Handler) ptDeleteSnapshots(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	ok, err := h.ptSvc.DeleteSnapshots(c.Param("site"))
	if err != nil {
		snapshotError(c, err)
		return
	}
	if !ok {
		respondError(c, http.StatusNotFound, "该站点没有快照")
		return
	}
	respond(c, gin.H{"deleted": true})
}

// ptExams 考核目标与进度
func (h *Handler) ptExams(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	respond(c, h.ptSvc.Exams(c.Request.Context()))
}

// ptSaveExam 保存考核目标
func (h *Handler) ptSaveExam(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	var e pt.Exam
	if err := c.ShouldBindJSON(&e); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效: "+err.Error())
		return
	}
	saved, err := h.ptSvc.SaveExam(e)
	if err != nil {
		respondError(c, http.StatusBadRequest, err.Error())
		return
	}
	respond(c, saved)
}

// ptDeleteExam 删除考核目标
func (h *Handler) ptDeleteExam(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	ok, err := h.ptSvc.DeleteExam(c.Param("site"))
	if err != nil {
		snapshotError(c, err)
		return
	}
	if !ok {
		respondError(c, http.StatusNotFound, "该站点没有考核目标")
		return
	}
	respond(c, gin.H{"deleted": true})
}

// ptGetSettings 读取 PT 全局阈值
func (h *Handler) ptGetSettings(c *gin.Context) {
	st := h.state.Get().PTSettings
	if st.ScarceSeeders <= 0 {
		st.ScarceSeeders = 10 // 与 pt.defaultScarceSeeders 一致：未配置时的默认稀缺阈值
	}
	respond(c, st)
}

// ptSaveSettings 保存 PT 全局阈值。
// ScarceSeeders 为 0 时按默认值处理；ReleaseTargetFreeGB 为 0 表示不做磁盘触发。
func (h *Handler) ptSaveSettings(c *gin.Context) {
	var in state.PTSettings
	if err := c.ShouldBindJSON(&in); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效: "+err.Error())
		return
	}
	if in.ScarceSeeders < 0 || in.ReleaseTargetFreeGB < 0 {
		respondError(c, http.StatusBadRequest, "阈值不能为负数")
		return
	}
	if err := h.state.Update(func(s *state.State) { s.PTSettings = in }); err != nil {
		respondError(c, http.StatusInternalServerError, err.Error())
		return
	}
	respond(c, in)
}

// ---------- 站点对照表（tracker 主机 ↔ 站点） ----------

// ptSiteRegistry 站点对照表：每个站名下有哪些 announce 主机、哪些主机还没站认领。
//
// 只读：数据来自当前种子列表与站点规则，不登录站点、不动种子。
func (h *Handler) ptSiteRegistry(c *gin.Context) {
	if !h.ptReady(c) {
		return
	}
	out, err := h.ptSvc.SiteRegistry(c.Request.Context())
	if err != nil {
		respondError(c, http.StatusBadGateway, "生成站点对照表失败: "+err.Error())
		return
	}
	respond(c, out)
}

// trackerRef 绑定/解绑请求体。
// 站点用**名字**而不是 ID：界面上的对照表是按站名排版的一列，用户选的就是那个名字，
// 而「新建一个站」时还没有 ID。
type trackerRef struct {
	Site string `json:"site"`
	Host string `json:"host"`
}

// ptBindTracker 把一个 announce 主机登记到站点名下。
//
// 这是对照表唯一的写操作，且只写站点规则（Trackers 清单）：不删种、不暂停、
// 不向任何站点发请求。站点还不存在时新建一条阈值全 0 的占位规则——与「一键生成规则」
// 同一口径，不为用户猜天数。
func (h *Handler) ptBindTracker(c *gin.Context) {
	var in trackerRef
	if err := c.ShouldBindJSON(&in); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效: "+err.Error())
		return
	}
	saved, err := pt.BindTracker(h.state, in.Site, in.Host)
	if err != nil {
		respondError(c, http.StatusBadRequest, err.Error())
		return
	}
	respond(c, saved)
}

// ptUnbindTracker 从站点规则里移除一个 tracker 主机（只解绑显式登记的那一条，
// 靠匹配串推断出来的归属要用改匹配串的方式断开）。
func (h *Handler) ptUnbindTracker(c *gin.Context) {
	var in trackerRef
	if err := c.ShouldBindJSON(&in); err != nil {
		respondError(c, http.StatusBadRequest, "请求体无效: "+err.Error())
		return
	}
	saved, err := pt.UnbindTracker(h.state, in.Site, in.Host)
	if err != nil {
		respondError(c, http.StatusBadRequest, err.Error())
		return
	}
	respond(c, saved)
}
