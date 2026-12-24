/**
 * 通过 Chrome DevTools Protocol 生成 docs/screenshots 的三张标准截图。
 *
 * - 零新增 npm 依赖：使用 Node 内置 http/fs/child_process/WebSocket + 系统 Chrome / Edge / Chromium。
 * - 固定 mock 时间/随机种子、冻结 1s 状态游走并关闭动画与 Toast，避免数字跳动导致重复截图画面漂移。
 * - 浏览器查找顺序：CHROME_PATH / CHROME_BIN 环境变量 > 常见安装路径 > PATH。
 */
import http from 'node:http'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import crypto from 'node:crypto'
import { spawn, spawnSync } from 'node:child_process'
import { fileURLToPath, pathToFileURL } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
export const FRONTEND_DIR = path.resolve(__dirname, '..')
export const REPO_DIR = path.resolve(FRONTEND_DIR, '..')

export const DEFAULT_SCREENSHOT_DIR = path.join(REPO_DIR, 'docs', 'screenshots')

// 像素尺寸与仓库既有 README 配图保持一致：桌面 1600×1000，移动 420×900 @2x = 840×1800。
export const SHOT_SPECS = [
  {
    file: 'desktop-light.png',
    width: 1600,
    height: 1000,
    dpr: 1,
    mobile: false,
    theme: 'light',
    viewMode: 'table',
  },
  {
    file: 'desktop-dark.png',
    width: 1600,
    height: 1000,
    dpr: 1,
    mobile: false,
    theme: 'dark',
    viewMode: 'table',
  },
  {
    file: 'mobile-dark.png',
    width: 420,
    height: 900,
    dpr: 2,
    mobile: true,
    theme: 'dark',
    viewMode: 'grid',
  },
]

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.webmanifest': 'application/manifest+json',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.ico': 'image/x-icon',
  '.txt': 'text/plain; charset=utf-8',
}

function isFile(p) {
  try { return fs.statSync(p).isFile() } catch { return false }
}

function isExecutableFile(p) {
  if (!isFile(p)) return false
  if (process.platform === 'win32') return true
  try {
    fs.accessSync(p, fs.constants.X_OK)
    return true
  } catch {
    return false
  }
}

function executableOnPath(names) {
  const dirs = (process.env.PATH || '').split(path.delimiter).filter(Boolean)
  for (const dir of dirs) {
    for (const name of names) {
      const full = path.join(dir, name)
      if (isExecutableFile(full)) return full
      if (process.platform === 'win32' && isExecutableFile(`${full}.exe`)) return `${full}.exe`
    }
  }
  return null
}

