//! MCP streamable HTTP 传输层（JSON-RPC 2.0）。
//!
//! 与 Go `modelcontextprotocol/go-sdk`（`Stateless: true, JSONResponse: true`）对齐：
//! 无会话状态、成功响应使用 `application/json`，要求 `Accept` 同时包含
//! `application/json` 与 `text/event-stream`；当前只支持 POST，其余方法 405。

use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{Request, StatusCode},
    response::Response,
    Router,
};
use serde_json::{json, Map, Value};

use super::Server;

/// 与 go-sdk `DefaultMaxRequestBodyBytes` 对齐：请求体上限 4 MiB，超限返回 413。
const MAX_MCP_BODY_SIZE: usize = 4 << 20;

/// 挂载 MCP 端点的 axum Router（任意路径均可，外层负责路由前缀与鉴权）。
pub fn mcp_router(server: Arc<Server>) -> Router<()> {
    Router::new()
        .fallback(handler)
        .with_state(server)
}

const LATEST_PROTOCOL_VERSION: &str = "2025-11-25";
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[
    "2024-11-05",
    "2025-03-26",
    "2025-06-18",
    "2025-11-25",
];

async fn handler(State(server): State<Arc<Server>>, req: Request<Body>) -> Response {
    if req.method() == "POST" {
        handle_post(server, req).await
    } else {
        method_not_allowed()
    }
}

fn text_response(status: StatusCode, body: &str) -> Response {
    Response::builder()
        .status(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        // Go 的 http.Error 会附带防嗅探头。
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from(format!("{body}\n")))
        .expect("response builder")
}

fn json_response(status: StatusCode, body: &Value) -> Response {
    let bytes = serde_json::to_vec(body).unwrap_or_default();
    Response::builder()
        .status(status)
        .header("Content-Type", "application/json")
        .body(Body::from(bytes))
        .expect("response builder")
}

fn method_not_allowed() -> Response {
    Response::builder()
        .status(StatusCode::METHOD_NOT_ALLOWED)
        .header("Allow", "POST")
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from("Method Not Allowed\n"))
        .expect("response builder")
}

/// 对齐 go-sdk `streamableAccepts`：拆分逗号与 `;` 参数，识别精确类型与
/// `application/*`、`text/*`、`*/*` 通配；要求同时命中 JSON 与 SSE 两类。
fn accept_ok(req: &Request<Body>) -> bool {
    let mut json_ok = false;
    let mut stream_ok = false;
    for value in req.headers().get_all("Accept").iter() {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for part in raw.split(',') {
            let base = part
                .split(';')
                .next()
                .unwrap_or(part)
                .trim()
                .to_lowercase();
            match base.as_str() {
                "application/json" | "application/*" => json_ok = true,
                "text/event-stream" | "text/*" => stream_ok = true,
                "*/*" => {
                    json_ok = true;
                    stream_ok = true;
                }
                _ => {}
            }
        }
    }
    json_ok && stream_ok
}

/// 对齐 go-sdk `baseMediaType`：Content-Type 必须为 `application/json`（忽略 `;` 参数）。
fn content_type_ok(req: &Request<Body>) -> bool {
    let Some(value) = req.headers().get("Content-Type") else {
        return false;
    };
    let Ok(raw) = value.to_str() else {
        return false;
    };
    let base = raw
        .split(';')
        .next()
        .unwrap_or(raw)
        .trim()
        .to_lowercase();
    base == "application/json"
}

/// 读取请求体并按 [`MAX_MCP_BODY_SIZE`] 截断；超限（或读取失败）返回 413，避免全量装入内存。
async fn read_capped_body(body: Body) -> Result<Vec<u8>, StatusCode> {
    axum::body::to_bytes(body, MAX_MCP_BODY_SIZE)
        .await
        .map(|b| b.to_vec())
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)
}

