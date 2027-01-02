import { useCallback, useEffect, useState } from 'react'
import { Download, Loader2, Lock } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { serverApi, sessionApi } from '@/api/torrent'
import { useAppStore } from '@/stores/appStore'
import { downloaderMeta } from '@/components/SettingsModal/downloaders'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { toast } from '@/lib/toast'
import type { DetectedDownloader } from '@/types'

// 忽略过的候选记在浏览器本地：同一个下载器不再反复提醒；
// 新增/修改服务器后后端会按「类型+主机+端口」过滤，也不会重复出现。
const DISMISS_KEY = 'seedark.detectedDownloaders.dismissed'
// 稍晚于首屏请求再探测，不与首屏数据加载争抢连接
const DETECT_DELAY_MS = 600

function candidateKey(c: DetectedDownloader): string {
  return `${c.type}|${c.url}`
}

function loadDismissed(): string[] {
  try {
    const raw = localStorage.getItem(DISMISS_KEY)
    const parsed: unknown = raw ? JSON.parse(raw) : []
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === 'string') : []
  } catch {
    return []
  }
}

function rememberDismissed(keys: string[]) {
  try {
    const merged = new Set([...loadDismissed(), ...keys])
    localStorage.setItem(DISMISS_KEY, JSON.stringify([...merged]))
  } catch {
    // localStorage 不可用（隐私模式/配额满）：跳过记忆，下次访问可能再提示一次
  }
}

