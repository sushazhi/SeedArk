//! 初始种子集与数据生成：站点池、样本名称/标签/分类、状态轮转、
//! 磁力元数据到达、对端/tracker/文件列表生成。对齐 Go 原版 `seed.go`。

use super::types::{FileEntry, Peer, PendingHttpAdd, Tracker, Torrent};
use super::util::*;
use super::Inner;
use serde_json::Value;

/// qBittorrent 表示「未知剩余时间」的哨兵值（驱动据此还原为 -1）。
pub const ETA_UNKNOWN: i64 = 8640000;

/// 假站点：announce URL + 是否私有（私有站拿不到 swarm 统计）。
pub struct SiteSpec {
    pub site: &'static str,
    pub announce: &'static str,
    pub private: bool,
}

pub const SEED_SITES: &[SiteSpec] = &[
    SiteSpec {
        site: "tracker.example-tracker.org",
        announce: "https://tracker.example-tracker.org/announce",
        private: false,
    },
    SiteSpec {
        site: "open-mirror.net",
        announce: "udp://open-mirror.net:6969/announce",
        private: false,
    },
    SiteSpec {
        site: "private-hd.club",
        announce: "https://private-hd.club/tracker.php",
        private: true,
    },
    SiteSpec {
        site: "public.pushep.com",
        announce: "udp://public.pushep.com:1337/announce",
        private: false,
    },
];

/// 额外 announce 池：公共种子常挂多级 tracker，用于验证 tier 与多 tracker 展示。
pub const EXTRA_TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "http://tracker.public.pushep.com:80/announce",
];

pub const SAMPLE_NAMES: &[&str] = &[
    "ubuntu-24.04-desktop-amd64.iso",
    "Big.Buck.Bunny.2008.1080p.BluRay.x264",
    "The.Wire.S01E01.720p.WEB-DL",
    "debian-12.5.0-amd64-DVD-1.iso",
    "archlinux-2024.06.01-x86_64.iso",
    "Nature.Documentary.Oceans.2160p.HDR",
    "fedora-workstation-live-40.iso",
    "Indie.Game.Soundtrack.FLAC",
    "openSUSE-Tumbleweed-DVD-x86_64.iso",
    "Blender.Foundation.Sintel.4K",
    "KDE.Plasma.Wallpapers.Pack",
    "LibreOffice.Help.Docs.All.Langs",
    "Vintage.Film.Collection.Remastered",
    "Machine.Learning.Course.Notes.PDF",
];

/// qBittorrent 侧标签（tags），与 trmock 的 labels 同源。
pub const SAMPLE_TAGS: &[&[&str]] = &[
    &["linux", "iso"],
    &["video", "hd"],
    &["video"],
    &["iso"],
    &["linux"],
    &["video", "4k"],
    &[],
    &["audio", "flac"],
    &["docs"],
    &[],
    &["wallpapers"],
    &["docs", "iso"],
    &["video"],
    &["docs"],
];

/// qBittorrent 独有维度：分类（category）。面板把分类并入 labels 展示，
/// 因此这里刻意让部分种子带分类，验证驱动的标签/分类拆分逻辑。
pub const SAMPLE_CATEGORIES: &[&str] = &["", "", "movies", "linux", "tv", "", "docs"];

pub const SAMPLE_DIRS: &[&str] = &[
    "/downloads",
    "/downloads/media",
    "/volume1/video",
    "/downloads/linux",
];

/// 状态轮转：任意种子数量下都能同时看到下载、做种、停滞、排队、强制、
/// 停止、磁力等场景，覆盖驱动 mapState 的全部分支。
pub const STATE_CYCLE: &[&str] = &[
    "downloading",
    "uploading",
    "stalledDL",
    "stalledUP",
    "queuedDL",
    "queuedUP",
    "forcedUP",
    "stoppedUP",
    "stoppedDL",
    "metaDL",
];

