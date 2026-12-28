//! 服务配置加载与本地配置保存。迁移自 Go `internal/config`。
//!
//! 加载优先级（高 → 低）：环境变量 > .env.local > .env > config.yaml > 默认值。
//! 其中 `.env` / `.env.local` 依次在当前工作目录与数据目录查找，后加载的覆盖先加载的。

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use serde_yaml::Value;

// ---------------------------------------------------------------------------
// 配置结构
// ---------------------------------------------------------------------------

/// 服务配置
#[derive(Debug, Clone, Default)]
pub struct Config {
    /// 下载器类型：transmission（默认）| qbittorrent
    pub transmission_type: String,
    /// 下载器 RPC 端点（qBittorrent 填 WebUI 根地址）
    pub transmission_url: String,
    /// RPC 用户名
    pub user: String,
    /// RPC 密码
    pub password: String,
    /// 本服务监听地址（默认仅回环，避免局域网裸奔）
    pub host: String,
    /// 本服务监听端口（字符串，对齐 Go 行为）
    pub port: String,
    /// 接口访问令牌；为空表示不启用鉴权
    pub api_token: String,
    /// 宿主平台：generic（默认）| fnos，留空时自动推断
    pub platform: String,
    /// 宿主网关挂载的 URL 前缀（如 /app/transmission）
    pub gateway_prefix: String,
    /// 允许按路径读取 .torrent 的根目录（NAS 文件选择器）
    pub torrent_path_roots: Vec<String>,
    /// 远端→本地路径映射（"远端路径=本地路径"）
    pub path_mappings: Vec<String>,
    /// WebSocket 轮询间隔
    pub poll_interval: Duration,
    /// 日志级别 debug/info/warn/error
    pub log_level: String,
    /// 数据目录（状态文件存放位置）
    pub data_dir: String,
    /// 启用 MCP 服务（/mcp 端点，供 AI 客户端接入）
    pub mcp_enabled: bool,
    /// 允许通过 MCP 删除种子（高危操作，默认关闭）
    pub mcp_allow_delete: bool,
    /// 允许通过 MCP 执行其它高危操作（移动/重命名/执行做种策略，默认关闭）
    pub mcp_allow_dangerous: bool,
    /// MCP 接入令牌；空表示不启用
    pub mcp_token: String,
    /// MCP 专用直连端口；空表示不开启
    pub mcp_port: String,
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

/// 加载配置，优先级：环境变量 > .env.local > .env > config.yaml > 默认值
pub fn load() -> Result<Config, anyhow::Error> {
    let mut map: HashMap<String, Value> = HashMap::new();

    // 默认值
    set_default(&mut map, "sa_type", "transmission");
    set_default(&mut map, "sa_url", "http://localhost:9091/transmission/rpc");
    set_default(&mut map, "sa_user", "");
    set_default(&mut map, "sa_pass", "");
    set_default(&mut map, "server_host", "127.0.0.1");
    set_default(&mut map, "server_port", Value::String("8200".into()));
    set_default(&mut map, "api_token", "");
    // platform 留空时由 platform.Detect 按 GATEWAY_PREFIX / 宿主环境变量推断
    set_default(&mut map, "platform", "");
    set_default(&mut map, "gateway_prefix", "");
    set_default(
        &mut map,
        "torrent_path_roots",
        Value::Sequence(vec![
            Value::String("/vol".into()),
            Value::String("/mnt".into()),
            Value::String("/media".into()),
            Value::String("/volume1".into()),
        ]),
    );
    set_default(&mut map, "path_mappings", Value::Sequence(vec![]));
    set_default(&mut map, "poll_interval", "2s");
    set_default(&mut map, "log_level", "info");
    set_default(&mut map, "data_dir", default_data_dir());
    set_default(&mut map, "mcp_enabled", Value::Bool(false));
    set_default(&mut map, "mcp_allow_delete", Value::Bool(false));
    set_default(&mut map, "mcp_allow_dangerous", Value::Bool(false));
    set_default(&mut map, "mcp_token", "");
    set_default(&mut map, "mcp_port", "");

    // 配置文件（可选）：当前目录优先，其次 ~/.seedark
    let home = home_dir();
    let yaml_search: Vec<PathBuf> = vec![
        PathBuf::from("."),
        home.as_ref().map(|h| h.join(".seedark")).unwrap_or_default(),
    ];
    for dir in yaml_search {
        let candidate = dir.join("config.yaml");
        if candidate.is_file() {
            match read_yaml_file(&candidate) {
                Ok(yaml) => merge_yaml(&mut map, &yaml),
                Err(e) => return Err(anyhow::anyhow!("读取配置文件失败: {e}")),
            }
            break;
        }
    }

    // 数据目录（SA_DATA_DIR > config.yaml > 默认家目录），用于定位 .env/.env.local
    let mut data_dir = expand_path(&get_string(&map, "data_dir"));
    if let Some(env_dir) = std::env::var("SA_DATA_DIR").ok().filter(|s| !s.is_empty()) {
        data_dir = expand_path(&env_dir);
    }

    // .env / .env.local 文件（可选，后者优先级更高）
    let env_candidates = [
        PathBuf::from(".env"),
        PathBuf::from(".env.local"),
        PathBuf::from(&data_dir).join(".env"),
        PathBuf::from(&data_dir).join(".env.local"),
    ];
    for env_name in env_candidates {
        if env_name.is_file() {
            if let Ok(entries) = parse_dotenv_file(&env_name) {
                for (k, v) in entries {
                    // viper 内部统一小写键名：env 文件里的 SA_URL 等大写键落到 sa_url 上
                    map.insert(k.to_lowercase(), Value::String(v));
                }
            }
        }
    }

    // 环境变量覆盖（最高优先级）
    let env_keys: &[(&str, &str)] = &[
        ("sa_type", "SA_TYPE"),
        ("sa_url", "SA_URL"),
        ("sa_user", "SA_USER"),
        ("sa_pass", "SA_PASS"),
        ("server_host", "SERVER_HOST"),
        ("server_port", "SERVER_PORT"),
        ("api_token", "API_TOKEN"),
        ("platform", "SA_PLATFORM"),
        ("gateway_prefix", "GATEWAY_PREFIX"),
        ("poll_interval", "POLL_INTERVAL"),
        ("log_level", "LOG_LEVEL"),
        ("data_dir", "SA_DATA_DIR"),
        ("mcp_enabled", "MCP_ENABLED"),
        ("mcp_allow_delete", "MCP_ALLOW_DELETE"),
        ("mcp_allow_dangerous", "MCP_ALLOW_DANGEROUS"),
        ("mcp_token", "MCP_TOKEN"),
        ("mcp_port", "MCP_PORT"),
    ];
    for (key, env) in env_keys {
        if let Ok(val) = std::env::var(env) {
            map.insert((*key).to_string(), Value::String(val));
        }
    }

    let poll_interval = parse_duration(&get_string(&map, "poll_interval"))
        .map_err(|e| anyhow::anyhow!("poll_interval 格式无效: {e}"))?;

    let mut roots = expand_list(get_string_slice(&map, "torrent_path_roots"));
    if let Ok(raw) = std::env::var("TORRENT_PATH_ROOTS") {
        roots = expand_list(raw.split(',').map(|s| s.to_string()).collect::<Vec<_>>());
    }

    let mut path_mappings = expand_list(get_string_slice(&map, "path_mappings"));
    if let Ok(raw) = std::env::var("PATH_MAPPINGS") {
        path_mappings = expand_list(raw.split(',').map(|s| s.to_string()).collect::<Vec<_>>());
    }

    let server_port = get_int(&map, "server_port", 8200);

    Ok(Config {
        transmission_type: get_string(&map, "sa_type").trim().to_string(),
        transmission_url: get_string(&map, "sa_url"),
        user: get_string(&map, "sa_user"),
        password: get_string(&map, "sa_pass"),
        host: get_string(&map, "server_host"),
        port: server_port.to_string(),
        api_token: get_string(&map, "api_token"),
        platform: get_string(&map, "platform").trim().to_string(),
        gateway_prefix: get_string(&map, "gateway_prefix").trim().to_string(),
        torrent_path_roots: roots,
        path_mappings,
        poll_interval,
        log_level: get_string(&map, "log_level"),
        data_dir,
        mcp_enabled: get_bool(&map, "mcp_enabled"),
        mcp_allow_delete: get_bool(&map, "mcp_allow_delete"),
        mcp_allow_dangerous: get_bool(&map, "mcp_allow_dangerous"),
        mcp_token: get_string(&map, "mcp_token").trim().to_string(),
        mcp_port: get_string(&map, "mcp_port").trim().to_string(),
    })
}

// ---------------------------------------------------------------------------
// 本地配置（界面保存到 .env.local）
// ---------------------------------------------------------------------------

/// 界面保存的全部受管配置。
/// .env.local 采用整文件重写：新增受管键必须纳入此处，否则会在下一次保存时被抹掉。
#[derive(Debug, Clone, Default)]
pub struct LocalSettings {
    /// 下载器类型：transmission | qbittorrent；空 = 不写入
    pub r#type: String,
    pub transmission_url: String,
    pub user: String,
    pub pass: String,
    /// 空 = 不写入，沿用 config.yaml / 环境变量
    pub poll_interval: String,
    pub mcp_enabled: bool,
    pub mcp_allow_delete: bool,
    /// 允许通过 MCP 执行移动 / 重命名 / 立即执行做种策略等其它高危操作
    pub mcp_allow_dangerous: bool,
    /// 空 = 显式关闭令牌鉴权（写入空值行，避免被 config.yaml 复活）
    pub mcp_token: String,
    /// 空 = 显式关闭直连端口（写入空值行，避免被 config.yaml 复活）；修改需重启生效
    pub mcp_port: String,
}

/// 校验会写入 .env.local 的字段值。
/// dotenv 按行解析，值里带换行就会被解析成一个新键（可注入鉴权令牌 / 放开文件白名单）。
pub fn validate_env_value(name: &str, value: &str) -> Result<(), anyhow::Error> {
    if value.contains('\r') || value.contains('\n') || value.contains('\0') {
        return Err(anyhow::anyhow!("{} 不能包含换行或空字符", name));
    }
    Ok(())
}

/// 将界面配置保存到数据目录（默认 ~/.seedark）。
/// 连接与 MCP 设置共用此文件，任何入口保存都必须携带全部受管键的当前生效值。
pub fn save_local_settings(data_dir: &str, s: &LocalSettings) -> Result<(), anyhow::Error> {
    // (key, value, always)：always 时空值也要写入显式覆盖行，防止低优先级来源的旧值复活
    let values: [(&str, &str, bool); 10] = [
        ("SA_TYPE", s.r#type.as_str(), true),
        ("SA_URL", s.transmission_url.as_str(), true),
        ("SA_USER", s.user.as_str(), true),
        ("SA_PASS", s.pass.as_str(), true),
        ("POLL_INTERVAL", s.poll_interval.as_str(), false),
        ("MCP_TOKEN", s.mcp_token.as_str(), true),
        ("MCP_PORT", s.mcp_port.as_str(), true),
        ("MCP_ENABLED", &s.mcp_enabled.to_string(), true),
        ("MCP_ALLOW_DELETE", &s.mcp_allow_delete.to_string(), true),
        ("MCP_ALLOW_DANGEROUS", &s.mcp_allow_dangerous.to_string(), true),
    ];

    let mut content = String::new();
    for (key, value, always) in values {
        validate_env_value(key, value)?;
        if value.is_empty() && !always {
            continue;
        }
        content.push_str(key);
        content.push('=');
        content.push_str(value);
        content.push('\n');
    }

    std::fs::create_dir_all(data_dir)
        .map_err(|e| anyhow::anyhow!("创建数据目录失败: {e}"))?;

    // 原子写入 + 0600：文件含下载器密码，进程中断不能留下半截文件
    let path = PathBuf::from(data_dir).join(".env.local");
    let tmp_name = unique_tmp_name(data_dir);
    match std::fs::write(&tmp_name, content.as_bytes()) {
        Ok(_) => {}
        Err(e) => {
            let _ = std::fs::remove_file(&tmp_name);
            return Err(anyhow::anyhow!("保存配置失败: {e}"));
        }
    }
    #[cfg(unix)]
    {
        // 显式设 0600 防 umask 之外的改动（文件含下载器密码）
        let cpath = std::ffi::CString::new(tmp_name.to_string_lossy().into_owned())
            .map_err(|e| anyhow::anyhow!("保存配置失败: {e}"))?;
        let rc = unsafe { libc::chmod(cpath.as_ptr(), 0o600) };
        if rc != 0 {
            let _ = std::fs::remove_file(&tmp_name);
            return Err(anyhow::anyhow!("保存配置失败: 设置文件权限失败"));
        }
    }
    if let Err(e) = std::fs::rename(&tmp_name, &path) {
        let _ = std::fs::remove_file(&tmp_name);
        return Err(anyhow::anyhow!("保存配置失败: {e}"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 内部辅助
// ---------------------------------------------------------------------------

fn home_dir() -> Option<PathBuf> {
    std::env::var("HOME").ok().map(PathBuf::from)
}

/// 默认数据目录为 ~/.seedark，避免运行时生成的状态/配置文件落在代码或部署目录
fn default_data_dir() -> String {
    match home_dir() {
        Some(home) => home.join(".seedark").to_string_lossy().into_owned(),
        None => ".".to_string(),
    }
}

fn set_default(map: &mut HashMap<String, Value>, key: &str, value: impl Into<Value>) {
    map.entry(key.to_string()).or_insert_with(|| value.into());
}

fn read_yaml_file(path: &PathBuf) -> Result<HashMap<String, Value>, anyhow::Error> {
    let text = std::fs::read_to_string(path)?;
    let value: Value = serde_yaml::from_str(&text)?;
    let mut out = HashMap::new();
    if let Value::Sequence(_) = value {
        return Ok(out);
    }
    if let Value::Mapping(map) = value {
        for (k, v) in map {
            if let Some(k) = k.as_str() {
                out.insert(k.to_string(), v.clone());
            }
        }
    }
    Ok(out)
}

fn merge_yaml(map: &mut HashMap<String, Value>, yaml: &HashMap<String, Value>) {
    for (k, v) in yaml {
        map.insert(k.clone(), v.clone());
    }
}

fn parse_dotenv_file(path: &PathBuf) -> Result<HashMap<String, String>, anyhow::Error> {
    let text = std::fs::read_to_string(path)?;
    let mut out = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(eq) = line.find('=') else { continue };
        let key = line[..eq].trim().trim_matches('"').trim_matches('\'');
        let value = line[eq + 1..].trim().trim_matches('"').trim_matches('\'');
        out.insert(key.to_string(), value.to_string());
    }
    Ok(out)
}

fn get_string(map: &HashMap<String, Value>, key: &str) -> String {
    match map.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Sequence(seq)) => seq
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect::<Vec<_>>()
            .join(","),
        _ => String::new(),
    }
}

fn get_int(map: &HashMap<String, Value>, key: &str, default: i64) -> i64 {
    match map.get(key) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(default),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(default),
        _ => default,
    }
}

fn get_bool(map: &HashMap<String, Value>, key: &str) -> bool {
    match map.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.trim().to_lowercase().as_str(), "true" | "1" | "yes" | "on" | "y"),
        _ => false,
    }
}

