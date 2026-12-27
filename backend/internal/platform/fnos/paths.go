package fnos

import (
	"log/slog"
	"net/http"
	"strings"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/models"
)

// 语义路径展示：把 Transmission 报上来的内部路径转成宿主展示路径。
// 展示属增强能力，任何失败都按「不可用」返回空映射，前端静默回退原始路径，不让 UI 报错。
type pathHandler struct {
	tc *trimPathClient
}

type semanticReq struct {
	Paths    []string `json:"paths"`
	Language string   `json:"language"`
}

const semanticMaxPaths = 256

// normalizeLanguage 前端界面语言（'zh'|'en'）归一化为宿主 locale
func normalizeLanguage(lang string) string {
	switch strings.TrimSpace(strings.ToLower(lang)) {
	case "en", "en-us":
		return "en-US"
	default:
		return "zh-CN"
	}
}

func (h *pathHandler) convert(c *gin.Context) {
	var body semanticReq
	if err := c.ShouldBindJSON(&body); err != nil {
		respond(c, gin.H{"available": false, "map": gin.H{}})
		return
	}
	if len(body.Paths) > semanticMaxPaths {
		// 静默截断会让超出部分的目录永远显示原始 /vol1/... 路径且无任何提示，
		// 排障时表现为「一部分目录转换成功、一部分没有」。
		// 这属于异常输入（正常只有个位数目录），保留 warn。
		// 注意：被截断的目录本批不会有结果，调用方按「未命中」处理即可；
		// 提高上限前需先确认宿主网关能吃下更大的批量。
		slog.Warn("语义路径请求超过上限，超出部分本批不转换",
			"got", len(body.Paths), "max", semanticMaxPaths)
		body.Paths = body.Paths[:semanticMaxPaths]
	}
	m, err := h.tc.Convert(c.Request.Context(), body.Paths, normalizeLanguage(body.Language))
	if err != nil {
		// 降为 debug：转换属展示增强，失败时静默回退原始路径，不打断 UI。
		// 常见失败原因是开放 API 网关按 manifest.appname 识别调用方（见 trimapi.go
		// resolveTrimAppName），包名调整后 appName 对不上会被当作「非本机应用」拒绝；
		// 真机排障时把 LOG_LEVEL 调成 debug 即可看到具体错误。
		slog.Debug("语义路径转换不可用", "err", err)
		respond(c, gin.H{"available": false, "map": gin.H{}})
		return
	}
	respond(c, gin.H{"available": true, "map": m})
}

// respond 统一成功响应格式（平台包不依赖 api 包，避免循环引用）
func respond(c *gin.Context, data interface{}) {
	c.JSON(http.StatusOK, models.OK(data))
}