/// 生成初始种子集，并注册分类表（qBittorrent 的分类是独立对象）。
pub(crate) fn seed_torrents(inner: &mut Inner, n: i64) {
    let now = now_unix();
    for i in 0..n {
        let site = &SEED_SITES[(i as usize) % SEED_SITES.len()];
        let name = SAMPLE_NAMES[(i as usize) % SAMPLE_NAMES.len()];
        let mut state = STATE_CYCLE[(i as usize) % STATE_CYCLE.len()].to_string();
        if i % 13 == 12 {
            state = "error".to_string(); // 少量报错样本，验证面板的错误列与红色状态
        }
        if inner.opts.compat == "4.x" {
            // 4.x 只有 pausedDL/pausedUP（stopped* 是 5.0 引入的）
            state = state.replace("stoppedUP", "pausedUP").replace("stoppedDL", "pausedDL");
        }

        let category = SAMPLE_CATEGORIES[(i as usize) % SAMPLE_CATEGORIES.len()].to_string();
        let mut dir = SAMPLE_DIRS[(i as usize) % SAMPLE_DIRS.len()].to_string();
        if !category.is_empty() {
            dir = format!("{}/{}", dir, category);
        }
        let tags: Vec<String> = SAMPLE_TAGS[(i as usize) % SAMPLE_TAGS.len()]
            .iter()
            .map(|s| s.to_string())
            .collect();

        let private = site.private || inner.rng.intn(5) == 0;
        let auto_tmm = inner.rng.intn(4) != 0;
        let created_by = format!(
            "qBittorrent v{}.{}.{}",
            4 + inner.rng.intn(2),
            inner.rng.intn(7),
            inner.rng.intn(4)
        );
        let size = guess_size(&mut inner.rng, name);
        let mut t = Torrent {
            hash: rand_hex(&mut inner.rng),
            infohash_v1: String::new(),
            name: name.to_string(),
            state,
            size,
            save_path: dir.clone(),
            category: category.clone(),
            tags,
            private,
            auto_tmm,
            created_by,
            creation_date: now - (90 + inner.rng.intn(600)) * 24 * 3600,
            // 添加时间按序号递增：列表默认按 added_on 排序，
            // 让测试里 list[0] 稳定落在 downloading 状态
            added_on: now - (n - i) * 48 * 3600 + inner.rng.intn(6 * 3600),
            comment: "mock torrent for development (qbmock)".to_string(),
            has_metadata: true,
            dl_limit: -1,
            ul_limit: -1,
            ratio_limit: -2.0,
            seeding_time_limit: -2,
            inactive_seeding_time_limit: -2,
            priority: i + 1,
            seq_dl: i % 7 == 3,
            reannounce: 300 + inner.rng.intn(1200),
            base_down: 1024 * 1024 + inner.rng.i63n(12 * 1024 * 1024),
            base_up: 128 * 1024 + inner.rng.i63n(3 * 1024 * 1024),
            // 以下字段在 assign_torrent_state 中补齐
            progress: 0.0,
            dl_speed: 0,
            ul_speed: 0,
            eta: ETA_UNKNOWN,
            num_seeds: 0,
            num_leechs: 0,
            num_complete: 0,
            num_incomplete: 0,
            ratio: 0.0,
            content_path: String::new(),
            downloaded: 0,
            uploaded: 0,
            downloaded_session: 0,
            uploaded_session: 0,
            completion_on: 0,
            last_activity: now,
            time_active: 0,
            seeding_time: 0,
            force_start: false,
            availability: 1.0,
            magnet_uri: String::new(),
            share_limit_action: String::new(),
            share_limits_mode: String::new(),
            files: Vec::new(),
            trackers: Vec::new(),
            peers: Default::default(),
            pieces: Vec::new(),
            piece_done: 0,
            check_progress: 0.0,
            true_progress: 0.0,
            prev_state: String::new(),
            meta_age: 0,
        };
        t.infohash_v1 = t.hash.clone();
        t.magnet_uri = format!(
            "magnet:?xt=urn:btih:{}&dn={}",
            t.hash,
            t.name.replace(' ', "%20")
        );
        // state=="error" 的种子挂 broken tracker；另留一个 state 正常但 tracker
        // 全部失败（Status=5）的样本，用于验证列表路径也能推导出种子级 tracker 错误。
        let broken_tracker = t.state == "error" || i % 11 == 10;
        t.trackers = gen_trackers(&mut inner.rng, site, t.private, broken_tracker);
        t.availability = 1.0;
        assign_torrent_state(inner, &mut t, now);
        inner.torrents.insert(t.hash.clone(), t);
        if !category.is_empty() {
            inner.cats.entry(category).or_insert(dir);
        }
    }
}

