//! 偏好默认值：对齐 qBittorrent 5.3.1 的原生偏好键与出厂默认。
//!
//! 与 Go 原版 `internal/qbmock/prefs.go` 一一对应；`setPreferences` 只认
//! 这里列出的键，未知键静默忽略（与真实 qBittorrent 行为一致）。

use serde_json::{Map, Value};
use std::collections::HashSet;

/// qBittorrent 出厂的内置 Tracker 列表（截取常用项）
pub const DEFAULT_TRACKERS: &str = concat!(
    "http://tracker.openbittorrent.com:80/announce\n",
    "udp://tracker.openbittorrent.com:80/announce\n",
    "udp://tracker.opentrackr.org:1337/announce\n",
    "udp://open.tracker.cl:1337/announce\n",
    "udp://9.rarbg.com:2810/announce"
);

/// qBittorrent 出厂的智能剧集过滤规则
pub const DEFAULT_SMART_EPISODE_FILTERS: &str = concat!(
    "s(\\d+)e(\\d+)\n",
    "(\\d+)x(\\d+)\n",
    "date.*(\\d{4}).*?(\\d{2}).*?(\\d{2})"
);

/// 构建一份全新的默认偏好表（api_key 回填到 `web_ui_api_key`，
/// 与真实实例把当前 API 密钥回报给界面的行为一致）。
/// legacy4=true 时模拟 4.x 的旧键名。
pub fn default_prefs(api_key: &str, legacy4: bool) -> Map<String, Value> {
    let mut m = Map::new();
    let put = |m: &mut Map<String, Value>, k: &str, v: Value| {
        m.insert(k.to_string(), v);
    };

    // ---- 行为 ----
    put(&mut m, "confirm_torrent_deletion", Value::Bool(false));
    put(&mut m, "confirm_torrent_recheck", Value::Bool(false));
    put(&mut m, "confirm_remove_all_tags", Value::Bool(true));
    put(
        &mut m,
        "confirm_remove_tracker_from_all_torrents",
        Value::Bool(true),
    );
    put(&mut m, "recheck_completed_torrents", Value::Bool(false));
    put(&mut m, "performance_warning", Value::Bool(true));
    put(&mut m, "status_bar_external_ip", Value::Bool(false));
    put(&mut m, "store_search_jobs", Value::Bool(false));
    put(&mut m, "store_search_job_results", Value::Bool(false));
    put(&mut m, "file_log_enabled", Value::Bool(false));
    put(
        &mut m,
        "file_log_path",
        Value::String("/config/qbittorrent/logs".to_string()),
    );
    put(&mut m, "file_log_backup_enabled", Value::Bool(true));
    put(&mut m, "file_log_max_size", Value::from(65));
    put(&mut m, "file_log_delete_old", Value::Bool(false));
    put(&mut m, "file_log_age", Value::from(1));
    put(&mut m, "file_log_age_type", Value::from(0));

    // ---- 下载 ----
    put(
        &mut m,
        "torrent_content_layout",
        Value::String("Original".to_string()),
    );
    put(
        &mut m,
        "torrent_stop_condition",
        Value::String("None".to_string()),
    );
    put(&mut m, "add_to_top_of_queue", Value::Bool(true));
    put(&mut m, "add_stopped_enabled", Value::Bool(false));
    put(&mut m, "merge_trackers", Value::Bool(false));
    put(&mut m, "auto_delete_mode", Value::from(0));
    put(&mut m, "preallocate_all", Value::Bool(false));
    put(&mut m, "incomplete_files_ext", Value::Bool(false));
    put(&mut m, "use_unwanted_folder", Value::Bool(true));
    put(&mut m, "auto_tmm_enabled", Value::Bool(true));
    put(
        &mut m,
        "torrent_changed_tmm_enabled",
        Value::Bool(false),
    );
    put(
        &mut m,
        "save_path_changed_tmm_enabled",
        Value::Bool(true),
    );
    put(
        &mut m,
        "category_changed_tmm_enabled",
        Value::Bool(true),
    );
    put(
        &mut m,
        "use_category_paths_in_manual_mode",
        Value::Bool(false),
    );
    put(&mut m, "save_path", Value::String("/downloads".to_string()));
    put(&mut m, "temp_path_enabled", Value::Bool(false));
    put(
        &mut m,
        "temp_path",
        Value::String("/downloads/.incomplete".to_string()),
    );
    put(
        &mut m,
        "torrent_files_backup_enabled",
        Value::Bool(false),
    );
    put(&mut m, "torrent_files_backup_dir", Value::String(String::new()));
    put(
        &mut m,
        "torrent_files_finished_backup_dir_enabled",
        Value::Bool(false),
    );
    put(
        &mut m,
        "torrent_files_finished_backup_dir",
        Value::String(String::new()),
    );
    put(
        &mut m,
        "remove_torrent_file_backup",
        Value::Bool(false),
    );
    put(
        &mut m,
        "excluded_file_names_enabled",
        Value::Bool(false),
    );
    put(&mut m, "excluded_file_names", Value::String(String::new()));
    put(&mut m, "mail_notification_enabled", Value::Bool(false));
    put(
        &mut m,
        "mail_notification_sender",
        Value::String(String::new()),
    );
    put(
        &mut m,
        "mail_notification_email",
        Value::String(String::new()),
    );
    put(
        &mut m,
        "mail_notification_smtp",
        Value::String("smtp.changeme.com".to_string()),
    );
    put(
        &mut m,
        "mail_notification_encryption_type",
        Value::String("SMTPS".to_string()),
    );
    put(
        &mut m,
        "mail_notification_auth_enabled",
        Value::Bool(false),
    );
    put(
        &mut m,
        "mail_notification_username",
        Value::String(String::new()),
    );
    put(
        &mut m,
        "mail_notification_password",
        Value::String(String::new()),
    );
    put(
        &mut m,
        "autorun_on_torrent_added_enabled",
        Value::Bool(false),
    );
    put(
        &mut m,
        "autorun_on_torrent_added_program",
        Value::String(String::new()),
    );
    put(&mut m, "autorun_enabled", Value::Bool(false));
    put(&mut m, "autorun_program", Value::String(String::new()));

    // ---- 连接 ----
    put(&mut m, "bittorrent_protocol", Value::from(0));
    put(&mut m, "listen_port", Value::from(6881));
    put(&mut m, "upnp", Value::Bool(true));
    put(&mut m, "max_connec", Value::from(500));
    put(&mut m, "max_connec_per_torrent", Value::from(100));
    put(&mut m, "max_uploads", Value::from(20));
    put(&mut m, "max_uploads_per_torrent", Value::from(4));
    put(&mut m, "i2p_enabled", Value::Bool(false));
    put(
        &mut m,
        "i2p_address",
        Value::String("127.0.0.1".to_string()),
    );
    put(&mut m, "i2p_port", Value::from(7656));
    put(&mut m, "i2p_mixed_mode", Value::Bool(false));
    put(&mut m, "i2p_pex_enabled", Value::Bool(true));
    put(&mut m, "i2p_inbound_quantity", Value::from(2));
    put(&mut m, "i2p_outbound_quantity", Value::from(2));
    put(&mut m, "i2p_inbound_length", Value::from(3));
    put(&mut m, "i2p_outbound_length", Value::from(3));
    put(
        &mut m,
        "i2p_inbound_length_variance",
        Value::from(0),
    );
    put(
        &mut m,
        "i2p_outbound_length_variance",
        Value::from(0),
    );
    put(&mut m, "proxy_type", Value::String("None".to_string()));
    put(&mut m, "proxy_ip", Value::String(String::new()));
    put(&mut m, "proxy_port", Value::from(8080));
    put(&mut m, "proxy_auth_enabled", Value::Bool(false));
    put(&mut m, "proxy_username", Value::String(String::new()));
    put(&mut m, "proxy_password", Value::String(String::new()));
    put(&mut m, "proxy_hostname_lookup", Value::Bool(false));
    put(&mut m, "proxy_bittorrent", Value::Bool(true));
    put(&mut m, "proxy_peer_connections", Value::Bool(false));
    put(&mut m, "proxy_rss", Value::Bool(true));
    put(&mut m, "proxy_misc", Value::Bool(false));
    put(&mut m, "ip_filter_enabled", Value::Bool(false));
    put(&mut m, "ip_filter_path", Value::String(String::new()));
    put(&mut m, "ip_filter_trackers", Value::Bool(false));
    put(&mut m, "banned_IPs", Value::String(String::new()));

    // ---- 速度（API 口径：bytes/s）----
    put(&mut m, "dl_limit", Value::from(0));
    put(&mut m, "up_limit", Value::from(0));
    put(&mut m, "alt_dl_limit", Value::from(10240));
    put(&mut m, "alt_up_limit", Value::from(10240));
    put(&mut m, "scheduler_enabled", Value::Bool(false));
    put(&mut m, "schedule_from_hour", Value::from(8));
    put(&mut m, "schedule_from_min", Value::from(0));
    put(&mut m, "schedule_to_hour", Value::from(20));
    put(&mut m, "schedule_to_min", Value::from(0));
    put(&mut m, "scheduler_days", Value::from(0));
    put(&mut m, "limit_utp_rate", Value::Bool(true));
    put(&mut m, "limit_tcp_overhead", Value::Bool(false));
    put(&mut m, "limit_lan_peers", Value::Bool(true));

    // ---- BitTorrent ----
    put(&mut m, "dht", Value::Bool(true));
    put(&mut m, "pex", Value::Bool(true));
    put(&mut m, "lsd", Value::Bool(true));
    put(&mut m, "encryption", Value::from(0));
    put(&mut m, "anonymous_mode", Value::Bool(false));
    put(
        &mut m,
        "max_active_checking_torrents",
        Value::from(1),
    );
    put(&mut m, "queueing_enabled", Value::Bool(true));
    put(&mut m, "max_active_downloads", Value::from(3));
    put(&mut m, "max_active_uploads", Value::from(5));
    put(&mut m, "max_active_torrents", Value::from(5));
    put(&mut m, "dont_count_slow_torrents", Value::Bool(false));
    put(
        &mut m,
        "slow_torrent_dl_rate_threshold",
        Value::from(2 * 1024),
    );
    put(
        &mut m,
        "slow_torrent_ul_rate_threshold",
        Value::from(2 * 1024),
    );
    put(&mut m, "slow_torrent_inactive_timer", Value::from(60));
    put(&mut m, "max_ratio_enabled", Value::Bool(false));
    put(&mut m, "max_ratio", Value::from(-1.0));
    put(
        &mut m,
        "max_seeding_time_enabled",
        Value::Bool(false),
    );
    put(&mut m, "max_seeding_time", Value::from(-1));
    put(
        &mut m,
        "max_inactive_seeding_time_enabled",
        Value::Bool(false),
    );
    put(
        &mut m,
        "max_inactive_seeding_time",
        Value::from(-1),
    );
    put(&mut m, "max_ratio_act", Value::from(0));
    put(
        &mut m,
        "share_limits_mode",
        Value::String("MatchAny".to_string()),
    );
    put(&mut m, "add_trackers_enabled", Value::Bool(false));
    put(
        &mut m,
        "add_trackers",
        Value::String(DEFAULT_TRACKERS.to_string()),
    );
    put(
        &mut m,
        "add_trackers_from_url_enabled",
        Value::Bool(false),
    );
    put(
        &mut m,
        "add_trackers_url",
        Value::String(
            "https://raw.githubusercontent.com/ngosang/trackerslist/master/trackers_all.txt"
                .to_string(),
        ),
    );
    put(
        &mut m,
        "add_trackers_url_list",
        Value::String(DEFAULT_TRACKERS.to_string()),
    );

    // ---- RSS ----
    put(&mut m, "rss_processing_enabled", Value::Bool(true));
    put(&mut m, "rss_refresh_interval", Value::from(30));
    put(&mut m, "rss_fetch_delay", Value::from(2));
    put(
        &mut m,
        "rss_max_articles_per_feed",
        Value::from(500),
    );
    put(
        &mut m,
        "rss_auto_downloading_enabled",
        Value::Bool(true),
    );
    put(
        &mut m,
        "rss_download_repack_proper_episodes",
        Value::Bool(true),
    );
    put(
        &mut m,
        "rss_smart_episode_filters",
        Value::String(DEFAULT_SMART_EPISODE_FILTERS.to_string()),
    );

    // ---- WebUI ----
    put(&mut m, "web_ui_address", Value::String("*".to_string()));
    put(&mut m, "web_ui_port", Value::from(8080));
    put(&mut m, "web_ui_upnp", Value::Bool(false));
    put(&mut m, "use_https", Value::Bool(false));
    put(
        &mut m,
        "web_ui_https_cert_path",
        Value::String(String::new()),
    );
    put(
        &mut m,
        "web_ui_https_key_path",
        Value::String(String::new()),
    );
    put(
        &mut m,
        "web_ui_username",
        Value::String("admin".to_string()),
    );
    // 与真实实例一致：密码从不回传（qBittorrent 固定给 null）
    put(&mut m, "web_ui_password", Value::Null);
    put(
        &mut m,
        "web_ui_api_key",
        Value::String(api_key.to_string()),
    );
    put(&mut m, "bypass_local_auth", Value::Bool(false));
    put(
        &mut m,
        "bypass_auth_subnet_whitelist_enabled",
        Value::Bool(false),
    );
    put(
        &mut m,
        "bypass_auth_subnet_whitelist",
        Value::String(
            "172.17.0.0/16\n192.168.0.0/16\n192.168.1.0/24".to_string(),
        ),
    );
    put(
        &mut m,
        "web_ui_max_auth_fail_count",
        Value::from(5),
    );
    put(&mut m, "web_ui_ban_duration", Value::from(3600));
    put(
        &mut m,
        "web_ui_session_timeout",
        Value::from(3600),
    );
    put(
        &mut m,
        "web_ui_sessions_count_limit",
        Value::from(15),
    );
    put(
        &mut m,
        "alternative_webui_enabled",
        Value::Bool(false),
    );
    put(
        &mut m,
        "alternative_webui_path",
        Value::String("/opt/qbittorrent/webui".to_string()),
    );
    put(
        &mut m,
        "web_ui_clickjacking_protection_enabled",
        Value::Bool(true),
    );
    put(
        &mut m,
        "web_ui_csrf_protection_enabled",
        Value::Bool(true),
    );
    put(
        &mut m,
        "web_ui_secure_cookie_enabled",
        Value::Bool(true),
    );
    put(
        &mut m,
        "web_ui_host_header_validation_enabled",
        Value::Bool(true),
    );
    put(&mut m, "web_ui_domain_list", Value::String("*".to_string()));
    put(
        &mut m,
        "web_ui_use_custom_http_headers_enabled",
        Value::Bool(false),
    );
    put(
        &mut m,
        "web_ui_custom_http_headers",
        Value::String(String::new()),
    );
    put(
        &mut m,
        "web_ui_reverse_proxy_enabled",
        Value::Bool(false),
    );
    put(
        &mut m,
        "web_ui_reverse_proxies_list",
        Value::String(String::new()),
    );
    put(&mut m, "dyndns_enabled", Value::Bool(false));
    // 未启用动态 DNS 时上游给 -1，面板读取会回落到首项（服务的空值）
    put(&mut m, "dyndns_service", Value::from(-1));
    put(
        &mut m,
        "dyndns_domain",
        Value::String("changeme.dyndns.org".to_string()),
    );
    put(&mut m, "dyndns_username", Value::String(String::new()));
    put(&mut m, "dyndns_password", Value::String(String::new()));

    // ---- 高级 ----
    put(
        &mut m,
        "resume_data_storage_type",
        Value::String("Legacy".to_string()),
    );
    put(
        &mut m,
        "torrent_content_remove_option",
        Value::String("Delete".to_string()),
    );
    put(
        &mut m,
        "memory_working_set_limit",
        Value::from(512),
    );
    put(
        &mut m,
        "current_network_interface",
        Value::String(String::new()),
    );
    put(
        &mut m,
        "current_interface_name",
        Value::String(String::new()),
    );
    put(
        &mut m,
        "current_interface_address",
        Value::String(String::new()),
    );
    put(
        &mut m,
        "save_resume_data_interval",
        Value::from(60),
    );
    put(
        &mut m,
        "save_statistics_interval",
        Value::from(15),
    );
    put(
        &mut m,
        "torrent_file_size_limit",
        Value::from(100),
    );
    put(&mut m, "app_instance_name", Value::String(String::new()));
    put(&mut m, "refresh_interval", Value::from(1500));
    put(
        &mut m,
        "resolve_peer_host_names",
        Value::Bool(false),
    );
    put(
        &mut m,
        "resolve_peer_countries",
        Value::Bool(true),
    );
    put(
        &mut m,
        "reannounce_when_address_changed",
        Value::Bool(false),
    );
    put(
        &mut m,
        "enable_embedded_tracker",
        Value::Bool(false),
    );
    put(
        &mut m,
        "embedded_tracker_port",
        Value::from(9000),
    );
    put(
        &mut m,
        "embedded_tracker_port_forwarding",
        Value::Bool(false),
    );
    put(&mut m, "mark_of_the_web", Value::Bool(false));
    put(&mut m, "ignore_ssl_errors", Value::Bool(false));
    put(
        &mut m,
        "python_executable_path",
        Value::String(String::new()),
    );
    put(&mut m, "start_paused", Value::Bool(false));
    put(&mut m, "shutdown_timeout", Value::from(-1));
    put(&mut m, "bdecode_depth_limit", Value::from(100));
    put(&mut m, "bdecode_token_limit", Value::from(10000000));
    put(&mut m, "async_io_threads", Value::from(10));
    put(&mut m, "hashing_threads", Value::from(1));
    put(&mut m, "file_pool_size", Value::from(40));
    put(&mut m, "checking_memory_use", Value::from(32));
    put(&mut m, "disk_cache", Value::from(-1));
    put(&mut m, "disk_cache_ttl", Value::from(60));
    put(&mut m, "disk_queue_size", Value::from(1024));
    put(&mut m, "disk_io_type", Value::from(0));
    put(&mut m, "disk_io_read_mode", Value::from(1));
    put(&mut m, "disk_io_write_mode", Value::from(1));
    put(
        &mut m,
        "enable_coalesce_read_write",
        Value::Bool(true),
    );
    put(
        &mut m,
        "enable_piece_extent_affinity",
        Value::Bool(false),
    );
    put(
        &mut m,
        "enable_upload_suggestions",
        Value::Bool(false),
    );
    put(&mut m, "send_buffer_watermark", Value::from(500));
    put(
        &mut m,
        "send_buffer_low_watermark",
        Value::from(10),
    );
    put(
        &mut m,
        "send_buffer_watermark_factor",
        Value::from(50),
    );
    put(&mut m, "connection_speed", Value::from(30));
    put(
        &mut m,
        "socket_send_buffer_size",
        Value::from(0),
    );
    put(
        &mut m,
        "socket_receive_buffer_size",
        Value::from(0),
    );
    put(&mut m, "socket_backlog_size", Value::from(30));
    put(&mut m, "outgoing_ports_min", Value::from(0));
    put(&mut m, "outgoing_ports_max", Value::from(0));
    put(&mut m, "upnp_lease_duration", Value::from(0));
    put(&mut m, "peer_tos", Value::from(4));
    put(&mut m, "utp_tcp_mixed_mode", Value::from(0));
    put(&mut m, "hostname_cache_ttl", Value::from(60));
    put(&mut m, "idn_support_enabled", Value::Bool(true));
    put(
        &mut m,
        "enable_multi_connections_from_same_ip",
        Value::Bool(false),
    );
    put(
        &mut m,
        "enable_multi_connections_from_same_peer_id",
        Value::Bool(false),
    );
    put(
        &mut m,
        "seeding_outgoing_connections",
        Value::Bool(true),
    );
    put(
        &mut m,
        "validate_https_tracker_certificate",
        Value::Bool(true),
    );
    put(&mut m, "ssrf_mitigation", Value::Bool(true));
    put(
        &mut m,
        "block_peers_on_privileged_ports",
        Value::Bool(false),
    );
    put(&mut m, "upload_slots_behavior", Value::from(0));
    put(&mut m, "upload_choking_algorithm", Value::from(1));
    put(&mut m, "announce_to_all_trackers", Value::Bool(false));
    put(&mut m, "announce_to_all_tiers", Value::Bool(true));
    put(&mut m, "announce_ip", Value::String(String::new()));
    put(&mut m, "announce_port", Value::from(0));
    put(
        &mut m,
        "max_concurrent_http_announces",
        Value::from(50),
    );
    put(&mut m, "stop_tracker_timeout", Value::from(5));
    put(&mut m, "peer_turnover", Value::from(4));
    put(&mut m, "peer_turnover_cutoff", Value::from(90));
    put(&mut m, "peer_turnover_interval", Value::from(300));
    put(&mut m, "request_queue_size", Value::from(500));
    put(
        &mut m,
        "max_outstanding_block_requests",
        Value::from(2000),
    );
    put(
        &mut m,
        "dht_bootstrap_nodes",
        Value::String(
            "dht.libtorrent.org:25401,router.bittorrent.com:6881,router.utorrent.com:6881,dht.transmissionbt.com:6881,dht.aelitis.com:6881"
                .to_string(),
        ),
    );
    put(
        &mut m,
        "webtorrent_stun_server",
        Value::String("stun.l.google.com:19302".to_string()),
    );

    if legacy4 {
        // 4.x 旧键：设置面板在 4.x 下列出的是这些键
        m.remove("add_stopped_enabled");
        m.insert("start_paused_enabled".to_string(), Value::Bool(false));
        m.insert("export_dir".to_string(), Value::String(String::new()));
        m.insert("export_dir_fin".to_string(), Value::String(String::new()));
        m.insert(
            "mail_notification_ssl_enabled".to_string(),
            Value::Bool(false),
        );
    }
    m
}

/// 已知偏好键表：`setPreferences` 只认识这里的键（真实 qBittorrent
/// 对未知键静默忽略）。
pub fn known_pref_keys(legacy4: bool) -> HashSet<String> {
    default_prefs("", legacy4).keys().cloned().collect()
}
