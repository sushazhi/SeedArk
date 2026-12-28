//! 内嵌前端静态资源托管（迁移自 Go `cmd/server/static.go`）。
//!
//! 构建产物由 `include_dir!` 在编译期嵌入二进制；运行期提供：
//!   - 网关前缀注入（`<meta name="app-base">`）与 HTML 资源路径重写
//!   - SPA 前端路由回退到重写后的 `index.html`
//!   - 静态资源（带哈希的 JS/CSS/图标/清单）未命中返回真 404，绝不回退 HTML
//!   - `/api/` 未命中返回 JSON 404，避免前端把 HTML 当脚本解析

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use bytes::Bytes;
use include_dir::{include_dir, Dir};
use std::path::Path;

/// 前端构建产物（由 Rust 后端托管，原样保留）。
static DIST: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/frontend/dist");

/// 静态资源托管状态：重写后的索引页与网关前缀。
#[derive(Clone)]
pub struct StaticAssets {
    index: String,
    prefix: String,
}

impl StaticAssets {
    /// 构建静态资源回退路由：未命中任何路由的请求由本处理器兜底。
    pub fn router(gateway_prefix: &str) -> Router<()> {
        let assets = Self {
            index: rewrite_index(&DIST, gateway_prefix),
            prefix: gateway_prefix.to_string(),
        };
        Router::new()
            .fallback(handler)
            .with_state(assets)
    }
}

async fn handler(State(assets): State<StaticAssets>, req: Request<Body>) -> Response {
    serve(&assets.index, &assets.prefix, req).await
}

/// 构建静态资源回退路由：未命中任何路由的请求由本处理器兜底。
pub fn fallback_router(gateway_prefix: &str) -> Router<()> {
    StaticAssets::router(gateway_prefix)
}

// ---------------------------------------------------------------------------
// 索引页注入 / 重写
// ---------------------------------------------------------------------------

/// 读取并改写 `index.html`：注入网关基础路径，重写相对/绝对资源路径。
fn rewrite_index(dir: &Dir<'static>, gateway_prefix: &str) -> String {
    let raw = dir
        .get_file("index.html")
        .map(|f| f.contents())
        .unwrap_or(b"")
        .to_vec();
    let mut index = String::from_utf8_lossy(&raw).into_owned();

    if gateway_prefix.is_empty() {
        return index;
    }

    // 前缀已在入口做过字符白名单校验，不可能出现引号/尖括号，故直接写入属性值。
    let inject = format!(r#"<meta name="app-base" content="{}">"#, gateway_prefix);
    index = index.replacen("<head>", &format!("<head>{}", inject), 1);

    // 顺序不可调换：先绝对路径再相对路径，否则后一轮会命中上一轮的产出而重复加前缀。
    for attr in ["src=\"", "href=\""] {
        for val in ["/", "./"] {
            let from = format!("{attr}{val}");
            let to = format!("{attr}{gateway_prefix}/");
            index = index.replace(&from, &to);
        }
    }
    index
}

// ---------------------------------------------------------------------------
// 处理器
// ---------------------------------------------------------------------------

async fn serve(index: &str, prefix: &str, req: Request<Body>) -> Response {
    let mut p = req.uri().path().to_string();
    if !prefix.is_empty() && p.starts_with(prefix) {
        p = p[prefix.len()..].to_string();
        if p.is_empty() {
            p = "/".to_string();
        }
    }

    // API 未命中返回 JSON 404（避免前端拿到 HTML 造成解析错误）。
    if p.starts_with("/api/") {
        return json_404();
    }

    let mut path = p.trim_start_matches('/').to_string();
    if path.is_empty() {
        path = "index.html".to_string();
    }

    // 首页 / SPA 回退：一律使用重写后的 index（网关模式已注入前缀），
    // 否则会从嵌入目录返回原始文件导致资源路径无前缀而 404。
    if path == "index.html" {
        return html_ok(index);
    }

    match DIST.get_file(&path) {
        Some(file) => {
            let ct = content_type(&path);
            // 嵌入目录是编译期静态数据：直接借用字节串构造 `Bytes`，不再 `to_vec()`
            // 堆拷一份；`Body::from` 持有这份静态引用，响应期间零拷贝。
            let body = Bytes::from_static(file.contents());
            let mut resp = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, ct)
                .body(Body::from(body))
                .unwrap_or_else(|_| plain_404());
            if is_immutable_asset(&path) {
                resp.headers_mut().insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("public, max-age=31536000, immutable"),
                );
            } else if Path::new(&path).extension().and_then(|e| e.to_str()) == Some("html") {
                // 根目录 HTML（含 mobile.html）文件名不带哈希，同样必须回源校验。
                resp.headers_mut().insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("no-cache"),
                );
            }
            resp
        }
        None => {
            // 静态资源未命中必须返回真 404，绝不能落到下面的 SPA 回退：
            // 旧 HTML 请求已删除的哈希 JS，若返回 200 + HTML，浏览器按 ES module
            // 解析失败会白屏，Service Worker 还会把这份 HTML 写进缓存永久毒化。
            if is_static_asset_path(&path) {
                plain_404()
            } else {
                html_ok(index)
            }
        }
    }
}