async fn handle_post(server: Arc<Server>, req: Request<Body>) -> Response {
    if !content_type_ok(&req) {
        return text_response(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Content-Type must be 'application/json'",
        );
    }
    if !accept_ok(&req) {
        return text_response(
            StatusCode::BAD_REQUEST,
            "Accept must contain both 'application/json' and 'text/event-stream'",
        );
    }
    let body = match read_capped_body(req.into_body()).await {
        Ok(body) => body,
        Err(_) => {
            return text_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                &format!("request body exceeds {} bytes", MAX_MCP_BODY_SIZE),
            );
        }
    };
    if body.is_empty() {
        return text_response(StatusCode::BAD_REQUEST, "POST requires a non-empty body");
    }
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return text_response(
                StatusCode::BAD_REQUEST,
                &format!("malformed payload: unmarshaling jsonrpc message: {e}"),
            );
        }
    };

    if let Value::Array(items) = parsed {
        if items.is_empty() {
            return text_response(StatusCode::BAD_REQUEST, "malformed payload: empty batch");
        }
        let mut out: Vec<Value> = Vec::new();
        for item in items {
            let obj = match item {
                Value::Object(o) => o,
                _ => {
                    return text_response(
                        StatusCode::BAD_REQUEST,
                        "malformed payload: batch item must be a JSON object",
                    );
                }
            };
            match validate_and_parse(&obj) {
                Ok(msg) => {
                    if let Some(resp) = handle_message(server.clone(), msg).await {
                        out.push(resp);
                    }
                }
                Err(text) => return text_response(StatusCode::BAD_REQUEST, &text),
            }
        }
        if out.is_empty() {
            return Response::builder()
                .status(StatusCode::ACCEPTED)
                .body(Body::empty())
                .expect("response builder");
        }
        return json_response(StatusCode::OK, &Value::Array(out));
    }

    let obj = match parsed {
        Value::Object(o) => o,
        _ => {
            return text_response(
                StatusCode::BAD_REQUEST,
                "malformed payload: request must be a JSON object or batch array",
            );
        }
    };
    let msg = match validate_and_parse(&obj) {
        Ok(m) => m,
        Err(text) => return text_response(StatusCode::BAD_REQUEST, &text),
    };
    match handle_message(server, msg).await {
        Some(resp) => json_response(StatusCode::OK, &resp),
        None => Response::builder()
            .status(StatusCode::ACCEPTED)
            .body(Body::empty())
            .expect("response builder"),
    }
}

struct JsonRpcMessage {
    id: Value,
    method: String,
    params: Value,
    is_notification: bool,
}

fn validate_and_parse(obj: &Map<String, Value>) -> Result<JsonRpcMessage, String> {
    let version = obj.get("jsonrpc").and_then(Value::as_str).unwrap_or("");
    if version != "2.0" {
        return Err(format!(
            "malformed payload: invalid message version tag {version:?}; expected \"2.0\""
        ));
    }
    let id = obj.get("id").cloned().unwrap_or(Value::Null);
    let method = obj
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    Ok(JsonRpcMessage {
        is_notification: id.is_null(),
        id,
        method,
        params,
    })
}

/// 处理单条消息：返回 Some(JSON-RPC 响应) 或 None（通知不回包）。
async fn handle_message(server: Arc<Server>, msg: JsonRpcMessage) -> Option<Value> {
    let outcome = dispatch(server, msg.method.clone(), msg.params).await;
    match outcome {
        DispatchOutcome::Ack => None,
        DispatchOutcome::Result(result) => Some(json!({
            "jsonrpc": "2.0",
            "id": msg.id,
            "result": result,
        })),
        DispatchOutcome::Error { code, message } => {
            if msg.is_notification {
                None
            } else {
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": msg.id,
                    "error": { "code": code, "message": message },
                }))
            }
        }
    }
}

enum DispatchOutcome {
    /// 通知类方法，无需回包。
    Ack,
    /// 成功结果。
    Result(Value),
    /// 协议级错误。
    Error { code: i64, message: String },
}