/// 按状态布置进度、速率、连接数与时间字段。
fn assign_torrent_state(inner: &mut Inner, t: &mut Torrent, now: i64) {
    match t.state.as_str() {
        "downloading" | "forcedDL" => {
            t.progress = 0.05 + inner.rng.f66() * 0.8;
            set_swarm(&mut inner.rng, t, 2, 10, 1, 8);
            dl_tick(t, &mut inner.rng, now);
        }
        "stalledDL" => {
            // 停滞 = 已连接但无人可传，速率归零
            t.progress = 0.1 + inner.rng.f66() * 0.7;
            t.num_seeds = 0;
            t.num_leechs = 0;
            idle(t);
        }
        "queuedDL" => {
            t.progress = inner.rng.f66() * 0.5;
            t.num_seeds = 0;
            t.num_leechs = 0;
            idle(t);
        }
        "uploading" | "forcedUP" => {
            completed(t, now, &mut inner.rng);
            set_swarm(&mut inner.rng, t, 0, 0, 2, 10);
            t.ul_speed = jitter(&mut inner.rng, t.base_up);
            t.eta = ETA_UNKNOWN;
        }
        "stalledUP" => {
            completed(t, now, &mut inner.rng);
            set_swarm(&mut inner.rng, t, 0, 0, 0, 0);
            idle(t);
        }
        "queuedUP" => {
            completed(t, now, &mut inner.rng);
            set_swarm(&mut inner.rng, t, 0, 0, 0, 0);
            idle(t);
        }
        "metaDL" => {
            // 磁力尚未拿到元数据：无体积、无文件、连接数未知（-1）
            t.has_metadata = false;
            t.size = 0;
            t.progress = 0.0;
            t.num_seeds = -1;
            t.num_leechs = -1;
            t.num_complete = -1;
            t.num_incomplete = -1;
            t.availability = -1.0;
            idle(t);
        }
        "error" => {
            t.progress = inner.rng.f66() * 0.6;
            set_swarm(&mut inner.rng, t, 0, 0, 0, 0);
            idle(t);
        }
        _ => {
            // stoppedUP / stoppedDL / pausedUP / pausedDL
            if t.state == "stoppedUP" || t.state == "pausedUP" {
                completed(t, now, &mut inner.rng);
            } else {
                t.progress = inner.rng.f66() * 0.9;
            }
            set_swarm(&mut inner.rng, t, 0, 0, 0, 0);
            idle(t);
        }
    }
    t.seeding_time_limit = -2;
    if t.progress >= 1.0 {
        t.seeding_time = inner.rng.intn(60 * 3600);
    }
    t.time_active = now - t.added_on - inner.rng.intn(3600);
    if t.time_active < 0 {
        t.time_active = 0;
    }
    if t.state == "metaDL" {
        t.meta_age = inner.rng.intn(4);
    }
    // Downloaded / Uploaded 是 Step 推进的基准，必须与 Progress 对齐，
    // 否则第一帧就会把进度拽回 0
    if t.progress < 1.0 && t.size > 0 {
        t.downloaded = (t.size as f64 * t.progress) as i64;
    }
    if t.uploaded == 0 {
        t.uploaded = (t.downloaded as f64 * inner.rng.f66() * 0.6) as i64;
    }
    if t.downloaded > 0 {
        t.ratio = t.uploaded as f64 / t.downloaded as f64;
    }
    fill_content(t, &mut inner.rng);
    if t.has_metadata {
        t.peers = gen_peers(&mut inner.rng, t, now);
    }
}

