package main

import (
	"bytes"
	"io/fs"
	"log/slog"
	"mime"
	"net/http"
	"path/filepath"
	"strings"

	"github.com/gin-gonic/gin"
	static "github.com/sushazhi/seedark/backend"
)

// serveStatic 通过 embed 提供前端静态文件，并支持 SPA 路由回退
func serveStatic(r *gin.Engine, gatewayPrefix string) {
	sub, err := fs.Sub(static.StaticFiles, "web/dist")
	if err != nil {
		slog.Error("内嵌静态资源加载失败", "err", err)
		return
	}
	index, err := fs.ReadFile(sub, "index.html")
	if err != nil {
		slog.Error("读取 index.html 失败", "err", err)
		return
	}
	// 网关模式：注入前端基础路径（API/WS 拼接前缀使用）并重写 HTML 中的资源路径。
	// Vite base='./' 下 index.html 的 script/link 是相对路径（./assets/...），
	// 一旦文档 URL 不带结尾斜杠（/app/transmission）浏览器就会解析到上一级导致 404，
	// 因此两种写法（/assets 与 ./assets）都要显式拼上网关前缀。
	if gatewayPrefix != "" {
		// 前缀已在入口做过字符白名单校验，不可能出现引号/尖括号，故直接写入属性值
		inject := `<meta name="app-base" content="` + gatewayPrefix + `">`
		index = bytes.Replace(index, []byte("<head>"), []byte("<head>"+inject), 1)
		for _, attr := range []string{`src="`, `href="`} {
			// 顺序不可调换：先绝对路径再相对路径，否则后一轮会命中上一轮的产出而重复加前缀
			for _, val := range []string{`/`, `./`} {
				index = bytes.ReplaceAll(index, []byte(attr+val), []byte(attr+gatewayPrefix+`/`))
			}
		}
	}
	r.NoRoute(func(c *gin.Context) {
		// 网关模式下静态资源/SPA 路径带前缀，剥离后再按 embed 文件处理
		p := c.Request.URL.Path
		if gatewayPrefix != "" && strings.HasPrefix(p, gatewayPrefix) {
			p = strings.TrimPrefix(p, gatewayPrefix)
			if p == "" {
				p = "/"
			}
		}
		// API 未命中返回 JSON 404（避免前端拿到 HTML 造成解析错误）
		if strings.HasPrefix(p, "/api/") {
			c.JSON(http.StatusNotFound, gin.H{"code": 1, "message": "接口不存在"})
			return
		}
		path := strings.TrimPrefix(p, "/")
		if path == "" {
			path = "index.html"
		}
		// 首页 / SPA 回退：一律使用重写后的 index（网关模式已注入前缀），
		// 否则会从 embed 返回原始文件导致资源路径无前缀而 404
		if path == "index.html" {
			c.Data(http.StatusOK, "text/html; charset=utf-8", index)
			return
		}
		if data, err := fs.ReadFile(sub, path); err == nil {
			ct := mime.TypeByExtension(filepath.Ext(path))
			if strings.HasSuffix(path, ".webmanifest") {
				ct = "application/manifest+json; charset=utf-8"
			} else if ct == "" {
				ct = "application/octet-stream"
			}
			c.Data(http.StatusOK, ct, data)
			return
		}
		// 静态资源未命中必须返回真 404，绝不能落到下面的 SPA 回退。
		//
		// 这是移动端"刷新即白屏"的成因：发布新版本后 index.html 里的资源哈希
		// 全部变化，持有旧 HTML 的客户端（SW 缓存 / HTTP 缓存 / 已装 PWA）仍会
		// 请求已删除的 /assets/index-OLDHASH.js。若此处返回 200 + HTML，
		// 浏览器把 HTML 当作 ES module 解析必然失败，#root 永远为空；
		// 更糟的是 SW 会把这份 200 的 HTML 当作该 JS 的合法响应写进缓存
		// （见 frontend/public/sw.js），此后即使服务端已修复，本地依然永久白屏。
		if isStaticAssetPath(path) {
			c.Status(http.StatusNotFound)
			return
		}
		// SPA 路由回退：仅对"看起来像前端路由"的路径生效（如 /torrents/123）
		c.Data(http.StatusOK, "text/html; charset=utf-8", index)
	})
}

// isStaticAssetPath 判断路径是否属于构建产物（带哈希的资源、图标、清单等）。
// 这类路径都是文件而非前端路由，未命中即为真 404，不能回退到 index.html。
func isStaticAssetPath(p string) bool {
	if strings.HasPrefix(p, "assets/") {
		return true
	}
	// 其余带扩展名的请求同样按静态文件处理（favicon、sw.js、pwa-register.js…）；
	// 前端路由不含扩展名，因此这个判据不会误伤 SPA 深链
	return filepath.Ext(p) != ""
}
