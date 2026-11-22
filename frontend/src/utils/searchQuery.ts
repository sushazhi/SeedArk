// 搜索语法：把「一个输入框」扩到四种表达，而不牺牲原来那条最宽松的匹配。
//
//   m team              → 空格/逗号分词，每个词都要命中（AND），忽略大小写与标点
//   "the matrix"        → 引号内整体作为一个词，空格不拆
//   -hdr                → 排除：命中即淘汰（可与包含词混用）
//   /^S\d+E\d+/         → 整串以 / 开头且 / 结尾才当正则；编译失败**静默降级**为文本
//
// 归一化沿用原有规则（小写 + 去掉字母/数字/中日韩以外的字符），所以 `m team` 仍能命中
// `M-Team`、`2160P` 仍能命中 `2160p`——这条能力是既有行为，不能被新语法破坏。
//
// 正则按整串判定（不参与分词），避免 `/a b/` 这种含空格的正则被拆开；大小写不敏感
// （与文本搜索一致：文本搜索本来就忽略大小写，若正则区分大小写，同一输入框里两种
// 语法的行为会打架）。模式长度设上限，防止手滑贴进一条长正则卡住主线程。

/** 归一化：小写并去掉空格/标点，保留字母、数字与中日韩文字 */
export function normalizeSearch(s: string): string {
  return s.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '')
}

export type SearchToken =
  | { kind: 'text'; value: string }
  | { kind: 'regex'; re: RegExp }

export interface ParsedSearch {
  include: SearchToken[]
  exclude: SearchToken[]
  /** 本次输入是否被当作正则（供输入框切换图标，让用户知道当前是哪种模式） */
  isRegex: boolean
  /** 是否存在排除词（用于提示「结果被排除词过滤」） */
  hasExclude: boolean
  /** 原串是否为空（空查询不该被当成「全部不匹配」） */
  isEmpty: boolean
}

// 正则模式长度上限：正常种子名筛选用不到这么长，超长基本是误贴
const MAX_REGEX_LENGTH = 120

const EMPTY: ParsedSearch = { include: [], exclude: [], isRegex: false, hasExclude: false, isEmpty: true }

function compileRegex(body: string): RegExp | null {
  if (!body || body.length > MAX_REGEX_LENGTH) return null
  try {
    return new RegExp(body, 'i')
  } catch {
    // 非法正则（未闭合分组、坏转义…）不报错：搜索框不该因为写错而变红
    return null
  }
}

// 引号感知的分词：分隔符是空格、半角逗号与全角逗号
function tokenize(raw: string): string[] {
  const out: string[] = []
  let buf = ''
  let quoted = false
  const push = () => {
    const v = buf.trim()
    if (v) out.push(v)
    buf = ''
  }
  for (const ch of raw) {
    if (ch === '"') {
      if (quoted) {
        // 闭合引号：整段作为一个词
        quoted = false
        push()
      } else {
        quoted = true
      }
      continue
    }
    if (!quoted && (ch === ' ' || ch === ',' || ch === '，' || ch === '\t')) {
      push()
      continue
    }
    buf += ch
  }
  push()
  return out
}

/**
 * 解析搜索串。纯函数、无状态，可安全用于 useMemo。
 */
export function parseSearchQuery(raw: string): ParsedSearch {
  const trimmed = raw.trim()
  if (!trimmed) return EMPTY

  // 整串正则：先于分词判定，含空格的正则才能成立
  if (trimmed.length >= 2 && trimmed.startsWith('/') && trimmed.endsWith('/')) {
    const re = compileRegex(trimmed.slice(1, -1))
    if (re) {
      return { include: [{ kind: 'regex', re }], exclude: [], isRegex: true, hasExclude: false, isEmpty: false }
    }
    // 编译失败：把模式本体当普通词继续搜，用户至少不会看到「0 条」而无解释
    const fallback = normalizeSearch(trimmed.slice(1, -1))
    if (!fallback) return EMPTY
    return { include: [{ kind: 'text', value: fallback }], exclude: [], isRegex: false, hasExclude: false, isEmpty: false }
  }

  const include: SearchToken[] = []
  const exclude: SearchToken[] = []
  for (const token of tokenize(trimmed)) {
    const isExclude = token.length > 1 && token.startsWith('-')
    const body = isExclude ? token.slice(1) : token
    const value = normalizeSearch(body)
    if (!value) continue
    const target = isExclude ? exclude : include
    target.push({ kind: 'text', value })
  }

  return {
    include,
    exclude,
    isRegex: false,
    hasExclude: exclude.length > 0,
    isEmpty: include.length === 0 && exclude.length === 0,
  }
}

function tokenMatches(token: SearchToken, fields: string[]): boolean {
  if (token.kind === 'regex') return fields.some((f) => f !== '' && token.re.test(f))
  return fields.some((f) => normalizeSearch(f).includes(token.value))
}

/**
 * 命中判定：包含词必须**全部**命中（AND），排除词命中任意一个即淘汰。
 * 字段可以是多个（名称 / 哈希 / 路径…），任一字段命中即算该词命中。
 */
export function matchesParsedSearch(fields: Array<string | null | undefined>, parsed: ParsedSearch): boolean {
  if (parsed.isEmpty) return true
  const values = fields.filter((f): f is string => typeof f === 'string' && f !== '')
  if (values.length === 0) return false
  if (!parsed.include.every((t) => tokenMatches(t, values))) return false
  return !parsed.exclude.some((t) => tokenMatches(t, values))
}

/** 一步到位的便捷入口：解析 + 判定。单次调用可接受；循环里请先 parse 再 matches。 */
export function matchesSearch(fields: Array<string | null | undefined>, raw: string): boolean {
  return matchesParsedSearch(fields, parseSearchQuery(raw))
}