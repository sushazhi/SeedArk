package fnos

import (
	"errors"
	"net/http"
	"os"
	"strings"
	"syscall"

	"github.com/gin-gonic/gin"
	"github.com/sushazhi/seedark/backend/internal/models"
)

type dirProbeResult struct {
	Path     string `json:"path"`
	Exists   bool   `json:"exists"`
	Writable bool   `json:"writable"`
	Reason   string `json:"reason,omitempty"`
}

// probeDirWritable 以当前进程身份（fnOS 上即应用运行用户）真实写入一次目录，
// 用来判断下载目录是否被宿主授权给应用。只创建并立即删除一个临时文件，
// 不改动目录里的任何已有内容。
func probeDirWritable(path string) dirProbeResult {
	res := dirProbeResult{Path: path}
	st, err := os.Stat(path)
	if err != nil {
		switch {
		case errors.Is(err, os.ErrNotExist):
			res.Reason = "enoent"
		case errors.Is(err, syscall.EACCES):
			res.Reason = "eacces"
		default:
			res.Reason = "error"
		}
		return res
	}
	if !st.IsDir() {
		res.Exists = true
		res.Reason = "notdir"
		return res
	}
	res.Exists = true

	f, err := os.CreateTemp(path, ".seedark-write-check-*")
	if err != nil {
		switch {
		case errors.Is(err, syscall.EACCES):
			res.Reason = "eacces"
		case errors.Is(err, syscall.EROFS):
			res.Reason = "erofs"
		case errors.Is(err, syscall.ENOSPC):
			res.Reason = "enospc"
		case errors.Is(err, syscall.EIO):
			res.Reason = "eio"
		default:
			res.Reason = "error"
		}
		return res
	}
	name := f.Name()
	_ = f.Close()
	_ = os.Remove(name)
	res.Writable = true
	return res
}

// checkDir 是 fnOS 专属接口：供前端在宿主目录授权缺失时探测当前下载目录是否可写。
// 通用部署（Docker/Web）不注册该路由，不会带上平台专属行为。
func (p *Platform) checkDir(c *gin.Context) {
	path := strings.TrimSpace(c.Query("path"))
	if path == "" {
		c.JSON(http.StatusBadRequest, models.Error("缺少 path 参数"))
		return
	}
	respond(c, probeDirWritable(path))
}