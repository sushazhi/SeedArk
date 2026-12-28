//! 种子列表 / 详情 / 添加 / 批量操作 / 限速 / 标签 / Tracker / 文件优先级 / 重命名 / 队列。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use futures_util::stream::{self, StreamExt};
use sha1::Digest;

use super::client::ErrAlreadyExists;
use super::mapper::{self, bool_str, contains, encode_pieces, site_names, split_tags};
use super::types::{TorrentFile, TorrentInfo, TorrentPeer, TorrentTracker};
use super::Client;
use crate::driver::{AddTorrentOptions, TorrentFlagPatch, TorrentPatch};
use crate::models;

const LIST_CACHE_TTL: Duration = Duration::from_secs(6);
const TRACKER_CACHE_TTL: Duration = Duration::from_secs(60);
const MAX_TORRENT_BYTES: usize = 20 * 1024 * 1024 + 1;
const WAIT_ATTEMPTS: i32 = 30;
const WAIT_INTERVAL: Duration = Duration::from_millis(300);

// ---------------------------------------------------------------------------
// 列表与详情（带 6 秒缓存与并发合并飞行记录）
// ---------------------------------------------------------------------------

/// 列表入口：`fresh=true` 跳过缓存；正常调用走缓存 + 并发合并。
pub(crate) async fn get_torrents(
    client: &Client,
    force: bool,
) -> Result<Arc<Vec<models::Torrent>>, anyhow::Error> {
    get_torrents_inner(client, force).await
}

async fn fetch_torrent_list(client: &Client) -> Result<Vec<models::Torrent>, anyhow::Error> {
    let raw: Vec<TorrentInfo> = client.get_json("torrents/info", &[]).await?;
    let mut out = client.map_torrents(&raw);
    // /torrents/info 不带 tracker 状态，但种子级错误（错误筛选 / 错误分布 / 错误通知）
    // 需要知道 tracker 是否全部失败。这里补一次带缓存的批量 tracker 拉取。
    let hashes: Vec<String> = raw
        .iter()
        .filter(|t| !t.hash.is_empty())
        .map(|t| t.hash.clone())
        .collect();
    let trackers = load_trackers(client, &hashes).await;
    for t in &mut out {
        if let Some(list) = trackers.get(&t.hash_string) {
            if !list.is_empty() {
                mapper::apply_trackers(t, list);
            }
        }
    }
    Ok(out)
}

async fn get_torrents_inner(
    client: &Client,
    force: bool,
) -> Result<Arc<Vec<models::Torrent>>, anyhow::Error> {
    let (flight, joined) = {
        let mut st = client.list_mu.lock();
        if !force && st.cache.is_some() && st.cached_at.map_or(false, |t| t.elapsed() < LIST_CACHE_TTL) {
            return Ok(st.cache.clone().unwrap_or_default());
        }
        if let Some(flight) = st.flight.clone() {
            let joinable = !force && *flight.epoch.lock() == st.epoch;
            if joinable {
                (flight, true)
            } else {
                let mut next = flight.next.lock();
                if next.is_none() {
                    *next = Some(Arc::new(super::Flight::new(force, st.epoch)));
                }
                (next.clone().expect("queued flight"), true)
            }
        } else {
            let flight = Arc::new(super::Flight::new(force, st.epoch));
            st.flight = Some(flight.clone());
            (flight, false)
        }
    };

    if joined {
        loop {
            // 在独立作用域内取锁并复制结果，确保 MutexGuard 不跨 await（future 保持 Send）。
            let outcome = {
                let result = flight.result.lock();
                result.as_ref().map(|r| match &r.err {
                    Some(e) => Err(anyhow!("{e}")),
                    None => Ok(r.list.clone().unwrap_or_default()),
                })
            };
            if let Some(outcome) = outcome {
                return outcome;
            }
            flight.done.notified().await;
        }
    }
    drive_flight(client, flight).await
}

/// 运行一条飞行记录：拉取列表、回填缓存、串联排队的下一条。
async fn drive_flight(
    client: &Client,
    flight: Arc<super::Flight>,
) -> Result<Arc<Vec<models::Torrent>>, anyhow::Error> {
    let fetch = tokio::time::timeout(Duration::from_secs(15), fetch_torrent_list(client)).await;
    let (list, err) = match fetch {
        Ok(Ok(l)) => (Some(l), None),
        Ok(Err(e)) => (None, Some(e.to_string())),
        Err(_) => (None, Some("获取种子列表超时".to_string())),
    };
    let list = list.map(Arc::new);

    let next;
    {
        let mut st = client.list_mu.lock();
        *flight.result.lock() = Some(super::FlightResult {
            list: list.clone(),
            err: err.clone(),
        });
        if err.is_none() && *flight.epoch.lock() == st.epoch {
            if let Some(l) = list.as_ref() {
                st.cache = Some(l.clone());
                st.cached_at = Some(Instant::now());
            }
        }
        next = flight.next.lock().clone();
        if let Some(cur) = st.flight.as_ref() {
            if Arc::ptr_eq(cur, &flight) {
                st.flight = next.clone();
                if let Some(n) = next.as_ref() {
                    *n.epoch.lock() = st.epoch;
                }
            }
        }
    }
    flight.done.notify_waiters();

    if let Some(n) = next {
        return Box::pin(drive_flight(client, n)).await;
    }
    match err {
        Some(e) => Err(anyhow!("{e}")),
        None => Ok(list.unwrap_or_default()),
    }
}

/// 单种子详情：列表字段 + 属性 / 文件 / Tracker / Peer / 块位图。
pub(crate) async fn get_torrent_detail(
    client: &Client,
    id: i64,
) -> Result<models::Torrent, anyhow::Error> {
    let hash = client.hash_for(id);
    if hash.is_empty() {
        anyhow::bail!("种子 {id} 不存在");
    }
    // 主列表过滤用 hashes；properties/files/trackers/peers/pieceStates 官方与
    // Go 参考均用单值 hash 参数（对齐 Go torrent.go 291-317）。
    let info_params = [("hashes".to_string(), hash.clone())];
    let detail_params = [("hash".to_string(), hash.clone())];
    let raw: Vec<TorrentInfo> = client.get_json("torrents/info", &info_params).await?;
    let Some(info) = raw.first() else {
        anyhow::bail!("种子 {id} 不存在");
    };
    let mut t = client.map_torrent(info, client.id_for(&info.hash));

    // 其余 5 个可选详情端点并发拉取；各自的失败语义与原串行版一致：
    // properties 可选回退，files/trackers/peers/pieceStates 失败按空处理，
    // 落地合并仍按原顺序执行，字段覆盖关系不变。
    let (props, files, trackers, peers, states) = tokio::join!(
        client.get_json::<Option<super::types::TorrentProperties>>("torrents/properties", &detail_params),
        client.get_json::<Vec<TorrentFile>>("torrents/files", &detail_params),
        client.get_json::<Vec<TorrentTracker>>("torrents/trackers", &detail_params),
        client.get_json::<HashMap<String, TorrentPeer>>("torrents/peers", &detail_params),
        client.get_json::<Vec<i64>>("torrents/pieceStates", &detail_params),
    );

    let props = props.ok().flatten();
    if let Some(p) = props.as_ref() {
        mapper::apply_properties(&mut t, p);
    }

    let files = files.unwrap_or_default();
    if !files.is_empty() {
        mapper::apply_files(&mut t, &files);
    }

    let trackers = trackers.unwrap_or_default();
    mapper::apply_trackers(&mut t, &trackers);

    let peers = peers.unwrap_or_default();
    mapper::apply_peers(&mut t, &peers);

    let states = states.unwrap_or_default();
    if !states.is_empty() {
        t.pieces = Some(encode_pieces(&states));
        if t.piece_count.is_none() {
            t.piece_count = Some(i64::try_from(states.len()).unwrap_or(0));
        }
    }
    Ok(t)
}