/// 按下载速率刷新一帧速率与 ETA。
fn dl_tick(t: &mut Torrent, rng: &mut Rng, now: i64) {
    t.dl_speed = jitter(rng, t.base_down);
    t.ul_speed = jitter(rng, t.base_up / 4);
    let left = t.size - (t.size as f64 * t.progress) as i64;
    if t.dl_speed > 0 && left > 0 {
        t.eta = left / t.dl_speed;
    } else {
        t.eta = ETA_UNKNOWN;
    }
    t.last_activity = now;
}

/// 布置「已下载完」的字段。
fn completed(t: &mut Torrent, now: i64, rng: &mut Rng) {
    t.progress = 1.0;
    t.completion_on = now - rng.intn(72 * 3600);
    t.downloaded = t.size;
    t.uploaded = (t.size as f64 * (0.3 + rng.f66() * 4.0)) as i64;
    t.last_activity = now;
}

/// 静止帧：速率归零、ETA 未知、活动时间是最近一次心跳。
fn idle(t: &mut Torrent) {
    t.dl_speed = 0;
    t.ul_speed = 0;
    t.eta = ETA_UNKNOWN;
    t.last_activity = now_unix() - 600;
}

/// 布置已连接做种者/下载者与全群数量（私有站点的总数 qB 拿不到，报 -1）。
pub(crate) fn set_swarm(rng: &mut Rng, t: &mut Torrent, seed_lo: i64, seed_hi: i64, leech_lo: i64, leech_hi: i64) {
    t.num_seeds = rand_int(rng, seed_lo, seed_hi);
    t.num_leechs = rand_int(rng, leech_lo, leech_hi);
    if t.private {
        t.num_complete = -1;
        t.num_incomplete = -1;
        return;
    }
    t.num_complete = t.num_seeds + rand_int(rng, 3, 200);
    t.num_incomplete = t.num_leechs + rand_int(rng, 0, 60);
}

fn rand_int(rng: &mut Rng, lo: i64, hi: i64) -> i64 {
    if hi <= lo {
        return lo;
    }
    lo + rng.intn(hi - lo + 1)
}

/// 主 tracker + 公共种子的额外 tracker。
fn gen_trackers(rng: &mut Rng, site: &SiteSpec, private: bool, broken: bool) -> Vec<Tracker> {
    let mk = |u: &str, tier: i64, rng: &mut Rng| -> Tracker {
        let mut tr = Tracker {
            url: u.to_string(),
            tier,
            status: 2,
            msg: "Working".to_string(),
            num_peers: rand_int(rng, 5, 80),
            num_seeds: 0,
            num_leechers: 0,
            num_downloaded: 0,
        };
        if private {
            // 私有站不返回 swarm 统计，qB 报 0
            tr.num_seeds = 0;
            tr.num_leechers = 0;
            tr.num_downloaded = 0;
        } else {
            tr.num_seeds = rand_int(rng, 3, 300);
            tr.num_leechers = rand_int(rng, 0, 80);
            tr.num_downloaded = rand_int(rng, 10, 5000);
        }
        tr
    };
    let mut out = vec![mk(site.announce, 0, rng)];
    if broken {
        out[0].status = 5; // WebAPI 2.13+：tracker 报错
        out[0].msg = "Could not connect to tracker".to_string();
        out[0].num_peers = 0;
        out[0].num_seeds = 0;
        out[0].num_leechers = 0;
        return out;
    }
    if !private {
        let extra: Vec<&str> = EXTRA_TRACKERS.to_vec();
        for i in 0..rng.intn(3) {
            out.push(mk(extra[(i as usize) % extra.len()], i + 1, rng));
        }
    }
    out
}