async fn dispatch(server: Arc<Server>, method: String, params: Value) -> DispatchOutcome {
    match method.as_str() {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("");
            let version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                LATEST_PROTOCOL_VERSION
            };
            DispatchOutcome::Result(json!({
                "protocolVersion": version,
                "capabilities": {
                    "logging": {},
                    "tools": { "listChanged": true },
                },
                "serverInfo": { "name": "SeedArk", "version": Server::version() },
            }))
        }
        // Go SDK 把不带 method 的消息视为客户端回包/通知，静默接受。
        "" => DispatchOutcome::Ack,
        // 通知类消息（notifications/ 前缀）没有 id，按既有规则静默接受。
        method if method.starts_with("notifications/") => DispatchOutcome::Ack,
        "ping" => DispatchOutcome::Result(json!({})),
        "tools/list" => {
            let set = server.tool_set();
            let mut listed: Vec<&crate::mcpserver::tools::ToolDesc> = set.tools.iter().collect();
            // Go SDK 的 tools/list 按工具名排序返回。
            listed.sort_by(|a, b| a.name.cmp(&b.name));
            let tools = listed
                .into_iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "inputSchema": normalize_schema(&t.name, &t.schema),
                    })
                })
                .collect::<Vec<_>>();
            DispatchOutcome::Result(json!({ "tools": tools }))
        }
        "tools/call" => match call_tool(server, params).await {
            Ok(result) => DispatchOutcome::Result(result),
            Err(ToolCallFailure::UnknownTool(name)) => DispatchOutcome::Error {
                code: -32602,
                message: format!("unknown tool {name:?}"),
            },
            Err(ToolCallFailure::Message(message)) => DispatchOutcome::Result(json!({
                "content": [{ "type": "text", "text": message }],
                "isError": true,
            })),
        },
        other => DispatchOutcome::Error {
            code: -32601,
            message: format!("method not found: {other:?}"),
        },
    }
}

enum ToolCallFailure {
    UnknownTool(String),
    Message(String),
}

/// 执行 `tools/call`：解析工具名与入参，分派到对应处理器。
async fn call_tool(server: Arc<Server>, params: Value) -> Result<Value, ToolCallFailure> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolCallFailure::Message("tools/call 缺少 name".to_string()))?
        .to_string();
    let set = server.tool_set();
    let Some(tool) = set.tools.iter().find(|t| t.name == name) else {
        return Err(ToolCallFailure::UnknownTool(name));
    };
    let arguments = match params.get("arguments").cloned() {
        None | Some(Value::Null) => Value::Object(serde_json::Map::new()),
        Some(v) => v,
    };
    // 对齐 Go SDK：tools/call 先用 inputSchema 校验 arguments，失败时作为工具级错误返回。
    let schema = normalize_schema(&name, &tool.schema);
    if let Err(detail) = validate_against_schema(&arguments, &schema, "") {
        return Err(ToolCallFailure::Message(format!(
            "validating \"arguments\": validating root: {detail}"
        )));
    }

    let result = super::tools::call_tool(server, &name, arguments)
        .await
        .map_err(ToolCallFailure::Message)?;
    let text = serde_json::to_string(&result).map_err(|e| ToolCallFailure::Message(e.to_string()))?;
    Ok(json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": result,
    }))
}