// 自动探测本机运行的 Transmission / qBittorrent 并弹窗提醒添加为服务器。
// 探测由后端完成（浏览器无法扫描本机端口），候选已排除服务器列表里配置过的端点。
export function LocalDownloaderPrompt({ onOpenSettings }: { onOpenSettings: (pane?: string) => void }) {
  const { t } = useTranslation()
  const [candidates, setCandidates] = useState<DetectedDownloader[]>([])
  // 需要登录的候选：点「添加」后先在卡片内补账号密码，再保存并测试连接
  const [credKey, setCredKey] = useState<string | null>(null)
  const [user, setUser] = useState('')
  const [pass, setPass] = useState('')
  const [busyKey, setBusyKey] = useState<string | null>(null)

  useEffect(() => {
    let cancelled = false
    const timer = window.setTimeout(() => {
      serverApi
        .detect()
        .then(({ candidates: found }) => {
          if (cancelled) return
          const dismissed = new Set(loadDismissed())
          const fresh = found.filter((c) => !dismissed.has(candidateKey(c)))
          if (fresh.length > 0) setCandidates(fresh)
        })
        .catch(() => {
          // 探测失败静默忽略：后端暂不可用或没有本机下载器都是正常情况
        })
    }, DETECT_DELAY_MS)
    return () => {
      cancelled = true
      window.clearTimeout(timer)
    }
  }, [])

  const dismissAll = useCallback(() => {
    rememberDismissed(candidates.map(candidateKey))
    setCredKey(null)
    setUser('')
    setPass('')
    setCandidates([])
  }, [candidates])

  const removeCandidate = (key: string) => {
    setCredKey((cur) => (cur === key ? null : cur))
    setCandidates((prev) => prev.filter((c) => candidateKey(c) !== key))
  }

  const addCandidate = async (c: DetectedDownloader) => {
    const key = candidateKey(c)
    if (c.authRequired && credKey !== key) {
      setCredKey(key)
      setUser('')
      setPass('')
      return
    }
    setBusyKey(key)
    try {
      const before = await serverApi.list()
      const hadEnabled = before.servers.some((s) => s.enabled && s.url.trim() !== '')
      const next = [
        ...before.servers,
        {
          name: downloaderMeta(c.type).label,
          type: c.type,
          url: c.url,
          user: c.authRequired ? user.trim() : '',
          pass: c.authRequired ? pass : '',
          hasPass: c.authRequired && pass !== '',
          enabled: true,
        },
      ]
      const saved = await serverApi.save(next)
      if (saved?.warning) toast.warning(saved.warning)
      const newIndex = next.length - 1
      // 首次配置（此前没有启用的服务器）直接切换过去并测试连接；
      // 已有其他服务器时只加入列表，交给聚合视图处理，不改变当前连接
      if (!hadEnabled) {
        try {
          await serverApi.switch(newIndex)
          // 首次添加即成为活动连接：刷新全局会话，否则状态栏/设置面板仍停留在未连接状态
          await sessionApi.get().then((s) => useAppStore.getState().setSession(s)).catch(() => {})
          toast.success(t('session.detected.added'))
        } catch {
          // 切换失败（凭据不对或下载器拒绝连接）：拦截器已提示原因，转到设置里修正
          onOpenSettings('multiServer')
        }
      } else {
        toast.success(t('session.detected.added'))
      }
      removeCandidate(key)
    } catch {
      // 保存失败由拦截器提示；保留弹窗与当前输入，用户可重试
    } finally {
      setBusyKey(null)
    }
  }

  return (
    <Dialog open={candidates.length > 0} onOpenChange={(o) => { if (!o) dismissAll() }}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <Download className="h-4 w-4 text-primary" />
            {t('session.detected.title')}
          </DialogTitle>
          <DialogDescription>{t('session.detected.desc')}</DialogDescription>
        </DialogHeader>
        <div className="space-y-2">
          {candidates.map((c) => {
            const key = candidateKey(c)
            const meta = downloaderMeta(c.type)
            const busy = busyKey === key
            const editingCred = c.authRequired && credKey === key
            return (
              <div key={key} className="rounded-lg glass-section border border-gray-200/60 p-2.5 space-y-2 dark:border-white/10">
                <div className="flex items-center gap-2">
                  <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-primary/12 text-caption1 font-semibold text-primary">
                    {meta.short}
                  </span>
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="text-body font-medium">{meta.label}</span>
                      {c.version && <span className="text-caption1 text-subtle">{c.version}</span>}
                      {c.authRequired && (
                        <Badge variant="outline" className="gap-1 border-amber-300/70 text-caption1 text-amber-600 dark:text-amber-400">
                          <Lock className="h-3 w-3" />
                          {t('session.detected.authRequired')}
                        </Badge>
                      )}
                    </div>
                    <div className="truncate font-mono text-caption1 text-gray-500 dark:text-subtle">{c.url}</div>
                  </div>
                  {!editingCred && (
                    <Button size="sm" className="h-8 shrink-0 text-footnote" disabled={busy} onClick={() => void addCandidate(c)}>
                      {busy && <Loader2 className="mr-1 h-3.5 w-3.5 animate-spin" />}
                      {t('common.add')}
                    </Button>
                  )}
                </div>
                {editingCred && (
                  <div className="space-y-2 pt-1">
                    <Input
                      value={user}
                      onChange={(e) => setUser(e.target.value)}
                      placeholder={t('session.username')}
                      autoComplete="off"
                      className="h-8 text-footnote"
                    />
                    <Input
                      type="password"
                      value={pass}
                      onChange={(e) => setPass(e.target.value)}
                      placeholder={t('session.password')}
                      autoComplete="new-password"
                      className="h-8 text-footnote"
                    />
                    <div className="flex justify-end gap-2">
                      <Button size="sm" variant="outline" className="h-8 text-footnote" disabled={busy} onClick={() => setCredKey(null)}>
                        {t('common.cancel')}
                      </Button>
                      <Button size="sm" className="h-8 text-footnote" disabled={busy} onClick={() => void addCandidate(c)}>
                        {busy && <Loader2 className="mr-1 h-3.5 w-3.5 animate-spin" />}
                        {t('session.detected.addAndConnect')}
                      </Button>
                    </div>
                  </div>
                )}
              </div>
            )
          })}
        </div>
        <div className="mt-3 flex justify-end">
          <Button variant="outline" size="sm" className="h-8 text-footnote" onClick={dismissAll}>
            {t('session.detected.later')}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  )
}