fn get_string_slice(map: &HashMap<String, Value>, key: &str) -> Vec<String> {
    match map.get(key) {
        Some(Value::Sequence(seq)) => seq
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        Some(Value::String(s)) => s
            .split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// 清理并展开路径列表中的 ~ 与环境变量，丢弃空项
fn expand_list(items: Vec<String>) -> Vec<String> {
    items
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| expand_path(&s))
        .collect()
}

/// 展开路径中的 ~ 与 `$VAR` / `${VAR}` 环境变量。
/// 与 Go `os.ExpandEnv` 对齐：逐个展开串中全部变量；未设置的变量替换为空串。
fn expand_path(p: &str) -> String {
    if p.is_empty() {
        return p.to_string();
    }
    let mut out = p.to_string();
    if let Some(rest) = out.strip_prefix('~') {
        if let Some(home) = home_dir() {
            out = home.join(rest.trim_start_matches('/')).to_string_lossy().into_owned();
        }
    }
    let mut result = String::with_capacity(out.len());
    let mut chars = out.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            result.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('{') => {
                chars.next(); // 消耗 '{'
                let mut name = String::new();
                while let Some(nc) = chars.peek().copied() {
                    if nc == '}' {
                        chars.next();
                        break;
                    }
                    name.push(nc);
                    chars.next();
                }
                result.push_str(&std::env::var(&name).unwrap_or_default());
            }
            Some(_) => {
                let mut name = String::new();
                while let Some(nc) = chars.peek().copied() {
                    if nc.is_alphanumeric() || nc == '_' {
                        name.push(nc);
                        chars.next();
                    } else {
                        break;
                    }
                }
                result.push_str(&std::env::var(&name).unwrap_or_default());
            }
            None => result.push('$'),
        }
    }
    result
}