/// 各种子 Tracker 站点名映射。
pub(crate) async fn get_torrent_sites(
    client: &Client,
) -> Result<HashMap<i64, Vec<String>>, anyhow::Error> {
    let hashes = all_hashes(client).await?;
    let trackers = tracker_map(client, &hashes).await?;
    let mut out = HashMap::new();
    for h in hashes {
        if let Some(urls) = trackers.get(&h) {
            out.insert(client.id_for(&h), site_names(urls));
        }
    }
    Ok(out)
}

async fn all_hashes(client: &Client) -> Result<Vec<String>, anyhow::Error> {
    let raw: Vec<TorrentInfo> = client.get_json("torrents/info", &[]).await?;
    let hashes: Vec<String> = raw.iter().filter(|t| !t.hash.is_empty()).map(|t| t.hash.clone()).collect();
    client.sync_ids(&hashes);
    Ok(hashes)
}

/// 返回 hashes 对应的 Tracker 列表（含状态），并刷新缓存中缺失或过期的条目。
/// 单个种子请求失败时保留旧缓存（若有），不阻断种子列表；同时按 hashes 剪枝已删除的种子。
async fn load_trackers(
    client: &Client,
    hashes: &[String],
) -> HashMap<String, Vec<TorrentTracker>> {
    let now = Instant::now();
    let pending: Vec<String> = {
        let mut cache = client.tracker_mu.write();
        let alive: HashSet<&String> = hashes.iter().filter(|h| !h.is_empty()).collect();
        // 按当前清单剪枝：已被删除的种子的站点记录必须一并清掉，
        // 否则界面上的站点分组会一直挂着早就删掉的种子。
        cache.trackers.retain(|h, _| alive.contains(h));
        hashes
            .iter()
            .filter(|h| !h.is_empty())
            .filter(|h| match cache.trackers.get(*h) {
                Some(e) => now.duration_since(e.fetched_at) >= TRACKER_CACHE_TTL,
                None => true,
            })
            .cloned()
            .collect()
    };

    // 并发拉取缺失 / 过期种子的 Tracker；失败保留旧缓存。
    let fetched: Vec<(String, Option<Vec<TorrentTracker>>)> = stream::iter(pending)
        .map(|h| async move {
            let params = [("hash".to_string(), h.clone())];
            let list: Vec<TorrentTracker> = match client.get_json("torrents/trackers", &params).await {
                Ok(l) => l,
                // 请求失败：返回 None，缓存写入阶段保留旧条目。
                Err(_) => return (h, None),
            };
            (h, Some(list))
        })
        .buffer_unordered(8)
        .collect()
        .await;

    {
        let mut cache = client.tracker_mu.write();
        for (h, list) in fetched {
            match list {
                Some(list) => {
                    cache.trackers.insert(
                        h,
                        super::TrackerCacheEntry {
                            list,
                            fetched_at: Instant::now(),
                        },
                    );
                }
                // 请求失败（旧缓存保留）：空列表不覆盖已有条目。
                None => {}
            }
        }
    }

    let mut out = HashMap::new();
    let cache = client.tracker_mu.read();
    for h in hashes {
        if let Some(entry) = cache.trackers.get(h) {
            out.insert(h.clone(), entry.list.clone());
        }
    }
    out
}

/// 作废全部（或指定种子的）Tracker 缓存，下次列表刷新重新拉取。
fn drop_tracker_cache(client: &Client, hashes: &[String]) {
    let mut cache = client.tracker_mu.write();
    if hashes.is_empty() {
        cache.trackers.clear();
        return;
    }
    for h in hashes {
        cache.trackers.remove(h);
    }
}