/// 判断路径是否属于构建产物（带哈希的资源、图标、清单等）。
/// 这类路径都是文件而非前端路由，未命中即为真 404，不能回退到 index.html。
fn is_static_asset_path(p: &str) -> bool {
    if p.starts_with("assets/") {
        return true;
    }
    // 其余带扩展名的请求同样按静态文件处理（favicon、sw.js、pwa-register.js…）；
    // 前端路由不含扩展名，因此这个判据不会误伤 SPA 深链。
    Path::new(p).extension().is_some()
}

/// `/assets/` 下都是带内容哈希的构建产物：文件名随内容变化，可放心做不可变长缓存。
/// 根目录的 `sw.js`、`manifest.webmanifest`、favicon 等文件名不带哈希，不在此列。
fn is_immutable_asset(p: &str) -> bool {
    p.starts_with("assets/")
}

fn content_type(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    match ext {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}

fn html_ok(body: &str) -> Response {
    // index.html 与 SPA 回退壳都必须每次回源校验：发版后文件名/内容已变，
    // 缓存旧壳会让浏览器去请求已被删除的哈希 JS 而白屏。
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(body.to_string()))
        .unwrap_or_else(|_| plain_404())
}

fn json_404() -> Response {
    let body = serde_json::json!({"code": 1, "message": "接口不存在"});
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(axum::http::header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Body::from(body.to_string()))
        .unwrap_or_else(|_| plain_404())
}