/// 解析 Go 风格时长（复合串如 1m30s，后缀 ns/us/µs/ms/s/m/h）
fn parse_duration(s: &str) -> Result<Duration, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("空时长".to_string());
    }
    let mut total = Duration::ZERO;
    let mut i = 0;
    let chars: Vec<char> = s.chars().collect();
    while i < chars.len() {
        // 读数字部分
        let mut j = i;
        while j < chars.len() && (chars[j].is_ascii_digit() || chars[j] == '.') {
            j += 1;
        }
        if j == i {
            return Err(format!("无法解析时长: {}", s));
        }
        let num_str: String = chars[i..j].iter().collect();
        let num: f64 = num_str.parse().map_err(|_| "数值解析失败")?;
        // 拒绝 NaN / 无穷大 / 负值：mul_f64 对非有限结果会 panic，这里提前兜底。
        if !num.is_finite() || num < 0.0 {
            return Err(format!("时长数值非法: {}", num_str));
        }
        // 读后缀
        let mut k = j;
        while k < chars.len() && chars[k].is_ascii_alphabetic() {
            k += 1;
        }
        let suffix: String = chars[j..k].iter().collect();
        let unit = match suffix.as_str() {
            "ns" => Duration::from_nanos(1),
            "us" | "µs" => Duration::from_micros(1),
            "ms" => Duration::from_millis(1),
            "s" => Duration::from_secs(1),
            "m" => Duration::from_secs(60),
            "h" => Duration::from_secs(3600),
            other => return Err(format!("未知时间单位: {}", other)),
        };
        let scaled = unit.as_secs_f64() * num;
        let part = Duration::try_from_secs_f64(scaled)
            .map_err(|_| format!("时长超出范围: {}", s))?;
        total = total
            .checked_add(part)
            .ok_or_else(|| format!("时长超出范围: {}", s))?;
        i = k;
    }
    Ok(total)
}