/// Tracker URL 列表（60 秒缓存，并发拉取缺失种子的 Tracker）。
async fn tracker_map(
    client: &Client,
    hashes: &[String],
) -> Result<HashMap<String, Vec<String>>, anyhow::Error> {
    let snap = load_trackers(client, hashes).await;
    let mut out = HashMap::new();
    for (hash, list) in snap {
        let urls: Vec<String> = list
            .into_iter()
            .map(|x| x.url)
            .filter(|u| !u.is_empty())
            .collect();
        out.insert(hash, urls);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 添加：文件 / 磁力链接 / 普通 URL
// ---------------------------------------------------------------------------

/// 通过本地 .torrent 文件内容添加。
pub(crate) async fn add_torrent_by_file(
    client: &Client,
    data: Vec<u8>,
    download_dir: String,
    paused: bool,
    labels: Vec<String>,
    _priority: Option<i64>,
    files_wanted: Vec<i64>,
    files_unwanted: Vec<i64>,
    opts: Option<&AddTorrentOptions>,
) -> Result<i64, anyhow::Error> {
    let mut fields: Vec<(String, String)> = Vec::new();
    fields.push(("paused".to_string(), bool_str(paused).to_string()));
    fields.push(("stopped".to_string(), bool_str(paused).to_string()));
    let o = opts.cloned().unwrap_or_default();
    if !o.auto_tmm && !download_dir.is_empty() {
        fields.push(("autoTMM".to_string(), "false".to_string()));
        fields.push(("savepath".to_string(), download_dir.clone()));
    }
    if !labels.is_empty() {
        fields.push(("tags".to_string(), labels.join(",")));
    }
    apply_add_options(client, &mut fields, &o).await;

    let raw = client
        .post_multipart("torrents/add", &fields, &[("torrents".to_string(), data.clone())])
        .await?;
    check_legacy_add_failure(&raw)?;

    let reported = added_hash(&raw);
    let mut hash = reported.clone();
    if hash.is_empty() {
        hash = info_hash_from_torrent(&data);
    }
    if hash.is_empty() {
        anyhow::bail!("添加成功，但未返回种子标识");
    }

    if !reported.is_empty() {
        let matched = wait_for_torrent_by_hashes(client, &[reported]).await?;
        let Some(m) = matched else {
            anyhow::bail!("添加任务未在队列中出现");
        };
        if !m.hash.is_empty() {
            hash = m.hash;
        }
        invalidate(client);
    }

    apply_file_selection(client, &hash, &files_wanted, &files_unwanted).await?;
    client.sync_ids(&[hash.clone()]);
    Ok(client.id_for(&hash))
}

/// 通过磁力链接 / 普通下载地址添加。
pub(crate) async fn add_torrent_by_url(
    client: &Client,
    link: String,
    download_dir: String,
    paused: bool,
    labels: Vec<String>,
    _priority: Option<i64>,
    opts: Option<&AddTorrentOptions>,
) -> Result<i64, anyhow::Error> {
    let o = opts.cloned().unwrap_or_default();
    // 普通 HTTP 链接：先下载成 .torrent 文件，走文件添加通道（便于校验元数据与选种）。
    if !is_magnet_link(&link) {
        let data = download_torrent_url(&link).await?;
        return Box::pin(add_torrent_by_file(
            client,
            data,
            download_dir,
            paused,
            labels,
            _priority,
            Vec::new(),
            Vec::new(),
            Some(&o),
        ))
        .await;
    }

    let magnet_hash = hash_from_magnet(&link);
    // 磁力链接去重：已存在则按 409 语义上报。
    if magnet_hash.is_empty() {
        let prev = all_hashes(client).await?;
        if contains(&prev, &magnet_hash) {
            return Err(anyhow::Error::new(ErrAlreadyExists).context("磁力链接已在任务列表中"));
        }
    } else if let Some(existing) = find_torrent_info_by_hash(client, &magnet_hash).await? {
        return Err(anyhow::Error::new(ErrAlreadyExists)
            .context(format!("磁力链接已存在：{}", existing.name)));
    }

    let mut fields: Vec<(String, String)> = Vec::new();
    fields.push(("urls".to_string(), link.clone()));
    fields.push(("paused".to_string(), bool_str(paused).to_string()));
    fields.push(("stopped".to_string(), bool_str(paused).to_string()));
    if !o.auto_tmm && !download_dir.is_empty() {
        fields.push(("autoTMM".to_string(), "false".to_string()));
        fields.push(("savepath".to_string(), download_dir.clone()));
    }
    if !labels.is_empty() {
        fields.push(("tags".to_string(), labels.join(",")));
    }
    apply_add_options(client, &mut fields, &o).await;

    let raw = client.post_form_bytes("torrents/add", &fields).await?;
    check_legacy_add_failure(&raw)?;

    invalidate(client);

    if !magnet_hash.is_empty() {
        let mut candidates = vec![magnet_hash.clone()];
        let report = parse_add_report(&raw)?;
        if let Some(rep) = report {
            candidates.extend(rep.added_ids.into_iter().filter(|x| !x.is_empty()));
        }
        let matched = wait_for_torrent_by_hashes(client, &candidates).await?;
        let Some(m) = matched else {
            anyhow::bail!("磁力链接未在任务列表中出现");
        };
        let hash = if !m.hash.is_empty() {
            m.hash
        } else if !m.infohash_v1.is_empty() {
            m.infohash_v1
        } else if !m.infohash_v2.is_empty() {
            m.infohash_v2
        } else {
            magnet_hash
        };
        client.sync_ids(&[hash.clone()]);
        return Ok(client.id_for(&hash));
    }

    // 无哈希可等待：记录添加前的快照，按新增任务回填 ID。
    let previous = all_hashes(client).await?;
    for _ in 0..WAIT_ATTEMPTS {
        tokio::time::sleep(WAIT_INTERVAL).await;
        let fresh = all_hashes(client).await?;
        if let Some(newhash) = new_torrents_since(&fresh, &previous) {
            client.sync_ids(&[newhash.clone()]);
            return Ok(client.id_for(&newhash));
        }
    }
    anyhow::bail!("添加任务未在队列中出现");
}

/// 把 AddTorrentOptions 展开成 torrents/add 表单字段。
async fn apply_add_options(
    client: &Client,
    fields: &mut Vec<(String, String)>,
    o: &AddTorrentOptions,
) {
    fields.push(("sequentialDownload".to_string(), bool_str(o.sequential_download).to_string()));
    fields.push(("firstLastPiecePrio".to_string(), bool_str(o.first_last_piece_prio).to_string()));
    if o.skip_hash_check {
        if client.webapi_at_least(2, 16).await.unwrap_or(false) {
            fields.push(("seedMode".to_string(), "true".to_string()));
        } else {
            fields.push(("skip_checking".to_string(), "true".to_string()));
        }
    }
    if !o.content_layout.is_empty() {
        fields.push(("contentLayout".to_string(), o.content_layout.clone()));
    }
    if o.download_limit > 0 {
        fields.push(("dlLimit".to_string(), (o.download_limit * 1024).to_string()));
    }
    if o.upload_limit > 0 {
        fields.push(("upLimit".to_string(), (o.upload_limit * 1024).to_string()));
    }
    if !o.category.is_empty() {
        fields.push(("category".to_string(), o.category.clone()));
    }
    if !o.rename.is_empty() {
        fields.push(("rename".to_string(), o.rename.clone()));
    }
    if !o.download_path.is_empty() {
        fields.push(("downloadPath".to_string(), o.download_path.clone()));
        fields.push(("useDownloadPath".to_string(), "true".to_string()));
    }
    if !o.stop_condition.is_empty() {
        fields.push(("stopCondition".to_string(), o.stop_condition.clone()));
    }
    fields.push(("addToTopOfQueue".to_string(), bool_str(o.add_to_top_of_queue).to_string()));
    fields.push(("forced".to_string(), bool_str(o.forced).to_string()));
    if let Some(r) = o.ratio_limit {
        fields.push(("ratioLimit".to_string(), format!("{r}")));
    }
    if let Some(v) = o.seeding_time_limit {
        fields.push(("seedingTimeLimit".to_string(), v.to_string()));
    }
    if let Some(v) = o.inactive_seeding_time_limit {
        fields.push(("inactiveSeedingTimeLimit".to_string(), v.to_string()));
    }
}

/// 文件选择：wanted / unwanted 分别下发文件优先级。
async fn apply_file_selection(
    client: &Client,
    hash: &str,
    wanted: &[i64],
    unwanted: &[i64],
) -> Result<(), anyhow::Error> {
    if !unwanted.is_empty() {
        set_file_priority(client, hash, unwanted, 0).await?;
    }
    if !wanted.is_empty() {
        set_file_priority(client, hash, wanted, 1).await?;
    }
    Ok(())
}

async fn download_torrent_url(link: &str) -> Result<Vec<u8>, anyhow::Error> {
    // 对齐 Go downloadTorrentURL：30s 请求超时 + 5s 连接超时，避免挂起远程阻塞添加任务。
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| anyhow!("初始化下载客户端失败: {e}"))?;
    let resp = http
        .get(link)
        .header("User-Agent", "SeedArk")
        .header("Accept", "application/x-bittorrent, application/octet-stream, */*")
        .send()
        .await
        .map_err(|e| anyhow!("下载 .torrent 失败: {e}"))?;
    if !resp.status().is_success() {
        anyhow::bail!("下载 .torrent 失败（HTTP {}）", resp.status().as_u16());
    }
    let data = resp
        .bytes()
        .await
        .map_err(|e| anyhow!("读取 .torrent 内容失败: {e}"))?;
    if data.len() > MAX_TORRENT_BYTES {
        anyhow::bail!("种子文件超过 20 MiB");
    }
    if info_hash_from_torrent(&data).is_empty() {
        anyhow::bail!("下载内容不是有效的 .torrent 文件");
    }
    Ok(data.to_vec())
}

fn is_magnet_link(link: &str) -> bool {
    link.trim_start().to_lowercase().starts_with("magnet:?")
}

fn new_torrents_since<'a>(fresh: &'a [String], previous: &[String]) -> Option<&'a String> {
    let prev: HashSet<&String> = previous.iter().collect();
    fresh.iter().find(|h| !prev.contains(h))
}

async fn fetch_torrent_infos(client: &Client) -> Result<Vec<TorrentInfo>, anyhow::Error> {
    Ok(client.get_json("torrents/info", &[]).await?)
}

async fn find_torrent_info_by_hash(
    client: &Client,
    hash: &str,
) -> Result<Option<TorrentInfo>, anyhow::Error> {
    let list = fetch_torrent_infos(client).await?;
    Ok(list.into_iter().find(|t| torrent_info_matches_hash(t, hash)))
}

fn torrent_info_matches_hash(t: &TorrentInfo, hash: &str) -> bool {
    let h = hash.trim().to_lowercase();
    !h.is_empty()
        && (t.hash.to_lowercase() == h
            || t.infohash_v1.to_lowercase() == h
            || t.infohash_v2.to_lowercase() == h)
}

