// Tracker 域名 → 站点显示名。
//
// 为什么需要这张表：界面上到处是 announce 主机名，而它们和「站点叫什么」经常对不上——
// `stackoverflow.tech` / `empirehost.me` / `bgp.technology` 是同一个站，`passthepopcorn.me`
// 谁也不会照域名念。只做「去 www」解决不了这些。
//
// 匹配方式是**后缀逐级回退**：`kp.m-team.cc` → 先查全串，再剥一段查 `m-team.cc`，
// 直到命中或没有点为止。于是一条 `x.net` 就能覆盖 `tracker.x.net`、`t.x.net`、`x.net`。
// 同一个名字允许多个域指向它（一个站多个 announce 域是常态），每个域仍各自成行。
//
// 数据只取公开事实（站点公布的 announce 域），不含任何私有信息；未收录的域名原样返回，
// 不会因为表里没有就显示成空白。
//
// 注意：这里只影响**显示**。筛选、分组限速、做种策略的匹配键仍是后端给的原始站点名，
// 否则改一次显示名就会把用户已保存的筛选条件全部失效。

// 键为可注册域（或站点自有的公布域），值为展示名
const SITE_ALIASES: Record<string, string> = {
  // —— 公共 tracker ——
  'opentrackr.org': 'OpenTrackr',
  'openbittorrent.com': 'OpenBitTorrent',
  'torrent.eu.org': 'Torrent.eu.org',
  'stealth.si': 'Stealth',
  'tiny-vps.com': 'Tiny-VPS',
  'dler.org': 'Dler',
  'ipv6tracker.org': 'IPv6Tracker',

  // —— 开放授权内容站 ——
  'debian.org': 'Debian',
  'ubuntu.com': 'Ubuntu',
  'fedoraproject.org': 'Fedora',
  'blender.org': 'Blender',
  'archive.org': 'Archive.org',
  'linuxtracker.org': 'LinuxTracker',
  'nyaa.si': 'Nyaa',
  'tokyotosho.info': 'TokyoTosho',
  'anidex.moe': 'AniDex',

  // —— 私有站（PT） ——
  'm-team.cc': 'M-Team',
  'passthepopcorn.me': 'PassThePopcorn',
  'redacted.ch': 'Redacted',
  'flacsfor.me': 'Redacted',
  'opsfet.ch': 'Orpheus',
  'orpheus.network': 'Orpheus',
  'landof.tv': 'BroadcasTheNet',
  'iptorrents.com': 'IPTorrents',
  'stackoverflow.tech': 'IPTorrents',
  'empirehost.me': 'IPTorrents',
  'bgp.technology': 'IPTorrents',
  'myanonamouse.net': 'MyAnonamouse',
  'animebytes.tv': 'AnimeBytes',
  'avistaz.to': 'AvistaZ',
  'cinemaz.to': 'CinemaZ',
  'privatehd.to': 'PrivateHD',
  'beyond-hd.me': 'Beyond-HD',
  'blutopia.cc': 'Blutopia',
  'digitalcore.club': 'DigitalCore',
  'gazellegames.net': 'GGn',
  'hdts-announce.ru': 'HDTorrents',
  'torrentleech.org': 'TorrentLeech',
  'tleechreload.org': 'TorrentLeech',
  'tv-vault.me': 'TV-Vault',
  'torrentdb.net': 'TorrentDB',
  'cartoonchaos.org': 'CartoonChaos',
  'alpharatio.cc': 'AlphaRatio',
  'filelist.io': 'FileList',
  'hd-space.org': 'HD-Space',
  'morethantv.me': 'MoreThanTV',
  'nebulance.io': 'Nebulance',
  'scenehd.org': 'SceneHD',
  'torrentday.com': 'TorrentDay',
  'ncore.pro': 'nCore',
  'superbits.org': 'Superbits',
  'immortalseed.me': 'ImmortalSeed',
  'milkie.cc': 'Milkie',
  'speedapp.io': 'SpeedApp',
  'hdbits.org': 'HDBits',
  'ptfiles.net': 'PTFiles',
  'funfile.org': 'FunFile',
  'bit-hdtv.com': 'Bit-HDTV',
  'torrentbytes.net': 'TorrentBytes',
  'revolutiontt.me': 'RevolutionTT',
}

// host 归一：小写、去端口、去尾点。后端给的站点名通常已是主机名，
// 但 qBittorrent 的 announce URL 里带端口的情况并不罕见。
function normalizeHost(raw: string): string {
  let h = raw.trim().toLowerCase()
  const schemeAt = h.indexOf('://')
  if (schemeAt >= 0) h = h.slice(schemeAt + 3)
  const slash = h.indexOf('/')
  if (slash >= 0) h = h.slice(0, slash)
  const colon = h.indexOf(':')
  if (colon >= 0) h = h.slice(0, colon)
  if (h.startsWith('www.')) h = h.slice(4)
  return h.replace(/\.+$/, '')
}

/**
 * 别名查表：命中返回品牌名，未收录返回 null。
 * 逐级剥后缀，因此任何 announce 子域都能落到一条别名上。
 */
function lookupAlias(raw: string | null | undefined): string | null {
  if (!raw) return null
  const host = normalizeHost(raw)
  if (!host) return null
  let h = host
  while (h.includes('.')) {
    const hit = SITE_ALIASES[h]
    if (hit) return hit
    h = h.slice(h.indexOf('.') + 1)
  }
  return null
}

/**
 * 站点显示名。
 * 命中别名表返回品牌名（`stackoverflow.tech` → `IPTorrents`）；
 * 未收录时返回**归一化后的主机名**（去掉协议、端口、路径、www），
 * 因为后端在拿不到站点名时会退化用 announce URL 当名字，直接显示一整条 URL 太长。
 */
export function siteLabel(raw: string | null | undefined): string {
  if (!raw) return ''
  return lookupAlias(raw) ?? (normalizeHost(raw) || raw)
}

/** 是否被品牌名替换（用于「显示名与原始域名不同」时补 title 提示） */
export function hasSiteAlias(raw: string | null | undefined): boolean {
  return lookupAlias(raw) != null
}