export function findBrowserExecutable() {
  const envCandidates = [process.env.CHROME_PATH, process.env.CHROME_BIN, process.env.PUPPETEER_EXECUTABLE_PATH]
  for (const p of envCandidates) {
    if (p && isExecutableFile(p)) return p
  }

  const candidates = []
  if (process.platform === 'win32') {
    const pf = process.env['PROGRAMFILES'] || 'C:\\Program Files'
    const pfx = process.env['PROGRAMFILES(X86)'] || 'C:\\Program Files (x86)'
    const local = process.env.LOCALAPPDATA || ''
    candidates.push(
      path.join(pf, 'Google', 'Chrome', 'Application', 'chrome.exe'),
      path.join(pfx, 'Google', 'Chrome', 'Application', 'chrome.exe'),
      path.join(pfx, 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
      path.join(pf, 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
      ...(local ? [path.join(local, 'Google', 'Chrome', 'Application', 'chrome.exe')] : []),
    )
  } else if (process.platform === 'darwin') {
    candidates.push(
      '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
      '/Applications/Chromium.app/Contents/MacOS/Chromium',
      '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
    )
  } else {
    for (const cmd of ['google-chrome-stable', 'google-chrome', 'chromium', 'chromium-browser', 'microsoft-edge']) {
      const found = executableOnPath([cmd])
      if (found) return found
    }
    candidates.push('/usr/bin/google-chrome', '/usr/bin/chromium', '/usr/bin/chromium-browser')
  }
  for (const p of candidates) if (isExecutableFile(p)) return p

  if (process.platform !== 'win32') {
    return executableOnPath(['google-chrome', 'chromium', 'chromium-browser', 'msedge'])
  }
  return null
}

async function startStaticServer(rootDir) {
  const root = path.resolve(rootDir)
  const server = http.createServer((req, res) => {
    try {
      const u = new URL(req.url || '/', 'http://127.0.0.1')
      let rel = decodeURIComponent(u.pathname)
      if (rel === '/' || rel.endsWith('/')) rel += 'index.html'
      let filePath = path.resolve(root, `.${rel}`)
      if (!filePath.startsWith(root + path.sep) && filePath !== root) {
        res.writeHead(403).end('Forbidden')
        return
      }
      if (!isFile(filePath)) {
        // SPA fallback；带扩展名的静态资源缺失则返回 404，避免把 HTML 当 JS 返回。
        if (!path.extname(rel)) filePath = path.join(root, 'index.html')
        else { res.writeHead(404).end('Not Found'); return }
      }
      const ext = path.extname(filePath).toLowerCase()
      res.writeHead(200, {
        'Content-Type': MIME[ext] || 'application/octet-stream',
        'Cache-Control': 'no-store',
      })
      fs.createReadStream(filePath).pipe(res)
    } catch (e) {
      res.writeHead(500).end(String(e))
    }
  })
  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, '127.0.0.1', resolve)
  })
  const { port } = server.address()
  return {
    url: `http://127.0.0.1:${port}`,
    close: () => new Promise(resolve => server.close(resolve)),
  }
}

function launchBrowser(executable, userDataDir) {
  const args = [
    '--headless=new',
    '--remote-debugging-port=0',
    `--user-data-dir=${userDataDir}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-background-networking',
    '--disable-extensions',
    '--disable-sync',
    '--disable-component-update',
    '--disable-default-apps',
    '--disable-dev-shm-usage',
    '--no-sandbox',
    '--hide-scrollbars',
    '--mute-audio',
    '--lang=zh-CN',
    '--window-size=1600,1000',
    'about:blank',
  ]
  const isWin = process.platform === 'win32'
  const child = spawn(executable, args, {
    stdio: ['ignore', 'pipe', 'pipe'],
    detached: !isWin,
  })
  let logTail = ''
  const collect = chunk => { logTail = (logTail + chunk.toString()).slice(-6000) }
  child.stdout?.on('data', collect)
  child.stderr?.on('data', collect)

  let exited = false
  let error = null
  child.once('exit', () => { exited = true })
  child.once('error', (e) => {
    error = e
    exited = true
    logTail = (logTail + `\n[spawn error] ${e?.stack || e}`).slice(-6000)
  })

  const waitForExit = ms => new Promise((resolve) => {
    if (exited) { resolve(); return }
    const timer = setTimeout(() => {
      child.off('exit', onExit)
      resolve()
    }, ms)
    const onExit = () => {
      clearTimeout(timer)
      resolve()
    }
    child.once('exit', onExit)
  })

  return {
    child,
    logTail: () => logTail,
    isExited: () => exited,
    failure: () => error,
    async stop() {
      if (!child.pid) return
      if (isWin) {
        if (!exited) {
          try {
            spawnSync('taskkill', ['/pid', String(child.pid), '/T', '/F'], { stdio: 'ignore', timeout: 10000 })
          } catch {}
          await waitForExit(2000)
        }
      } else {
        if (!exited) {
          try { process.kill(-child.pid, 'SIGTERM') } catch {}
          await waitForExit(1500)
        }
        if (!exited) {
          try { process.kill(-child.pid, 'SIGKILL') } catch {}
          try { child.kill('SIGKILL') } catch {}
          await waitForExit(1000)
        }
      }
    },
  }
}

async function readDebugPort(userDataDir, browser) {
  const portFile = path.join(userDataDir, 'DevToolsActivePort')
  const deadline = Date.now() + 20000
  while (Date.now() < deadline) {
    const startupError = browser.failure?.()
    if (startupError) {
      throw new Error(`浏览器启动失败：${startupError.message || startupError}\n${browser.logTail()}`)
    }
    if (browser.isExited()) throw new Error(`浏览器启动后提前退出：\n${browser.logTail()}`)
    try {
      const text = fs.readFileSync(portFile, 'utf8').trim().split(/\r?\n/)
      const port = Number(text[0])
      if (port > 0) {
        const res = await fetch(`http://127.0.0.1:${port}/json/version`).catch(() => null)
        if (res?.ok) return port
      }
    } catch {}
    await new Promise(r => setTimeout(r, 120))
  }
  throw new Error(`等待浏览器 DevTools 端口超时：\n${browser.logTail()}`)
}

