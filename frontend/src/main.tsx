import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import App from './App'
import i18n, { initI18n } from './i18n'
import { PlatformProvider } from './platform'
import { useAppStore } from './stores/appStore'
import './styles/index.css'
// 自托管国旗图标（Windows 无彩色国旗字体，emoji 方案显示不出旗帜）
import 'flag-icons/css/flag-icons.min.css'

// 生产环境注册 Service Worker（PWA）；相对页面路径解析，子路径部署（网关/GitHub Pages）同样成立
if (import.meta.env.PROD && 'serviceWorker' in navigator) {
  window.addEventListener('load', () => {
    navigator.serviceWorker.register('sw.js').catch(() => {})
  })
}

const rootElement = document.getElementById('root')!

// 语言包按需加载：等首屏语言就绪后再挂载 React，避免先渲染出翻译 key 再闪成正文。
// 同时把 store 的 language 对齐到实际生效的语言，防止首帧 effect 用旧默认值把
// 浏览器语言选择覆盖掉（或反向触发一次多余的懒加载）。
void initI18n()
  .then(() => {
    useAppStore.setState({ language: i18n.language.startsWith('zh') ? 'zh' : 'en' })
    createRoot(rootElement).render(
      <StrictMode>
        <PlatformProvider>
          <App />
        </PlatformProvider>
      </StrictMode>,
    )
  })
  .catch((error) => {
    console.error('SeedArk failed to initialize language resources', error)
    rootElement.textContent = 'SeedArk 加载失败，请刷新重试 / Failed to load. Please refresh.'
  })