/// 按名称线索给出量级合理的体积：ISO 数 GB、4K 数十 GB、文档几十 MB。
fn guess_size(rng: &mut Rng, name: &str) -> i64 {
    const MB: i64 = 1024 * 1024;
    let lower = name.to_lowercase();
    if lower.contains(".iso") {
        return 2048 * MB + rng.i63n(4096 * MB);
    }
    if lower.contains("2160p") || lower.contains("4k") {
        return 8192 * MB + rng.i63n(18 * 1024 * MB);
    }
    if lower.contains("1080p") || lower.contains("720p") {
        return 2048 * MB + rng.i63n(8 * 1024 * MB);
    }
    if lower.contains("flac") {
        return 200 * MB + rng.i63n(600 * MB);
    }
    if lower.contains("wallpaper") {
        return 60 * MB + rng.i63n(400 * MB);
    }
    if lower.contains("pdf") || lower.contains("docs") {
        return 8 * MB + rng.i63n(180 * MB);
    }
    200 * MB + rng.i63n(6 * 1024 * MB)
}

/// qBittorrent 的自动分块策略：体积越大块越大，
/// 同时把块数压在一两万以内，避免 mock 常驻内存过大。
fn piece_size_for(size: i64) -> i64 {
    const KIB: i64 = 1024;
    const MIB: i64 = 1024 * KIB;
    match size {
        s if s >= 16 * 1024 * MIB => 16 * MIB,
        s if s >= 4 * 1024 * MIB => 8 * MIB,
        s if s >= 1024 * MIB => 4 * MIB,
        s if s >= 128 * MIB => 1 * MIB,
        _ => 256 * KIB,
    }
}

/// 依据当前进度生成文件列表与块状态，保证三者自洽：
/// 面板详情同时读 files.progress、pieceStates 与 completed，
/// 任一处漂移都会让「文件进度条 / 块视图 / 总量」互相对不上。
fn fill_content(t: &mut Torrent, rng: &mut Rng) {
    if t.size <= 0 {
        t.files = Vec::new();
        t.pieces = Vec::new();
        t.piece_done = 0;
        return;
    }
    let ps = piece_size_for(t.size);
    let mut pieces = (t.size / ps) as usize;
    if pieces < 1 {
        pieces = 1;
    }
    t.pieces = vec![0; pieces];
    let mut done = (pieces as f64 * clamp01(t.progress)) as usize;
    if done > pieces {
        done = pieces;
    }
    for i in 0..done {
        t.pieces[i] = 2;
    }
    if done < pieces && is_live_download(&t.state) {
        t.pieces[done] = 1; // 正在下载的块
    }
    t.piece_done = done as i32;

    let names = file_names(t, rng);
    t.files = split_files(t, rng, &names, ps, pieces, done);
    // content_path：多文件指向顶层目录，单文件指向文件本身
    if let Some(idx) = names[0].find('/') {
        if idx > 0 {
            t.content_path = format!("{}/{}", t.save_path, &names[0][..idx]);
            return;
        }
    }
    t.content_path = format!("{}/{}", t.save_path, names[0]);
}

/// 生成与名称气质相符的文件名：单文件直接叫种子名，
/// 多文件则落在同名目录下（qBittorrent 的 content_path 语义）。
fn file_names(t: &Torrent, rng: &mut Rng) -> Vec<String> {
    let folder = t.name.trim_end_matches(path_ext(&t.name).as_str());
    let lower = t.name.to_lowercase();
    if lower.contains(".iso") || rng.intn(3) == 0 {
        return vec![t.name.clone()];
    }
    if lower.contains("flac") {
        return vec![
            format!("{}/disc.flac", folder),
            format!("{}/.cue", folder),
            format!("{}/.m3u", folder),
        ];
    }
    if lower.contains("pdf") || lower.contains("docs") {
        return vec![
            format!("{}/notes.pdf", folder),
            format!("{}/README.txt", folder),
        ];
    }
    vec![
        format!("{}/{}.mkv", folder, folder),
        format!("{}/{}.en.srt", folder, folder),
        format!("{}/sample.nfo", folder),
    ]
}