class CdpClient {
  constructor(wsUrl) {
    this.ws = new WebSocket(wsUrl)
    this.nextId = 1
    this.pending = new Map()
    this.ws.addEventListener('message', (ev) => {
      const raw = typeof ev.data === 'string' ? ev.data : Buffer.from(ev.data).toString('utf8')
      const msg = JSON.parse(raw)
      if (!msg.id) return
      const entry = this.pending.get(msg.id)
      if (!entry) return
      this.pending.delete(msg.id)
      clearTimeout(entry.timer)
      if (msg.error) entry.reject(new Error(`${msg.error.code}: ${msg.error.message}`))
      else entry.resolve(msg.result ?? {})
    })
    this.ws.addEventListener('close', () => {
      for (const { reject, timer } of this.pending.values()) {
        clearTimeout(timer)
        reject(new Error('CDP WebSocket 已关闭'))
      }
      this.pending.clear()
    })
  }

  ready() {
    return new Promise((resolve, reject) => {
      if (this.ws.readyState === WebSocket.OPEN) { resolve(); return }
      const timer = setTimeout(() => reject(new Error('连接 CDP WebSocket 超时')), 10000)
      this.ws.addEventListener('open', () => { clearTimeout(timer); resolve() }, { once: true })
      this.ws.addEventListener('error', (e) => { clearTimeout(timer); reject(new Error(`CDP WebSocket 错误: ${String(e.message || e)}`)) }, { once: true })
    })
  }

  send(method, params = {}, timeoutMs) {
    const id = this.nextId++
    const timeout = timeoutMs ?? (method === 'Page.captureScreenshot' ? 45000 : 30000)
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        if (!this.pending.delete(id)) return
        reject(new Error('CDP 超时: ' + method))
      }, timeout)
      this.pending.set(id, { resolve, reject, timer })
      try {
        this.ws.send(JSON.stringify({ id, method, params }))
      } catch (e) {
        clearTimeout(timer)
        this.pending.delete(id)
        reject(e)
      }
    })
  }

  close() {
    try { this.ws.close() } catch {}
  }
}

const sleep = ms => new Promise(r => setTimeout(r, ms))

// 注入到页面所有业务脚本之前：固定时间、固定随机种子、阻止 setInterval 推进模拟器、写入固定外观偏好。
function buildBootstrapSource(spec) {
  const persisted = {
    state: {
      theme: spec.theme,
      themePreset: 'blue',
      language: 'zh',
      fontSize: 14,
      sidebarWidth: 300,
      viewMode: spec.viewMode,
      singleLine: true,
      showCheckboxes: true,
      reduceGlass: false,
      reduceMotion: true,
      moreContrast: false,
      a11yTouched: true,
      glassOpacity: 100,
      wallpaper: '',
    },
    version: 0,
  }
  return `
(() => {
  try {
    localStorage.clear();
    localStorage.setItem('tm-store', ${JSON.stringify(JSON.stringify(persisted))});
  } catch (e) {}
  const FIXED_NOW = ${Date.UTC(2026, 11, 24, 12, 0, 0)};
  Date.now = () => FIXED_NOW;
  const origSetInterval = window.setInterval.bind(window);
  window.setInterval = function (cb, ms, ...rest) {
    // 只冻结 demo/state 每 1000ms 一次的随机进度/速度游走；保留 DemoSocket 1500ms 快照推送（状态不变则内容一致）。
    if (ms === 1000) return 0;
    return origSetInterval(cb, ms, ...rest);
  };
  let seed = 20261224;
  Math.random = function () {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return seed / 4294967296;
  };
})();`
}

