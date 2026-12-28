//! 共享小工具：数值钳制、速率抖动、字段解析。

use rand::Rng;
use serde_json::Value;

/// 把浮点钳制到 [0, 1]。
pub fn clamp01(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

/// 在基准速度上下 ±30% 抖动，返回非负值。
pub fn jitter(rng: &mut rand::rngs::StdRng, base: i64) -> i64 {
    if base <= 0 {
        return 0;
    }
    let f = 0.7 + rng.gen::<f64>() * 0.6;
    (base as f64 * f) as i64
}

/// 按单种限速（KB/s）压住模拟速率，与 Transmission 的 torrent-set
/// uploadLimit / downloadLimit 语义一致。
pub fn cap_rate(rate: i64, limited: bool, limit_kb: i64) -> i64 {
    if limited && limit_kb > 0 && rate > limit_kb * 1024 {
        limit_kb * 1024
    } else {
        rate
    }
}

/// 从 JSON 对象取整数字段（整数/浮点均可）。
pub fn num_field(m: &serde_json::Map<String, Value>, key: &str) -> (i64, bool) {
    match m.get(key) {
        Some(Value::Number(n)) => n.as_i64().map(|v| (v, true)).unwrap_or((0, false)),
        _ => (0, false),
    }
}

/// 从 JSON 对象取浮点字段。
pub fn float_field(m: &serde_json::Map<String, Value>, key: &str) -> (f64, bool) {
    match m.get(key) {
        Some(Value::Number(n)) => n.as_f64().map(|v| (v, true)).unwrap_or((0.0, false)),
        _ => (0.0, false),
    }
}

/// 从 JSON 对象取布尔字段。
pub fn bool_field(m: &serde_json::Map<String, Value>, key: &str) -> (bool, bool) {
    match m.get(key) {
        Some(Value::Bool(b)) => (*b, true),
        _ => (false, false),
    }
}

/// 从 JSON 对象取字符串字段。
pub fn str_field(m: &serde_json::Map<String, Value>, key: &str) -> (String, bool) {
    match m.get(key) {
        Some(Value::String(s)) => (s.clone(), true),
        _ => (String::new(), false),
    }
}

/// 把 JSON 数组转成字符串切片（忽略非字符串元素）。
pub fn to_string_slice(v: &Value) -> Vec<String> {
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|x| x.as_str().map(|s| s.to_string()))
        .collect()
}

/// 把 ids（JSON 数字数组）转成 i64 列表；缺省返回空（= 全部）。
pub fn parse_ids(v: &Value) -> Vec<i64> {
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|x| x.as_i64())
        .collect()
}

/// 把 fields（JSON 字符串数组）转成字符串列表。
pub fn parse_fields(v: &Value) -> Vec<String> {
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|x| x.as_str().map(|s| s.to_string()))
        .collect()
}
