import {
  BellRing,
  Bot,
  Hash,
  MessageCircle,
  MessageSquare,
  MessagesSquare,
  QrCode,
  Send,
  Server,
  Webhook,
  type LucideIcon,
} from 'lucide-react'
import type { NotificationChannelType } from '@/types'

// 通知推送筛选：分类顺序与后端 notifyCategoryOrder 保持一致。
export const NOTIFY_CATEGORIES = ['system', 'connection', 'torrent', 'policy', 'automove'] as const

export const NOTIFY_MIN_LEVELS = [
  { value: 'info', labelKey: 'notify.settings.minLevelAll' },
  { value: 'warning', labelKey: 'notify.settings.minLevelWarning' },
  { value: 'error', labelKey: 'notify.settings.minLevelError' },
] as const

/** 与后端 notify.MaskedCredential 对齐：已配置的敏感字段在回显时替换为该掩码，
 *  保存时若仍为该掩码则视为「沿用旧值」，不应把掩码写回成真实凭据。 */
export const MASKED_CREDENTIAL = '********'

export interface ChannelFieldMeta {
  key: string
  labelKey: string
  placeholder?: string
  /** 密钥 / Token 类字段，使用密码框输入 */
  secret?: boolean
  hintKey?: string
}

export interface ChannelMeta {
  type: NotificationChannelType
  icon: LucideIcon
  fields: ChannelFieldMeta[]
}