const LOCK_STYLE = `
*, *::before, *::after {
  animation: none !important;
  animation-delay: 0s !important;
  transition: none !important;
  transition-delay: 0s !important;
  caret-color: transparent !important;
}
[data-sonner-toaster], .tm-toast-area, .tm-toast { display: none !important; }
`

async function captureOne({ cdpPort, baseUrl, spec, outDir }) {
  const newRes = await fetch(`http://127.0.0.1:${cdpPort}/json/new?about:blank`, { method: 'PUT' })
  if (!newRes.ok) throw new Error(`创建浏览器标签失败：HTTP ${newRes.status}`)
  const target = await newRes.json()
  const cdp = new CdpClient(target.webSocketDebuggerUrl)

  try {
    await cdp.ready()
    await cdp.send('Page.enable')
    await cdp.send('Runtime.enable')
    await cdp.send('Emulation.setDeviceMetricsOverride', {
      width: spec.width,
      height: spec.height,
      deviceScaleFactor: spec.dpr,
      mobile: spec.mobile,
    })
    await cdp.send('Emulation.setTouchEmulationEnabled', {
      enabled: spec.mobile,
      maxTouchPoints: spec.mobile ? 5 : 1,
    })
    await cdp.send('Emulation.setEmulatedMedia', {
      features: [
        { name: 'prefers-reduced-motion', value: 'reduce' },
        { name: 'prefers-reduced-transparency', value: 'no-preference' },
      ],
    })
    await cdp.send('Page.addScriptToEvaluateOnNewDocument', {
      source: buildBootstrapSource(spec),
    })
    await cdp.send('Page.setBypassServiceWorker', { bypass: true }).catch(() => {})
    await cdp.send('Page.navigate', { url: `${baseUrl}/` })

    const readyExpr = `(() => {
      const expectedMobile = ${spec.mobile ? "'true'" : "'false'"};
      if (document.documentElement.dataset.mobile !== expectedMobile) return false;
      const rows = document.querySelectorAll('[role="rowgroup"] [role="row"]').length;
      const cards = document.querySelectorAll('.glass-card').length;
      return ${spec.mobile ? 'cards >= 5' : `(rows >= 4 || cards >= 5)`};
    })()`

    const deadline = Date.now() + 20000
    let ready = false
    while (Date.now() < deadline) {
      const evalRes = await cdp.send('Runtime.evaluate', { expression: readyExpr, returnByValue: true }).catch((e) => ({ err: String(e) }))
      if (evalRes?.result?.value === true) { ready = true; break }
      await sleep(150)
    }
    if (!ready) {
      const diag = await cdp.send('Runtime.evaluate', {
        expression: `({ href: location.href, title: document.title, text: (document.body?.innerText || '').slice(0, 500), ds: { ...document.documentElement.dataset }, rootKids: document.getElementById('root')?.childElementCount, rs: document.readyState, rows: document.querySelectorAll('[role="row"][aria-rowindex="2"]').length, cards: document.querySelectorAll('.glass-card').length, scripts: [...document.scripts].map(s => s.src), local: (() => { try { return !!localStorage.getItem('tm-store') } catch { return false } })() })`,
        returnByValue: true,
      }).catch(() => null)
      throw new Error(`${spec.file} 等待应用数据渲染超时；现场：${JSON.stringify(diag?.result?.value || null)}`)
    }

    let settleRes
    try {
      settleRes = await cdp.send('Runtime.evaluate', {
        expression: `(async () => {
        const style = document.createElement('style');
        style.textContent = ${JSON.stringify(LOCK_STYLE)};
        document.head.appendChild(style);
        window.scrollTo(0, 0);
        document.querySelectorAll('*').forEach(el => {
          if (el.scrollTop) el.scrollTop = 0;
          if (el.scrollLeft && !el.classList.contains('overflow-x-auto')) el.scrollLeft = 0;
        });
        if (document.fonts && document.fonts.ready) await document.fonts.ready;
        // 等过 DemoSocket 首次 1500ms 全量快照与首屏懒预取窗口，消除冷启动首张截图与后续运行的时间差。
        await new Promise(r => setTimeout(r, 1900));
        window.scrollTo(0, 0);
        await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
        return true;
      })()`,
        awaitPromise: true,
        returnByValue: true,
      })
    } catch (e) {
      throw new Error(`${spec.file} 页面样式锁定/字体等待执行失败：${e?.message || e}`)
    }
    if (settleRes?.exceptionDetails) {
      const detail = settleRes.exceptionDetails
      const desc = detail.exception?.description || detail.exception?.value || detail.text || JSON.stringify(detail)
      throw new Error(`${spec.file} 页面样式锁定/字体等待抛出异常：${desc}`)
    }
    await sleep(200)

    const checkExpr = `(() => {
      const firstCard = document.querySelector('.glass-card');
      const firstRow = document.querySelector('[role="row"][aria-rowindex="2"]');
      const topGlass = document.querySelector('.tm-dock-top.glass-panel') || document.querySelector('.tm-dock-top > header');
      return {
        innerW: window.innerWidth,
        innerH: window.innerHeight,
        coarse: matchMedia('(hover: none), (pointer: coarse)').matches,
        dataMobile: document.documentElement.dataset.mobile,
        touchUi: document.documentElement.dataset.touchUi,
        openDialogs: document.querySelectorAll('[role="dialog"][data-state="open"]').length,
        cardCount: document.querySelectorAll('.glass-card').length,
        tableRows: document.querySelectorAll('[role="row"]').length,
        firstCardRect: firstCard ? [Math.round(firstCard.getBoundingClientRect().x), Math.round(firstCard.getBoundingClientRect().width), Math.round(firstCard.getBoundingClientRect().height)] : null,
        cardTitle: (() => { const t = firstCard?.querySelector('.text-card-title'); return t ? { fs: getComputedStyle(t).fontSize, lh: getComputedStyle(t).lineHeight } : null })(),
        firstRowRect: firstRow ? [Math.round(firstRow.getBoundingClientRect().x), Math.round(firstRow.getBoundingClientRect().height)] : null,
        topBlur: topGlass ? getComputedStyle(topGlass).backdropFilter : null,
      };
    })()`
    const checkRes = await cdp.send('Runtime.evaluate', { expression: checkExpr, returnByValue: true })
    const info = checkRes.result.value
    if (info.innerW !== spec.width || info.innerH !== spec.height) {
      throw new Error(`${spec.file} 视口尺寸异常：期望 ${spec.width}×${spec.height}，实际 ${info.innerW}×${info.innerH}`)
    }
    if (info.openDialogs > 0) throw new Error(`${spec.file} 截图时存在意外打开的弹窗`)

    const shot = await cdp.send('Page.captureScreenshot', {
      format: 'png',
      fromSurface: true,
      captureBeyondViewport: false,
    })
    const buf = Buffer.from(shot.data, 'base64')
    const outPath = path.join(outDir, spec.file)
    const tmpPath = `${outPath}.tmp-${process.pid}`
    fs.mkdirSync(outDir, { recursive: true })
    fs.writeFileSync(tmpPath, buf)
    try {
      fs.renameSync(tmpPath, outPath)
    } finally {
      try { fs.rmSync(tmpPath, { force: true }) } catch {}
    }
    const hash = crypto.createHash('sha256').update(buf).digest('hex').slice(0, 16)
    console.log(`[screenshots] ${spec.file} -> ${outPath} (${buf.length} bytes, sha256:${hash})`)
    console.log(`[screenshots]   layout: ${JSON.stringify(info)}`)
    return { file: spec.file, bytes: buf.length, sha256: hash, info }
  } finally {
    cdp.close()
    await fetch(`http://127.0.0.1:${cdpPort}/json/close/${target.id}`).catch(() => {})
  }
}

