//! 语义路径展示：把 Transmission 报上来的内部路径转成宿主展示路径。
//!
//! 展示属增强能力，任何失败都按「不可用」返回空映射，前端静默回退原始路径，不让 UI 报错。
//! 迁移自 Go `internal/platform/fnos/paths.go`。

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::State;
use axum::{routing::post, Json, Router};
use serde::Serialize;
use serde_json::Value;

use crate::models::ApiResponse;

use super::trimapi::TrimPathClient;

const SEMANTIC_MAX_PATHS: usize = 256;

/// 语义路径转换处理器
pub struct PathHandler {
    tc: TrimPathClient,
}

impl PathHandler {
    pub fn new(gateway_prefix: &str) -> Self {
        Self {
            tc: TrimPathClient::new(gateway_prefix),
        }
    }

    /// fnOS 专属路由（POST /paths/semantic）
    pub fn routes(self: &Arc<Self>) -> Router {
        Router::new()
            .route("/paths/semantic", post(convert_handler))
            .with_state(Arc::clone(self))
    }
}

impl Default for PathHandler {
    fn default() -> Self {
        Self::new("")
    }
}

#[derive(Debug, Serialize)]
struct SemanticResp {
    available: bool,
    map: HashMap<String, String>,
}

/// 前端界面语言（'zh'|'en'）归一化为宿主 locale
fn normalize_language(lang: &str) -> String {
    match lang.trim().to_lowercase().as_str() {
        "en" | "en-us" => "en-US".to_string(),
        _ => "zh-CN".to_string(),
    }
}

async fn convert_handler(
    State(handler): State<Arc<PathHandler>>,
    Json(value): Json<Value>,
) -> Json<ApiResponse> {
    let mut paths: Vec<String> = value
        .get("paths")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let language = value
        .get("language")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();

    if paths.len() > SEMANTIC_MAX_PATHS {
        // 静默截断会让超出部分的目录永远显示原始路径且无任何提示；这属于异常输入，保留 warn。
        tracing::warn!(
            got = paths.len(),
            max = SEMANTIC_MAX_PATHS,
            "语义路径请求超过上限，超出部分本批不转换"
        );
        paths.truncate(SEMANTIC_MAX_PATHS);
    }

    match handler
        .tc
        .convert(&paths, &normalize_language(&language))
        .await
    {
        Ok(map) => Json(ApiResponse::ok(SemanticResp {
            available: true,
            map,
        })),
        Err(err) => {
            // 降为 debug：宿主侧端点故障时保持静默降级，避免日志刷屏
            tracing::debug!(error = %err, "语义路径转换不可用");
            Json(ApiResponse::ok(SemanticResp {
                available: false,
                map: HashMap::new(),
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_language_maps_locale() {
        let cases = [
            ("zh", "zh-CN"),
            ("", "zh-CN"),
            ("ZH-cn", "zh-CN"),
            ("未知", "zh-CN"),
            ("en", "en-US"),
            ("en-US", "en-US"),
        ];
        for (input, want) in cases {
            assert_eq!(normalize_language(input), want, "normalizeLanguage({input:?})");
        }
    }
}
