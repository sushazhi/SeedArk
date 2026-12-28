import i18n from 'i18next'
import { initReactI18next } from 'react-i18next'

export const SUPPORTED_LANGUAGES = ['zh', 'en'] as const
export type Language = (typeof SUPPORTED_LANGUAGES)[number]

type LocaleModule = { default: Record<string, unknown> }

// 语言包用动态 import：首屏只下载当前语言，切换时再按需拉另一份。
// 两份语言包各自成 chunk，既减少首屏 JS，也避免新增文案时把另一语言一起带上。
const localeLoaders: Record<Language, () => Promise<LocaleModule>> = {
  zh: () => import('./locales/zh'),
  en: () => import('./locales/en'),
}

function isLanguage(value: unknown): value is Language {
  return typeof value === 'string' && (SUPPORTED_LANGUAGES as readonly string[]).includes(value)
}

export function getInitialLanguage(): Language {
  try {
    const saved = localStorage.getItem('tm-language')
    if (isLanguage(saved)) return saved
  } catch {
    // localStorage 被禁用时继续按浏览器语言判断
  }
  // 跟随浏览器语言
  const nav = navigator.language.toLowerCase()
  if (nav.startsWith('zh')) return 'zh'
  return 'en'
}

let initPromise: Promise<typeof i18n> | null = null
let requestedLanguage: Language | null = null

/** 在渲染 React 之前等待当前语言包就绪，避免首屏先闪出翻译 key。 */
export function initI18n(): Promise<typeof i18n> {
  if (initPromise) return initPromise
  const language = getInitialLanguage()
  requestedLanguage = language
  initPromise = localeLoaders[language]().then(async ({ default: translation }) => {
    await i18n.use(initReactI18next).init({
      resources: { [language]: { translation } },
      lng: language,
      fallbackLng: language,
      supportedLngs: [...SUPPORTED_LANGUAGES],
      interpolation: { escapeValue: false },
      initAsync: false,
    })
    return i18n
  })
  return initPromise
}

/**
 * 语言切换也先等目标语言包下载完成，再一次性 changeLanguage：
 * 旧语言会保留到新语言包就绪，不会出现半屏英文半屏 key 的闪烁。
 */
export async function changeLanguage(language: Language): Promise<void> {
  requestedLanguage = language
  if (i18n.language === language && i18n.hasResourceBundle(language, 'translation')) return

  const { default: translation } = await localeLoaders[language]()
  // 连续快速切换时，较慢的旧请求回来后不能覆盖最后一次选择。
  if (requestedLanguage !== language) return
  if (!i18n.hasResourceBundle(language, 'translation')) {
    i18n.addResourceBundle(language, 'translation', translation, true, true)
  }
  await i18n.changeLanguage(language)
}

export default i18n
