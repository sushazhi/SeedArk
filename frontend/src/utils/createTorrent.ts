import { bencodeEncode } from './bencode'
import type { BencodeValue } from './bencode'

export interface TorrentSourceFile {
  /** 相对路径（多文件时含顶层目录名） */
  path: string
  file: File
}

export interface CreateTorrentOptions {
  announce?: string
  announceList?: string[][]
  privateTorrent?: boolean
  comment?: string
  createdBy?: string
  pieceLength?: number
  webSeeds?: string[]
}

async function sha1(data: Uint8Array): Promise<Uint8Array> {
  const digest = await crypto.subtle.digest('SHA-1', data as BufferSource)
  return new Uint8Array(digest)
}

/** 拆分相对路径为非空组件；路径缺失时回退到文件名，保证每个文件至少有一个组件 */
function splitPathParts(path: string, fallbackName: string): string[] {
  const parts = path.split('/').filter(Boolean)
  return parts.length ? parts : [fallbackName]
}

/** 清理种子名中的文件系统非法字符 */
function sanitizeName(name: string): string {
  return name.replace(/[\\/:*?"<>|]/g, '_') || 'torrent'
}

export interface TorrentPlan {
  /** 种子名（info.name） */
  name: string
  /** 是否多文件种子（含单文件位于子目录的情形） */
  isMulti: boolean
  /** 每个文件对应的 path 组件（与 files 一一对应） */
  partsList: string[][]
}

/**
 * 推导种子名与各文件的 path 组件，口径与后端 internal/torrentcreate/creator.go 对齐：
 * - 单文件：种子名为文件名；
 * - 目录输入：所有文件共享的顶层目录名作为种子名；BEP 3 规定 files[].path 相对
 *   info.name 所在目录，因此 path 必须去掉该顶层组件（否则解压会多套一层同名目录，
 *   且 info 字典与常规工具生成的种子不同、hash 不一致无法辅种）；
 * - 裸文件 / 文件与目录混合（首组件不一致）：以首个文件名去扩展名生成顶层目录名，
 *   避免 path 退化为空数组的非法 BEP 3 种子。
 */
export function planTorrentFiles(files: TorrentSourceFile[]): TorrentPlan {
  const partsList = files.map((f) => splitPathParts(f.path, f.file.name))
  const isMulti = files.length > 1 || partsList[0].length > 1
  if (!isMulti) {
    return { name: sanitizeName(partsList[0][partsList[0].length - 1]), isMulti, partsList }
  }
  const firstTop = partsList[0][0]
  // 共享顶层且每个路径都比顶层多段（都有实际文件名）才按目录输入剥掉顶层，
  // 避免某条路径恰好等于顶层名时剥出空 path 数组。
  const sharedTop = partsList.every((p) => p.length > 1 && p[0] === firstTop)
  if (sharedTop) {
    return { name: sanitizeName(firstTop), isMulti, partsList: partsList.map((p) => p.slice(1)) }
  }
  const firstFile = partsList[0][partsList[0].length - 1]
  const name = firstFile.replace(/\.[^./]+$/, '') || firstFile
  return { name: sanitizeName(name), isMulti, partsList }
}

// 浏览器端创建 .torrent（bencode + 块 SHA1）
export async function createTorrent(
  files: TorrentSourceFile[],
  opts: CreateTorrentOptions,
  onProgress?: (done: number, total: number) => void,
): Promise<Uint8Array> {
  if (files.length === 0) throw new Error('没有文件')
  const pieceLength = opts.pieceLength ?? 1024 * 1024

  // 预先汇总全部文件总大小，进度按 processed/totalSize 计算，避免边处理边累加导致百分比失真
  const totalSize = files.reduce((n, f) => n + f.file.size, 0)

  const hashes: Uint8Array[] = []
  let buffer = new Uint8Array(0)
  let processed = 0

  const flushPieces = async () => {
    while (buffer.length >= pieceLength) {
      const piece = buffer.slice(0, pieceLength)
      buffer = buffer.slice(pieceLength)
      hashes.push(await sha1(piece))
    }
  }

  for (const f of files) {
    let offset = 0
    while (offset < f.file.size) {
      const chunk = new Uint8Array(await f.file.slice(offset, offset + pieceLength).arrayBuffer())
      const merged = new Uint8Array(buffer.length + chunk.length)
      merged.set(buffer, 0)
      merged.set(chunk, buffer.length)
      buffer = merged
      offset += chunk.length
      processed += chunk.length
      await flushPieces()
      onProgress?.(processed, totalSize)
    }
  }
  if (buffer.length > 0) hashes.push(await sha1(buffer))
  // 空文件或末片不足一块时兜底回调，确保进度走到 100%
  onProgress?.(processed, totalSize)

  const pieces = new Uint8Array(hashes.length * 20)
  hashes.forEach((h, i) => pieces.set(h, i * 20))

  // info 字典
  const { name, isMulti, partsList } = planTorrentFiles(files)

  const info: Record<string, BencodeValue> = {
    name,
    'piece length': pieceLength,
    pieces,
  }
  if (opts.privateTorrent) info.private = 1

  if (isMulti) {
    const fileList: BencodeValue[] = files.map((f, i) => ({
      length: f.file.size,
      path: partsList[i],
    }))
    info.files = fileList
  } else {
    info.length = totalSize
  }

  // 顶层字典
  const root: Record<string, BencodeValue> = { info }
  if (opts.announce?.trim()) root.announce = opts.announce.trim()
  if (opts.announceList?.length) root['announce-list'] = opts.announceList
  if (opts.comment?.trim()) root.comment = opts.comment.trim()
  if (opts.createdBy?.trim()) root['created by'] = opts.createdBy.trim()
  if (opts.webSeeds?.length) root['url-list'] = opts.webSeeds.filter((x) => x.trim())
  root['creation date'] = Math.floor(Date.now() / 1000)

  return bencodeEncode(root)
}

// 推荐块大小
export function suggestPieceLength(totalSize: number): number {
  if (totalSize < 256 * 1024 * 1024) return 256 * 1024
  if (totalSize < 1024 * 1024 * 1024) return 512 * 1024
  if (totalSize < 4 * 1024 * 1024 * 1024) return 1024 * 1024
  if (totalSize < 16 * 1024 * 1024 * 1024) return 4 * 1024 * 1024
  return 16 * 1024 * 1024
}

// 递归收集目录句柄中的文件；调用方应把所选目录名作为 prefix 传入，
// 使返回路径带顶层目录名，便于 planTorrentFiles 推导种子名并剥离顶层。
export async function collectDirHandle(
  dir: FileSystemDirectoryHandle,
  prefix = '',
): Promise<TorrentSourceFile[]> {
  const result: TorrentSourceFile[] = []
  const entries = (dir as unknown as {
    entries: () => AsyncIterableIterator<[string, FileSystemHandle]>
  }).entries()
  for await (const [name, handle] of entries) {
    const path = prefix ? `${prefix}/${name}` : name
    if (handle.kind === 'file') {
      const file = await (handle as FileSystemFileHandle).getFile()
      result.push({ path, file })
    } else {
      result.push(...(await collectDirHandle(handle as FileSystemDirectoryHandle, path)))
    }
  }
  return result
}
