//! qBittorrent WebAPI v2 模拟服务命令行入口（迁移自 Go `cmd/qbmock/main.go`）。

use std::time::Duration;

use seedark_rs::qbmock::{Options, Server};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = tracing_subscriber::fmt().try_init();

    let mut addr = "127.0.0.1:8080".to_string();
    let mut user = String::new();
    let mut pass = String::new();
    let mut api_key = String::new();
    let mut compat = "5.x".to_string();
    let mut seed: i64 = 14;
    let mut tick = Duration::from_secs(1);
    let mut r#static = false;

    // 与 Go flag 包一致：同时接受 -flag / --flag / -flag=value；-h/--help 打印用法。
    let mut args: Vec<String> = Vec::new();
    for raw in std::env::args().skip(1) {
        if raw == "-h" || raw == "--help" || raw == "-help" {
            print_usage();
            return Ok(());
        }
        if let Some(rest) = raw.strip_prefix("--") {
            args.push(format!("-{rest}"));
        } else {
            args.push(raw);
        }
    }
    // 展开 -key=value 为两个参数
    let mut expanded: Vec<String> = Vec::new();
    for a in args {
        if a.starts_with('-') {
            if let Some((k, v)) = a.split_once('=') {
                expanded.push(k.to_string());
                expanded.push(v.to_string());
                continue;
            }
        }
        expanded.push(a);
    }
    let args = expanded;
    let mut i = 0;
    while i < args.len() {
        let key = args[i].trim_start_matches('-').to_string();
        match key.as_str() {
            "addr" => {
                addr = args.get(i + 1).cloned().unwrap_or(addr);
                i += 2;
            }
            "user" => {
                user = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "pass" => {
                pass = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "api-key" => {
                api_key = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "compat" => {
                compat = args
                    .get(i + 1)
                    .map(|v| v.trim().to_string())
                    .unwrap_or(compat);
                i += 2;
            }
            "seed" => {
                seed = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(14);
                i += 2;
            }
            "tick" => {
                tick = args
                    .get(i + 1)
                    .and_then(|v| parse_duration(v))
                    .unwrap_or(Duration::from_secs(1));
                i += 2;
            }
            "static" => {
                r#static = true;
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }

    let has_auth = !user.is_empty() || !pass.is_empty();
    let opts = Options {
        user,
        pass,
        api_key,
        compat,
        version: String::new(),
        webapi: String::new(),
        seed,
    };
    let srv = Server::new(opts);

    if !r#static {
        let srv2 = srv.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(tick);
            loop {
                ticker.tick().await;
                srv2.step(chrono::Duration::from_std(tick).unwrap());
            }
        });
    }

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(
        addr = %addr,
        version = srv.version(),
        webapi = srv.webapi_version(),
        seeds = seed,
        auth = has_auth,
        api_key = !srv.api_key().is_empty(),
        "qbmock 已启动: http://{addr}/api/v2/"
    );
    axum::serve(listener, srv.router())
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

/// 打印命令行用法（对齐 Go flag 包输出字段）。
fn print_usage() {
    println!(
        "Usage of qbmock:\n  -addr string\n    \t监听地址 (default \"127.0.0.1:8080\")\n  -api-key string\n    \tAPI Key（qbt_ 开头共 32 位；空 = 自动生成）\n  -compat string\n    \t兼容模式：5.x（qBittorrent 5.3.1）或 4.x（隐藏 start/stop/setTags 验证回退） (default \"5.x\")\n  -pass string\n    \t登录密码（空 = 不校验）\n  -seed int\n    \t初始种子数量 (default 14)\n  -static\n    \t关闭实时模拟（静态快照）\n  -tick duration\n    \t模拟推进间隔 (default 1s)\n  -user string\n    \t登录用户名（空 = 不校验）"
    );
}

/// 解析 Go 风格时长（后缀 ns/us/µs/ms/s/m/h；裸数字按秒，与 flag.Duration 一致）。
fn parse_duration(s: &str) -> Option<Duration> {
    let s = s.trim();
    let idx = s.find(|c: char| !c.is_ascii_digit() && c != '.');
    let (num, unit): (f64, &str) = match idx {
        Some(idx) => (s[..idx].parse().ok()?, &s[idx..]),
        // 无单位后缀：Go flag.Duration 把裸数字当作秒。
        None => (s.parse().ok()?, "s"),
    };
    if !num.is_finite() || num <= 0.0 {
        return None;
    }
    let unit = match unit {
        "ns" => Duration::from_nanos(1),
        "us" | "µs" => Duration::from_micros(1),
        "ms" => Duration::from_millis(1),
        "s" => Duration::from_secs(1),
        "m" => Duration::from_secs(60),
        "h" => Duration::from_secs(3600),
        _ => return None,
    };
    // 对齐 Go flag.Duration：非有限/非正数拒绝；结果纳秒超 i64::MAX 拒绝，避免 mul_f64 溢出 panic。
    if unit.as_nanos() as f64 * num > i64::MAX as f64 {
        return None;
    }
    Some(unit.mul_f64(num))
}

/// 等待 SIGINT / SIGTERM。
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

#[cfg(test)]
mod audit_tests {
    use super::parse_duration;
    use std::time::Duration;

    #[test]
    fn bare_number_is_treated_as_seconds() {
        assert_eq!(parse_duration("30"), Some(Duration::from_secs(30)));
    }

    #[test]
    fn duration_suffix_units_parsed() {
        assert_eq!(parse_duration("500ms"), Some(Duration::from_millis(500)));
        assert_eq!(parse_duration("2m"), Some(Duration::from_secs(120)));
    }

    #[test]
    fn invalid_duration_returns_none() {
        assert_eq!(parse_duration("abc"), None);
    }

    #[test]
    fn non_finite_and_non_positive_duration_rejected() {
        assert_eq!(parse_duration("-3s"), None);
        assert_eq!(parse_duration("0"), None);
        assert_eq!(parse_duration("nan"), None);
        assert_eq!(parse_duration("inf"), None);
        assert_eq!(parse_duration("999999999999999999999h"), None);
    }
}
