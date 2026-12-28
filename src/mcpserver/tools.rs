//! MCP 工具定义与处理器（迁移自 Go `internal/mcpserver/tools.go`）。
//!
//! 分级原则：只读工具全量提供；添加/启停默认开放；删除必须显式配置。
//! 当前下载器没有的能力（见 [`Capabilities`]）不注册：AI 客户端看不到用不上的工具，
//! 而不是调用后才收到「不支持」。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::driver::{self, Capabilities, Kind};
use crate::models;
use crate::rpc;

use super::Server;

/// 单个工具的静态描述（名称、描述、入参 JSON Schema）。
#[derive(Debug, Clone)]
pub struct ToolDesc {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

/// 能力位掩码：把全部 bool 能力打包成 u64 以便作驱动签名缓存键。
pub fn caps_bitmask(caps: &Capabilities) -> u64 {
    let mut mask: u64 = 0;
    let bits = [
        caps.bandwidth_groups,
        caps.blocklist,
        caps.free_space,
        caps.port_test,
        caps.sequential_download,
        caps.queue_move,
        caps.rename_file,
        caps.system_command,
        caps.alt_speed_schedule,
        caps.tracker_replace,
        caps.piece_bitmap,
        caps.incomplete_dir,
        caps.script_hooks,
        caps.global_seed_ratio,
        caps.queue_stalled,
        caps.peer_limit,
        caps.per_torrent_limits,
        caps.honors_session_limits,
        caps.file_handling,
        caps.utp_toggle,
        caps.add_sequential,
        caps.add_first_last_piece,
        caps.add_skip_hash_check,
        caps.add_content_layout,
        caps.add_speed_limit,
        caps.add_category,
        caps.add_rename,
        caps.add_auto_tmm,
        caps.add_download_path,
        caps.add_stop_condition,
        caps.add_queue_top,
        caps.add_forced,
        caps.add_share_limits,
        caps.add_verify_after_add,
    ];
    for (i, bit) in bits.iter().enumerate() {
        if *bit {
            mask |= 1 << i;
        }
    }
    mask
}

// ---------------------------------------------------------------------------
// Schema 构造助手
// ---------------------------------------------------------------------------

pub(crate) fn str_prop(desc: &str) -> Value {
    json!({ "type": "string", "description": desc })
}

pub(crate) fn int_prop(desc: &str) -> Value {
    json!({ "type": "integer", "description": desc })
}

pub(crate) fn bool_prop(desc: &str) -> Value {
    json!({ "type": "boolean", "description": desc })
}

pub(crate) fn array_prop(item: &str, desc: &str) -> Value {
    json!({ "type": "array", "items": { "type": item }, "description": desc })
}

pub(crate) fn schema(props: &[(&str, Value)], required: &[&str]) -> Value {
    let properties: Map<String, Value> = props
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect();
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
    })
}

/// qBittorrent 下追加行为差异说明；Transmission 下返回空串。
fn qb_note(kind: &Kind, text: &str) -> String {
    if kind.as_str() == Kind::QBITTORRENT {
        format!("。{text}")
    } else {
        String::new()
    }
}

// ---------------------------------------------------------------------------
// 工具清单注册
// ---------------------------------------------------------------------------