/// 轮询等待候选哈希中的种子出现在列表中。
async fn wait_for_torrent_by_hashes(
    client: &Client,
    candidates: &[String],
) -> Result<Option<TorrentInfo>, anyhow::Error> {
    let targets: Vec<String> = candidates
        .iter()
        .map(|h| h.trim().to_lowercase())
        .filter(|h| !h.is_empty())
        .collect();
    if targets.is_empty() {
        return Ok(None);
    }
    for _ in 0..WAIT_ATTEMPTS {
        let list = fetch_torrent_infos(client).await?;
        if let Some(m) = list.into_iter().find(|t| {
            targets.iter().any(|h| torrent_info_matches_hash(t, h))
        }) {
            return Ok(Some(m));
        }
        tokio::time::sleep(WAIT_INTERVAL).await;
    }
    Ok(None)
}

/// 旧版 torrents/add 成功时返回空 body 或纯文本 `Ok.`；仅 `Fails.`（忽略大小写）
/// 表示添加失败（对齐 Go checkLegacyAddFailure）。
fn check_legacy_add_failure(raw: &[u8]) -> Result<(), anyhow::Error> {
    let text = String::from_utf8_lossy(raw).trim().to_string();
    if text.is_empty() || looks_json(&text) {
        return Ok(());
    }
    if text.eq_ignore_ascii_case("Fails.") {
        anyhow::bail!("qBittorrent 添加失败：服务器返回 Fails.（种子可能已存在，或链接/文件无效）");
    }
    Ok(())
}

fn looks_json(s: &str) -> bool {
    let t = s.trim();
    t.starts_with('{') || t.starts_with('[')
}

/// 2.15 报告里的 added_torrent_ids 首项。
fn added_hash(raw: &[u8]) -> String {
    parse_add_report(raw)
        .ok()
        .flatten()
        .and_then(|r| r.added_ids.into_iter().next())
        .unwrap_or_default()
        .to_lowercase()
}

/// 解析添加结果；非 JSON（旧版本 `Ok.`）返回 `Ok(None)`。
/// 解析成功但 `failure_count > 0`、或 success/pending 均为 0 时返回错误上抛
/// （对齐 Go parseAddReport）。
fn parse_add_report(
    raw: &[u8],
) -> Result<Option<super::types::TorrentAddReport>, anyhow::Error> {
    if raw.is_empty() {
        return Ok(None);
    }
    let Ok(text) = std::str::from_utf8(raw) else {
        return Ok(None);
    };
    if !looks_json(text) {
        return Ok(None);
    }
    let rep: super::types::TorrentAddReport = match serde_json::from_slice(raw) {
        Ok(r) => r,
        // 与 Go 一致：JSON 解码失败按非报告处理，不报错。
        Err(_) => return Ok(None),
    };
    if rep.added_ids.is_empty() && rep.failure_count > 0 {
        anyhow::bail!(
            "qBittorrent 报告添加失败（success={} pending={} failure={}）",
            rep.success_count,
            rep.pending_count,
            rep.failure_count
        );
    }
    if rep.added_ids.is_empty() && rep.success_count == 0 && rep.pending_count == 0 {
        anyhow::bail!(
            "qBittorrent 未确认种子添加成功（success={} pending={} failure={}）",
            rep.success_count,
            rep.pending_count,
            rep.failure_count
        );
    }
    Ok(Some(rep))
}

/// 从磁力链接提取 btih 哈希（v1 40 hex / v2 64 hex；base32 形态还原为 v1 十六进制）。
fn hash_from_magnet(link: &str) -> String {
    let Ok(u) = url::Url::parse(link) else { return String::new() };
    for (k, v) in u.query_pairs() {
        if k != "xt" {
            continue;
        }
        let lower = v.to_lowercase();
        if let Some(h) = lower.strip_prefix("urn:btih:") {
            if h.len() == 40 && h.chars().all(|c| c.is_ascii_hexdigit()) {
                return h.to_string();
            }
            if h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()) {
                return h.to_string();
            }
            if h.len() == 32 && h.chars().all(|c| c.is_ascii_alphanumeric()) {
                // base32 编码的 v1 哈希：转成十六进制再算 SHA1。
                if let Some(decoded) = base32_decode(h) {
                    if decoded.len() == 20 {
                        let digest = sha1::Sha1::digest(&decoded);
                        return hex_encode(digest.as_slice());
                    }
                }
            }
        }
        if let Some(h) = lower.strip_prefix("urn:btmh:") {
            if h.len() == 68 && h.starts_with("1220") {
                return h[4..].to_string();
            }
        }
    }
    String::new()
}

// ---------------------------------------------------------------------------
// 基础批量操作
// ---------------------------------------------------------------------------

pub(crate) async fn start_torrents(client: &Client, ids: &[i64]) -> Result<(), anyhow::Error> {
    let hashes = client.require_hashes(ids)?;
    client
        .post_fallback(
            &[("hashes".to_string(), hashes)],
            &["torrents/start", "torrents/resume"],
        )
        .await
}

pub(crate) async fn start_torrents_now(client: &Client, ids: &[i64]) -> Result<(), anyhow::Error> {
    let hashes = client.require_hashes(ids)?;
    client
        .post_form(
            "torrents/setForceStart",
            &[("hashes".to_string(), hashes), ("value".to_string(), "true".to_string())],
        )
        .await
}

pub(crate) async fn stop_torrents(client: &Client, ids: &[i64]) -> Result<(), anyhow::Error> {
    let hashes = client.require_hashes(ids)?;
    client
        .post_fallback(
            &[("hashes".to_string(), hashes)],
            &["torrents/stop", "torrents/pause"],
        )
        .await
}

pub(crate) async fn verify_torrents(client: &Client, ids: &[i64]) -> Result<(), anyhow::Error> {
    let hashes = client.require_hashes(ids)?;
    client.post_form("torrents/recheck", &[("hashes".to_string(), hashes)]).await
}

pub(crate) async fn reannounce_torrents(client: &Client, ids: &[i64]) -> Result<(), anyhow::Error> {
    let hashes = client.require_hashes(ids)?;
    client.post_form("torrents/reannounce", &[("hashes".to_string(), hashes)]).await
}

pub(crate) async fn remove_torrents(
    client: &Client,
    ids: &[i64],
    delete_data: bool,
) -> Result<(), anyhow::Error> {
    let hashes = client.require_hashes(ids)?;
    invalidate(client);
    client
        .post_form(
            "torrents/delete",
            &[
                ("hashes".to_string(), hashes),
                ("deleteFiles".to_string(), bool_str(delete_data).to_string()),
            ],
        )
        .await
}

/// 写操作后作废列表缓存，保证下次拉取拿到最新状态。
/// Tracker 缓存按条目 TTL 刷新，并在替换 Tracker 列表时由调用方显式作废，
/// 普通属性修改不必重拉全量 Tracker。
fn invalidate(client: &Client) {
    let mut st = client.list_mu.lock();
    st.cache = None;
    st.epoch += 1;
}

// ---------------------------------------------------------------------------
// 单种 / 批量修改：限速、标签、分享限制、队列、文件优先级、Tracker
// ---------------------------------------------------------------------------