/// 按块区间切分文件，并按已下载块数计算每个文件的进度。
fn split_files(
    t: &Torrent,
    rng: &mut Rng,
    names: &[String],
    ps: i64,
    pieces: usize,
    done: usize,
) -> Vec<FileEntry> {
    let mut shares: Vec<f64> = Vec::with_capacity(names.len());
    let mut total = 0.0;
    for i in 0..names.len() {
        // 主文件占大头，附带文件小
        let share = if i == 0 { 1.0 } else { 0.02 + rng.f66() * 0.1 };
        shares.push(share);
        total += share;
    }
    let mut out = Vec::with_capacity(names.len());
    let mut used_size: i64 = 0;
    let mut used_pieces: i64 = 0;
    for (i, n) in names.iter().enumerate() {
        let mut size = (t.size as f64 * shares[i] / total) as i64;
        if i == names.len() - 1 {
            size = t.size - used_size;
        }
        if size < 1 {
            size = 1;
        }
        let mut cnt = (size / ps) as i64;
        if i == names.len() - 1 {
            cnt = pieces as i64 - used_pieces;
        }
        if cnt < 1 {
            cnt = 1;
        }
        let start = used_pieces;
        let mut end = start + cnt - 1;
        if end > pieces as i64 - 1 {
            end = pieces as i64 - 1;
        }
        let have = clamp_float((done as i64 - start) as f64, 0.0, (end - start + 1) as f64);
        let mut prog = 0.0;
        if end >= start {
            prog = have / (end - start + 1) as f64;
        }
        used_size += size;
        used_pieces = end + 1;
        out.push(FileEntry {
            index: i as i64,
            name: n.clone(),
            size,
            progress: clamp01(prog),
            priority: 1,
            piece_start: start,
            piece_end: end,
            availability: avail_of(t),
        });
    }
    out
}

fn avail_of(t: &Torrent) -> f64 {
    if t.availability < 0.0 {
        return -1.0;
    }
    if t.progress >= 1.0 {
        return 1.0;
    }
    0.7
}

/// 取扩展名（含点），无扩展名返回空串。
fn path_ext(p: &str) -> String {
    let last_dot = p.rfind('.');
    let last_slash = p.rfind('/');
    match last_dot {
        Some(d) if d > last_slash.unwrap_or(0) => p[d..].to_string(),
        _ => String::new(),
    }
}

pub(crate) fn is_live_download(state: &str) -> bool {
    state == "downloading" || state == "forcedDL"
}

/// 添加时的保存路径：显式路径 > 分类路径 > 全局默认。
pub(crate) fn resolve_save_path(inner: &Inner, save_path: &str, category: &str) -> String {
    if !save_path.is_empty() {
        return save_path.trim_end_matches('/').to_string();
    }
    if !category.is_empty() {
        if let Some(cp) = inner.cats.get(category) {
            if !cp.is_empty() {
                return cp.clone();
            }
        }
    }
    if let Some(Value::String(sp)) = inner.prefs.get("save_path") {
        if !sp.is_empty() {
            return sp.clone();
        }
    }
    "/downloads".to_string()
}

