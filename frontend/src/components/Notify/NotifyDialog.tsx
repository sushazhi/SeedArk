import { Bell, ScrollText, Settings2 } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { ModalShell } from '@/components/ui/modal-shell'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { useLayoutStore } from '@/layout/layoutStore'
import { cn } from '@/lib/utils'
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
  const isDrawerLayout = useLayoutStore((s) => s.decision.sidebarForm === 'drawer')

  return (
    <ModalShell
      open={open}
      onClose={onClose}
      bodyScroll={false}
      mobileHeight="94dvh"
      desktopClassName="h-[min(88dvh,52rem)] w-[min(96vw,64rem)] max-w-[64rem]"
      title={
        <span className="flex items-center gap-2">
          <Bell className="h-5 w-5 shrink-0 text-primary" />
          <span>{t('notify.title')}</span>
          {unread > 0 && (
            <span className="ml-0.5 inline-flex h-5 min-w-5 items-center justify-center rounded-full bg-red-500 px-1.5 text-caption2 font-semibold leading-none text-white">
              {unread > 99 ? '99+' : unread}
            </span>
          )}
        </span>
      }
      subtitle={t('notify.subtitle')}
    >
      <Tabs
        defaultValue="notifications"
        className={cn('flex min-h-0 flex-1 flex-col pt-2 pb-1', isDrawerLayout ? 'px-3' : 'px-4 sm:pb-3')}
      >
        <TabsList
          className={isDrawerLayout
            ? 'glass-subcard grid h-auto w-full shrink-0 grid-cols-3 gap-1 rounded-tile p-1'
            : 'glass-subcard flex h-auto w-auto shrink-0 flex-wrap items-center gap-1 rounded-tile p-1'}
        >
          {TABS.map(({ id, icon: Icon }) => (
            <TabsTrigger
              key={id}
              value={id}
              className={cn(
                'min-h-11 min-w-0 shrink-0 gap-1.5 text-footnote data-[state=active]:bg-background',
                isDrawerLayout ? 'px-2' : 'px-4',
              )}
            >
              <Icon className="h-4 w-4 shrink-0" />
              {t(`notify.tab.${id}`)}
              {id === 'notifications' && unread > 0 && (
                <span className="rounded-full bg-primary/12 px-1.5 text-caption2 font-semibold leading-[18px] text-primary">
                  {unread > 99 ? '99+' : unread}
                </span>
              )}
            </TabsTrigger>
          ))}
        </TabsList>
        <div className="min-h-0 flex-1 overflow-y-auto px-0.5 py-2">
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
    </ModalShell>
  )
}