pub(crate) async fn set_torrent(
    client: &Client,
    ids: &[i64],
    patch: TorrentPatch,
) -> Result<(), anyhow::Error> {
    if ids.is_empty() {
        anyhow::bail!("缺少种子 ID");
    }
    let hashes = client.require_hashes(ids)?;

    if !patch.labels.is_empty() {
        let stripped = strip_categories(client, ids[0], &patch.labels);
        set_tags(client, &hashes, &stripped.join(",")).await?;
    }

    let dl = resolve_limit(patch.download_limit, patch.download_limited);
    if dl > 0 || patch.download_limited == Some(false) {
        client
            .post_form(
                "torrents/setDownloadLimit",
                &[("hashes".to_string(), hashes.clone()), ("dlLimit".to_string(), dl.to_string())],
            )
            .await?;
    }
    let ul = resolve_limit(patch.upload_limit, patch.upload_limited);
    if ul > 0 || patch.upload_limited == Some(false) {
        client
            .post_form(
                "torrents/setUploadLimit",
                &[("hashes".to_string(), hashes.clone()), ("upLimit".to_string(), ul.to_string())],
            )
            .await?;
    }

    // 分享率 / 做种时长：qBittorrent 用 -1 表示「无限制」，-2 表示「跟随全局」。
    // 面板 seedRatioMode：0 跟随全局 / 1 单种覆盖 / 2 不限。
    // 仅在相关字段被提交时才调用整体覆盖接口；未修改的字段先读回原样带回
    // （对齐 Go SetTorrent）。
    let has_share = patch.seed_ratio_limit.is_some()
        || patch.seed_ratio_mode.is_some()
        || patch.seed_idle_limit_min.is_some()
        || patch.seed_idle_mode.is_some();
    if has_share {
        let limits = current_share_limits(client, &hashes).await?;
        let resolved = resolve_share_limits(&patch, &limits);
        let ratio_s = resolved
            .ratio
            .map(|r| format!("{r:.2}"))
            .unwrap_or_else(|| "-2".to_string());
        let seeding_s = resolved
            .seeding_time
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-2".to_string());
        let inactive_s = resolved
            .inactive
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-2".to_string());
        client
            .post_form(
                "torrents/setShareLimits",
                &[
                    ("hashes".to_string(), hashes.clone()),
                    ("ratioLimit".to_string(), ratio_s),
                    ("seedingTimeLimit".to_string(), seeding_s),
                    ("inactiveSeedingTimeLimit".to_string(), inactive_s),
                    ("shareLimitAction".to_string(), limits.action),
                    ("shareLimitsMode".to_string(), limits.mode),
                ],
            )
            .await?;
    }

    if let Some(pos) = patch.queue_position {
        let top = pos >= 0;
        let endpoint = if top { "torrents/topPrio" } else { "torrents/bottomPrio" };
        client.post_form(endpoint, &[("hashes".to_string(), hashes.clone())]).await?;
    }

    let hash = client.hash_for(ids[0]);
    if !patch.files_unwanted.is_empty() {
        set_file_priority(client, &hash, &patch.files_unwanted, 0).await?;
    }
    if !patch.files_wanted.is_empty() {
        set_file_priority(client, &hash, &patch.files_wanted, 1).await?;
    }
    // qBittorrent 的文件优先级：0=不下载 / 1=普通 / 2=低 / 6=高 / 7=最大，
    // 没有「低于正常」这一档：0 已被 filesUnwanted 占用（语义是不下载，而非慢下），
    // 所以 low 退化为 1。高优先级必须下发 6（与 mapFilePriority 回读对齐：6/7 判为高），
    // 原先写成 2 会把用户选的「高」经一轮往返变成「低」。
    if !patch.priority_high.is_empty() {
        set_file_priority(client, &hash, &patch.priority_high, 6).await?;
    }
    if !patch.priority_normal.is_empty() {
        set_file_priority(client, &hash, &patch.priority_normal, 1).await?;
    }
    if !patch.priority_low.is_empty() {
        set_file_priority(client, &hash, &patch.priority_low, 1).await?;
    }

    if !patch.tracker_list.is_empty() {
        replace_tracker_list(client, &hash, &patch.tracker_list).await?;
        drop_tracker_cache(client, &[hash.clone()]);
    }

    // 以下字段 qBittorrent 无对应能力，记录为未消费。
    if patch.honors_session_limits.is_some() || patch.peer_limit.is_some() {
        tracing::debug!("qBittorrent 不支持部分种子级限制字段，已忽略");
    }

    invalidate(client);
    Ok(())
}

/// 限速归一：关闭或未给出 → 0（不限）；KB/s → bytes/s。
fn resolve_limit(limit: Option<i64>, enabled: Option<bool>) -> i64 {
    if enabled == Some(false) {
        return 0;
    }
    match limit {
        Some(v) if v > 0 => v * 1024,
        _ => 0,
    }
}

async fn set_tags(client: &Client, hashes: &str, tags: &str) -> Result<(), anyhow::Error> {
    let form = &[
        ("hashes".to_string(), hashes.to_string()),
        ("tags".to_string(), tags.to_string()),
    ];
    if client.post_known("torrents/setTags", form).await.is_ok() {
        return Ok(());
    }
    // 老版本无 setTags：逐种子做标签差集。
    for hash in hashes.split('|').filter(|h| !h.is_empty()) {
        let current = current_tags(client, hash).await;
        let want = split_tags(tags);
        let remove: Vec<String> = current.iter().filter(|t| !contains(&want, t)).cloned().collect();
        let add: Vec<String> = want.iter().filter(|t| !contains(&current, t)).cloned().collect();
        if !remove.is_empty() {
            let _ = client
                .post_form("torrents/removeTags", &[
                    ("hashes".to_string(), hash.to_string()),
                    ("tags".to_string(), remove.join(",")),
                ])
                .await;
        }
        if !add.is_empty() {
            let _ = client
                .post_form("torrents/addTags", &[
                    ("hashes".to_string(), hash.to_string()),
                    ("tags".to_string(), add.join(",")),
                ])
                .await;
        }
    }
    Ok(())
}

async fn current_tags(client: &Client, hash: &str) -> Vec<String> {
    let params = [("hashes".to_string(), hash.to_string())];
    let list: Vec<TorrentInfo> = client.get_json("torrents/info", &params).await.unwrap_or_default();
    list.first().map(|t| split_tags(&t.tags)).unwrap_or_default()
}

/// 标签里剔除该种子已有的分类（分类由分类接口单独维护）。
fn strip_categories(client: &Client, id: i64, labels: &[String]) -> Vec<String> {
    let hash = client.hash_for(id);
    let cat = client.category_of(&hash);
    labels
        .iter()
        .filter(|l| **l != cat)
        .cloned()
        .collect()
}

async fn set_file_priority(
    client: &Client,
    hash: &str,
    ids: &[i64],
    priority: i64,
) -> Result<(), anyhow::Error> {
    let id_list = ids
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("|");
    client
        .post_form(
            "torrents/filePrio",
            &[
                ("hash".to_string(), hash.to_string()),
                ("id".to_string(), id_list),
                ("priority".to_string(), priority.to_string()),
            ],
        )
        .await
}

async fn replace_tracker_list(
    client: &Client,
    hash: &str,
    urls: &[String],
) -> Result<(), anyhow::Error> {
    let params = [("hash".to_string(), hash.to_string())];
    let old: Vec<TorrentTracker> = client
        .get_json("torrents/trackers", &params)
        .await
        .unwrap_or_default();
    let old_urls: Vec<String> = old.into_iter().map(|t| t.url).filter(|u| !u.is_empty()).collect();
    if !old_urls.is_empty() {
        client
            .post_form(
                "torrents/removeTrackers",
                &[
                    ("hash".to_string(), hash.to_string()),
                    // 官方 removeTrackers 的 urls 以 `|` 分隔（addTrackers 才用换行）。
                ("urls".to_string(), old_urls.join("|")),
                ],
            )
            .await?;
    }
    if urls.is_empty() {
        return Ok(());
    }
    client
        .post_form(
            "torrents/addTrackers",
            &[
                ("hash".to_string(), hash.to_string()),
                ("urls".to_string(), urls.join("\n")),
            ],
        )
        .await
}

