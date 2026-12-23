# 设计规范：Liquid Glass（HIG / WWDC25–26 对齐）

本项目以 CSS 变量 + backdrop-filter 在 Web 上实现 iOS 26 的 Liquid Glass，并按
iOS 27 beta 的方向保留「玻璃更透、用户可控」的无障碍降级。改任何界面先读本文。
令牌唯一定义处：`frontend/src/styles/index.css`。

## 1. 材质分层（核心规则）

| 档位 | 类名 | 用途 | 模糊 |
| --- | --- | --- | --- |
| dock | `.glass-panel` + `.tm-dock` | 压在滚动内容之上的停靠栏（顶栏/侧栏/状态栏/列表表头） | rest 8px → scrolled 28px，随滚动增强 |
| card | `.glass-card` | 种子卡片（列表项） | 14px / 160% |
| float | `.glass-panel-strong` | 弹窗 / 菜单 / Toast / 悬浮胶囊（顶层浮层） | 40px / 200%，不随滚动变化 |
| solid | `.glass-panel-solid` | 玻璃弹窗**内**的下拉 / 子菜单（二级浮层） | 无（实底 + 浮层阴影） |
| subcard | `.glass-subcard` | 面板**内部**的子卡片、分组块 | 无（实色半透明 + 内高光） |
| section | `.glass-section` | 玻璃弹窗/面板内的**分区块与规则行**（设置、统计卡片） | 无（极淡填充 + 内高光） |

- **只有承载滚动内容的顶层面板允许 `backdrop-filter`**；玻璃容器内的子卡片用
  `.glass-subcard`、二级浮层（下拉/子菜单）用 `.glass-panel-solid`，禁止二次模糊叠加。
- 玻璃浓度可由用户调节（设置 → 界面滑杆，20–100%），统一由 `--glass-user-opacity`
  乘数驱动；新材质填充 alpha 必须写成 `calc(基础alpha * var(--glass-user-opacity))`。
  `.glass-panel-solid` 与 reduce 实底不参与缩放。
- 遮罩层：`bg-black/25 backdrop-blur-[10px] backdrop-saturate-[.8]`（dialog/sheet 通用）。
- 滚动边缘（scroll edge effect）：内容滑入停靠栏用 `.tm-scroll` 的 mask 渐隐，
  材质增强由 `.tm-shell[data-edge='scrolled']` 驱动，两处都不要手写。

## 2. 同心圆角

外层 22 → 面板 20 → 卡片/弹层内容 16 → 控件 10–14。
嵌套公式：**内圆角 = 外圆角 − 内间距**（如 22 容器、12 间距 → 内 10）。
令牌：`rounded-sm/md/lg/tile/panel/dock` = 10/12/14/16/20/22。禁止 `rounded-[..]` 任意值。

## 3. 字号（HIG Dynamic Type 语义刻度）

| 令牌 | px | 用途 |
| --- | --- | --- |
| `text-caption2` | 11 | 玻璃上的最小文字；**禁止 <11px**（对比度不足） |
| `text-caption1` | 12 | 标签、徽章、次级时间 |
| `text-footnote` | 13 | 元信息、状态栏 |
| `text-body` | 14 | 正文、列表项 |
| `text-subhead` | 15 | 小标题、按钮 |
| `text-title2` | 17 | 弹窗/区块标题 |
| `text-title1` | 20 | 页面标题 |

- 玻璃上的次要文字叠加 `.tm-glass-label`（text-shadow）把对比度拉回 ≥4.5:1。
- 数字一律 `.tm-mono`（等宽数字）。

## 4. 颜色与语义

- 主色 `#007aff`、破坏性 `#ff3b30`（暗色 `#ff453a`）、成功 `#34c759`、
  警告 `#ff9500`；中性灰用令牌 `--color-gray-50..950`。
- 状态色写 `tagColor()/statusDotColor()` 之类既有工具，不要临时拼 `${hex}1c` 透明度。
- 阴影只用令牌：`--glass-shadow-light/float/dark/float-dark` + `--glass-ring-*`。
- 选中态 = 品牌色渗入玻璃 + 内高光翻转（`.glass-card[data-selected]`），不是描边框。

## 5. 触控目标

- 桌面最小命中区 **32px**；移动端主操作按钮 **≥44px**，行级控件 ≥32。
- 触屏无 hover：`(hover:none),(pointer:coarse)` 下选择框/菜单按钮必须常显
  （`.tm-reveal-hover` / `.tm-touch-menu` 已处理，新控件照抄该模式）。
- 交互元素需有 `:focus-visible` 可见环；菜单项至少要有背景高亮。

