/**
 * `pnpm build:demo` 包装器：先执行 vite build --mode demo，再默认更新三张 README 截图。
 *
 * 跳过截图的方式（CI / 无浏览器构建机 / Docker 页面构建使用）：
 *   - `pnpm build:demo:only`（纯 vite build --mode demo）
 *   - `pnpm build:demo -- --no-screenshots`（或 `--no-screenshots`，脚本会在转交 Vite 前剥离）
 *   - 环境变量 `SKIP_DEMO_SCREENSHOTS=1`
 *   - CI=true 环境默认自动跳过，除非显式设置 `UPDATE_DEMO_SCREENSHOTS=1`
 * 本机找不到 Chrome/Edge/Chromium 时会明确警告但不让 demo 包构建失败；找到浏览器后截图失败则报错退出。
 */
import path from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import {
  DEFAULT_SCREENSHOT_DIR,
  FRONTEND_DIR,
  findBrowserExecutable,
  runViteDemoBuild,
  updateDemoScreenshots,
} from './screenshots.mjs'

const truthy = v => v === '1' || v === 'true'

async function main() {
  const raw = process.argv.slice(2)
  const noShotsFlag = raw.includes('--no-screenshots') || raw.includes('--no-shots')
  const viteArgs = raw.filter(a => a !== '--' && a !== '--no-screenshots' && a !== '--no-shots')

  runViteDemoBuild(viteArgs)

  const isCi = process.env.CI === 'true' || process.env.CI === '1'
  const skipByEnv = truthy(process.env.SKIP_DEMO_SCREENSHOTS) || (isCi && !truthy(process.env.UPDATE_DEMO_SCREENSHOTS))
  if (noShotsFlag || skipByEnv) {
    console.log('[build:demo] 演示包已生成；按配置跳过 README 截图更新（可运行 pnpm screenshots 单独生成）。')
    return
  }

  const executable = findBrowserExecutable()
  if (!executable) {
    console.warn('[build:demo] 警告：演示包已生成，但未找到 Chrome / Edge / Chromium，已跳过自动截图更新。')
    console.warn('           可设置 CHROME_PATH 指向浏览器，或使用 pnpm build:demo:only 纯构建演示包。')
    return
  }

  console.log(`[build:demo] 使用浏览器自动更新截图：${executable}`)
  try {
    let distDir = path.join(FRONTEND_DIR, 'dist')
    for (let i = 0; i < viteArgs.length; i++) {
      const arg = viteArgs[i]
      if (arg === '--outDir' && viteArgs[i + 1]) distDir = path.resolve(FRONTEND_DIR, viteArgs[i + 1])
      else if (arg.startsWith('--outDir=') && arg.slice('--outDir='.length)) {
        distDir = path.resolve(FRONTEND_DIR, arg.slice('--outDir='.length))
      }
    }
    await updateDemoScreenshots({
      distDir,
      outDir: DEFAULT_SCREENSHOT_DIR,
      chromePath: executable,
    })
  } catch (e) {
    console.error('[build:demo] 演示包已构建成功，但自动更新截图失败。')
    console.error(e?.stack || e)
    console.error('可设置 SKIP_DEMO_SCREENSHOTS=1 或改用 pnpm build:demo:only 跳过截图后重试。')
    process.exitCode = 1
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main().catch((e) => {
    console.error('[build:demo] 失败：', e?.stack || e)
    process.exit(1)
  })
}