/// 按当前下载器类型与能力、保种台可用性构建工具清单。
pub fn build_tools(kind: &Kind, caps: &Capabilities, pt_ok: bool) -> Vec<ToolDesc> {
    let mut tools: Vec<ToolDesc> = Vec::new();

    tools.push(ToolDesc {
        name: "list_torrents",
        description: "列出下载器中的种子，支持按关键词 / 状态 / 站点过滤与 offset/limit 分页；返回摘要字段，尺寸单位为字节",
        schema: schema(
            &[
                ("search", str_prop("关键词过滤：大小写不敏感的子串，匹配名称 / 哈希 / 磁力链接")),
                ("status", str_prop("状态过滤：downloading(下载中) / seeding(做种中) / paused(已暂停) / checking(校验中) / finished(已完成) / error(出错)")),
                ("site", str_prop("按 tracker 主机名过滤，大小写不敏感子串匹配")),
                ("limit", int_prop("最多返回条数，默认 50，上限 500")),
                ("offset", int_prop("跳过匹配结果数量，用于分页；从 0 开始")),
            ],
            &[],
        ),
    });
    tools.push(ToolDesc {
        name: "get_torrent",
        description: "获取单个种子详情，含文件列表 / Peers / Tracker 状态",
        schema: schema(&[("id", int_prop("种子 ID（list_torrents 返回的 id）"))], &["id"]),
    });
    tools.push(ToolDesc {
        name: "preview_torrent_operation",
        description: "只读预览批量启停、校验、重宣告或删除的影响范围；返回命中种子、缺失 ID 与涉及体积，不执行任何操作。真正写入前应先预览并向用户说明影响",
        schema: schema(
            &[
                ("ids", array_prop("integer", "目标种子 ID，来自 list_torrents，最多 100 个")),
                ("action", str_prop("要预览的操作：start / stop / verify / reannounce / remove")),
                ("deleteData", bool_prop("仅 remove 有效；true 表示同时删除本地数据，仅预览不执行")),
            ],
            &["ids", "action"],
        ),
    });
    tools.push(ToolDesc {
        name: "get_torrent_operation_status",
        description: "检查批量开始 / 暂停 / 删除后的当前状态；只读取下载器实时状态，不持久化任务，也不提供百分比进度",
        schema: schema(
            &[
                ("ids", array_prop("integer", "目标种子 ID，最多 100 个")),
                ("action", str_prop("要核对的操作：start / stop / remove")),
            ],
            &["ids", "action"],
        ),
    });
    tools.push(ToolDesc {
        name: "start_torrent_batch_task",
        description: "启动可查询进度、可取消的后台批量校验 / 重宣告任务；单次最多 100 个 ID，任务仅保存在当前进程内",
        schema: schema(
            &[
                ("ids", array_prop("integer", "目标种子 ID，来自 list_torrents，最多 100 个")),
                ("action", str_prop("后台任务类型：verify（校验）或 reannounce（重宣告）")),
            ],
            &["ids", "action"],
        ),
    });
    tools.push(ToolDesc {
        name: "get_torrent_batch_task",
        description: "查询后台批量校验 / 重宣告任务的状态、进度与失败 ID",
        schema: schema(
            &[("taskId", str_prop("start_torrent_batch_task 返回的任务 ID"))],
            &["taskId"],
        ),
    });
    tools.push(ToolDesc {
        name: "cancel_torrent_batch_task",
        description: "取消尚未完成的后台批量校验 / 重宣告任务",
        schema: schema(
            &[("taskId", str_prop("start_torrent_batch_task 返回的任务 ID"))],
            &["taskId"],
        ),
    });
    tools.push(ToolDesc {
        name: "get_stats",
        description: "获取下载器会话统计：版本、种子数量、当前与累计上传 / 下载量",
        schema: schema(&[], &[]),
    });
    tools.push(ToolDesc {
        name: "get_seed_policy_report",
        description: "SeedArk 做种策略报告：列出已配置规则，以及当前已达标但尚未处理的种子与达标依据；只读评估，不会执行暂停或删除",
        schema: schema(&[], &[]),
    });
    tools.push(ToolDesc {
        name: "add_torrent",
        description: "添加种子：磁力链接 / .torrent 的 http(s) URL / 下载器所在主机上的 .torrent 路径（受文件白名单限制）。默认以暂停状态添加",
        schema: schema(
            &[
                ("link", str_prop("磁力链接或 .torrent 的 http(s) URL；与 path 二选一")),
                ("path", str_prop("Transmission 所在主机上 .torrent 文件的绝对路径（受文件读取白名单限制）；与 link 二选一")),
                ("downloadDir", str_prop("下载目录，留空使用 Transmission 全局默认目录")),
                ("paused", bool_prop("是否以暂停状态添加；默认 true（安全默认），添加后用 start_torrents 启动")),
                ("labels", array_prop("string", "标签列表")),
            ],
            &[],
        ),
    });
    tools.push(ToolDesc {
        name: "start_torrents",
        description: "按 ID 批量开始种子（下载或做种）",
        schema: schema(&[("ids", array_prop("integer", "种子 ID 列表（来自 list_torrents），单次最多 100 个"))], &["ids"]),
    });
    tools.push(ToolDesc {
        name: "stop_torrents",
        description: "按 ID 批量暂停种子",
        schema: schema(&[("ids", array_prop("integer", "种子 ID 列表（来自 list_torrents），单次最多 100 个"))], &["ids"]),
    });
    tools.push(ToolDesc {
        name: "remove_torrents",
        description: "按 ID 批量删除种子；deleteData=true 时同时删除本地文件（不可恢复）。需服务端显式开启",
        schema: schema(
            &[
                ("ids", array_prop("integer", "种子 ID 列表，单次最多 100 个")),
                ("deleteData", bool_prop("true 时同时删除已下载的本地文件（不可恢复）")),
            ],
            &["ids"],
        ),
    });

    // 只读：会话与诊断
    if caps.free_space {
        let desc = format!(
            "查询下载器主机某目录的剩余空间与总容量；不传 path 时查询全局下载目录（添加种子前预判磁盘是否够用）{}",
            qb_note(kind, "qBittorrent 只提供全局下载目录的剩余空间：path 参数被忽略；总容量需在多服务器管理里手填，未填时为 0")
        );
        tools.push(ToolDesc {
            name: "get_free_space",
            description: Box::leak(desc.into_boxed_str()),
            schema: schema(&[("path", str_prop("要查询的目录；留空使用全局下载目录"))], &[]),
        });
    }
    tools.push(ToolDesc {
        name: "get_session_config",
        description: Box::leak(
            format!(
                "获取下载器会话配置摘要：版本、下载目录、速度限制、队列、加密、端口与黑名单等{}",
                qb_note(kind, "qBittorrent 没有黑名单 / 脚本钩子 / 全局连接数等概念，对应字段返回空值或近似值（如备用限速开关由定时调度近似）")
            )
            .into_boxed_str(),
        ),
        schema: schema(&[], &[]),
    });
    if caps.port_test {
        tools.push(ToolDesc {
            name: "test_port",
            description: "测试 Transmission 监听端口能否从外网访问（排查下载无连接）",
            schema: schema(&[], &[]),
        });
    }
    tools.push(ToolDesc {
        name: "get_torrent_sites",
        description: "列出全部种子的站点归属：站点名到种子数汇总，以及每个种子对应的站点列表",
        schema: schema(&[], &[]),
    });

    // 只读：诊断
    tools.push(ToolDesc {
        name: "get_diagnostics",
        description: "面板自检：下载器连通性与版本、聚合视图里各台服务器的连接状态、会话统计与下载目录剩余空间、本地配置规模（站点规则/策略规则/服务器数）、MoviePilot 数据源上次同步结果与失败原因、MCP 写权限姿态，并给出 warnings 列表。排障第一步：先调它，再决定去看种子还是去看配置。不返回任何令牌明文",
        schema: schema(&[], &[]),
    });
    tools.push(ToolDesc {
        name: "get_tracker_health",
        description: "按 Tracker 主机聚合宣告健康度：涉及多少种子、成功宣告数、失败数、state=down（宣告全失败且持续 ≥10 分钟）/rejected（站点拒绝本客户端：白名单、封禁、UA 不支持）/issues（个别失败或种子级未注册）/ok。回答「为什么这批种子都没速度」「是不是站点挂了」。从未宣告过的备用域不计入，暂停中的种子不计入故障",
        schema: schema(&[], &[]),
    });

    // 保种台（只读）
    if pt_ok {
        super::pt_tools::register_pt_tools(&mut tools, kind);
    }

    // 写操作（默认开放）
    tools.push(ToolDesc {
        name: "verify_torrents",
        description: "按 ID 批量触发本地数据校验（排查下载卡住 / 数据损坏）",
        schema: schema(&[("ids", array_prop("integer", "种子 ID 列表（来自 list_torrents），单次最多 100 个"))], &["ids"]),
    });
    tools.push(ToolDesc {
        name: "reannounce_torrents",
        description: "按 ID 批量向 Tracker 重新宣告（排查 Tracker 连接失败）",
        schema: schema(&[("ids", array_prop("integer", "种子 ID 列表（来自 list_torrents），单次最多 100 个"))], &["ids"]),
    });
    tools.push(ToolDesc {
        name: "set_torrent_labels",
        description: Box::leak(
            format!(
                "按 ID 批量设置种子标签（整体覆盖现有标签）{}",
                qb_note(kind, "qBittorrent 下标签即其「标签」概念，分类不受影响")
            )
            .into_boxed_str(),
        ),
        schema: schema(
            &[
                ("ids", array_prop("integer", "种子 ID 列表（来自 list_torrents），单次最多 100 个")),
                ("labels", array_prop("string", "标签列表（整体覆盖现有标签；传空数组即清空）")),
            ],
            &["ids", "labels"],
        ),
    });
    tools.push(ToolDesc {
        name: "set_torrent_limits",
        description: Box::leak(
            format!(
                "按 ID 批量设置种子限速：上传 / 下载上限（KB/s）及是否启用、是否遵循全局限速{}",
                qb_note(kind, "qBittorrent 无带宽优先级，且忽略 honorsSessionLimits（跟随全局限速）")
            )
            .into_boxed_str(),
        ),
        schema: schema(
            &[
                ("ids", array_prop("integer", "种子 ID 列表（来自 list_torrents），单次最多 100 个")),
                ("uploadLimit", int_prop("上传速度上限（KB/s）")),
                ("downloadLimit", int_prop("下载速度上限（KB/s）")),
                ("uploadLimited", bool_prop("是否启用上传限速")),
                ("downloadLimited", bool_prop("是否启用下载限速")),
                ("honorsSessionLimits", bool_prop("是否遵循全局速度限制")),
            ],
            &["ids"],
        ),
    });
    if caps.queue_move {
        tools.push(ToolDesc {
            name: "queue_move",
            description: "按 ID 批量调整队列顺序：top / up / down / bottom",
            schema: schema(
                &[
                    ("ids", array_prop("integer", "种子 ID 列表（来自 list_torrents），单次最多 100 个")),
                    ("direction", str_prop("移动方向：top / up / down / bottom")),
                ],
                &["ids", "direction"],
            ),
        });
    }
    if caps.blocklist {
        tools.push(ToolDesc {
            name: "update_blocklist",
            description: "更新黑名单规则（需 Transmission 已启用黑名单），返回规则数",
            schema: schema(&[], &[]),
        });
    }
    tools.push(ToolDesc {
        name: "set_session_config",
        description: Box::leak(
            format!(
                "修改下载器会话设置：下载目录（仅影响之后新添加的种子）、限速（全局 / 备用含定时）、队列、网络（端口 / 加密 / DHT / PEX 等）、做种策略默认值、黑名单、磁盘缓存等；未提供的字段保持不变{}",
                qb_note(kind, "qBittorrent 下黑名单、脚本钩子、未完成文件重命名、回收源文件、队列停滞、全局连接数、uTP 开关等 Transmission 专属项会被忽略")
            )
            .into_boxed_str(),
        ),
        schema: set_session_schema(),
    });

    // 高危操作（需服务端显式开启「允许通过 MCP 执行高危操作」）
    tools.push(ToolDesc {
        name: "move_torrents",
        description: Box::leak(
            format!(
                "按 ID 批量移动种子数据到新目录（可实际搬移本地文件，影响较大）。需服务端显式开启{}",
                qb_note(kind, "qBittorrent 只能连同文件一起搬移，不支持 move=false 仅更新指向")
            )
            .into_boxed_str(),
        ),
        schema: schema(
            &[
                ("ids", array_prop("integer", "种子 ID 列表（来自 list_torrents），单次最多 100 个")),
                ("location", str_prop("目标目录（Transmission 主机上的绝对路径）")),
                ("move", bool_prop("true 时把本地文件搬移到新目录（默认 true）；false 仅更新种子记录的路径")),
            ],
            &["ids", "location"],
        ),
    });
    if caps.rename_file {
        tools.push(ToolDesc {
            name: "rename_file",
            description: "重命名种子内的文件或目录（影响做种完整性，慎用）。需服务端显式开启",
            schema: schema(
                &[
                    ("id", int_prop("种子 ID（list_torrents 返回的 id）")),
                    ("path", str_prop("要重命名的文件 / 目录在种子内的相对路径；空串表示重命名整个种子根目录")),
                    ("name", str_prop("新的名称（不含路径分隔符）")),
                ],
                &["id", "path", "name"],
            ),
        });
    }
    tools.push(ToolDesc {
        name: "execute_seed_policy",
        description: "立即执行一轮做种策略：对已达标种子按规则暂停或删除（含删数据）。需服务端显式开启",
        schema: schema(&[], &[]),
    });

    // 通用透传：Transmission 官方 RPC 方法白名单。
    if kind.as_str() == Kind::TRANSMISSION {
        tools.push(ToolDesc {
            name: "transmission_api_request",
            description: "Transmission RPC 通用透传：直接调用官方 RPC 白名单方法（含客户端库未封装的能力），返回原始 arguments。只读方法（torrent-get / session-get 等）直接可用；写方法（torrent-set / torrent-add / session-set 等）需服务端开启「允许通过 MCP 执行高危操作」；关停会话与脚本类配置永久屏蔽",
            schema: schema(
                &[
                    ("method", str_prop("Transmission RPC 方法名（官方白名单），如 torrent-get / session-get / torrent-set / queue-move-top")),
                    ("args", json!({ "type": "object", "description": "RPC arguments 对象，键使用 Transmission 官方下划线命名（如 ids / fields / download-dir）；留空表示无参数", "additionalProperties": true })),
                ],
                &["method"],
            ),
        });
    }

    tools
}

/// 分派工具调用；找不到工具名返回方法不支持错误。
pub async fn call_tool(
    server: Arc<Server>,
    name: &str,
    args: Value,
) -> Result<Value, String> {
    match name {
        "list_torrents" => list_torrents(server.clone(), args).await,
        "get_torrent" => get_torrent(server.clone(), args).await,
        "preview_torrent_operation" => preview_torrent_operation(server.clone(), args).await,
        "get_torrent_operation_status" => get_torrent_operation_status(server.clone(), args).await,
        "start_torrent_batch_task" => start_torrent_batch_task(server.clone(), args).await,
        "get_torrent_batch_task" => get_torrent_batch_task(server.clone(), args).await,
        "cancel_torrent_batch_task" => cancel_torrent_batch_task(server.clone(), args).await,
        "get_stats" => get_stats(server.clone(), args).await,
        "get_seed_policy_report" => get_seed_policy_report(server.clone(), args).await,
        "add_torrent" => add_torrent(server.clone(), args).await,
        "start_torrents" => start_torrents(server.clone(), args).await,
        "stop_torrents" => stop_torrents(server.clone(), args).await,
        "remove_torrents" => remove_torrents(server.clone(), args).await,
        "get_free_space" => get_free_space(server.clone(), args).await,
        "get_session_config" => get_session_config(server.clone(), args).await,
        "test_port" => test_port(server.clone(), args).await,
        "get_torrent_sites" => get_torrent_sites(server.clone(), args).await,
        "get_diagnostics" => super::diagnostics::get_diagnostics(server.clone(), args).await,
        "get_tracker_health" => super::diagnostics::get_tracker_health(server.clone(), args).await,
        "pt_seed_ledger" => super::pt_tools::pt_seed_ledger(server.clone(), args).await,
        "pt_release_calendar" => super::pt_tools::pt_release_calendar(server.clone(), args).await,
        "pt_vault_search" => super::pt_tools::pt_vault_search(server.clone(), args).await,
        "pt_content_matrix" => super::pt_tools::pt_content_matrix(server.clone(), args).await,
        "pt_site_registry" => super::pt_tools::pt_site_registry(server.clone(), args).await,
        "verify_torrents" => verify_torrents(server.clone(), args).await,
        "reannounce_torrents" => reannounce_torrents(server.clone(), args).await,
        "set_torrent_labels" => set_torrent_labels(server.clone(), args).await,
        "set_torrent_limits" => set_torrent_limits(server.clone(), args).await,
        "queue_move" => queue_move(server.clone(), args).await,
        "update_blocklist" => update_blocklist(server.clone(), args).await,
        "set_session_config" => set_session_config(server.clone(), args).await,
        "move_torrents" => move_torrents(server.clone(), args).await,
        "rename_file" => rename_file(server.clone(), args).await,
        "execute_seed_policy" => execute_seed_policy(server.clone(), args).await,
        "transmission_api_request" => transmission_api_request(server.clone(), args).await,
        other => Err(format!("不支持的工具: {other}")),
    }
}

