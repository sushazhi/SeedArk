import { Bell, ScrollText, Settings2 } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { useAppStore } from '@/stores/appStore'
import { LogsTab } from './LogsTab'
import { NotificationsTab } from './NotificationsTab'
import { NotifySettingsTab } from './NotifySettingsTab'

const TABS = [
  { id: 'notifications', icon: Bell },
  { id: 'logs', icon: ScrollText },
  { id: 'settings', icon: Settings2 },
] as const

export function NotifyDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { t } = useTranslation()
  const unread = useAppStore((s) => s.notifyUnread)

  return (
    <Dialog open={open} onOpenChange={(v) => { if (!v) onClose() }}>
      <DialogContent className="flex max-h-[88vh] w-[min(96vw,64rem)] max-w-5xl flex-col gap-3 overflow-hidden p-3 sm:p-6">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2 pr-8">
            <Bell className="h-5 w-5 shrink-0 text-primary" />
            <span>{t('notify.title')}</span>
            {unread > 0 && (
              <span className="ml-0.5 inline-flex h-5 min-w-5 items-center justify-center rounded-full bg-red-500 px-1.5 text-caption2 font-semibold leading-none text-white">
                {unread > 99 ? '99+' : unread}
              </span>
            )}
          </DialogTitle>
          <p className="hidden text-caption1 text-gray-500 dark:text-gray-400 sm:block">{t('notify.subtitle')}</p>
        </DialogHeader>

        <Tabs defaultValue="notifications" className="flex min-h-0 flex-1 flex-col">
          <TabsList className="glass-subcard grid h-auto w-full shrink-0 grid-cols-3 gap-1 rounded-tile p-1 sm:flex sm:w-auto sm:justify-start">
            {TABS.map(({ id, icon: Icon }) => (
              <TabsTrigger
                key={id}
                value={id}
                className="min-h-11 min-w-0 shrink-0 gap-1.5 px-2 text-footnote data-[state=active]:bg-background sm:px-4"
              >
                <Icon className="h-4 w-4" />
                {t(`notify.tab.${id}`)}
                {id === 'notifications' && unread > 0 && (
                  <span className="rounded-full bg-primary/12 px-1.5 text-caption2 font-semibold leading-[18px] text-primary">
                    {unread > 99 ? '99+' : unread}
                  </span>
                )}
              </TabsTrigger>
            ))}
          </TabsList>
          <div className="min-h-0 flex-1 overflow-y-auto px-0.5 py-2 sm:py-3">
            <TabsContent value="notifications">
              <NotificationsTab />
            </TabsContent>
            <TabsContent value="logs">
              <LogsTab />
            </TabsContent>
            <TabsContent value="settings">
              <NotifySettingsTab />
            </TabsContent>
          </div>
        </Tabs>
      </DialogContent>
    </Dialog>
  )
}