export async function updateDemoScreenshots({
  distDir = path.join(FRONTEND_DIR, 'dist'),
  outDir = DEFAULT_SCREENSHOT_DIR,
  baseUrl: externalUrl,
  chromePath,
} = {}) {
  if (!isFile(path.join(distDir, 'index.html')) && !externalUrl) {
    throw new Error(`找不到构建产物 ${path.join(distDir, 'index.html')}，请先执行 demo 构建（或直接 pnpm screenshots --build）`)
  }
  const executable = chromePath || findBrowserExecutable()
  if (!executable) {
    const err = new Error('未找到 Chrome / Edge / Chromium 可执行文件；可设置 CHROME_PATH 后重试，或用 pnpm build:demo:only 跳过截图更新')
    err.code = 'NO_BROWSER'
    throw err
  }
  if (process.platform === 'win32' && /\.(cmd|bat)$/i.test(executable)) {
    throw new Error(`浏览器路径 ${executable} 是 .cmd/.bat 脚本，直接 spawn 会触发 Windows EINVAL；请将 CHROME_PATH 指向 chrome.exe 或 msedge.exe`)
  }

  const server = externalUrl ? null : await startStaticServer(distDir)
  const baseUrl = externalUrl || server.url
  let userDataDir
  let browser
  try {
    userDataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'seedark-shots-'))
    browser = launchBrowser(executable, userDataDir)
  } catch (e) {
    if (server) await server.close()
    throw e
  }

  try {
    const port = await readDebugPort(userDataDir, browser)
    const results = []
    for (const spec of SHOT_SPECS) {
      results.push(await captureOne({ cdpPort: port, baseUrl, spec, outDir }))
    }
    return { results, outDir, browser: executable }
  } finally {
    if (browser) await browser.stop()
    if (server) await server.close()
    if (userDataDir) {
      await sleep(process.platform === 'win32' ? 300 : 400)
      try {
        fs.rmSync(userDataDir, { recursive: true, force: true, maxRetries: 6, retryDelay: 250 })
      } catch (e) {
        console.warn(`[screenshots] 警告：临时目录清理失败，残留路径 ${userDataDir}：${e?.message || e}`)
      }
    }
  }
}