## 6. 动效

- 曲线只用两个：`var(--ease-standard)` cubic-bezier(.25,.1,.25,1)、
  `var(--ease-spring)` cubic-bezier(.34,1.56,.64,1)。
- 时长 0.15–0.42s；进度条、导航胶囊用 spring；材质/阴影过渡用 standard。
- 按压反馈 `.tm-press`（scale 0.955 + 高光翻转）；主按钮扫光 `.tm-btn-primary`。
- 不写 `duration-150/200`、`ease-in-out` 之类随意值。

## 7. 布局与安全区

- 组件内只读 `var(--safe-*) / --chrome-inset-* / --pad-top/bottom`，
  不直接写 `env(safe-area-*)`（已在 :root 收口）。
- 全出血滚动容器用 `.tm-content` + `.tm-scroll`；停靠栏用 `.tm-dock-top/bottom`。
- 横屏刘海域：列表左右留白需叠加 `--safe-left/right`。
- **固定高的停靠栏（顶栏 `h-9`、底栏 `h-9`、列表表头 `h-9`）不要加内容**：
  它们是 `h-9` 定高 flex，行内一旦放不下就会换行并被裁掉（内嵌 WebView 视口更窄，
  更容易触发）。要往里面加东西，先确认最窄目标宽度下仍放得下，或把可省略项
  交给更宽的断点；不要靠 `flex-wrap` 兜底——那正是"变成两行"的成因。

### 7.1 长表单面板：桌面双列 / 窄屏单列

设置这类"分节多、单节可能极长"的面板，一律按 **`md`（768px）** 一分为二：
宽屏左侧 `PaneNav` 常驻节导航、右侧只渲染选中的那一节；窄屏退回单列长滚动 +
`Section` 折叠分节。判据与 `useResponsive` 的 `isMobile` 同口径。

- **显示断点必须与 `isMobile` 一致**（都用 `md`）。曾用 `sm` 隐藏导航，导致
  640–767px 之间"导航已出现、右侧仍按移动端长滚动渲染"的两不像布局。
- **同一时刻只渲染一节**，不要靠折叠隐藏其它节——几十个隐藏表单留在渲染树里
  正是长滚动卡顿的来源。
- **状态提升到面板**：草稿、当前节这类跨节共享的状态放在面板组件里
  （见 `useQBDraft`）。挂在节内会随节卸载而丢失，翻页后已改未存的内容就没了。
- 内容超高时用 `ScrollArea`（量父级实测高度）而不是写死 `dvh`：写死会在内容更矮时
  留一大片空白，看起来就是"这一节底下空着半屏"。

## 8. 深色与无障碍（必维护）

- 深色模式玻璃转黑玻璃；新增材质类必须同时写 `.dark` 变体。
- `data-a11y-glass="reduce"`：玻璃退化为实底高对比，**所有新玻璃样式都要有降级**。
- `data-a11y-contrast="more"`：次要文字自动升级；`data-a11y-motion="reduce"`：
  动画归零。新动画不要绕过这两条。
- 对应 HIG：Reduce Transparency / Increase Contrast / Reduce Motion。

## 9. 禁止清单

1. 嵌套 `backdrop-filter`（玻璃弹层内再开玻璃下拉：下拉走 portal，视觉上形成
   双重模糊——现状遗留，见审计项，新代码避免）。
2. `rounded-[..]`、`text-[..px]`、`blur-*`、`shadow-md/lg` 等绕过令牌的写法。
3. <11px 文字、<32px 桌面命中区。
4. 玻璃上用裸灰字而不加 `.tm-glass-label`。
5. 硬编码中文/英文字面量：可见文案全走 `t()`；设置开关/选项必须配一行说明。
6. `transition-all`、无曲线的默认过渡。

## 10. 合规审计（2026-08-29，已全部修复）

已符合：材质分层（无嵌套模糊）、同心圆角、字号刻度、安全区变量、选中态/按压语言、
触屏常显控件、Reduce-* 三档降级、scroll edge effect。

修复记录：