// ---------------------------------------------------------------------------
// 开关：顺序下载 / 分类 / 保存路径 / 队列
// ---------------------------------------------------------------------------

pub(crate) async fn set_torrent_flags(
    client: &Client,
    ids: &[i64],
    flags: TorrentFlagPatch,
) -> Result<(), anyhow::Error> {
    if flags.empty() {
        return Ok(());
    }
    let hashes = client.require_hashes(ids)?;
    if let Some(seq) = flags.sequential_download {
        set_sequential_download(client, &hashes, seq).await?;
    }
    if !flags.groups.is_empty() {
        let category = flags.groups.first().cloned().unwrap_or_default();
        if !category.is_empty() {
            client
                .post_form("torrents/createCategory", &[("category".to_string(), category.clone())])
                .await?;
        }
        client
            .post_form(
                "torrents/setCategory",
                &[
                    ("hashes".to_string(), hashes.clone()),
                    ("category".to_string(), category),
                ],
            )
            .await?;
        invalidate(client);
    }
    Ok(())
}

async fn set_sequential_download(
    client: &Client,
    hashes: &str,
    want: bool,
) -> Result<(), anyhow::Error> {
    let params = [("hashes".to_string(), hashes.to_string())];
    let infos: Vec<TorrentInfo> = client.get_json("torrents/info", &params).await?;
    let diff: Vec<String> = infos
        .into_iter()
        .filter(|t| t.sequential_download != want)
        .map(|t| t.hash)
        .filter(|h| !h.is_empty())
        .collect();
    if diff.is_empty() {
        return Ok(());
    }
    client
        .post_form("torrents/toggleSequentialDownload", &[("hashes".to_string(), diff.join("|"))])
        .await
}

pub(crate) async fn set_torrent_location(
    client: &Client,
    id: i64,
    location: String,
    r#move: bool,
) -> Result<(), anyhow::Error> {
    let hash = client.hash_for(id);
    if hash.is_empty() {
        anyhow::bail!("种子 {id} 不存在（可能已删除，请刷新列表）");
    }
    if !r#move {
        anyhow::bail!("qBittorrent 不支持仅修改指向，请勾选「同时移动文件」");
    }
    invalidate(client);
    client
        .post_form(
            "torrents/setLocation",
            &[
                ("hashes".to_string(), hash),
                ("location".to_string(), location),
            ],
        )
        .await
}

pub(crate) async fn queue_move(
    client: &Client,
    ids: &[i64],
    direction: &str,
) -> Result<(), anyhow::Error> {
    let hashes = client.require_hashes(ids)?;
    let endpoint = match direction {
        "top" => "torrents/topPrio",
        "bottom" => "torrents/bottomPrio",
        "up" => "torrents/increasePrio",
        "down" => "torrents/decreasePrio",
        other => anyhow::bail!("不支持的队列方向: {other}"),
    };
    client.post_form(endpoint, &[("hashes".to_string(), hashes)]).await
}

// ---------------------------------------------------------------------------
// 分享限制读取
// ---------------------------------------------------------------------------

struct ShareLimitsState {
    ratio: Option<f64>,
    seeding_time: Option<i64>,
    inactive: Option<i64>,
    action: String,
    mode: String,
}

/// 分享限制解析结果（哨兵值：-1 不限 / -2 跟随全局）。
struct ResolvedShareLimits {
    ratio: Option<f64>,
    seeding_time: Option<i64>,
    inactive: Option<i64>,
}

/// 按面板补丁与现有设置解析 ratio / seeding / idle 目标（纯函数，便于单测）。
/// 对齐 Go SetTorrent 的模式翻译：
///   - ratio 分支：默认 -2；模式 2 → -1/-1；填了正数 limit → 用该正数（模式 2 时长仍 -1）。
///   - idle 分支：默认 -2；填了正数 limit → 用该值；仅模式 2 → -1。
fn resolve_share_limits(
    patch: &TorrentPatch,
    limits: &ShareLimitsState,
) -> ResolvedShareLimits {
    let mut ratio = limits.ratio;
    let mut seeding_time = limits.seeding_time;
    let mut inactive = limits.inactive;

    if patch.seed_ratio_limit.is_some() || patch.seed_ratio_mode.is_some() {
        ratio = Some(-2.0);
        seeding_time = Some(-2);
        if patch.seed_ratio_mode == Some(2) {
            ratio = Some(-1.0);
            seeding_time = Some(-1);
        }
        if let Some(rl) = patch.seed_ratio_limit {
            if rl > 0.0 {
                ratio = Some(rl);
                // 单种覆盖：时长仍跟随全局；「不限」时时长也置 -1。
                if patch.seed_ratio_mode == Some(2) {
                    seeding_time = Some(-1);
                }
            }
        }
    }
    if patch.seed_idle_limit_min.is_some() || patch.seed_idle_mode.is_some() {
        inactive = Some(-2);
        if let Some(idle) = patch.seed_idle_limit_min {
            if idle > 0 {
                inactive = Some(idle);
            }
        } else if patch.seed_idle_mode == Some(2) {
            inactive = Some(-1);
        }
    }

    ResolvedShareLimits {
        ratio,
        seeding_time,
        inactive,
    }
}

async fn current_share_limits(
    client: &Client,
    hashes: &str,
) -> Result<ShareLimitsState, anyhow::Error> {
    let params = [("hashes".to_string(), hashes.to_string())];
    let infos: Vec<TorrentInfo> = client.get_json("torrents/info", &params).await?;
    let Some(first) = infos.first() else {
        anyhow::bail!("种子不存在（可能已删除，请刷新列表）");
    };
    Ok(ShareLimitsState {
        ratio: (first.ratio_limit >= 0.0).then_some(first.ratio_limit),
        seeding_time: (first.seeding_time_limit >= 0).then_some(first.seeding_time_limit),
        inactive: (first.inactive_seeding_time_limit >= 0)
            .then_some(first.inactive_seeding_time_limit),
        action: if first.share_limit_action.trim().is_empty() {
            "Default".to_string()
        } else {
            first.share_limit_action.trim().to_string()
        },
        mode: if first.share_limits_mode.trim().is_empty() {
            "Default".to_string()
        } else {
            first.share_limits_mode.trim().to_string()
        },
    })
}

// ---------------------------------------------------------------------------
// 重命名：文件 / 顶层目录
// ---------------------------------------------------------------------------

pub(crate) async fn rename_file(
    client: &Client,
    id: i64,
    path: String,
    name: String,
) -> Result<(), anyhow::Error> {
    let hash = client.hash_for(id);
    if hash.is_empty() {
        anyhow::bail!("种子 {id} 不存在（可能已删除，请刷新列表）");
    }
    let new_name = name.trim().to_string();
    if new_name.is_empty() {
        anyhow::bail!("新名称不能为空");
    }
    if path.trim().is_empty() || name == torrent_name(client, &hash).await? {
        rename_top_level(client, &hash, &new_name).await?;
    } else {
        let form = &[
            ("hash".to_string(), hash.clone()),
            ("oldPath".to_string(), path.clone()),
            ("newName".to_string(), new_name),
        ];
        if let Err(e) = client.post_known("torrents/renameFile", form).await {
            if e.downcast_ref::<super::client::ErrEndpointMissing>().is_some() {
                client
                    .post_form("torrents/renameFolder", form)
                    .await?;
            } else {
                return Err(e);
            }
        }
    }
    invalidate(client);
    Ok(())
}