function parseCliArgs(argv) {
  const opts = { build: false, distDir: undefined, outDir: undefined, baseUrl: undefined, chromePath: undefined }
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]
    if (a === '--build') opts.build = true
    else if (a === '--dir') opts.distDir = path.resolve(argv[++i])
    else if (a === '--out') opts.outDir = path.resolve(argv[++i])
    else if (a === '--url') opts.baseUrl = argv[++i]
    else if (a === '--chrome') opts.chromePath = path.resolve(argv[++i])
    else throw new Error(`未知参数：${a}`)
  }
  return opts
}

export function runViteDemoBuild(extraArgs = []) {
  const viteBin = path.join(FRONTEND_DIR, 'node_modules', 'vite', 'bin', 'vite.js')
  const res = spawnSync(process.execPath, [viteBin, 'build', '--mode', 'demo', ...extraArgs], {
    cwd: FRONTEND_DIR,
    stdio: 'inherit',
  })
  if (res.error) throw res.error
  if (res.status !== 0) throw new Error(`vite build --mode demo 退出码 ${res.status}`)
}

async function cli() {
  const opts = parseCliArgs(process.argv.slice(2))
  if (opts.build) runViteDemoBuild()
  await updateDemoScreenshots({
    distDir: opts.distDir || path.join(FRONTEND_DIR, 'dist'),
    outDir: opts.outDir || DEFAULT_SCREENSHOT_DIR,
    baseUrl: opts.baseUrl,
    chromePath: opts.chromePath,
  })
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  cli().catch((e) => {
    console.error('[screenshots] 失败：', e?.stack || e)
    process.exit(1)
  })
}