pub(crate) fn plain_404() -> Response {
    // 与 Go `http.NotFound`（直连端口/静态资源未命中）输出一致。
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(axum::http::header::CONTENT_TYPE, "text/plain")
        .body(Body::from("404 page not found"))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

// ---------------------------------------------------------------------------
// 测试（移植自 Go `cmd/server/static_fallback_test.go`）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;
    use tower::Service;

    fn router(prefix: &str) -> Router<()> {
        StaticAssets::router(prefix)
    }

    async fn get(router: Router<()>, path: &str) -> Response {
        let req = Request::builder().uri(path).body(Body::empty()).unwrap();
        router
            .into_service()
            .call(req)
            .await
            .unwrap_or_else(|_| Response::new(Body::empty()))
    }

    #[tokio::test]
    async fn missing_asset_returns_404_and_not_html() {
        let r = router("");
        for p in [
            "/assets/index-OLDHASH.js",
            "/assets/index-OLDHASH.css",
            "/assets/vendor-OLDHASH.js",
            "/favicon-oldhash.png",
            "/sw.js.bak",
        ] {
            let w = get(r.clone(), p).await;
            assert_eq!(w.status(), StatusCode::NOT_FOUND, "{p}: 期望 404");
            let body = hyper_body(w).await;
            assert!(
                !body.to_lowercase().contains("<!doctype html")
                    && !body.to_lowercase().contains("<html"),
                "{p}: 响应体是 HTML，会毒化脚本请求"
            );
        }
    }

    #[tokio::test]
    async fn spa_route_falls_back_to_index() {
        let r = router("");
        for p in ["/", "/index.html", "/torrents", "/torrents/123", "/settings"] {
            let w = get(r.clone(), p).await;
            assert_eq!(w.status(), StatusCode::OK, "{p}: 期望 200（SPA 回退）");
            let body = hyper_body(w).await;
            assert!(
                body.to_lowercase().contains("<!doctype html"),
                "{p}: SPA 回退应返回 HTML 文档"
            );
        }
    }

    #[tokio::test]
    async fn missing_api_returns_json_404() {
        let r = router("");
        let w = get(r.clone(), "/api/does-not-exist").await;
        assert_eq!(w.status(), StatusCode::NOT_FOUND);
        let body = hyper_body(w).await;
        assert!(!body.to_lowercase().contains("<html"), "API 404 不应返回 HTML");
    }

    #[tokio::test]
    async fn existing_asset_served() {
        let r = router("");
        let w = get(r.clone(), "/manifest.webmanifest").await;
        assert_eq!(w.status(), StatusCode::OK, "manifest.webmanifest 期望 200");
        let ct = w
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap_or(""))
            .unwrap_or("");
        assert!(ct.contains("manifest+json"), "Content-Type 应为 manifest+json，实际 {ct}");
    }

    #[tokio::test]
    async fn hashed_assets_get_immutable_cache() {
        let r = router("");
        // 运行期从嵌入目录挑一个真实存在的哈希 JS / CSS，避免硬编码文件名随构建变化。
        let asset = DIST
            .get_dir("assets")
            .unwrap()
            .files()
            .find(|f| {
                matches!(
                    f.path().extension().and_then(|e| e.to_str()),
                    Some("js") | Some("css")
                )
            })
            .unwrap();
        let name = asset.path().file_name().unwrap().to_string_lossy();
        let w = get(r.clone(), &format!("/assets/{name}")).await;
        assert_eq!(w.status(), StatusCode::OK, "哈希资源期望 200");
        let cc = w
            .headers()
            .get(header::CACHE_CONTROL)
            .map(|v| v.to_str().unwrap_or(""))
            .unwrap_or("");
        assert_eq!(
            cc, "public, max-age=31536000, immutable",
            "哈希资源应走不可变长缓存，实际 {cc}"
        );
        // 零拷贝借用：响应体必须与嵌入字节串一致（未被截断/改写）。
        let body = hyper_body_bytes(w).await;
        assert_eq!(body, asset.contents());
    }

    #[tokio::test]
    async fn root_non_hashed_asset_not_immutable() {
        let r = router("");
        let w = get(r.clone(), "/sw.js").await;
        if w.status() == StatusCode::OK {
            let cc = w
                .headers()
                .get(header::CACHE_CONTROL)
                .map(|v| v.to_str().unwrap_or(""))
                .unwrap_or("");
            assert!(
                !cc.contains("immutable"),
                "根目录 sw.js 不带哈希，不应标记 immutable，实际 {cc}"
            );
        }
    }

    #[tokio::test]
    async fn html_and_spa_fallback_are_no_cache() {
        let r = router("");
        for p in ["/", "/index.html", "/mobile.html", "/torrents/123", "/settings"] {
            let w = get(r.clone(), p).await;
            assert_eq!(w.status(), StatusCode::OK, "{p}: 期望 200");
            let cc = w
                .headers()
                .get(header::CACHE_CONTROL)
                .map(|v| v.to_str().unwrap_or(""))
                .unwrap_or("");
            assert_eq!(cc, "no-cache", "{p}: HTML/SPA 回退应 no-cache，实际 {cc}");
        }
    }

    #[test]
    fn static_asset_path_criterion() {
        for p in [
            "assets/index-abc.js",
            "assets/x.css",
            "favicon.ico",
            "sw.js",
            "icons/icon-512.png",
        ] {
            assert!(is_static_asset_path(p), "{p} 应判定为静态资源");
        }
        for p in ["", "torrents", "torrents/123", "settings/advanced"] {
            assert!(!is_static_asset_path(p), "{p} 不应判定为静态资源");
        }
    }

    #[tokio::test]
    async fn gateway_prefix_stripped_on_spa() {
        let r = router("/app/transmission");
        let w = get(r.clone(), "/app/transmission/torrents/123").await;
        assert_eq!(w.status(), StatusCode::OK);
        let body = hyper_body(w).await;
        assert!(body.to_lowercase().contains("<!doctype html"));
        let index = rewrite_index(&DIST, "/app/transmission");
        assert!(index.contains(r#"<meta name="app-base" content="/app/transmission">"#));
        assert!(index.contains(r#"src="/app/transmission/"#));
    }

    async fn hyper_body(resp: Response) -> String {
        String::from_utf8_lossy(&hyper_body_bytes(resp).await).into_owned()
    }

    async fn hyper_body_bytes(resp: Response) -> Vec<u8> {
        use futures_util::StreamExt;
        resp.into_body()
            .into_data_stream()
            .map(|b| b.unwrap_or_default())
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .flatten()
            .collect()
    }
}