// 通知推送渠道定义：顺序与字段名与后端 notify/channels.go 保持一致。
export const CHANNEL_META: ChannelMeta[] = [
  {
    type: 'wechat',
    icon: MessageSquare,
    fields: [
      {
        key: 'corpId',
        labelKey: 'notify.settings.fields.corpId',
        placeholder: 'ww1234567890abcdef',
      },
      {
        key: 'agentId',
        labelKey: 'notify.settings.fields.agentId',
        placeholder: '1000002',
      },
      {
        key: 'appSecret',
        labelKey: 'notify.settings.fields.appSecret',
        secret: true,
      },
      {
        key: 'toUser',
        labelKey: 'notify.settings.fields.toUser',
        placeholder: '@all',
        hintKey: 'notify.settings.hints.wechatToUser',
      },
      {
        key: 'proxy',
        labelKey: 'notify.settings.fields.proxy',
        placeholder: 'http://127.0.0.1:7890',
        hintKey: 'notify.settings.hints.wechatProxy',
      },
    ],
  },
  {
    type: 'wechatclawbot',
    icon: QrCode,
    fields: [
      {
        key: 'baseUrl',
        labelKey: 'notify.settings.fields.serverOptional',
        placeholder: 'https://ilinkai.weixin.qq.com',
        hintKey: 'notify.settings.hints.clawbotBaseUrl',
      },
      {
        key: 'toUser',
        labelKey: 'notify.settings.fields.clawbotTarget',
        placeholder: 'wxid_xxx / xxx@im.wechat',
        hintKey: 'notify.settings.hints.clawbotTarget',
      },
      {
        key: 'contextToken',
        labelKey: 'notify.settings.fields.clawbotContextToken',
        secret: true,
        hintKey: 'notify.settings.hints.clawbotContextToken',
      },
    ],
  },
  {
    type: 'qqbot',
    icon: Bot,
    fields: [
      {
        key: 'appId',
        labelKey: 'notify.settings.fields.appId',
        placeholder: 'QQ 开放平台 AppID',
      },
      {
        key: 'appSecret',
        labelKey: 'notify.settings.fields.appSecret',
        secret: true,
      },
      {
        key: 'openId',
        labelKey: 'notify.settings.fields.qqOpenId',
        placeholder: '单聊用户 OpenID',
        hintKey: 'notify.settings.hints.qqTarget',
      },
      {
        key: 'groupOpenId',
        labelKey: 'notify.settings.fields.qqGroupOpenId',
        placeholder: '群聊 Group OpenID',
      },
      {
        key: 'targetType',
        labelKey: 'notify.settings.fields.qqTargetType',
        placeholder: 'group / private',
        hintKey: 'notify.settings.hints.qqTargetType',
      },
    ],
  },  {
    type: 'feishu',
    icon: MessageCircle,
    fields: [
      {
        key: 'appId',
        labelKey: 'notify.settings.fields.appId',
        placeholder: 'cli_xxxxxxxxx',
      },
      {
        key: 'appSecret',
        labelKey: 'notify.settings.fields.appSecret',
        secret: true,
      },
      {
        key: 'openId',
        labelKey: 'notify.settings.fields.openId',
        placeholder: 'ou_xxxxxxxxx',
        hintKey: 'notify.settings.hints.feishuTarget',
      },
      {
        key: 'chatId',
        labelKey: 'notify.settings.fields.chatIdOptional',
        placeholder: 'oc_xxxxxxxxx',
      },
      {
        key: 'baseUrl',
        labelKey: 'notify.settings.fields.serverOptional',
        placeholder: 'https://open.feishu.cn',
        hintKey: 'notify.settings.hints.feishuBaseUrl',
      },
    ],
  },
  {
    type: 'telegram',
    icon: Send,
    fields: [
      {
        key: 'botToken',
        labelKey: 'notify.settings.fields.botToken',
        placeholder: '123456789:AA...',
        secret: true,
      },
      {
        key: 'chatId',
        labelKey: 'notify.settings.fields.chatId',
        placeholder: '123456789 / -1001234567890',
      },
      {
        key: 'topicId',
        labelKey: 'notify.settings.fields.topicId',
        placeholder: '例如 12（普通会话留空）',
      },
      {
        key: 'apiUrl',
        labelKey: 'notify.settings.fields.apiUrl',
        placeholder: 'https://api.telegram.org',
        hintKey: 'notify.settings.hints.telegramApiUrl',
      },
      {
        key: 'proxy',
        labelKey: 'notify.settings.fields.proxy',
        placeholder: 'http://127.0.0.1:7890',
        hintKey: 'notify.settings.hints.telegramProxy',
      },
    ],
  },
  {
    type: 'dingtalk',
    icon: BellRing,
    fields: [
      {
        key: 'webhook',
        labelKey: 'notify.settings.fields.groupWebhook',
        placeholder: 'https://oapi.dingtalk.com/robot/send?access_token=...',
      },
      {
        key: 'secret',
        labelKey: 'notify.settings.fields.signSecret',
        secret: true,
        hintKey: 'notify.settings.hints.dingtalkSecret',
      },
      {
        key: 'clientId',
        labelKey: 'notify.settings.fields.dingtalkClientId',
        placeholder: 'dingxxxxxxxxxxxx',
        hintKey: 'notify.settings.hints.dingtalkApp',
      },
      {
        key: 'clientSecret',
        labelKey: 'notify.settings.fields.dingtalkClientSecret',
        secret: true,
      },
      {
        key: 'targetType',
        labelKey: 'notify.settings.fields.dingtalkTargetType',
        placeholder: 'user / group',
        hintKey: 'notify.settings.hints.dingtalkTargetType',
      },
      {
        key: 'userId',
        labelKey: 'notify.settings.fields.dingtalkUserId',
        placeholder: 'staffId',
        hintKey: 'notify.settings.hints.dingtalkTarget',
      },
      {
        key: 'openConversationId',
        labelKey: 'notify.settings.fields.dingtalkOpenConversationId',
        placeholder: 'cidxxxxxxxxxxxx',
      },
    ],
  },
  {
    type: 'slack',
    icon: Hash,
    fields: [
      {
        key: 'botToken',
        labelKey: 'notify.settings.fields.botToken',
        placeholder: 'xoxb-...',
        secret: true,
        hintKey: 'notify.settings.hints.slackToken',
      },
      {
        key: 'channel',
        labelKey: 'notify.settings.fields.channel',
        placeholder: 'C0123456789',
        hintKey: 'notify.settings.hints.slackChannel',
      },
    ],
  },
  {
    type: 'discord',
    icon: MessagesSquare,
    fields: [
      {
        key: 'botToken',
        labelKey: 'notify.settings.fields.botToken',
        placeholder: 'Discord Bot Token',
        secret: true,
      },
      {
        key: 'channelId',
        labelKey: 'notify.settings.fields.channelId',
        placeholder: '123456789012345678',
        hintKey: 'notify.settings.hints.discordChannel',
      },
    ],
  },
  {
    type: 'synologychat',
    icon: Server,
    fields: [
      {
        key: 'webhook',
        labelKey: 'notify.settings.fields.synologyWebhook',
        placeholder: 'https://nas.example.com/webapi/entry.cgi?...',
        hintKey: 'notify.settings.hints.synologyWebhook',
      },
    ],
  },
  {
    type: 'vocechat',
    icon: MessagesSquare,
    fields: [
      {
        key: 'host',
        labelKey: 'notify.settings.fields.server',
        placeholder: 'https://vocechat.example.com',
        hintKey: 'notify.settings.hints.voceHost',
      },
      {
        key: 'apiKey',
        labelKey: 'notify.settings.fields.apiKey',
        secret: true,
      },
      {
        key: 'channelId',
        labelKey: 'notify.settings.fields.channelId',
        placeholder: '1',
        hintKey: 'notify.settings.hints.voceChannel',
      },
    ],
  },
  {
    type: 'webhook',
    icon: Webhook,
    fields: [
      {
        key: 'url',
        labelKey: 'notify.settings.fields.webhookUrl',
        placeholder: 'https://example.com/webhook',
      },
      {
        key: 'secret',
        labelKey: 'notify.settings.fields.secret',
        secret: true,
        hintKey: 'notify.settings.hints.webhookSecret',
      },
    ],
  },
]