| # | 问题 | 修复 |
| --- | --- | --- |
| 1 | 绝大多数设置开关缺一行说明 | SettingsModal `Row` 增加 `hint`，约 34 个开关/选项补齐 `*Hint` 文案（zh/en） |
| 2 | 控件 28px（排序胶囊、`h-7` 按钮、弹窗关闭钮） | 全站交互控件统一抬到 `h-8`/`w-8`（ListHeader、Settings、Detail、AutoMove、AddTorrent、Sidebar、TopBar、TagInput、ui/dialog 关闭钮 32px） |
| 3 | 硬编码文案 `['一'…'日']`、`Server n`、`Tier n`、`more/Auto` | 新增 `session.dayShort*`、`multiServer.server`、`detail.trackerTier`、`createTorrent.autoPiece/moreFiles/fileSummary` |
| 4 | 双重模糊：玻璃弹窗内的 Select/子菜单 | 新增 `.glass-panel-solid` 实底材质，弹窗内下拉/子菜单全部换用；顶层浮层保持 `.glass-panel-strong` |
| 5 | 详情页移动端是 Dialog；InfoGrid 手写背景；文件树展开钮过小 | 移动端改底部 Sheet（可下滑关闭）、InfoGrid 用 `.glass-subcard rounded-tile`、展开/重命名钮 28px+负边距扩至 ≥32px 命中区 |
| 6 | GridView 横屏左右留白未叠加安全区 | 容器 padding 改 `calc(var(--safe-left/right) + .75rem)` |
| 7 | DesktopTable 表头裸 `backdrop-blur-xl bg-white/50` | 改 `tm-dock glass-panel`，纳入滚动联动材质 |
| 8 | 焦点态缺失：周几按钮、手写右键菜单项、文件树按钮 | 统一补 `focus-visible:outline-none` + `focus-visible:ring-1 ring-ring`（菜单项用主题色底） |
| 9 | Canvas 块位图硬编码 hex 色 | 绘制改读 `--color-green-500`/`--color-blue-500` 令牌（暗色 pending 用 gray-700），随 theme/themePreset 重绘；图例圆点化 |

## 11. 合规审计（2026-09-11，第二轮）

第一轮把规范立了起来，但执行到具体组件时仍有漂移；这一轮逐条收敛。

| # | 问题 | 修复 |
| --- | --- | --- |
| 1 | DesktopTable 表头 `justify-center`、单元格 `text-right`，数字列无共同基线 | 表头对齐跟随 `NUMERIC_COLS` 分流（数字列 `justify-end`，其余 `justify-start`）；排序图标改为常驻等宽槽位，切排序时表头文字不再左右跳 |
| 2 | TopBar 右侧常驻 9 颗图标，选中态再加 8 颗，顶栏从未"安静" | 低频项（创建种子、打开下载目录、配置目录）收进 `⋯` 溢出菜单，顶栏只留排序/视图/刷新/添加/头像 |
| 3 | 第 10 节 #2 声称命中区已全站 32px，实际仍有 `w-7 h-7`（McpManager 复制钮、TorrentDetail 树展开钮）、`h-7`（SeedPolicy 清日志、App 标签模式分段控件） | 全部抬到 `h-8`/`w-8`；树展开钮用负边距抵消视觉尺寸，不改变行高 |
| 4 | `shadow-md/lg/xl` 与 `border-gray-200/70 dark:border-gray-700/50` 散落 10+ 处，绕过令牌 | 新增 `.glass-section`（玻璃内分区块，含 `.dark` 与 `data-a11y-glass="reduce"` 降级）；Dashboard/AutoMove/SpeedPolicy/SeedPolicy/SettingsModal 的卡片全部换用；阴影改用具体令牌值或 `color-mix` |
| 5 | 弹窗标题字号不一：TorrentDetail 用 `text-subhead`，其余用 `text-title2` | 统一回 `text-title2`；`ui/input.tsx` 的 `text-subhead md:text-body` 改为固定 `text-body`（触屏 ≥16px 由 CSS 层统一承担） |
| 6 | 状态栏窄屏把计数/空间全部 `hidden md:` 隐藏 | 明细补进「详情」浮层（`md:hidden` 分组），窄屏保留硬盘图标与 ↓/↑ 流量数字；仅隐藏「本次会话」文字标签。（曾加过一行窄屏摘要，因底栏定高、内容超宽会折行被裁，已移除；流量则应放在左侧 `ml-auto` 空档内，不要整块隐藏） |
| 7 | ~~侧栏单选/多选分组无法判断点击语义~~（**已撤销**） | 曾加 `mode` 属性在标题行显示「单选/多选」标识，后判定为伪需求：两种语义本就由视觉语言区分——单选走滑动胶囊（`tm-nav-rail`，一次只亮一个且可见位移），多选走逐项 `tm-nav-active` + ✓（可同时亮多个）。标识反而在标题行制造噪声且重复 9 次，已移除 |
| 8 | 侧栏标签 chip 内名称/体积/计数同为 `opacity-70`，无主次 | 名称加 `truncate` 承担主体，体积与计数收进低对比度分组并用 `·` 分隔 |
| 9 | GridView 元信息行 `flex-nowrap + overflow-hidden`，窄屏静默截断做种时长 | 窄屏允许折行（`flex-wrap`），宽屏保持 `md:flex-nowrap`；分隔点在折行时隐藏 |
| 10 | 拖拽落点整屏 `bg-primary/20` + 16px 图标，深色下刺眼 | 底色降到 `/7`，提示内容收进 `.glass-panel-strong` 卡片，图标 11px 圆形衬底 |
| 11 | 空列表两种语义（无数据 / 被筛选）共用 `AlertCircle`，正常空态带告警色彩 | 分化为 `Inbox`（无数据）与 `SearchX`（被筛选），并补 `focus-visible` 环 |