// ---------------------------------------------------------------------------
// 入参抽取助手
// ---------------------------------------------------------------------------

fn arg_str(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn arg_opt_str(args: &Value, key: &str) -> Option<String> {
    let s = arg_str(&args, key);
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn arg_i64(args: &Value, key: &str) -> i64 {
    args.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn arg_opt_i64(args: &Value, key: &str) -> Option<i64> {
    args.get(key).and_then(Value::as_i64)
}

fn arg_opt_bool(args: &Value, key: &str) -> Option<bool> {
    args.get(key).and_then(Value::as_bool)
}

fn arg_vec_i64(args: &Value, key: &str) -> Vec<i64> {
    match args.get(key) {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_i64()).collect(),
        _ => Vec::new(),
    }
}

fn arg_vec_str(args: &Value, key: &str) -> Vec<String> {
    match args.get(key) {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect(),
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// 状态映射
// ---------------------------------------------------------------------------

/// 状态过滤到 Transmission 状态码的映射。
static STATUS_GROUPS: std::sync::LazyLock<HashMap<&'static str, &'static [i64]>> =
    std::sync::LazyLock::new(|| {
        HashMap::from([
            ("downloading", &[3, 4][..]),
            ("seeding", &[5, 6][..]),
            ("paused", &[0][..]),
            ("checking", &[1, 2][..]),
        ])
    });

/// Transmission 状态码的可读文本。
fn status_text(status: i64) -> &'static str {
    match status {
        0 => "stopped",
        1 => "checkWait",
        2 => "checking",
        3 => "downloadWait",
        4 => "downloading",
        5 => "seedWait",
        6 => "seeding",
        _ => "",
    }
}

/// 大小写不敏感子串匹配。`needle_lower` 需由调用方先 `to_lowercase()`。
///
/// haystack 与 needle 均为 ASCII 时走零分配字节窗口（`eq_ignore_ascii_case`），
/// 避免每条种子都为 name/hash/magnet/host 分配小写 String；含非 ASCII 时
/// 回退到 `to_lowercase().contains(needle_lower)`，保持 Unicode 搜索语义不变。
fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let hb = haystack.as_bytes();
        let nb = needle_lower.as_bytes();
        let n = nb.len();
        if hb.len() < n {
            return false;
        }
        hb.windows(n).any(|w| w.eq_ignore_ascii_case(nb))
    } else {
        haystack.to_lowercase().contains(needle_lower)
    }
}

fn torrent_matches(t: &models::Torrent, status: &str, search: &str, site: &str) -> bool {
    match status {
        "finished" => {
            if !t.is_finished {
                return false;
            }
        }
        "error" => {
            if !models::tracker::active_error(t) {
                return false;
            }
        }
        _ => {
            if let Some(group) = STATUS_GROUPS.get(status) {
                if !group.contains(&t.status) {
                    return false;
                }
            }
        }
    }
    if !search.is_empty()
        && !contains_ignore_case(&t.name, search)
        && !contains_ignore_case(&t.hash_string, search)
        && !contains_ignore_case(&t.magnet_link, search)
    {
        return false;
    }
    if !site.is_empty() {
        let hit = t
            .tracker_stats
            .as_ref()
            .map(|stats| {
                stats
                    .iter()
                    .any(|ts| contains_ignore_case(&ts.host, site))
            })
            .unwrap_or(false);
        if !hit {
            return false;
        }
    }
    true
}

/// 主 tracker 主机名。
fn primary_host(stats: &Option<Vec<models::TrackerStat>>) -> String {
    let Some(stats) = stats else { return String::new() };
    for ts in stats {
        if !ts.is_backup && !ts.host.is_empty() {
            return ts.host.clone();
        }
    }
    stats.first().map(|ts| ts.host.clone()).unwrap_or_default()
}

/// 单个种子的摘要输出（typed 出参，JSON key 与历史实现一一对应）。
#[derive(Debug, Serialize)]
struct TorrentBrief {
    id: i64,
    name: String,
    hash: String,
    status: &'static str,
    #[serde(rename = "percentDone")]
    percent_done: f64,
    #[serde(rename = "totalSize")]
    total_size: i64,
    #[serde(rename = "leftUntilDone")]
    left_until_done: i64,
    #[serde(rename = "rateDownload")]
    rate_download: i64,
    #[serde(rename = "rateUpload")]
    rate_upload: i64,
    #[serde(rename = "uploadedEver")]
    uploaded_ever: i64,
    #[serde(rename = "uploadRatio")]
    upload_ratio: f64,
    #[serde(rename = "secondsSeeding")]
    seconds_seeding: i64,
    eta: i64,
    #[serde(rename = "isFinished")]
    is_finished: bool,
    #[serde(rename = "isStalled")]
    is_stalled: bool,
    #[serde(rename = "isPrivate")]
    is_private: bool,
    error: i64,
    #[serde(rename = "errorString")]
    error_string: String,
    labels: Vec<String>,
    #[serde(rename = "queuePosition")]
    queue_position: i64,
    #[serde(rename = "downloadDir")]
    download_dir: String,
    site: String,
    #[serde(rename = "addedDate")]
    added_date: i64,
    #[serde(rename = "doneDate")]
    done_date: i64,
}

/// `list_torrents` 汇总信封；`nextOffset` / `note` 仅在还有下一页时出现。
#[derive(Debug, Serialize)]
struct ListTorrentsOut {
    total: i64,
    offset: i64,
    returned: usize,
    torrents: Vec<TorrentBrief>,
    #[serde(rename = "nextOffset", skip_serializing_if = "Option::is_none")]
    next_offset: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

fn torrent_brief(t: &models::Torrent) -> TorrentBrief {
    TorrentBrief {
        id: t.id,
        name: t.name.clone(),
        hash: t.hash_string.clone(),
        status: status_text(t.status),
        percent_done: t.percent_done,
        total_size: t.total_size,
        left_until_done: t.left_until_done,
        rate_download: t.rate_download,
        rate_upload: t.rate_upload,
        uploaded_ever: t.uploaded_ever,
        upload_ratio: t.upload_ratio,
        seconds_seeding: t.seconds_seeding,
        eta: t.eta,
        is_finished: t.is_finished,
        is_stalled: t.is_stalled,
        is_private: t.is_private,
        error: t.error,
        error_string: t.error_string.clone(),
        labels: t.labels.clone(),
        queue_position: t.queue_position,
        download_dir: t.download_dir.clone(),
        site: primary_host(&t.tracker_stats),
        added_date: t.added_date,
        done_date: t.done_date,
    }
}

// ---------------------------------------------------------------------------
// 种子查询工具
// ---------------------------------------------------------------------------

async fn list_torrents(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let status_raw = arg_str(&args, "status");
    let status = status_raw.to_lowercase();
    if !status.is_empty()
        && status != "finished"
        && status != "error"
        && !STATUS_GROUPS.contains_key(status.as_str())
    {
        return Err(format!(
            "status 无效: {status_raw:?}，可选 downloading/seeding/paused/checking/finished/error"
        ));
    }
    let torrents = server
        .manager
        .get_torrents()
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;

    let mut limit = arg_i64(&args, "limit");
    if limit <= 0 {
        limit = 50;
    }
    if limit > 500 {
        limit = 500;
    }
    let mut offset = arg_i64(&args, "offset");
    if offset < 0 {
        offset = 0;
    }
    if offset > 1_000_000 {
        return Err("offset 不能超过 1000000".to_string());
    }
    let search = arg_str(&args, "search").to_lowercase();
    let site = arg_str(&args, "site").to_lowercase();

    let mut total: i64 = 0;
    let mut briefs: Vec<TorrentBrief> = Vec::with_capacity(limit as usize);
    for t in torrents.iter() {
        if !torrent_matches(t, &status, &search, &site) {
            continue;
        }
        if total >= offset && (briefs.len() as i64) < limit {
            briefs.push(torrent_brief(t));
        }
        total += 1;
    }
    let matched = total;
    if offset > matched {
        briefs.clear();
    }
    let returned = briefs.len();
    let next_offset = if offset + (returned as i64) < matched {
        Some(offset + returned as i64)
    } else {
        None
    };
    let note = next_offset.map(|off| {
        format!(
            "共匹配 {matched} 条，当前返回第 {}-{returned} 条；继续查询请传 offset={off}",
            offset + 1,
        )
    });
    let out = ListTorrentsOut {
        total: matched,
        offset,
        returned,
        torrents: briefs,
        next_offset,
        note,
    };
    serde_json::to_value(&out).map_err(|e| e.to_string())
}

async fn get_torrent(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let id = arg_i64(&args, "id");
    if id <= 0 {
        return Err("种子 ID 必须为正整数".to_string());
    }
    let mut t = server
        .manager
        .get_torrent_detail(id)
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    // 块位图是 base64 大字段，对 AI 决策无意义；空串按 Go 的 omitempty 省略。
    t.pieces = None;
    serde_json::to_value(&t).map_err(|e| e.to_string())
}

async fn preview_torrent_operation(
    server: Arc<Server>,
    args: Value,
) -> Result<Value, String> {
    let ids = normalize_torrent_ids(&arg_vec_i64(&args, "ids"))?;
    let action = arg_str(&args, "action").to_lowercase();
    match action.as_str() {
        "start" | "stop" | "verify" | "reannounce" | "remove" => {}
        _ => return Err("action 仅支持 start/stop/verify/reannounce/remove".to_string()),
    }
    let delete_data = args
        .get("deleteData")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if action != "remove" && delete_data {
        return Err("deleteData 仅适用于 remove".to_string());
    }
    let torrents = server
        .manager
        .get_torrents()
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    Ok(build_preview(torrents.as_slice(), &ids, &action, delete_data))
}

/// 汇总批量操作的实际命中对象与体积，不产生副作用。
fn build_preview(
    torrents: &[models::Torrent],
    ids: &[i64],
    action: &str,
    delete_data: bool,
) -> Value {
    let wanted: std::collections::HashSet<i64> = ids.iter().copied().collect();
    let mut items: Vec<Value> = Vec::with_capacity(ids.len());
    let mut found: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut total_size: i64 = 0;
    for t in torrents {
        if !wanted.contains(&t.id) {
            continue;
        }
        found.insert(t.id);
        total_size += t.total_size;
        items.push(json!({
            "id": t.id,
            "name": t.name,
            "status": status_text(t.status),
            "sizeBytes": t.total_size,
            "percentDone": t.percent_done,
        }));
    }
    let missing: Vec<i64> = ids.iter().filter(|id| !found.contains(id)).copied().collect();
    json!({
        "action": action,
        "matched": items.len(),
        "requested": ids.len(),
        "missingIDs": missing,
        "totalSizeBytes": total_size,
        "deleteData": delete_data,
        "items": items,
        "note": "这是只读预览，不会执行操作；实际执行前请再次确认目标状态",
    })
}

async fn get_torrent_operation_status(
    server: Arc<Server>,
    args: Value,
) -> Result<Value, String> {
    let ids = normalize_torrent_ids(&arg_vec_i64(&args, "ids"))?;
    let action = arg_str(&args, "action").to_lowercase();
    match action.as_str() {
        "start" | "stop" | "remove" => {}
        _ => return Err("action 仅支持 start/stop/remove".to_string()),
    }
    let torrents = server
        .manager
        .get_torrents()
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    Ok(build_status(torrents.as_slice(), &ids, &action))
}

/// 对照下载器当前状态核对操作结果，不声称提供后台任务进度。
fn build_status(torrents: &[models::Torrent], ids: &[i64], action: &str) -> Value {
    let by_id: HashMap<i64, &models::Torrent> =
        torrents.iter().map(|t| (t.id, t)).collect();
    let mut items: Vec<Value> = Vec::with_capacity(ids.len());
    let mut completed = 0;
    for &id in ids {
        let Some(t) = by_id.get(&id) else {
            let mut item = json!({ "id": id, "present": false });
            let done = action == "remove";
            if done {
                item["state"] = json!("removed");
            } else {
                item["state"] = json!("missing");
            }
            item["completed"] = json!(done);
            if done {
                completed += 1;
            }
            items.push(item);
            continue;
        };
        let status = status_text(t.status);
        let done = match action {
            "start" => t.status != 0,
            "stop" => t.status == 0,
            _ => false,
        };
        let state = if done { "completed" } else { "pending" };
        if done {
            completed += 1;
        }
        items.push(json!({
            "id": id,
            "present": true,
            "status": status,
            "state": state,
            "completed": done,
        }));
    }
    json!({
        "action": action,
        "requested": ids.len(),
        "completed": completed,
        "pending": ids.len() - completed,
        "items": items,
        "note": "按当前下载器状态核对结果；这是实时快照，不是后台任务进度记录",
    })
}

// ---------------------------------------------------------------------------
// 后台批量任务
// ---------------------------------------------------------------------------

async fn start_torrent_batch_task(
    server: Arc<Server>,
    args: Value,
) -> Result<Value, String> {
    let ids = normalize_torrent_ids(&arg_vec_i64(&args, "ids"))?;
    let action = arg_str(&args, "action").to_lowercase();
    if action != "verify" && action != "reannounce" {
        return Err("后台批量任务仅支持 verify/reannounce".to_string());
    }
    server.tasks.start(&action, &ids).await
}

async fn get_torrent_batch_task(
    server: Arc<Server>,
    args: Value,
) -> Result<Value, String> {
    let id = arg_str(&args, "taskId");
    if id.is_empty() {
        return Err("缺少 taskId".to_string());
    }
    server.tasks.get(&id)
}

async fn cancel_torrent_batch_task(
    server: Arc<Server>,
    args: Value,
) -> Result<Value, String> {
    let id = arg_str(&args, "taskId");
    if id.is_empty() {
        return Err("缺少 taskId".to_string());
    }
    server.tasks.cancel(&id)
}

// ---------------------------------------------------------------------------
// 会话统计与策略报告
// ---------------------------------------------------------------------------

async fn get_stats(server: Arc<Server>, _args: Value) -> Result<Value, String> {
    let stats = server
        .manager
        .get_session_stats()
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    let sess = server
        .manager
        .get_session()
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    Ok(json!({
        "version": sess.version,
        "torrentCount": stats.torrent_count,
        "activeTorrentCount": stats.active_torrent_count,
        "pausedTorrentCount": stats.paused_torrent_count,
        "downloadSpeed": stats.download_speed,
        "uploadSpeed": stats.upload_speed,
        "cumulative": stats.cumulative,
        "current": stats.current,
    }))
}

async fn get_seed_policy_report(server: Arc<Server>, _args: Value) -> Result<Value, String> {
    let Some(policy) = &server.policy else {
        return Err("做种策略服务不可用".to_string());
    };
    // 注：策略服务内部聚合的错误不在此按下载器连接失败收敛，保留原提示并脱敏。
    let (entries, enforce) = policy
        .preview()
        .await
        .map_err(|e| rpc::sanitize_client_msg(&e.to_string()))?;
    let Some(store) = &server.store else {
        return Err("状态存储不可用".to_string());
    };
    let st = store.get();
    let mode = if enforce { "execute" } else { "preview" };
    let rules: Vec<Value> = st
        .seed_policy_rules
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "name": r.name,
                "enabled": r.enabled,
                "action": r.action,
                "minRatio": r.min_ratio,
                "minSeedDays": r.min_seed_days,
                "minUploadGB": r.min_upload_gb,
                "sites": r.sites,
                "labels": r.labels,
                "nameMatch": r.name_match,
            })
        })
        .collect();
    let mut out = json!({
        "mode": mode,
        "rules": rules,
        "matched": entries.len(),
        "items": entries,
    });
    if st.seed_policy_rules.is_empty() {
        out["note"] = json!("尚未配置做种策略规则");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 添加 / 启停 / 删除
// ---------------------------------------------------------------------------

fn normalize_torrent_ids(ids: &[i64]) -> Result<Vec<i64>, String> {
    if ids.is_empty() {
        return Err("缺少 ids".to_string());
    }
    if ids.len() > crate::mcpserver::tasks::MAX_BATCH_TORRENT_IDS {
        return Err(format!(
            "单次最多操作 {} 颗种子",
            crate::mcpserver::tasks::MAX_BATCH_TORRENT_IDS
        ));
    }
    let mut seen: HashSet<i64> = HashSet::new();
    let mut out = Vec::with_capacity(ids.len());
    for &id in ids {
        if id <= 0 {
            return Err(format!("种子 ID 必须为正整数: {id}"));
        }
        if seen.insert(id) {
            out.push(id);
        }
    }
    Ok(out)
}

async fn add_torrent(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let link = arg_str(&args, "link");
    let path = arg_str(&args, "path");
    if !link.is_empty() && !path.is_empty() {
        return Err("link 与 path 只能提供一个".to_string());
    }
    let paused = arg_opt_bool(&args, "paused").unwrap_or(true);
    let download_dir = arg_str(&args, "downloadDir");
    let labels = arg_vec_str(&args, "labels");

    let id: i64 = match () {
        _ if !path.is_empty() => {
            let Some(plat) = &server.plat else {
                return Err("种子路径不可用".to_string());
            };
            match crate::platform::read_file_capped(
                plat.as_ref(),
                &path,
                crate::platform::MAX_TORRENT_FILE_SIZE,
            ) {
                Ok(data) => server
                    .manager
                    .add_torrent_by_file(
                        data,
                        download_dir.clone(),
                        paused,
                        labels.clone(),
                        None,
                        vec![],
                        vec![],
                        None,
                    )
                    .await
                    .map_err(|e| super::errors::sanitize_manager_err(&e))?,
                Err(read_err) => {
                    tracing::warn!("MCP 按路径添加种子被拒 path={path} err={read_err}");
                    if read_err.downcast_ref::<crate::platform::ErrFileTooLarge>().is_some() {
                        return Err("种子文件过大（上限 10MB）".to_string());
                    }
                    return Err("种子路径不可用".to_string());
                }
            }
        }
        _ if !link.is_empty() => {
            // 与 REST 的按链接添加一致：Transmission 的 filename 支持本地路径，
            // 不限制 scheme 即可借它的权限读任意文件、绕过文件白名单。
            if !rpc::valid_torrent_link(&link) {
                return Err("link 仅支持 http(s) 链接或磁力链接".to_string());
            }
            server
                .manager
                .add_torrent_by_url(link, download_dir, paused, labels, None, None)
                .await
                .map_err(|e| super::errors::sanitize_manager_err(&e))?
        }
        _ => return Err("缺少 link 或 path".to_string()),
    };

    server.bump();
    let mut out = json!({ "id": id, "paused": paused });
    if id == 0 {
        // qBittorrent 已接受 HTTP 链接但种子还在异步获取，暂时没有种子 ID。
        out.as_object_mut().expect("object").remove("id");
        out["pending"] = json!(true);
        out["note"] = json!("种子链接已提交，下载器正在获取种子文件，稍后刷新列表可见");
    } else if paused {
        out["note"] = json!("种子已按暂停添加，需调用 start_torrents 启动");
    }
    Ok(out)
}

async fn start_torrents(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let ids = normalize_torrent_ids(&arg_vec_i64(&args, "ids"))?;
    server
        .manager
        .start_torrents(ids.clone())
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    server.bump();
    Ok(json!({ "ids": ids, "action": "started" }))
}

async fn stop_torrents(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let ids = normalize_torrent_ids(&arg_vec_i64(&args, "ids"))?;
    server
        .manager
        .stop_torrents(ids.clone())
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    server.bump();
    Ok(json!({ "ids": ids, "action": "stopped" }))
}

async fn remove_torrents(server: Arc<Server>, args: Value) -> Result<Value, String> {
    use std::sync::atomic::Ordering;
    if !server.allow_delete.load(Ordering::Relaxed) {
        return Err(
            "删除功能未开放：需在本产品的设置界面开启「允许通过 MCP 删除种子」".to_string(),
        );
    }
    let ids = normalize_torrent_ids(&arg_vec_i64(&args, "ids"))?;
    let delete_data = args
        .get("deleteData")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    server
        .manager
        .remove_torrents(ids.clone(), delete_data)
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    server.bump();
    tracing::info!("MCP 删除种子 ids={} deleteData={delete_data}", ids.len());
    Ok(json!({ "ids": ids, "deleted": true, "deleteData": delete_data }))
}

// ---------------------------------------------------------------------------
// 只读：会话 / 站点 / 磁盘
// ---------------------------------------------------------------------------

async fn get_free_space(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let mut path = arg_str(&args, "path");
    if path.is_empty() {
        let sess = server
            .manager
            .get_session()
            .await
            .map_err(|e| super::errors::sanitize_manager_err(&e))?;
        if sess.download_dir.is_empty() {
            return Err("未提供 path，且全局下载目录为空".to_string());
        }
        path = sess.download_dir;
    }
    let (free, mut total) = server
        .manager
        .get_free_space(path.clone())
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    // 下载器不提供总容量时用手填值补（qBittorrent 即如此），与 HTTP 接口同口径。
    if total <= 0 {
        if let Some(store) = &server.store {
            let st = store.get();
            total = st.disk_total(st.active_server as usize);
        }
    }
    let mut out = json!({ "path": path, "freeSpace": free, "totalSize": total });
    // qBittorrent 忽略 path（只有全局下载目录的剩余空间），如实说明而不是让它看起来像按目录查的。
    if !arg_str(&args, "path").is_empty() && server.manager.kind().as_str() == Kind::QBITTORRENT {
        out["note"] = json!("qBittorrent 只提供全局下载目录的剩余空间，该结果与传入 path 无关");
    }
    Ok(out)
}

async fn get_session_config(server: Arc<Server>, _args: Value) -> Result<Value, String> {
    let sess = server
        .manager
        .get_session()
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    Ok(json!({
        "version": sess.version,
        "downloadDir": sess.download_dir,
        "incompleteDir": sess.incomplete_dir,
        "incompleteDirEnabled": sess.incomplete_dir_enabled,
        "speedLimitUp": sess.speed_limit_up,
        "speedLimitUpOn": sess.speed_limit_up_on,
        "speedLimitDown": sess.speed_limit_down,
        "speedLimitDownOn": sess.speed_limit_down_on,
        "altSpeedUp": sess.alt_speed_up,
        "altSpeedDown": sess.alt_speed_down,
        "altSpeedEnabled": sess.alt_speed_enabled,
        "peerLimitGlobal": sess.peer_limit_global,
        "peerPort": sess.peer_port,
        "portForwardingEnabled": sess.port_forwarding_enabled,
        "encryption": sess.encryption,
        "downloadQueueEnabled": sess.download_queue_enabled,
        "downloadQueueSize": sess.download_queue_size,
        "seedQueueEnabled": sess.seed_queue_enabled,
        "seedQueueSize": sess.seed_queue_size,
        "blocklistEnabled": sess.blocklist_enabled,
        "blocklistURL": sess.blocklist_url,
        "blocklistSize": sess.blocklist_size,
        "startAdded": sess.start_added,
    }))
}

async fn test_port(server: Arc<Server>, _args: Value) -> Result<Value, String> {
    let open = server
        .manager
        .test_port()
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    Ok(json!({ "open": open }))
}

async fn get_torrent_sites(server: Arc<Server>, _args: Value) -> Result<Value, String> {
    let m = server
        .manager
        .get_torrent_sites()
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    let mut counts: HashMap<String, i64> = HashMap::new();
    let mut by_torrent: HashMap<i64, Vec<String>> = HashMap::new();
    for (id, sites) in &m {
        by_torrent.insert(*id, sites.clone());
        for site in sites {
            *counts.entry(site.clone()).or_insert(0) += 1;
        }
    }
    Ok(json!({ "counts": counts, "byTorrent": by_torrent }))
}

// ---------------------------------------------------------------------------
// 写操作（默认开放）
// ---------------------------------------------------------------------------

async fn verify_torrents(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let ids = normalize_torrent_ids(&arg_vec_i64(&args, "ids"))?;
    server
        .manager
        .verify_torrents(ids.clone())
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    server.bump();
    Ok(json!({ "ids": ids, "action": "verify" }))
}

async fn reannounce_torrents(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let ids = normalize_torrent_ids(&arg_vec_i64(&args, "ids"))?;
    server
        .manager
        .reannounce_torrents(ids.clone())
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    server.bump();
    Ok(json!({ "ids": ids, "action": "reannounce" }))
}

async fn set_torrent_labels(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let ids = normalize_torrent_ids(&arg_vec_i64(&args, "ids"))?;
    let labels = arg_vec_str(&args, "labels");
    let patch = driver::TorrentPatch {
        labels: labels.clone(),
        tracker_list: vec![],
        bandwidth_priority: None,
        download_limited: None,
        download_limit: None,
        upload_limited: None,
        upload_limit: None,
        honors_session_limits: None,
        peer_limit: None,
        seed_ratio_limit: None,
        seed_ratio_mode: None,
        queue_position: None,
        files_wanted: vec![],
        files_unwanted: vec![],
        priority_high: vec![],
        priority_low: vec![],
        priority_normal: vec![],
        seed_idle_mode: None,
        seed_idle_limit_min: None,
    };
    server
        .manager
        .set_torrent(ids.clone(), patch)
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    server.bump();
    Ok(json!({ "ids": ids, "labels": labels }))
}

async fn set_torrent_limits(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let ids = normalize_torrent_ids(&arg_vec_i64(&args, "ids"))?;
    let upload_limit = arg_opt_i64(&args, "uploadLimit");
    let download_limit = arg_opt_i64(&args, "downloadLimit");
    let upload_limited = arg_opt_bool(&args, "uploadLimited");
    let download_limited = arg_opt_bool(&args, "downloadLimited");
    let honors = arg_opt_bool(&args, "honorsSessionLimits");
    if upload_limit.is_none()
        && download_limit.is_none()
        && upload_limited.is_none()
        && download_limited.is_none()
        && honors.is_none()
    {
        return Err("至少提供一项要修改的限速字段".to_string());
    }
    let payload = driver::TorrentPatch {
        labels: vec![],
        tracker_list: vec![],
        bandwidth_priority: None,
        download_limited,
        download_limit,
        upload_limited,
        upload_limit,
        honors_session_limits: honors,
        peer_limit: None,
        seed_ratio_limit: None,
        seed_ratio_mode: None,
        queue_position: None,
        files_wanted: vec![],
        files_unwanted: vec![],
        priority_high: vec![],
        priority_low: vec![],
        priority_normal: vec![],
        seed_idle_mode: None,
        seed_idle_limit_min: None,
    };
    server
        .manager
        .set_torrent(ids.clone(), payload)
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    server.bump();
    Ok(json!({ "ids": ids, "action": "set-limits" }))
}

async fn queue_move(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let ids = normalize_torrent_ids(&arg_vec_i64(&args, "ids"))?;
    let dir = arg_str(&args, "direction").to_lowercase();
    match dir.as_str() {
        "top" | "up" | "down" | "bottom" => {}
        _ => {
            return Err(format!(
                "direction 无效: {:?}，可选 top/up/down/bottom",
                arg_str(&args, "direction")
            ))
        }
    }
    server
        .manager
        .queue_move(ids.clone(), dir.clone())
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    server.bump();
    Ok(json!({ "ids": ids, "direction": dir }))
}

async fn update_blocklist(server: Arc<Server>, _args: Value) -> Result<Value, String> {
    let n = server
        .manager
        .update_blocklist()
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    Ok(json!({ "ruleCount": n }))
}

// ---------------------------------------------------------------------------
// 会话配置写入
// ---------------------------------------------------------------------------

fn set_session_schema() -> Value {
    schema(
        &[
            ("downloadDir", str_prop("全局下载目录（仅影响之后新添加的种子；已有种子移动目录请用 move_torrents）")),
            ("incompleteDir", str_prop("未完成任务临时目录（需 incompleteDirEnabled=true 才生效）")),
            ("incompleteDirEnabled", bool_prop("是否启用未完成临时目录")),
            ("renamePartialFiles", bool_prop("未完成的文件是否追加 .part 后缀")),
            ("startAdded", bool_prop("新种子添加后是否自动开始")),
            ("trashOriginalTorrent", bool_prop("添加后是否删除原始 .torrent 文件")),
            ("speedLimitUp", int_prop("全局上传限速（KB/s），需 speedLimitUpOn=true 生效")),
            ("speedLimitUpOn", bool_prop("是否启用全局上传限速")),
            ("speedLimitDown", int_prop("全局下载限速（KB/s），需 speedLimitDownOn=true 生效")),
            ("speedLimitDownOn", bool_prop("是否启用全局下载限速")),
            ("altSpeedUp", int_prop("备用限速上传（KB/s）")),
            ("altSpeedDown", int_prop("备用限速下载（KB/s）")),
            ("altSpeedEnabled", bool_prop("是否启用备用限速（乌龟模式）")),
            ("altSpeedTimeEnabled", bool_prop("是否按时间段自动切换备用限速")),
            ("altSpeedTimeBegin", int_prop("备用限速开始时间（午夜起分钟数 0-1439）")),
            ("altSpeedTimeEnd", int_prop("备用限速结束时间（午夜起分钟数 0-1439）")),
            ("altSpeedTimeDay", int_prop("备用限速生效日（位掩码，全部为 127）")),
            ("downloadQueueEnabled", bool_prop("是否限制同时下载数")),
            ("downloadQueueSize", int_prop("最大同时下载数")),
            ("seedQueueEnabled", bool_prop("是否限制同时做种数")),
            ("seedQueueSize", int_prop("最大同时做种数")),
            ("queueStalledEnabled", bool_prop("是否把长时间无流量的种子视为停滞（不计入队列）")),
            ("queueStalledMinutes", int_prop("判定停滞的空闲分钟数")),
            ("peerLimitGlobal", int_prop("全局最大 Peer 数")),
            ("peerLimitPerTorrent", int_prop("单个种子最大 Peer 数")),
            ("peerPort", int_prop("Peer 监听端口（1-65535）")),
            ("peerPortRandomOnStart", bool_prop("启动时是否随机选择端口")),
            ("portForwardingEnabled", bool_prop("是否启用 UPnP / NAT-PMP 端口转发")),
            ("pexEnabled", bool_prop("是否启用 PEX（私有种子无效）")),
            ("dhtEnabled", bool_prop("是否启用 DHT（私有种子无效）")),
            ("lpdEnabled", bool_prop("是否启用本地 Peer 发现（私有种子无效）")),
            ("utpEnabled", bool_prop("是否启用 uTP")),
            ("encryption", str_prop("加密策略：required / preferred / tolerated")),
            ("seedRatioLimit", json!({ "type": "number", "description": "全局做种分享率上限，需 seedRatioLimited=true 生效" })),
            ("seedRatioLimited", bool_prop("是否启用全局做种分享率上限")),
            ("idleSeedingLimit", int_prop("做种空闲多少分钟后自动停止，需 idleSeedingLimitEnabled=true 生效")),
            ("idleSeedingLimitEnabled", bool_prop("是否启用做种空闲停止")),
            ("blocklistEnabled", bool_prop("是否启用黑名单")),
            ("blocklistURL", str_prop("黑名单规则文件地址")),
            ("cacheSizeMB", int_prop("磁盘缓存大小（MB）")),
        ],
        &[],
    )
}

async fn set_session_config(server: Arc<Server>, args: Value) -> Result<Value, String> {
    let mut payload = driver::SessionPatch {
        download_dir: arg_opt_str(&args, "downloadDir"),
        incomplete_dir: arg_opt_str(&args, "incompleteDir"),
        incomplete_dir_enabled: arg_opt_bool(&args, "incompleteDirEnabled"),
        rename_partial_files: arg_opt_bool(&args, "renamePartialFiles"),
        start_added: arg_opt_bool(&args, "startAdded"),
        trash_original_torrent_files: arg_opt_bool(&args, "trashOriginalTorrent"),
        speed_limit_up: arg_opt_i64(&args, "speedLimitUp"),
        speed_limit_up_on: arg_opt_bool(&args, "speedLimitUpOn"),
        speed_limit_down: arg_opt_i64(&args, "speedLimitDown"),
        speed_limit_down_on: arg_opt_bool(&args, "speedLimitDownOn"),
        alt_speed_up: arg_opt_i64(&args, "altSpeedUp"),
        alt_speed_down: arg_opt_i64(&args, "altSpeedDown"),
        alt_speed_enabled: arg_opt_bool(&args, "altSpeedEnabled"),
        alt_speed_time_enabled: arg_opt_bool(&args, "altSpeedTimeEnabled"),
        alt_speed_time_begin: arg_opt_i64(&args, "altSpeedTimeBegin"),
        alt_speed_time_end: arg_opt_i64(&args, "altSpeedTimeEnd"),
        alt_speed_time_day: arg_opt_i64(&args, "altSpeedTimeDay"),
        download_queue_enabled: arg_opt_bool(&args, "downloadQueueEnabled"),
        download_queue_size: arg_opt_i64(&args, "downloadQueueSize"),
        seed_queue_enabled: arg_opt_bool(&args, "seedQueueEnabled"),
        seed_queue_size: arg_opt_i64(&args, "seedQueueSize"),
        queue_stalled_enabled: arg_opt_bool(&args, "queueStalledEnabled"),
        queue_stalled_minutes: arg_opt_i64(&args, "queueStalledMinutes"),
        peer_limit_global: arg_opt_i64(&args, "peerLimitGlobal"),
        peer_limit_per_torrent: arg_opt_i64(&args, "peerLimitPerTorrent"),
        peer_port: arg_opt_i64(&args, "peerPort"),
        peer_port_random_on_start: arg_opt_bool(&args, "peerPortRandomOnStart"),
        port_forwarding_enabled: arg_opt_bool(&args, "portForwardingEnabled"),
        pex_enabled: arg_opt_bool(&args, "pexEnabled"),
        dht_enabled: arg_opt_bool(&args, "dhtEnabled"),
        lpd_enabled: arg_opt_bool(&args, "lpdEnabled"),
        utp_enabled: arg_opt_bool(&args, "utpEnabled"),
        encryption: None,
        seed_ratio_limit: args
            .get("seedRatioLimit")
            .and_then(Value::as_f64)
            .map(|v| v as f64),
        seed_ratio_limited: arg_opt_bool(&args, "seedRatioLimited"),
        idle_seeding_limit: arg_opt_i64(&args, "idleSeedingLimit"),
        idle_seeding_limit_enabled: arg_opt_bool(&args, "idleSeedingLimitEnabled"),
        blocklist_enabled: arg_opt_bool(&args, "blocklistEnabled"),
        blocklist_url: arg_opt_str(&args, "blocklistURL"),
        cache_size_mb: arg_opt_i64(&args, "cacheSizeMB"),
        script_torrent_added_enabled: None,
        script_torrent_added_filename: None,
        script_torrent_done_enabled: None,
        script_torrent_done_filename: None,
        script_torrent_done_seeding_enabled: None,
        script_torrent_done_seeding_filename: None,
        default_trackers: vec![],
        qb: None,
    };

    let encryption = arg_str(&args, "encryption");
    if !encryption.is_empty() {
        let enc = encryption.to_lowercase();
        match enc.as_str() {
            "required" | "preferred" | "tolerated" => payload.encryption = Some(enc),
            _ => {
                return Err(format!(
                    "encryption 无效: {encryption:?}，可选 required/preferred/tolerated"
                ))
            }
        }
    }
    if let Some(port) = payload.peer_port {
        if port < 1 || port > 65535 {
            return Err("peerPort 必须在 1-65535 之间".to_string());
        }
    }
    // 数值范围校验：负值/越界值不得透传给下载器（与 encryption/peerPort 同口径）。
    // 区间依据工具 schema 自述：时间为午夜起分钟数 0-1439；星期位掩码 0-127；
    // 队列/Peer/限速/缓存等计数与容量均非负，上限留足合理余量。
    let range_checks: [(&str, Option<i64>, i64, i64); 14] = [
        ("altSpeedTimeBegin", payload.alt_speed_time_begin, 0, 1439),
        ("altSpeedTimeEnd", payload.alt_speed_time_end, 0, 1439),
        ("altSpeedTimeDay", payload.alt_speed_time_day, 0, 127),
        ("downloadQueueSize", payload.download_queue_size, 0, MAX_QUEUE_SIZE),
        ("seedQueueSize", payload.seed_queue_size, 0, MAX_QUEUE_SIZE),
        ("peerLimitGlobal", payload.peer_limit_global, 0, MAX_PEER_LIMIT),
        (
            "peerLimitPerTorrent",
            payload.peer_limit_per_torrent,
            0,
            MAX_PEER_LIMIT,
        ),
        ("speedLimitUp", payload.speed_limit_up, 0, MAX_SPEED_KBPS),
        ("speedLimitDown", payload.speed_limit_down, 0, MAX_SPEED_KBPS),
        ("altSpeedUp", payload.alt_speed_up, 0, MAX_SPEED_KBPS),
        ("altSpeedDown", payload.alt_speed_down, 0, MAX_SPEED_KBPS),
        (
            "queueStalledMinutes",
            payload.queue_stalled_minutes,
            0,
            MAX_STALLED_MINUTES,
        ),
        ("idleSeedingLimit", payload.idle_seeding_limit, 0, MAX_IDLE_MINUTES),
        ("cacheSizeMB", payload.cache_size_mb, 0, MAX_CACHE_MB),
    ];
    for (name, v, min, max) in range_checks {
        bounded_int(name, v, min, max)?;
    }
    if let Some(ratio) = payload.seed_ratio_limit {
        if ratio < 0.0 || ratio > MAX_SEED_RATIO {
            return Err(format!("seedRatioLimit 必须在 0-{} 之间", MAX_SEED_RATIO));
        }
    }
    if !session_field_set(&args) {
        return Err("至少提供一项要修改的配置".to_string());
    }
    server
        .manager
        .set_session(payload)
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    server.bump();
    Ok(json!({ "updated": true }))
}

/// 会话配置数值校验上限（宽松余量，防止非法负值/越界值透传给下载器）。
const MAX_QUEUE_SIZE: i64 = 10_000;
const MAX_PEER_LIMIT: i64 = 100_000;
const MAX_SPEED_KBPS: i64 = 1_000_000;
const MAX_STALLED_MINUTES: i64 = 1_000_000;
const MAX_IDLE_MINUTES: i64 = 1_000_000;
const MAX_CACHE_MB: i64 = 1_048_576;
const MAX_SEED_RATIO: f64 = 10_000.0;

/// 校验可选整型字段是否落在 [min, max] 内；字段为 `None` 时跳过。
/// 返回参数错误提示，`Ok(())` 表示通过。
fn bounded_int(name: &str, v: Option<i64>, min: i64, max: i64) -> Result<(), String> {
    match v {
        Some(v) if v < min || v > max => Err(format!("{name} 必须在 {min}-{max} 之间")),
        _ => Ok(()),
    }
}

/// 入参里是否有任一字段提供了非零值（指针非 nil / 字符串非空）。
fn session_field_set(args: &Value) -> bool {
    let str_keys = [
        "downloadDir",
        "incompleteDir",
        "trashOriginalTorrent",
        "blocklistURL",
        "encryption",
    ];
    for k in str_keys {
        if !arg_str(&args, k).is_empty() {
            return true;
        }
    }
    let opt_keys = [
        "incompleteDirEnabled",
        "renamePartialFiles",
        "startAdded",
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
    ];
    for k in opt_keys {
        if args.get(k).is_some() {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// 高危操作（需 allowDangerous）
// ---------------------------------------------------------------------------

fn require_dangerous(server: &Server) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    if !server.allow_dangerous.load(Ordering::Relaxed) {
        return Err(
            "高危操作未开放：需在本产品的设置界面开启「允许通过 MCP 执行高危操作」".to_string(),
        );
    }
    Ok(())
}

async fn move_torrents(server: Arc<Server>, args: Value) -> Result<Value, String> {
    require_dangerous(&server)?;
    let ids = normalize_torrent_ids(&arg_vec_i64(&args, "ids"))?;
    let location = arg_str(&args, "location");
    if location.is_empty() {
        return Err("缺少 location".to_string());
    }
    let r#move = arg_opt_bool(&args, "move").unwrap_or(true);
    let mut failed: Vec<i64> = Vec::new();
    for &id in &ids {
        if let Err(e) = server
            .manager
            .set_torrent_location(id, location.clone(), r#move)
            .await
        {
            tracing::warn!("MCP 移动种子失败 id={id} err={e}");
            failed.push(id);
        }
    }
    server.bump();
    tracing::info!(
        "MCP 移动种子 ids={} location={} move={} failed={}",
        ids.len(),
        location,
        r#move,
        failed.len()
    );
    let mut out = json!({
        "ids": ids,
        "location": location,
        "move": r#move,
        "failed": failed,
    });
    if !failed.is_empty() {
        out["note"] = json!("部分种子移动失败，见 failed 列表");
    }
    Ok(out)
}

async fn rename_file(server: Arc<Server>, args: Value) -> Result<Value, String> {
    require_dangerous(&server)?;
    let id = arg_i64(&args, "id");
    if id <= 0 {
        return Err("种子 ID 必须为正整数".to_string());
    }
    let path = arg_str(&args, "path");
    let name = arg_str(&args, "name");
    if name.is_empty() || name.contains('/') || name.contains('\\') {
        return Err("name 不能为空且不能包含路径分隔符".to_string());
    }
    server
        .manager
        .rename_file(id, path.clone(), name.clone())
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    server.bump();
    tracing::info!("MCP 重命名种子文件 id={id} path={path} name={name}");
    Ok(json!({ "id": id, "path": path, "name": name }))
}

async fn execute_seed_policy(server: Arc<Server>, _args: Value) -> Result<Value, String> {
    require_dangerous(&server)?;
    let enforced = server
        .store
        .as_ref()
        .map(|s| s.get().seed_policy_guard.enforce)
        .unwrap_or(false);
    let Some(policy) = &server.policy else {
        return Err("做种策略服务不可用".to_string());
    };
    // 注：策略服务内部聚合的错误不在此按下载器连接失败收敛，保留原提示并脱敏。
    let result = policy
        .tick()
        .await
        .map_err(|e| rpc::sanitize_client_msg(&e.to_string()))?;
    tracing::info!("MCP 执行做种策略 enforced={enforced} result={result:?}");
    let mut out = json!({ "enforced": enforced, "result": result });
    if !enforced {
        out["note"] = json!("做种策略保护栏未开启，本轮仅评估并刷新待办清单，未执行任何动作");
    } else if result.deleted > 0 {
        out["note"] = json!("本轮已按规则删除种子（含按规则配置的删数据），详情见执行记录");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Transmission RPC 通用透传
// ---------------------------------------------------------------------------

/// 只读方法：免开关直接可用。
const TRANSMISSION_READ_METHODS: &[&str] = &[
    "torrent-get",
    "session-get",
    "session-stats",
    "free-space",
    "port-test",
    "group-get",
];

/// 写方法：需 allowDangerous 高危开关。
const TRANSMISSION_WRITE_METHODS: &[&str] = &[
    "torrent-add",
    "torrent-set",
    "torrent-start",
    "torrent-start-now",
    "torrent-stop",
    "torrent-remove",
    "torrent-reannounce",
    "torrent-verify",
    "torrent-set-location",
    "torrent-rename-path",
    "session-set",
    "group-set",
    "blocklist-update",
    "queue-move-top",
    "queue-move-up",
    "queue-move-down",
    "queue-move-bottom",
];

/// session-set 中可在宿主机执行任意命令的脚本类键，透传时屏蔽。
const SESSION_SET_BLOCKED_KEYS: &[&str] = &[
    "script-torrent-added-filename",
    "script-torrent-done-filename",
    "script-torrent-done-seeding-filename",
];

/// 对透传的 torrent-add 做与 add_torrent 同口径的校验。
fn validate_torrent_add_args(args: &Map<String, Value>) -> Result<(), String> {
    let Some(raw) = args.get("filename") else {
        return Ok(());
    };
    let Some(link) = raw.as_str() else {
        return Err("torrent-add 的 filename 必须是字符串".to_string());
    };
    if !rpc::valid_torrent_link(link) {
        return Err("torrent-add 的 filename 仅支持 http(s) 链接或磁力链接（本地路径请用 add_torrent 的 path 参数，受文件白名单限制）".to_string());
    }
    Ok(())
}

/// 返回用于日志的脱敏副本，避免透传参数中的凭据进入日志。
fn redact_sensitive_fields(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, item) in map {
                let normalized = key
                    .replace('-', "")
                    .replace('_', "")
                    .to_lowercase();
                let sensitive = ["password", "passwd", "token", "secret", "authorization", "cookie", "apikey", "credential"]
                    .iter()
                    .any(|s| normalized.contains(*s));
                if sensitive {
                    out.insert(key.clone(), json!("[已脱敏]"));
                } else {
                    out.insert(key.clone(), redact_sensitive_fields(item));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact_sensitive_fields).collect()),
        other => other.clone(),
    }
}

/// 递归裁剪对 AI 决策无意义的大字段（torrent-get 的 pieces 为 base64 块位图）。
fn sanitize_rpc_result(v: Value) -> Value {
    match v {
        Value::Object(mut map) => {
            for (k, val) in map.iter_mut() {
                if k == "pieces" {
                    *val = json!("<base64 块位图已省略>");
                    continue;
                }
                *val = sanitize_rpc_result(val.clone());
            }
            Value::Object(map)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sanitize_rpc_result).collect()),
        other => other,
    }
}

async fn transmission_api_request(
    server: Arc<Server>,
    args: Value,
) -> Result<Value, String> {
    let kind = server.manager.kind();
    if kind.as_str() != Kind::TRANSMISSION {
        return Err(format!(
            "原始 RPC 透传仅支持 Transmission，当前连接的是 {}",
            kind.label()
        ));
    }
    let raw_method = arg_str(&args, "method");
    let method = raw_method.to_lowercase();
    if method.is_empty() {
        return Err("缺少 method".to_string());
    }
    if method == "session-close" {
        return Err("session-close 属敏感操作（关停 Transmission 会话），已永久屏蔽".to_string());
    }
    let args_map = match args.get("args") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    let is_read = TRANSMISSION_READ_METHODS.contains(&method.as_str());
    let is_write = TRANSMISSION_WRITE_METHODS.contains(&method.as_str());
    if !is_read && !is_write {
        return Err(format!(
            "不支持的 RPC 方法: {raw_method:?}（仅允许官方白名单方法，详见工具描述）"
        ));
    }
    if is_write {
        require_dangerous(&server)?;
        if method == "session-set" {
            for k in args_map.keys() {
                // RPC 规范用连字符，但客户端常按下划线提交，两种写法都要挡住。
                let norm = k.replace('_', "-").to_lowercase();
                if SESSION_SET_BLOCKED_KEYS.contains(&norm.as_str()) {
                    return Err(format!(
                        "session-set 的 {k:?} 属敏感配置（可在宿主机执行脚本），已屏蔽"
                    ));
                }
            }
        }
        if method == "torrent-add" {
            validate_torrent_add_args(&args_map)?;
        }
    }

    let out = server
        .manager
        .raw_call(&method, args_map.clone())
        .await
        .map_err(|e| super::errors::sanitize_manager_err(&e))?;
    if !is_read {
        let redacted = redact_sensitive_fields(&Value::Object(args_map.clone()));
        tracing::info!("MCP 透传 RPC 写操作 method={method} args={redacted}");
        server.bump();
    }
    Ok(json!({
        "method": method,
        "result": sanitize_rpc_result(Value::Object(out)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcpserver::pt_tools::filter_ledger_rows;
    use crate::models::tracker::classify_tracker_stat;
    use crate::models::{Torrent, TrackerStat};
    use crate::pt::types::TorrentRef;

    #[test]
    fn normalize_ids_validates_and_dedupes() {
        assert!(normalize_torrent_ids(&[]).is_err());
        let big: Vec<i64> = (1..=101).collect();
        assert!(normalize_torrent_ids(&big).is_err());
        assert!(normalize_torrent_ids(&[0]).is_err());
        assert_eq!(normalize_torrent_ids(&[1, 1, 2]).unwrap(), vec![1, 2]);
    }

    #[test]
    fn status_text_maps_codes() {
        assert_eq!(status_text(0), "stopped");
        assert_eq!(status_text(4), "downloading");
        assert_eq!(status_text(6), "seeding");
        assert_eq!(status_text(99), "");
    }

    #[test]
    fn preview_reports_missing_and_size() {
        let torrents = vec![
            Torrent {
                id: 10,
                name: "a".into(),
                total_size: 100,
                ..Default::default()
            },
            Torrent {
                id: 11,
                name: "b".into(),
                total_size: 250,
                ..Default::default()
            },
        ];
        let v = build_preview(&torrents, &[10, 99], "remove", false);
        assert_eq!(v["matched"], 1);
        assert_eq!(v["missingIDs"][0], 99);
        assert_eq!(v["totalSizeBytes"], 100);
    }

    #[test]
    fn classify_tracker_stat_states() {
        let mut ok = TrackerStat::default();
        ok.last_announce_succeeded = true;
        assert_eq!(classify_tracker_stat(&ok), "ok");

        let mut rejected = TrackerStat::default();
        rejected.announce_state = 1;
        rejected.last_announce_result = "Whitelist rejected".into();
        assert_eq!(classify_tracker_stat(&rejected), "rejected");

        let mut torrent = TrackerStat::default();
        torrent.announce_state = 1;
        torrent.last_announce_result = "unregistered torrent".into();
        assert_eq!(classify_tracker_stat(&torrent), "torrent");

        let mut tracker = TrackerStat::default();
        tracker.announce_state = 1;
        tracker.last_announce_result = "connection refused".into();
        assert_eq!(classify_tracker_stat(&tracker), "tracker");
    }

    #[test]
    fn contains_ignore_case_ascii_and_unicode() {
        // 空 needle 恒为命中。
        assert!(contains_ignore_case("Any Name", ""));
        // ASCII 大小写不敏感。
        assert!(contains_ignore_case("My.Movie.2025.1080p", "movie"));
        assert!(contains_ignore_case("MAGNET:?XT=URN", "magnet:?xt=urn"));
        assert!(contains_ignore_case("tracker.m-team.cc", "m-team"));
        assert!(!contains_ignore_case("short", "longer-needle"));
        // 非 ASCII 走 Unicode 回退，语义与 to_lowercase().contains 一致。
        assert!(contains_ignore_case("夺宝奇兵 国语版", "国语"));
        assert!(contains_ignore_case("ÉLITE Mission", "élite"));
        assert!(!contains_ignore_case("夺宝奇兵", "国语"));
        // 混合 ASCII/Unicode：haystack 含非 ASCII 时整体回落回退路径，ASCII 子串仍命中。
        assert!(contains_ignore_case("Movie 夺宝奇兵", "movie"));
        // ASCII haystack + 非 ASCII needle 走回退路径，不命中。
        assert!(!contains_ignore_case("hello world", "élite"));
        // 完全相等即命中。
        assert!(contains_ignore_case("QBit", "qbit"));
    }

    #[test]
    fn redact_masks_sensitive_fields() {
        let v = json!({
            "token": "abc",
            "name": "n",
            "nested": { "password": "p" },
            "arr": [{ "cookie": "c" }],
        });
        let out = redact_sensitive_fields(&v);
        assert_eq!(out["token"], json!("[已脱敏]"));
        assert_eq!(out["nested"]["password"], json!("[已脱敏]"));
        assert_eq!(out["arr"][0]["cookie"], json!("[已脱敏]"));
        assert_eq!(out["name"], json!("n"));
    }

    #[test]
    fn filter_ledger_rows_filters_by_state_and_site() {
        let rows = vec![
            TorrentRef {
                hash: "h1".into(),
                site: "M-Team".into(),
                idle_days: 10,
                invalid_seed: false,
                has_contract: false,
                ..Default::default()
            },
            TorrentRef {
                hash: "h2".into(),
                site: "PTer".into(),
                idle_days: 1,
                invalid_seed: true,
                has_contract: false,
                ..Default::default()
            },
            TorrentRef {
                hash: "h3".into(),
                site: "u2".into(),
                idle_days: 0,
                invalid_seed: false,
                has_contract: true,
                ..Default::default()
            },
        ];
        let idle = filter_ledger_rows(&rows, "idle", "").unwrap();
        assert_eq!(idle.len(), 1);
        let invalid = filter_ledger_rows(&rows, "invalid", "pter").unwrap();
        assert_eq!(invalid.len(), 1);
        let contract = filter_ledger_rows(&rows, "contract", "").unwrap();
        assert_eq!(contract.len(), 1);
        assert!(filter_ledger_rows(&rows, "bad", "").is_err());
    }

    #[test]
    fn bounded_int_bounds() {
        assert!(bounded_int("altSpeedTimeBegin", Some(1439), 0, 1439).is_ok());
        assert!(bounded_int("altSpeedTimeDay", Some(127), 0, 127).is_ok());
        assert!(bounded_int("altSpeedTimeBegin", None, 0, 1439).is_ok());
        assert!(bounded_int("altSpeedTimeBegin", Some(-1), 0, 1439).is_err());
        assert!(bounded_int("altSpeedTimeBegin", Some(1440), 0, 1439).is_err());
        let err = bounded_int("cacheSizeMB", Some(-1), 0, MAX_CACHE_MB).unwrap_err();
        assert!(err.contains("cacheSizeMB"));
    }

    #[test]
    fn active_error_excludes_paused_tracker_error() {
        use crate::models::tracker::active_error;
        // 暂停种子的 tracker 级错误（1/2）不算活动错误；本地硬错误（3）仍算。
        let paused_tracker = Torrent { status: 0, error: 2, ..Default::default() };
        assert!(!active_error(&paused_tracker));
        let paused_hard = Torrent { status: 0, error: 3, ..Default::default() };
        assert!(active_error(&paused_hard));
        let running_tracker = Torrent { status: 6, error: 2, ..Default::default() };
        assert!(active_error(&running_tracker));
        let no_error = Torrent { status: 6, error: 0, ..Default::default() };
        assert!(!active_error(&no_error));
    }

    #[test]
    fn torrent_brief_serializes_known_keys_and_envelope_paging() {
        let t = Torrent {
            id: 7,
            name: "Movie".into(),
            hash_string: "abc".into(),
            status: 6,
            percent_done: 0.5,
            total_size: 1024,
            left_until_done: 10,
            rate_download: 1,
            rate_upload: 2,
            uploaded_ever: 2048,
            upload_ratio: 1.5,
            seconds_seeding: 3600,
            eta: -1,
            is_finished: false,
            is_stalled: false,
            is_private: true,
            error: 0,
            error_string: String::new(),
            labels: vec!["label".into()],
            queue_position: 1,
            download_dir: "/data".into(),
            added_date: 100,
            done_date: 0,
            ..Default::default()
        };
        let brief = torrent_brief(&t);
        let v = serde_json::to_value(&brief).unwrap();
        let mut keys: Vec<&str> = v
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        let mut want = vec![
                "id",
                "name",
                "hash",
                "status",
                "percentDone",
                "totalSize",
                "leftUntilDone",
                "rateDownload",
                "rateUpload",
                "uploadedEver",
                "uploadRatio",
                "secondsSeeding",
                "eta",
                "isFinished",
                "isStalled",
                "isPrivate",
                "error",
                "errorString",
                "labels",
                "queuePosition",
                "downloadDir",
                "site",
                "addedDate",
                "doneDate",
        ];
        want.sort_unstable();
        assert_eq!(keys, want);
        // 无 tracker 时 site 为空串，不输出 null。
        assert_eq!(v["site"], json!(""));

        // 末页：nextOffset / note 省略。
        let last = ListTorrentsOut {
            total: 1,
            offset: 0,
            returned: 1,
            torrents: vec![brief],
            next_offset: None,
            note: None,
        };
        let lv = serde_json::to_value(&last).unwrap();
        assert!(lv.get("nextOffset").is_none());
        assert!(lv.get("note").is_none());

        // 非末页：两个字段都出现。
        let more = ListTorrentsOut {
            total: 5,
            offset: 0,
            returned: 1,
            torrents: vec![],
            next_offset: Some(1),
            note: Some("n".into()),
        };
        let mv = serde_json::to_value(&more).unwrap();
        assert_eq!(mv["nextOffset"], 1);
        assert_eq!(mv["note"], json!("n"));
    }
}