/// 通过 .torrent 文件或 http(s) 链接添加的种子：
/// 元数据即时可用，直接落到低进度的下载态（paused 时为停止态）。
pub(crate) fn new_added_torrent(
    inner: &mut Inner,
    hash: &str,
    name: &str,
    paused: bool,
    save_path: &str,
    tags: Vec<String>,
    category: &str,
) -> Torrent {
    let now = now_unix();
    let mut name = name.to_string();
    if name.is_empty() {
        name = format!("torrent-{}", &hash[..8]);
    }
    let size = guess_size(&mut inner.rng, &name);
    let mut t = Torrent {
        hash: hash.to_string(),
        infohash_v1: hash.to_string(),
        name,
        size,
        save_path: resolve_save_path(inner, save_path, category),
        category: category.to_string(),
        tags,
        added_on: now,
        time_active: 0,
        has_metadata: true,
        auto_tmm: save_path.is_empty(),
        availability: 1.0,
        reannounce: 300 + inner.rng.intn(1200),
        created_by: "qBittorrent v5.3.1".to_string(),
        creation_date: now - 24 * 3600,
        comment: "added via qbmock".to_string(),
        magnet_uri: format!("magnet:?xt=urn:btih:{}", hash),
        dl_limit: -1,
        ul_limit: -1,
        ratio_limit: -2.0,
        seeding_time_limit: -2,
        inactive_seeding_time_limit: -2,
        priority: inner.torrents.len() as i64 + 1,
        base_down: 1024 * 1024 + inner.rng.i63n(8 * 1024 * 1024),
        base_up: 128 * 1024 + inner.rng.i63n(2 * 1024 * 1024),
        state: "downloading".to_string(),
        progress: 0.0,
        dl_speed: 0,
        ul_speed: 0,
        eta: ETA_UNKNOWN,
        num_seeds: 0,
        num_leechs: 0,
        num_complete: 0,
        num_incomplete: 0,
        ratio: 0.0,
        content_path: String::new(),
        downloaded: 0,
        uploaded: 0,
        downloaded_session: 0,
        uploaded_session: 0,
        completion_on: 0,
        last_activity: now,
        seeding_time: 0,
        seq_dl: false,
        force_start: false,
        private: false,
        prev_state: String::new(),
        share_limit_action: String::new(),
        share_limits_mode: String::new(),
        files: Vec::new(),
        trackers: Vec::new(),
        peers: Default::default(),
        pieces: Vec::new(),
        piece_done: 0,
        check_progress: 0.0,
        true_progress: 0.0,
        meta_age: 0,
    };
    let site = &SEED_SITES[inner.torrents.len() % SEED_SITES.len()];
    t.trackers = gen_trackers(&mut inner.rng, site, t.private, false);
    if paused {
        super::stop_locked(inner.opts.compat == "4.x", &mut t);
    } else {
        t.state = "downloading".to_string();
    }
    set_swarm(&mut inner.rng, &mut t, 1, 8, 0, 4);
    fill_content(&mut t, &mut inner.rng);
    t.peers = gen_peers(&mut inner.rng, &t, now);
    t
}

/// 磁力链接：停留在 metaDL，等 Step 模拟元数据到达。
pub(crate) fn new_magnet_torrent(
    inner: &mut Inner,
    hash: &str,
    name: &str,
    paused: bool,
    save_path: &str,
    tags: Vec<String>,
    category: &str,
) -> Torrent {
    let now = now_unix();
    let mut t = Torrent {
        hash: hash.to_string(),
        infohash_v1: hash.to_string(),
        name: name.to_string(),
        state: "metaDL".to_string(),
        save_path: resolve_save_path(inner, save_path, category),
        category: category.to_string(),
        tags,
        added_on: now,
        has_metadata: false,
        auto_tmm: save_path.is_empty(),
        availability: -1.0,
        magnet_uri: format!("magnet:?xt=urn:btih:{}", hash),
        dl_limit: -1,
        ul_limit: -1,
        ratio_limit: -2.0,
        seeding_time_limit: -2,
        inactive_seeding_time_limit: -2,
        priority: inner.torrents.len() as i64 + 1,
        num_seeds: -1,
        num_leechs: -1,
        num_complete: -1,
        num_incomplete: -1,
        eta: ETA_UNKNOWN,
        meta_age: 0,
        size: 0,
        progress: 0.0,
        dl_speed: 0,
        ul_speed: 0,
        ratio: 0.0,
        content_path: String::new(),
        downloaded: 0,
        uploaded: 0,
        downloaded_session: 0,
        uploaded_session: 0,
        completion_on: 0,
        last_activity: now,
        time_active: 0,
        seeding_time: 0,
        seq_dl: false,
        force_start: false,
        private: false,
        created_by: String::new(),
        creation_date: 0,
        comment: String::new(),
        reannounce: 0,
        prev_state: String::new(),
        share_limit_action: String::new(),
        share_limits_mode: String::new(),
        files: Vec::new(),
        trackers: Vec::new(),
        peers: Default::default(),
        pieces: Vec::new(),
        piece_done: 0,
        check_progress: 0.0,
        true_progress: 0.0,
        base_down: 0,
        base_up: 0,
    };
    if paused {
        super::stop_locked(inner.opts.compat == "4.x", &mut t);
    }
    t
}