async fn torrent_name(client: &Client, hash: &str) -> Result<String, anyhow::Error> {
    let params = [("hashes".to_string(), hash.to_string())];
    let infos: Vec<TorrentInfo> = client.get_json("torrents/info", &params).await?;
    Ok(infos.first().map(|t| t.name.clone()).unwrap_or_default())
}

struct RenameStep {
    old: String,
    new: String,
    folder: bool,
}

async fn rename_top_level(
    client: &Client,
    hash: &str,
    new_name: &str,
) -> Result<(), anyhow::Error> {
    let params = [("hash".to_string(), hash.to_string())];
    let files: Vec<TorrentFile> = client
        .get_json("torrents/files", &params)
        .await
        .unwrap_or_default();
    if files.is_empty() {
        anyhow::bail!("种子尚无文件信息");
    }
    let old_name = torrent_name(client, hash).await?;
    let plan = plan_top_level_rename(&files, &old_name, new_name);
    for step in plan {
        let endpoint = if step.folder {
            "torrents/renameFolder"
        } else {
            "torrents/renameFile"
        };
        let form = &[
            ("hash".to_string(), hash.to_string()),
            ("oldPath".to_string(), step.old),
            ("newName".to_string(), step.new),
        ];
        client.post_form(endpoint, form).await?;
    }
    invalidate(client);
    Ok(())
}

fn plan_top_level_rename(
    files: &[TorrentFile],
    old_name: &str,
    new_name: &str,
) -> Vec<RenameStep> {
    let mut prefixes: Vec<Option<String>> = Vec::with_capacity(files.len());
    let mut has_bare_top_level = false;
    for f in files {
        let mut parts = f.name.splitn(2, '/');
        match (parts.next(), parts.next()) {
            (Some(prefix), Some(_)) => prefixes.push(Some(prefix.to_string())),
            _ => {
                prefixes.push(None);
                has_bare_top_level = true;
            }
        }
    }

    let mut all_folder = true;
    for p in &prefixes {
        if p.as_deref() != Some(old_name) {
            all_folder = false;
            break;
        }
    }

    let mut steps: Vec<RenameStep> = Vec::new();
    if all_folder && has_bare_top_level {
        // 顶层目录 + 裸文件（旧版 qB 混合结构）。
        steps.push(RenameStep {
            old: old_name.to_string(),
            new: new_name.to_string(),
            folder: true,
        });
        for (f, p) in files.iter().zip(prefixes.iter()) {
            if p.is_some() {
                let rest = f.name.trim_start_matches(&format!("{old_name}/"));
                steps.push(RenameStep {
                    old: f.name.clone(),
                    new: format!("{new_name}/{rest}"),
                    folder: false,
                });
            }
        }
        return steps;
    }
    if all_folder {
        for (f, _) in files.iter().zip(prefixes.iter()) {
            let rest = f.name.trim_start_matches(&format!("{old_name}/"));
            steps.push(RenameStep {
                old: f.name.clone(),
                new: format!("{new_name}/{rest}"),
                folder: false,
            });
        }
        steps.insert(0, RenameStep {
            old: old_name.to_string(),
            new: new_name.to_string(),
            folder: true,
        });
        return steps;
    }
    if !has_bare_top_level {
        for (f, p) in files.iter().zip(prefixes.iter()) {
            if p.as_deref() == Some(old_name) {
                let rest = f.name.trim_start_matches(&format!("{old_name}/"));
                steps.push(RenameStep {
                    old: f.name.clone(),
                    new: format!("{new_name}/{rest}"),
                    folder: false,
                });
            }
        }
        steps.insert(0, RenameStep {
            old: old_name.to_string(),
            new: new_name.to_string(),
            folder: true,
        });
        return steps;
    }
    // 混合：顶层裸文件直接改名，目录内文件换前缀。
    for (f, p) in files.iter().zip(prefixes.iter()) {
        match p.as_deref() {
            Some(old) if old == old_name => {
                let rest = f.name.trim_start_matches(&format!("{old_name}/"));
                steps.push(RenameStep {
                    old: f.name.clone(),
                    new: format!("{new_name}/{rest}"),
                    folder: false,
                });
            }
            None => steps.push(RenameStep {
                old: f.name.clone(),
                new: new_name.to_string(),
                folder: false,
            }),
            _ => {}
        }
    }
    steps
}

// ---------------------------------------------------------------------------
// Tracker 全局替换
// ---------------------------------------------------------------------------

pub(crate) async fn replace_tracker(
    client: &Client,
    from: &str,
    to: &str,
    append_mode: bool,
) -> Result<(i64, Vec<String>), anyhow::Error> {
    let all = all_hashes(client).await?;
    let trackers = tracker_map(client, &all).await?;
    let regex = regex::Regex::new(from).map_err(|e| anyhow!("Tracker 正则无效: {e}"))?;

    let mut affected = 0;
    let mut names: Vec<String> = Vec::new();

    for h in all {
        let urls = trackers.get(&h).cloned().unwrap_or_default();
        let matched = urls.iter().any(|u| regex.is_match(u) || (!append_mode && u == from));
        if !matched {
            continue;
        }
        let mut next: Vec<String> = if append_mode {
            let mut n = urls.clone();
            n.push(to.to_string());
            n
        } else {
            urls.iter()
                .map(|u| if regex.is_match(u) || u == from { to.to_string() } else { u.clone() })
                .collect()
        };
        next.sort();
        next.dedup();
        let prev: HashSet<&String> = urls.iter().collect();
        if next.iter().collect::<HashSet<_>>() == prev {
            continue;
        }
        replace_tracker_list(client, &h, &next).await?;
        affected += 1;
        if let Some(name) = find_torrent_info_by_hash(client, &h)
            .await?
            .map(|t| t.name)
        {
            names.push(name);
        }
    }
    drop_tracker_cache(client, &[]);
    invalidate(client);
    Ok((affected, names))
}

// ---------------------------------------------------------------------------
// Bencode 工具：从 .torrent 字节流提取 info 哈希
// ---------------------------------------------------------------------------

/// 解析 .torrent 的 info 字典并返回其 SHA1 十六进制哈希。
pub(crate) fn info_hash_from_torrent(data: &[u8]) -> String {
    let Some(info) = benc_dict_value(data, b"info") else {
        return String::new();
    };
    let digest = sha1::Sha1::digest(info);
    hex_encode(digest.as_slice())
}

/// bencode 嵌套深度上限，防止畸形样本递归撑爆栈。
const BENC_MAX_DEPTH: usize = 1000;

fn benc_dict_value<'a>(data: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    if data.first() != Some(&b'd') {
        return None;
    }
    let mut pos = 1;
    loop {
        if data.get(pos) == Some(&b'e') {
            return None;
        }
        let (k, next) = benc_bytes(data, pos)?;
        if k == key {
            let (_, v_end) = benc_skip(data, next, 0)?;
            if v_end > data.len() || next > v_end {
                return None;
            }
            return Some(&data[next..v_end]);
        }
        let (_, next) = benc_skip(data, next, 0)?;
        pos = next;
    }
}