**遗留（未处理，需产品决策）**：侧栏六个分组信息量仍偏大，若要根治需引入分组 Tab 或折叠默认值调整，属交互模型变更而非样式修正，留待单独评审。

## 12. 合规审计（2026-12-23，第三轮）

这一轮从“把玻璃做出来”转向“安静、可读但不灰白的工作台”：收敛光晕范围与高饱和噪声，保留品牌色调、玻璃层次与清晰的数字/状态。初版把背景和控件压得过淡，随后按实机截图做了一轮视觉回补（见下表终态）。

| # | 问题 | 修复 |
| --- | --- | --- |
| 1 | 内容区紫粉渐变过强、光晕贯穿表格，与状态色/下载器品牌色抢注意力 | `.tm-shell` 保留蓝紫青品牌基调与中等饱和光晕，光晕收在屏幕边缘，中心叠加柔白/柔暗 veil 保障表格对比；五个主题预设同步校准；dock 玻璃材质保留 |
| 2 | 进度条整块蓝底像按钮，100% 仍是大面积高饱和 | 改“7px 带内阴影轨道 + 蓝白渐变填充 + 独立右对齐 `.tm-mono` 百分比”；完成态用蓝绿混合渐变并压淡发光；错误态用语义红渐变；不再回到整块按钮观感 |
| 3 | 状态标签使用整块绿色/蓝色胶囊，移动卡片只有色点无文字 | StatusTag 改“浅着色玻璃胶囊 + 色点 + 高对比混合色文字”，错误态语义红；GridView 复用并补明确状态文字 |
| 4 | 表格数字列基线不齐，下载器徽标橙/蓝抢眼，分隔线偏重，零速度为彩色 | 补齐数字列 `.tm-mono` 与右对齐；KindBadge 恢复浅着色 TR 橙 / QB 蓝，名字自带前缀时改用轻量品牌色文字；行线、悬停与调宽线保持可见但不过重；零速度与零 peer 转中性灰；标签每行限 2 个并收 +N |
| 5 | 默认 12 列过宽，首屏扫读困难 | 默认显示 9 个核心列；做种时间、标签、优先级默认隐藏，可在列菜单开启；保留旧用户已保存列偏好 |
| 6 | 移动端顶栏图标与标题占高、搜索被挤压；低频刷新/建种常驻 | 移动端隐藏顶栏 Logo、搜索占位改短文案；ListHeader 标题收到 `text-title1`，刷新/创建种子收进 ⋯ 溢出菜单 |
| 7 | 移动卡片两层信息混杂，标题单行截断，零速度仍是彩色 | 标题最多两行；卡片信息分层为“标题 / 大小+进度+状态 / 速度+主指标（未完成 ETA、已完成分享率）”；移动端种子标签靠右置于第三行、最多 2 个，做种时长与下载器归属收进详情 |
| 8 | 移动悬浮加号居中遮挡卡片中部 | 改右下角（服从 `--safe-right`），展开向左生长；列表底部净空加到 `h-20`，滚动到底最后一张卡片可读 |
| 9 | Tracker 告警为细长胶囊、按钮图标难懂、窄屏信息挤压 | 改 `rounded-tile` 高对比告警卡片（无二次模糊），主文案站点+状态、次文案影响数量；主操作“重新宣告”常驻，次操作桌面内联、窄屏收进更多菜单；单条告警不显示“全部清除” |
| 10 | 侧栏六个分组全展开，信息过密（第 11 节遗留） | 非状态分组新用户默认折叠，保留旧用户显式偏好；SectionHeader 去 uppercase/tracking，桌面 32px / 移动 44px 命中区，元信息统一 `·` 分组与 `.tm-mono` |

## 参考

- WWDC25/iOS 26：Liquid Glass 首发——半透明折射、滚动边缘、控件随内容形变。
- WWDC26/iOS 27 beta：玻璃默认更透、提供「降低透明度」系统开关——对应本项目
  `data-a11y-glass="reduce"` 必须是可预期的一等路径，不是兜底。