/// 校验 JSON 值是否满足工具入参 schema（复刻 jsonschema-go 的常用子集与错误文案）。
/// `schema_path` 为空表示根；子 schema 路径如 `/properties/limit`。
fn validate_against_schema(value: &Value, schema: &Value, schema_path: &str) -> Result<(), String> {
    let Some(sch) = schema.as_object() else {
        return Ok(());
    };
    let wrap = |msg: String| -> String {
        if schema_path.is_empty() {
            msg
        } else {
            format!("validating {schema_path}: {msg}")
        }
    };
    // type
    if let Some(t) = sch.get("type") {
        let got = go_json_type(value);
        let ok = match t {
            Value::String(want) => got == want || (got == "integer" && want == "number"),
            Value::Array(wants) => wants.iter().filter_map(Value::as_str).any(|w| {
                got == w || (got == "integer" && w == "number")
            }),
            _ => true,
        };
        if !ok {
            let msg = match t {
                Value::String(want) => format!(
                    "type: {} has type {:?}, want {:?}",
                    go_value_string(value),
                    got,
                    want
                ),
                Value::Array(wants) => {
                    let joined = wants
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!(
                        "type: {} has type {:?}, want one of {:?}",
                        go_value_string(value),
                        got,
                        joined
                    )
                }
                _ => String::new(),
            };
            return Err(wrap(msg));
        }
    }
    // enum
    if let Some(Value::Array(enums)) = sch.get("enum") {
        if !enums.iter().any(|e| e == value) {
            let items = enums.iter().map(go_value_string).collect::<Vec<_>>().join(" ");
            return Err(wrap(format!(
                "enum: {} does not equal any of: [{}]",
                go_value_string(value),
                items
            )));
        }
    }
    match value {
        Value::Object(map) => {
            let props = sch.get("properties").and_then(Value::as_object);
            if let Some(props) = props {
                for (key, sub) in props {
                    if let Some(v) = map.get(key) {
                        let p = format!("{schema_path}/properties/{key}");
                        if let Err(e) = validate_against_schema(v, sub, &p) {
                            return Err(wrap(e));
                        }
                    }
                }
            }
            let additional_false = matches!(sch.get("additionalProperties"), Some(Value::Bool(false)));
            if additional_false {
                let mut disallowed: Vec<&str> = map
                    .keys()
                    .filter(|k| !props.is_some_and(|p| p.contains_key(k.as_str())))
                    .map(String::as_str)
                    .collect();
                if !disallowed.is_empty() {
                    disallowed.sort_unstable();
                    let list = disallowed
                        .iter()
                        .map(|k| format!("{k:?}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    return Err(wrap(format!("unexpected additional properties [{list}]")));
                }
            }
            if let Some(Value::Array(req)) = sch.get("required") {
                let mut missing: Vec<&str> = Vec::new();
                for r in req.iter().filter_map(Value::as_str) {
                    if !map.contains_key(r) {
                        missing.push(r);
                    }
                }
                if !missing.is_empty() {
                    let list = missing
                        .iter()
                        .map(|k| format!("{k:?}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    return Err(wrap(format!("required: missing properties: [{list}]")));
                }
            }
        }
        Value::Array(items) => {
            if let Some(items_schema) = sch.get("items") {
                let p = format!("{schema_path}/items");
                for item in items {
                    if let Err(e) = validate_against_schema(item, items_schema, &p) {
                        return Err(wrap(e));
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// JSON 值的 Go 口径类型名（整数与浮点区分）。
fn go_json_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                "integer"
            } else if n.as_f64().is_some_and(|f| f.fract() == 0.0) {
                "integer"
            } else {
                "number"
            }
        }
    }
}

/// 近似 Go `fmt.Sprintf("%v", any)` 的文本，用于错误信息。
fn go_value_string(v: &Value) -> String {
    match v {
        Value::Null => "<nil>".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::String(s) => s.clone(),
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if f.fract() == 0.0 && f.abs() < 1e15 {
                    format!("{}", f as i64)
                } else {
                    n.to_string()
                }
            } else {
                n.to_string()
            }
        }
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(go_value_string).collect::<Vec<_>>().join(" ")
        ),
        Value::Object(map) => format!(
            "map[{}]",
            map.iter()
                .map(|(k, v)| format!("{k}:{}", go_value_string(v)))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    }
}

/// 对齐 Go SDK 依据入参结构体反射生成的 JSON Schema：
/// 顶层对象 `additionalProperties: false`、空的 `required` 省略、Go 切片一律可为 null、
/// 指针/可选基本类型可为 null。
fn normalize_schema(tool: &str, schema: &Value) -> Value {
    let mut out = schema.clone();
    let Some(obj) = out.as_object_mut() else {
        return out;
    };
    obj.entry("additionalProperties")
        .or_insert_with(|| Value::Bool(false));
    if let Some(req) = obj.get("required").and_then(Value::as_array) {
        if req.is_empty() {
            obj.remove("required");
        }
    }
    if obj.get("properties").and_then(Value::as_object).is_some_and(|p| p.is_empty()) {
        obj.remove("properties");
    }
    if let Some(props) = obj.get_mut("properties").and_then(Value::as_object_mut) {
        for prop in props.values_mut() {
            if let Some(p) = prop.as_object_mut() {
                if p.get("type").and_then(Value::as_str) == Some("array") {
                    p.insert("type".to_string(), json!(["null", "array"]));
                }
            }
        }
        let nullable: &[&str] = match tool {
            "add_torrent" => &["paused"],
            "move_torrents" => &["move"],
            "set_torrent_limits" => &[
                "uploadLimit",
                "downloadLimit",
                "uploadLimited",
                "downloadLimited",
                "honorsSessionLimits",
            ],
            "set_session_config" => &[
                "incompleteDirEnabled",
                "renamePartialFiles",
                "startAdded",
                "trashOriginalTorrent",
                "speedLimitUp",
                "speedLimitUpOn",
                "speedLimitDown",
                "speedLimitDownOn",
                "altSpeedUp",
                "altSpeedDown",
                "altSpeedEnabled",
                "altSpeedTimeEnabled",
                "altSpeedTimeBegin",
                "altSpeedTimeEnd",
                "altSpeedTimeDay",
                "downloadQueueEnabled",
                "downloadQueueSize",
                "seedQueueEnabled",
                "seedQueueSize",
                "queueStalledEnabled",
                "queueStalledMinutes",
                "peerLimitGlobal",
                "peerLimitPerTorrent",
                "peerPort",
                "peerPortRandomOnStart",
                "portForwardingEnabled",
                "pexEnabled",
                "dhtEnabled",
                "lpdEnabled",
                "utpEnabled",
                "seedRatioLimit",
                "seedRatioLimited",
                "idleSeedingLimit",
                "idleSeedingLimitEnabled",
                "blocklistEnabled",
                "cacheSizeMB",
            ],
            _ => &[],
        };
        for key in nullable {
            if let Some(p) = props.get_mut(*key).and_then(Value::as_object_mut) {
                if let Some(ty) = p.get("type").cloned() {
                    if !ty.is_array() {
                        p.insert("type".to_string(), json!(["null", ty]));
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "ids": {"type": ["null", "array"], "items": {"type": "integer"}},
                "action": {"type": "string"},
                "paused": {"type": ["null", "boolean"]}
            },
            "required": ["ids", "action"],
            "additionalProperties": false
        })
    }

    #[test]
    fn validate_schema_required_and_type() {
        let err = validate_against_schema(&json!({"ids": [1], "action": "x", "extra": 1}), &schema(), "").unwrap_err();
        assert_eq!(err, r#"unexpected additional properties ["extra"]"#);
        let err = validate_against_schema(&json!({"action": "x"}), &schema(), "").unwrap_err();
        assert_eq!(err, r#"required: missing properties: ["ids"]"#);
        let err = validate_against_schema(&json!({"ids": ["a", 2], "action": "x"}), &schema(), "").unwrap_err();
        assert_eq!(
            err,
            "validating /properties/ids: validating /properties/ids/items: type: a has type \"string\", want \"integer\""
        );
        assert!(validate_against_schema(&json!({"ids": null, "action": "x", "paused": null}), &schema(), "").is_ok());
        assert!(validate_against_schema(&json!({"ids": [1, 2], "action": "x", "paused": true}), &schema(), "").is_ok());
    }

    fn req_with_headers(accept: Option<&str>, content_type: Option<&str>) -> Request<Body> {
        let mut builder = Request::builder();
        if let Some(accept) = accept {
            builder = builder.header("Accept", accept);
        }
        if let Some(ct) = content_type {
            builder = builder.header("Content-Type", ct);
        }
        builder.body(Body::empty()).expect("request builder")
    }

    #[test]
    fn accept_matches_exact_and_wildcards() {
        let exact = req_with_headers(Some("application/json, text/event-stream"), None);
        assert!(accept_ok(&exact));

        let app_wild = req_with_headers(Some("application/*, text/event-stream"), None);
        assert!(accept_ok(&app_wild));

        let text_wild = req_with_headers(Some("application/json, text/*"), None);
        assert!(accept_ok(&text_wild));

        let all_wild = req_with_headers(Some("*/*"), None);
        assert!(accept_ok(&all_wild));

        let params = req_with_headers(Some("application/json; charset=utf-8, text/event-stream"), None);
        assert!(accept_ok(&params));

        let missing_sse = req_with_headers(Some("application/json"), None);
        assert!(!accept_ok(&missing_sse));

        let unknown = req_with_headers(Some("text/html"), None);
        assert!(!accept_ok(&unknown));
    }

    #[test]
    fn content_type_requires_json() {
        let ok = req_with_headers(None, Some("application/json"));
        assert!(content_type_ok(&ok));

        let with_params = req_with_headers(None, Some("application/json; charset=utf-8"));
        assert!(content_type_ok(&with_params));

        let missing = req_with_headers(None, None);
        assert!(!content_type_ok(&missing));

        let form = req_with_headers(None, Some("application/x-www-form-urlencoded"));
        assert!(!content_type_ok(&form));
    }

    #[tokio::test]
    async fn read_body_caps_at_four_mib() {
        let small = Body::from(vec![1u8; 1024]);
        let got = read_capped_body(small).await.expect("under limit");
        assert_eq!(got.len(), 1024);

        let oversized = Body::from(vec![1u8; MAX_MCP_BODY_SIZE + 1]);
        let err = read_capped_body(oversized).await.expect_err("over limit");
        assert_eq!(err, StatusCode::PAYLOAD_TOO_LARGE);
    }

    fn offline_server() -> Arc<Server> {
        use crate::driver::Kind;
        use crate::rpc::{self, Credentials};
        use std::sync::atomic::AtomicBool;

        let cred = Credentials {
            kind: Kind::normalize("transmission"),
            url: "http://127.0.0.1:1/transmission/rpc".into(),
            user: String::new(),
            pass: String::new(),
        };
        let manager = Arc::new(rpc::new_manager(cred).expect("构造 Manager"));
        crate::mcpserver::new(
            manager,
            None,
            None,
            None,
            None,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
            None,
            None,
        )
    }

    #[test]
    fn parse_accepts_unknown_method() {
        let obj = json!({"jsonrpc": "2.0", "id": 9, "method": "foo/bar"})
            .as_object()
            .unwrap()
            .clone();
        let msg = validate_and_parse(&obj).unwrap();
        assert_eq!(msg.method, "foo/bar");
        assert_eq!(msg.id, json!(9));
        assert!(!msg.is_notification);
    }

    #[tokio::test]
    async fn unknown_method_returns_method_not_found() {
        let server = offline_server();

        let msg = JsonRpcMessage {
            id: json!(9),
            method: "foo/bar".into(),
            params: Value::Null,
            is_notification: false,
        };
        let resp = handle_message(server.clone(), msg).await.expect("错误响应");
        assert_eq!(resp["error"]["code"], json!(-32601));
        assert_eq!(resp["id"], json!(9));
        assert!(resp["error"]["message"].as_str().unwrap().contains("foo/bar"));

        // 字符串 id 原样回传。
        let msg2 = JsonRpcMessage {
            id: json!("abc"),
            method: "foo/bar".into(),
            params: Value::Null,
            is_notification: false,
        };
        let resp2 = handle_message(server, msg2).await.expect("错误响应");
        assert_eq!(resp2["id"], json!("abc"));
        assert_eq!(resp2["error"]["code"], json!(-32601));
    }

    #[tokio::test]
    async fn unknown_notification_is_acknowledged() {
        let server = offline_server();
        let msg = JsonRpcMessage {
            id: Value::Null,
            method: "notifications/unknown/foo".into(),
            params: Value::Null,
            is_notification: true,
        };
        assert!(handle_message(server, msg).await.is_none());
    }
}