/// 跳过 bencode 原子 / 容器，返回新的位置。
fn benc_skip(data: &[u8], pos: usize, depth: usize) -> Option<(usize, usize)> {
    if depth > BENC_MAX_DEPTH {
        return None;
    }
    match data.get(pos)? {
        b'i' => {
            let rel = data[pos..].iter().position(|&b| b == b'e')?;
            let end = pos + rel + 1;
            if end > data.len() {
                return None;
            }
            Some((pos, end))
        }
        b'l' | b'd' => {
            let mut p = pos + 1;
            loop {
                if data.get(p) == Some(&b'e') {
                    return Some((pos, p + 1));
                }
                let (_, n) = benc_skip(data, p, depth + 1)?;
                p = n;
            }
        }
        _ => benc_bytes(data, pos).map(|(_, n)| (pos, n)),
    }
}

/// 解析 bencode 字节串 `<len>:<bytes>`。
fn benc_bytes(data: &[u8], pos: usize) -> Option<(&[u8], usize)> {
    if pos >= data.len() {
        return None;
    }
    let rel = data[pos..].iter().position(|&b| b == b':')?;
    let colon = pos + rel;
    if colon == pos {
        return None;
    }
    let len: usize = std::str::from_utf8(&data[pos..colon])
        .ok()?
        .parse()
        .ok()?;
    let start = colon + 1;
    let end = start.checked_add(len)?;
    // 边界校验：声明长度不得超过剩余字节（Go bencBytes 同口径），否则越界切片 panic。
    if end > data.len() {
        return None;
    }
    Some((&data[start..end], end))
}

// ---------------------------------------------------------------------------
// 编码小工具
// ---------------------------------------------------------------------------

fn hex_encode(bytes: &[u8]) -> String {
    hex::encode(bytes)
}

const BASE32_ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn base32_decode(input: &str) -> Option<Vec<u8>> {
    let input = input.to_uppercase();
    let chars: Vec<u8> = input.bytes().filter(|&b| b != b'=').collect();
    let mut out = Vec::with_capacity(chars.len() / 8 * 5);
    let mut buffer = 0u32;
    let mut bits = 0;
    for c in chars {
        let idx = BASE32_ALPHABET.iter().position(|&a| a == c)?;
        buffer = (buffer << 5) | (idx as u32);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    use crate::driver::TorrentPatch;

    #[test]
    fn benc_bytes_valid_roundtrip() {
        let data = b"5:hello";
        let (bytes, next) = benc_bytes(data, 0).expect("合法字节串应解析成功");
        assert_eq!(bytes, b"hello");
        assert_eq!(next, 7);
    }

    #[test]
    fn benc_bytes_declared_len_overflow_returns_none_not_panic() {
        // 声明 100 字节，实际只有 2 字节：必须返回 None，不得越界切片。
        let data = b"100:ab";
        assert!(benc_bytes(data, 0).is_none());
    }

    #[test]
    fn benc_bytes_truncated_len_prefix_returns_none() {
        // 长度前缀被截断（冒号后无内容）。
        let data = b"12";
        assert!(benc_bytes(data, 0).is_none());
    }

    #[test]
    fn benc_dict_value_extracts_info_on_valid_torrent() {
        // d4:infod6:pieces0:ee —— info 为空字典片段。
        let data = b"d4:infod6:pieces0:ee";
        let info = benc_dict_value(data, b"info").expect("应取到 info 字典");
        assert_eq!(info, b"d6:pieces0:e");
    }

    #[test]
    fn benc_dict_value_malformed_value_returns_none_not_panic() {
        // info 字典内字节串声明超长，整体应优雅返回 None。
        let data = b"d4:infod100:abee";
        assert!(benc_dict_value(data, b"info").is_none());
    }

    #[test]
    fn info_hash_from_truncated_torrent_is_empty() {
        // 缺少收尾 e 的截断样本：解析应优雅失败，返回空哈希而非 panic。
        let data = b"d4:infod5:pieces2:xy";
        assert!(info_hash_from_torrent(data).is_empty());
    }

    #[test]
    fn legacy_add_failure_only_flags_fails() {
        // 空体 / Ok. / 其他纯文本均为成功；仅 Fails.（忽略大小写）判失败。
        assert!(check_legacy_add_failure(b"").is_ok());
        assert!(check_legacy_add_failure(b"Ok.").is_ok());
        assert!(check_legacy_add_failure(b"some plain message").is_ok());
        assert!(check_legacy_add_failure(b"Fails.").is_err());
        assert!(check_legacy_add_failure(b"fails.").is_err());
        // JSON 报告不走纯文本失败判定。
        assert!(check_legacy_add_failure(b"{\"added_torrent_ids\":[]}").is_ok());
    }

    #[test]
    fn add_report_non_json_is_none() {
        assert!(parse_add_report(b"").unwrap().is_none());
        assert!(parse_add_report(b"Ok.").unwrap().is_none());
    }

    #[test]
    fn add_report_surfaces_failure_count() {
        let body = br#"{"added_torrent_ids":[],"success_count":0,"pending_count":0,"failure_count":2}"#;
        assert!(parse_add_report(body).is_err());
    }

    #[test]
    fn add_report_zero_success_pending_is_error() {
        let body = br#"{"added_torrent_ids":[],"success_count":0,"pending_count":0,"failure_count":0}"#;
        assert!(parse_add_report(body).is_err());
    }

    #[test]
    fn add_report_valid_ids_parsed() {
        let body = br#"{"added_torrent_ids":["abc123"],"success_count":1,"pending_count":0,"failure_count":0}"#;
        let rep = parse_add_report(body).unwrap().expect("应有报告");
        assert_eq!(rep.added_ids, vec!["abc123".to_string()]);
    }

    fn base_limits() -> ShareLimitsState {
        ShareLimitsState {
            ratio: Some(1.0),
            seeding_time: Some(60),
            inactive: Some(30),
            action: "Default".to_string(),
            mode: "Default".to_string(),
        }
    }

    #[test]
    fn share_limits_keep_current_when_no_share_fields() {
        let patch = TorrentPatch::default();
        let resolved = resolve_share_limits(&patch, &base_limits());
        assert_eq!(resolved.ratio, Some(1.0));
        assert_eq!(resolved.seeding_time, Some(60));
        assert_eq!(resolved.inactive, Some(30));
    }

    #[test]
    fn share_limits_mode_unlimited_maps_to_minus_one() {
        let mut patch = TorrentPatch::default();
        patch.seed_ratio_mode = Some(2);
        patch.seed_idle_mode = Some(2);
        let resolved = resolve_share_limits(&patch, &base_limits());
        assert_eq!(resolved.ratio, Some(-1.0));
        assert_eq!(resolved.seeding_time, Some(-1));
        assert_eq!(resolved.inactive, Some(-1));
    }

    #[test]
    fn share_limits_explicit_ratio_keeps_seeding_global() {
        let mut patch = TorrentPatch::default();
        patch.seed_ratio_limit = Some(1.5);
        patch.seed_ratio_mode = Some(1);
        let resolved = resolve_share_limits(&patch, &base_limits());
        assert_eq!(resolved.ratio, Some(1.5));
        assert_eq!(resolved.seeding_time, Some(-2));
        assert_eq!(resolved.inactive, Some(30));
    }

    #[test]
    fn share_limits_idle_limit_and_unlimited_mode() {
        let mut patch = TorrentPatch::default();
        patch.seed_idle_limit_min = Some(45);
        let resolved = resolve_share_limits(&patch, &base_limits());
        assert_eq!(resolved.inactive, Some(45));

        let mut patch2 = TorrentPatch::default();
        patch2.seed_idle_mode = Some(2);
        let resolved2 = resolve_share_limits(&patch2, &base_limits());
        assert_eq!(resolved2.inactive, Some(-1));
    }
}
