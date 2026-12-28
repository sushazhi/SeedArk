// 本地建种（createTorrent）回归脚本：覆盖 #5 路径组装、#22 creation date 键名、#23 进度百分比。
// 运行：node scripts/test-create-torrent.mjs（借助 Vite SSR 加载真实 TS 函数，不经过浏览器）。
import { createServer } from 'vite'
import { fileURLToPath } from 'node:url'
import path from 'node:path'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')

let failures = 0
function check(cond, msg) {
  if (cond) {
    console.log(`  ✓ ${msg}`)
  } else {
    failures += 1
    console.error(`  ✗ ${msg}`)
  }
}

const td = new TextDecoder('utf-8')
// bencode 字节串在解码后为 Uint8Array，统一转成字符串便于断言
const s = (v) => (v instanceof Uint8Array ? td.decode(v) : String(v))

const vite = await createServer({
  configFile: path.join(root, 'vite.config.ts'),
  root,
  server: { middlewareMode: true },
  appType: 'custom',
  logLevel: 'error',
})

try {
  const torrentMod = await vite.ssrLoadModule('/src/utils/createTorrent.ts')
  const bencodeMod = await vite.ssrLoadModule('/src/utils/bencode.ts')
  const { createTorrent, planTorrentFiles, collectDirHandle } = torrentMod
  const { bencodeDecode } = bencodeMod

  const makeFile = (content, name) => new File([content], name)

  // 用例 1：多选裸文件（文件选择框 multiple 场景）——#5
  console.log('\n[用例1] 多选裸文件')
  const sources1 = [
    { path: 'a.txt', file: makeFile('aaa', 'a.txt') },
    { path: 'b.txt', file: makeFile('bbb', 'b.txt') },
  ]
  const plan1 = planTorrentFiles(sources1)
  check(plan1.isMulti === true, '多选裸文件判定为多文件种子')
  check(
    plan1.partsList.every((p) => p.length > 0 && p[p.length - 1] !== ''),
    '每个文件 path 至少包含文件名组件，不为空数组',
  )
  check(plan1.name !== 'a.txt' && plan1.name !== 'b.txt', `种子名自动生成顶层目录名（实际: ${plan1.name}）`)

  const data1 = await createTorrent(sources1, { pieceLength: 16 })
  const root1 = bencodeDecode(data1)
  const info1 = root1.info
  check(s(info1.name) === plan1.name, 'info.name 与推导种子名一致')
  check(Array.isArray(info1.files) && info1.files.length === 2, '多文件种子包含 files 列表')
  info1.files.forEach((f, i) => {
    const pathParts = f.path.map(s)
    check(pathParts.length > 0, `files[${i}].path 非空数组`)
    check(pathParts[pathParts.length - 1] === sources1[i].file.name, `files[${i}].path 末段为文件名`)
    check(f.length === sources1[i].file.size, `files[${i}].length 与文件大小一致`)
  })
  check(!('creationdate' in root1), '顶层不再使用非法 creationdate 键')
  check(typeof root1['creation date'] === 'number', '顶层使用标准 creation date 键')

  // 用例 2：文件 + 目录混合添加——#5
  console.log('\n[用例2] 文件与目录混合')
  const sources2 = [
    { path: 'a.txt', file: makeFile('aaa', 'a.txt') },
    { path: 'sub/b.txt', file: makeFile('bbbb', 'sub/b.txt') },
  ]
  const data2 = await createTorrent(sources2, { pieceLength: 16 })
  const root2 = bencodeDecode(data2)
  check(root2.info.files.every((f) => f.path.length > 0), '混合场景每个文件 path 非空')
  check(
    root2.info.files[1].path.map(s).join('/') === 'sub/b.txt',
    '混合场景目录内文件路径保留相对层级',
  )

  // 用例 3：目录输入（共享顶层目录名）——#5，BEP 3：files[].path 相对 info.name
  console.log('\n[用例3] 目录输入（共享顶层目录）')
  const sources3 = [
    { path: 'dir/a.txt', file: makeFile('aaa', 'a.txt') },
    { path: 'dir/sub/b.txt', file: makeFile('bbb', 'b.txt') },
  ]
  const data3 = await createTorrent(sources3, { pieceLength: 16 })
  const root3 = bencodeDecode(data3)
  check(s(root3.info.name) === 'dir', '目录输入种子名为顶层目录名')
  check(root3.info.files[0].path.map(s).join('/') === 'a.txt', '目录输入 path 剥离顶层组件（a.txt）')
  check(root3.info.files[1].path.map(s).join('/') === 'sub/b.txt', '目录输入子目录 path 保留相对层级')

  // 用例 4：单文件
  console.log('\n[用例4] 单文件')
  const sources4 = [{ path: 'x.bin', file: makeFile('1234567890', 'x.bin') }]
  const data4 = await createTorrent(sources4, { pieceLength: 16 })
  const root4 = bencodeDecode(data4)
  check(!('files' in root4.info), '单文件种子不输出 files 列表')
  check(root4.info.length === 10, '单文件种子 length 为文件大小')
  check(s(root4.info.name) === 'x.bin', '单文件种子名为文件名')

  // 用例 5：空文件 + 普通文件，进度预先汇总、单调准确——#23
  console.log('\n[用例5] 空文件与普通文件（进度）')
  const sources5 = [
    { path: 'empty.txt', file: new File([], 'empty.txt') },
    { path: 'b.txt', file: makeFile('bbbbbb', 'b.txt') },
  ]
  const progress5 = []
  await createTorrent(sources5, { pieceLength: 16 }, (done, total) => progress5.push([done, total]))
  const total5 = sources5.reduce((n, f) => n + f.file.size, 0)
  check(progress5.every(([, t]) => t === total5), `进度 total 预先汇总且恒定（total=${total5}）`)
  let monotonic = true
  let prevRatio = 0
  for (const [done, total] of progress5) {
    const ratio = total ? done / total : 1
    if (ratio < prevRatio - 1e-9) monotonic = false
    prevRatio = ratio
  }
  check(monotonic, '进度百分比单调不降，无先满后回落')
  const last5 = progress5.at(-1)
  check(last5[0] === total5 && last5[1] === total5, '收尾进度回调达到 100%')

  // 用例 6：单文件位于子目录——按多文件处理（对齐后端 buildInfo）
  console.log('\n[用例6] 单文件位于子目录')
  const sources6 = [{ path: 'dir/a.txt', file: makeFile('aaa', 'a.txt') }]
  const data6 = await createTorrent(sources6, { pieceLength: 16 })
  const root6 = bencodeDecode(data6)
  check(Array.isArray(root6.info.files) && root6.info.files.length === 1, '单文件位于子目录按多文件种子处理')
  check(s(root6.info.name) === 'dir', '单文件子目录输入种子名为目录名')
  check(root6.info.files[0].path.map(s).join('/') === 'a.txt', '子目录单文件路径剥离顶层组件')

  // 用例 7：File System Access 目录句柄采集需带顶层目录名，规划时再剥离
  console.log('\n[用例7] 目录句柄路径采集与规划')
  const fakeDir = {
    entries: async function* () {
      yield ['a.txt', { kind: 'file', getFile: async () => makeFile('aaa', 'a.txt') }]
      yield [
        'sub',
        {
          kind: 'directory',
          entries: async function* () {
            yield ['b.txt', { kind: 'file', getFile: async () => makeFile('bbbb', 'b.txt') }]
          },
        },
      ]
    },
  }
  const collected = await collectDirHandle(fakeDir, 'dir')
  check(
    collected.map((x) => x.path).join(',') === 'dir/a.txt,dir/sub/b.txt',
    `目录句柄采集路径带顶层目录名（实际: ${collected.map((x) => x.path).join(',')}）`,
  )
  const plan7 = planTorrentFiles(collected)
  check(plan7.name === 'dir', `目录句柄规划种子名为目录名（实际: ${plan7.name}）`)
  check(plan7.partsList[1].join('/') === 'sub/b.txt', '目录句柄规划路径剥离顶层目录名')
} finally {
  await vite.close()
}

if (failures) {
  console.error(`\n${failures} 项断言失败`)
  process.exit(1)
}
console.log('\n全部用例通过')