fn unique_tmp_name(data_dir: &str) -> PathBuf {
    let suffix = format!("{:016x}", rand::random::<u64>());
    PathBuf::from(data_dir).join(format!(".env.local.tmp{}", suffix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_duration_basic() {
        assert_eq!(parse_duration("2s").unwrap(), Duration::from_secs(2));
        assert_eq!(parse_duration("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_duration("1m30s").unwrap(), Duration::from_secs(90));
        assert!(parse_duration("").is_err());
    }

    #[test]
    fn validate_env_value_rejects_newline() {
        assert!(validate_env_value("SA_PASS", "x\nAPI_TOKEN=y").is_err());
        assert!(validate_env_value("SA_PASS", "ok").is_ok());
    }

    #[test]
    fn parse_duration_rejects_non_finite_and_overflow() {
        // 超长数字解析为 Inf，必须返回错误而不是 panic。
        let huge = "9".repeat(500) + "s";
        assert!(parse_duration(&huge).is_err());
        // 负值与非法单位同样拒绝。
        assert!(parse_duration("-5s").is_err());
        assert!(parse_duration("10x").is_err());
        // 合法复合串不受影响。
        assert_eq!(parse_duration("1m30s").unwrap(), Duration::from_secs(90));
    }

    #[test]
    fn expand_path_expands_all_vars_and_drops_unset() {
        // 未设置的变量替换为空串（对齐 os.ExpandEnv）。
        assert_eq!(
            expand_path("/data/$SEEDARK_NO_SUCH_VAR/sub"),
            "/data//sub"
        );
        assert_eq!(expand_path("${SEEDARK_NO_SUCH_VAR}/x"), "/x");

        let key = "SEEDARK_TEST_EXPAND_VAR";
        std::env::set_var(key, "hello");
        let expanded = expand_path(&format!("/data/${{{key}}}/sub"));
        std::env::remove_var(key);
        assert_eq!(expanded, "/data/hello/sub");
    }
}