/// 磁力元数据到达：补齐体积/名称/文件/块/tracker，
/// 与真实 qBittorrent 收到 metadata 后的表现一致。
pub(crate) fn build_magnet_metadata(inner: &mut Inner, hash: &str) {
    let Some(t) = inner.torrents.get_mut(hash) else {
        return;
    };
    let rng = &mut inner.rng;
    if t.name.is_empty() || t.name.starts_with("magnet-") {
        t.name = SAMPLE_NAMES[rng.intn(SAMPLE_NAMES.len() as i64) as usize].to_string();
    }
    t.size = guess_size(rng, &t.name);
    t.has_metadata = true;
    t.availability = 0.6 + rng.f66() * 0.4;
    t.created_by = "qBittorrent v5.3.1".to_string();
    t.creation_date = now_unix() - 30 * 24 * 3600;
    t.comment = "metadata resolved by qbmock".to_string();
    let site = &SEED_SITES[rng.intn(SEED_SITES.len() as i64) as usize];
    t.private = site.private;
    t.trackers = gen_trackers(rng, site, t.private, false);
    t.state = "downloading".to_string();
    set_swarm(rng, t, 1, 8, 1, 6);
    t.base_down = 1024 * 1024 + rng.i63n(8 * 1024 * 1024);
    t.base_up = 128 * 1024 + rng.i63n(2 * 1024 * 1024);
    fill_content(t, rng);
    t.peers = gen_peers(rng, t, now_unix());
}

/// 生成对端表。键为 "ip:port"，与 torrents/peers 的响应结构一致；
/// connection 字段带 utp / encrypted 线索，驱动的 IsUTP / IsEncrypted 靠它判定。
pub(crate) fn gen_peers(rng: &mut Rng, t: &Torrent, _now: i64) -> std::collections::HashMap<String, Peer> {
    let mut n = (t.num_seeds + t.num_leechs) as i64;
    if n <= 0 {
        n = 1 + rng.intn(3);
    }
    if n > 12 {
        n = 12;
    }
    let clients = [
        "qBittorrent/5.3.1",
        "qBittorrent/4.6.5",
        "Transmission/4.0.6",
        "Deluge/2.1.1",
        "libtorrent/2.0.10",
    ];
    let countries = [
        "China",
        "United States",
        "Germany",
        "Japan",
        "Netherlands",
        "Brazil",
    ];
    let mut out = std::collections::HashMap::with_capacity(n as usize);
    for _ in 0..n {
        let ip = format!(
            "{}.{}.{}.{}",
            rng.intn(200) + 10,
            rng.intn(255),
            rng.intn(255),
            rng.intn(250) + 2
        );
        let port = 1024 + rng.intn(64000);
        let utp = rng.intn(2) == 0;
        let enc = rng.intn(3) != 0;
        let mut conn = "tcp".to_string();
        if utp {
            conn = "utp".to_string();
        }
        if enc {
            conn += ", encrypted";
        }
        let down = t.state == "downloading" || t.state == "forcedDL" || t.state == "metaDL";
        let mut flags = "D".to_string();
        if down {
            flags = "DL".to_string();
        }
        if enc {
            flags += "E";
        }
        if rng.intn(3) == 0 {
            flags += "H";
        }
        let key = format!("{}:{}", ip, port);
        out.insert(
            key,
            Peer {
                ip,
                port,
                client: clients[rng.intn(clients.len() as i64) as usize].to_string(),
                connection: conn,
                country: countries[rng.intn(countries.len() as i64) as usize].to_string(),
                country_code: "CN".to_string(),
                flags,
                flags_desc: "Downloading, Interested, Hashed".to_string(),
                progress: rng.f66(),
                dl_speed: rng.intn(800 * 1024),
                up_speed: rng.intn(400 * 1024),
                downloaded: rng.intn(500 * 1024 * 1024),
                uploaded: rng.intn(200 * 1024 * 1024),
                relevance: rng.f66(),
            },
        );
    }
    out
}

/// 供 add 路径暂存的 HTTP 添加项（避免与 pendingHTTPAdd 结构重复）。
pub(crate) fn into_pending(torrent: Torrent, polls_left: i32) -> PendingHttpAdd {
    PendingHttpAdd {
        torrent,
        polls_left,
    }
}
