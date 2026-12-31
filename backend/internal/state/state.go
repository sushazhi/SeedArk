package state

import (
	"bytes"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"maps"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"
)

// Server 一台下载器服务端的连接配置。
// Type 为下载器类型（transmission / qbittorrent），空值按 Transmission 处理，
// 这样既有部署的状态文件无需迁移即可继续工作。
// Pass 在 qBittorrent 下既可以是密码，也可以是 5.2+ 的 API Key（qbt_ 前缀）。
type Server struct {
	ID      string `json:"id"`
	Name    string `json:"name"`
	Type    string `json:"type"`
	URL     string `json:"url"`
	User    string `json:"user"`
	Pass    string `json:"pass"`
	Enabled bool   `json:"enabled"`
	// DiskTotal 该盘总容量（字节，界面按 GB 录入）。0 表示未知：
	// qBittorrent Web API 只给剩余空间，界面无从自动取得总容量（Transmission
	// 的 free-space 接口两者都给），故允许手填，用于侧栏的占比环。
	DiskTotal int64 `json:"diskTotal,omitempty"`
}

// AutoMoveRule 自动文件管理规则
type AutoMoveRule struct {
	ID        string   `json:"id"`
	Name      string   `json:"name"`
	Enabled   bool     `json:"enabled"`
	Sites     []string `json:"sites"`     // Tracker 站点（主机名）
	Labels    []string `json:"labels"`    // 标签
	NameMatch string   `json:"nameMatch"` // 名称包含
	TargetDir string   `json:"targetDir"`
}

// 做种策略动作
const (
	PolicyActionPause      = "pause"
	PolicyActionDelete     = "delete"
	PolicyActionDeleteData = "deleteData"
)

// SeedPolicyRule 做种策略：按站点/标签/名称圈定范围，达到分享率等目标后执行动作。
// MinRatio 等达标条件填 0 表示不参与判断，但至少需配置一个，否则规则无意义。
type SeedPolicyRule struct {
	ID          string   `json:"id"`
	Name        string   `json:"name"`
	Enabled     bool     `json:"enabled"`
	Sites       []string `json:"sites"`     // Tracker 站点（主机名）
	Labels      []string `json:"labels"`    // 标签
	NameMatch   string   `json:"nameMatch"` // 名称包含
	MinRatio    float64  `json:"minRatio"`
	MinSeedDays float64  `json:"minSeedDays"`
	MinUploadGB float64  `json:"minUploadGB"`
	Action      string   `json:"action"` // pause / delete / deleteData
	// InheritSite 开启后，本规则留 0 的阈值字段取该种子所属站点的 SiteProfile 值，
	// 规则自身填了值的字段仍以规则为准（用于标签/名称级覆盖）。
	// 这样「站点要求保多少天、分享率多少」只需在站点规则里配一次，
	// 不必在策略规则里再抄一遍——两处抄两遍正是日历与策略会互相矛盾的根源。
	// 默认 false：既有规则行为完全不变。
	InheritSite bool `json:"inheritSite"`
}

// SeedPolicyGuard 做种策略全局安全保护，对所有规则生效
type SeedPolicyGuard struct {
	// Enforce 需显式开启，策略才会真正动作；关闭时只写预览记录。
	// 取这个方向是为了让「从未配置」落在安全的一侧。
	Enforce       bool     `json:"enforce"`
	MinSeedHours  float64  `json:"minSeedHours"`  // 全局最低做种时长（小时），0 表示不设下限
	ExcludeSites  []string `json:"excludeSites"`  // 排除的站点
	ExcludeLabels []string `json:"excludeLabels"` // 排除的标签
}

// SeedPolicyReasonPart 一条达标依据的结构化片段，由界面按语言渲染成文案
type SeedPolicyReasonPart struct {
	Kind   string  `json:"kind"`   // ratio / days / upload
	Actual float64 `json:"actual"` // 实际值（分享率 / 做种天数 / 上传 GB）
	Target float64 `json:"target"` // 规则设定的目标值
}

// SeedPolicyLog 策略执行记录，供界面回看引擎对哪些种子做了什么
type SeedPolicyLog struct {
	Time    int64                  `json:"time"`
	Rule    string                 `json:"rule"`
	Torrent string                 `json:"torrent"`
	Site    string                 `json:"site"`
	Action  string                 `json:"action"`
	Reason  []SeedPolicyReasonPart `json:"reason"`
	DryRun  bool                   `json:"dryRun"`
}

// 组内总限速方向
const (
	SpeedDirectionDown = "down" // 下载
	SpeedDirectionUp   = "up"   // 上传
)

// SpeedPolicyRule 分组限速规则：命中站点/标签/名称的一组种子。
// 默认（PerTorrent=false）为整组共享总速度上限：引擎每轮把「上限减去组内
// 手动限速种子实际占用」后的余量均分给组内运行中且未单独限速的种子；
// PerTorrent=true 时上限作用于组内每一个可接管的种子（各自封顶，不共享）。
// 下载与上传可同时设置；填 0 表示该方向不限制（引擎不接管该方向）。
type SpeedPolicyRule struct {
	ID         string   `json:"id"`
	Name       string   `json:"name"`
	Enabled    bool     `json:"enabled"`
	DownLimit  int64    `json:"downLimit"`  // KB/s，组内下载上限 / 单种下载上限；0 = 不限
	UpLimit    int64    `json:"upLimit"`    // KB/s，组内上传上限 / 单种上传上限；0 = 不限
	PerTorrent bool     `json:"perTorrent"` // true = 上限按每个种子生效，false = 整组共享总上限
	Sites      []string `json:"sites"`      // Tracker 站点（与做种策略同口径）
	Labels     []string `json:"labels"`     // 标签
	NameMatch  string   `json:"nameMatch"`  // 名称包含
}

// SpeedPolicyGuard 组内总限速引擎开关
type SpeedPolicyGuard struct {
	Enforce bool `json:"enforce"` // 关闭时引擎不触碰任何种子
}

// SpeedApplied 引擎对某个种子的接管记录。
// Honors 保存接管前该种子「跟随全局限速」的原值：下发单种限速前必须关掉它
// （honors 为 true 时 Transmission 会忽略本种子的限速字段），释放时再按原值还原，
// 否则会把原本跟随全局限速的种子改成完全不限速。
type SpeedApplied struct {
	Down        int64  `json:"down"`                  // KB/s，0 表示该方向未接管
	Up          int64  `json:"up"`                    // KB/s
	Honors      bool   `json:"honors"`                // 接管前 honorsSessionLimits 的值
	ServerIndex *int   `json:"serverIndex,omitempty"` // 兼容旧记录
	ServerKey   string `json:"serverKey,omitempty"`   // 稳定归属摘要；服务器重排后仍可识别
	LocalID     int64  `json:"localId,omitempty"`     // 下载器内的本地种子 ID
}

// 时魔引擎（SiteProfile.BonusEngine）。它回答的是「这个站的时魔从哪来、口径是什么」，
// 而不是「公式长什么样」——后者是 BonusT0Weeks 那组常数的事。
//
// 参考 PT-depiler 的分层：引擎给默认来源，站点覆写差异项（见 docs/pt-site-rules-research.md 1.6.1）。
// 我们比它少一层「登录抓页面」，所以只剩「按公式估」与「用户抄一个站点值」两条路。
const (
	// BonusEngineNone 不估算：显示「—」。Gazelle 这类**本来就没有时魔**的站选它，
	// 这样界面能区分「没录」和「这站没有」，而不是一律显示 0。
	BonusEngineNone = "none"
	// BonusEngineNexusPHP 按 NexusPHP mybonus.php 的闭式公式估**单颗边际** A 值。
	// 它校不到站方显示的总时魔 B（B 依赖全站做种集合，拿不到），所以口径必须写清是边际值。
	BonusEngineNexusPHP = "nexusphp"
	// BonusEngineManual 用户从站点魔力页抄一个「当前每小时能获取」的数。
	// 覆盖所有站（含 Unit3D / 魔改站），是唯一能与站方对账的口径。
	BonusEngineManual = "manual"
)

// 时魔公式的**曲线形态**（SiteProfile.BonusCurve）。同一档引擎（nexusphp）下，
// 各站魔改的差异主要落在这一条曲线上：常数不同只是换参数，曲线不同则是换函数。
const (
	// BonusCurveAtan 原版 NexusPHP mybonus.php：B = B0×(2/π)×atan(A/L)。有上限 B0，
	// A 趋无穷才逼近它。
	BonusCurveAtan = "atan"
	// BonusCurveLog 魔改版（Springsunday/春天 实测）：B = B0×ln(1+A/L)。无上限，
	// A≪L 时近似线性 B≈B0·A/L；此时 B0 不再是「封顶值」而是「对数的尺度」。
	// 判据：把页面上的 A 代进这条式子能算中页面 B 值，代进 atan 式会差 30% 以上。
	BonusCurveLog = "log"
)

// BonusCurveOf 归一化曲线取值：空串按 atan 处理（v3 配置只有这一条公式，升上来语义
// 不变），未知取值也按 atan——宁可按原版算，也不猜一条没见过的曲线。
func BonusCurveOf(p SiteProfile) string {
	if p.BonusCurve == BonusCurveLog {
		return BonusCurveLog
	}
	return BonusCurveAtan
}

// 时魔公式里**单颗 A 值的形态**（SiteProfile.BonusAModel）。曲线管「A 怎么变成 B」，
// 这里管「A 怎么由体积/周龄/做种人数算出来」——两层都会被站点魔改，必须能分别选。
const (
	// BonusAModelClassic 原版 NexusPHP mybonus.php：
	//
	//	A_t = (1 − 10^(−周龄/T0)) × 体积GB × (1 + √2 × 10^(−(做种人数−1)/(N0−1)))
	BonusAModelClassic = "classic"
	// BonusAModelLog 对数周龄 + 分档稀缺（Springsunday 2026-11 站点页实测）：
	//
	//	A_t = f(S_i) × (0.25 + 0.32×ln(1+周龄))
	//	              × (0.12 + 2.88×10^(−⌈(做种人数−1)/5⌉/(N0−1)))
	//
	// 与 classic 的三处差别：时间项没有上限、做种人数按 5 人一档向上取整、体积项换成 f(S_i)。
	// 0.25/0.32/0.12/2.88/5 是该形态的定义（站点页本来就印这几个数），不是站点可调参数。
	//
	// **f(S_i) 站点明确「定义不公开」**（Springsunday 魔力说明原文），本地只能取 f=体积GB
	// 这个假设口径。用该站 2026-11 对账表验算：A=46.962 ÷ 869.2GB ≈ 0.054/GB，而公式里
	// 时间项×稀缺项的下界是 0.25×0.12=0.030——只有「全部种子刚发布且每颗 80+ 人做种」才凑得出，
	// 说明 f 不是线性体积，按 f=GB 算出的 A 会高一个数量级以上。因此本形态在 f 未公开的站上
	// **只能用于站内相对排序，不能当绝对值**；需要与站点对账的站一律用 manual 抄录。
	BonusAModelLog = "log"
)

// BonusAModelOf 归一化 A 值形态：空串/未知按 classic（老配置只有原版公式，语义不变）。
// 不认识的值不猜，否则会拿一条没见过的形态去算出一个看似精确的 A。
func BonusAModelOf(p SiteProfile) string {
	if p.BonusAModel == BonusAModelLog {
		return BonusAModelLog
	}
	return BonusAModelClassic
}

// BonusEngineOf 归一化引擎取值：空串按 NexusPHP 处理（v3 老配置只有公式常数，
// 升上来时语义不变），未知取值一律当 none——宁可不显示，也不套错公式。
func BonusEngineOf(p SiteProfile) string {
	switch p.BonusEngine {
	case BonusEngineNexusPHP, BonusEngineManual, BonusEngineNone:
		return p.BonusEngine
	case "":
		return BonusEngineNexusPHP
	default:
		return BonusEngineNone
	}
}

// SiteProfile PT 站点规则：把「哪个站的种子要保多久、分享率目标多少、
// H&R 要求多少小时」收敛成一条可编辑配置，供 PT 中心的释放日历/资产台账估算。
// MinSeedDays 与 HRSeedHours 都为 0 时视为规则缺失，估算一律显示「待定」而不是猜。
//
// v3 起它同时承载「站点规则卡」：保号/H&R 参数、时魔公式常数、等级阶梯与规则来源。
// 这些值站点各改各的、且会变（HDSky 2025-03-01 就换过等级表），所以一律由用户录入，
// 代码里不内置任何站点阈值——内置的那份迟早是错的，还会让人以为面板算错了。
type SiteProfile struct {
	ID          string  `json:"id"`
	Name        string  `json:"name"`        // 展示名
	Match       string  `json:"match"`       // Tracker 主机名/站点名的子串（大小写不敏感）
	MinSeedDays float64 `json:"minSeedDays"` // 站点要求的最短做种天数，0 = 不设

	// Trackers 该站自己使用的 announce 主机清单（`m-team.cc`、`tracker.m-team.cc`、
	// `kp.m-team.cc` …）。与 Match 的分工：Match 是「一个模糊串」，回答「像不像这个站」；
	// Trackers 是「一份明确清单」，回答「这个域名归这个站」。
	//
	// 为什么必须两者都有：一个站常有多个 announce 域（主域 / 备用域 / 各地区子域），
	// 而站点数据（快照、考核）里的站名是用户手打的。只有 Match 时，`m-team` 能盖住
	// `tracker.m-team.cc`，却盖不住另一家 `m-team.io`；而站点分布与站点数据对不上的
	// 场景，恰恰是「同一个站的两个域名各算一行」——对照表就是这条归属关系，
	// 见 internal/pt/siteregistry.go 与 docs/pt-api-contract.md「站点对照」。
	//
	// 按域名后缀比较（`m-team.cc` 命中 `tracker.m-team.cc`，不命中 `m-teambition.com`），
	// 不是裸子串——裸子串会把无关站也算进来。
	Trackers []string `json:"trackers,omitempty"`

	MinRatio    float64 `json:"minRatio"`    // 目标分享率，0 = 不设
	HRSeedHours float64 `json:"hrSeedHours"` // H&R 要求的最短做种小时数，0 = 无 H&R
	// BudgetGB 该站保种体积预算（GB），0 = 不设。
	// 只用于在概览里标出「这台站占了多少盘、超没超预算」，不触发任何自动清理。
	BudgetGB float64 `json:"budgetGb"`
	Enabled  bool    `json:"enabled"`

	// —— H&R 四参数（NexusPHP HitAndRunRepository）——
	// HRAmnestyRatio 分享率达标即豁免，判定式是「上传量 ÷ 种子体积」。
	// 注意分母是 **种子体积**，不是下载量——照抄下载量会把 H&R 算松。
	HRAmnestyRatio float64 `json:"hrAmnestyRatio,omitempty"`
	// HRInspectHours 观察窗：距下载完成超过这么多小时仍未达标，记一次未达标。
	HRInspectHours float64 `json:"hrInspectHours,omitempty"`
	// HRBanCount 累计未达标几次封号；只用于提示「还剩几次」，不参与任何动作。
	HRBanCount int `json:"hrBanCount,omitempty"`

	// —— 删号线（NexusPHP $ACCOUNT），0 = 未配置 ——
	DeleteUnpackedDays   float64 `json:"deleteUnpackedDays,omitempty"`   // 未封存，N 天未登录
	DeletePackedDays     float64 `json:"deletePackedDays,omitempty"`     // 已封存，N 天未登录
	DeleteNoTransferDays float64 `json:"deleteNoTransferDays,omitempty"` // 注册后 N 天无流量

	// —— 时魔公式常数（NexusPHP mybonus.php 的 $BONUS）——
	// 全部为 0 表示未配置，此时不估算时魔（显示「—」），而不是拿内核默认值假装准确。
	BonusT0Weeks    float64 `json:"bonusT0Weeks,omitempty"`
	BonusN0         float64 `json:"bonusN0,omitempty"`
	BonusB0         float64 `json:"bonusB0,omitempty"`
	BonusL          float64 `json:"bonusL,omitempty"`
	BonusPerSeeding float64 `json:"bonusPerSeeding,omitempty"`
	BonusMaxSeeding float64 `json:"bonusMaxSeeding,omitempty"`

	// BonusOfficialPattern 官种匹配正则（对种子名匹配，大小写不敏感）。
	// 空 = 不区分官种，**所有在做种的种子**都计入「每种加成」的计数——原版 NexusPHP 就是这样。
	//
	// 为什么要有它：有的站把数量项限死在官种上（Springsunday 写的是
	// 「0.4 × 做种数，做种数最多计 50 个不小于 3GB 的官种」）。拿全部做种颗数去算，
	// 这一项会系统性偏高（实测该站 24 颗做种里只有 22 颗被计入，多算 0.8/小时）。
	// 各站官种命名各有一套，所以由用户录一次正则（docs/pt-site-rules-research.md 1.7
	// 有 M-Team / HDSky / CHDBits 的现成串），代码里不内置任何站点规则。
	BonusOfficialPattern string `json:"bonusOfficialPattern,omitempty"`
	// BonusOfficialMinGB 计入数量项的最小体积（GB）；0 = 不限体积。
	// Springsunday 的「不小于 3GB 的官种」→ 填 3。
	BonusOfficialMinGB float64 `json:"bonusOfficialMinGb,omitempty"`

	// BonusEngine 该站的时魔怎么算。空串 = 按 BonusNexusPHP 处理（v3 只有一条公式，
	// 老配置升上来时语义不变）。
	//
	// 为什么要有这个字段：站点内核不止 NexusPHP 一种（Unit3D / Gazelle / 二次开发魔改），
	// 时魔的**来源与口径**因此不同——NPHP 是「周龄×体积×稀有度」的闭式公式，
	// Unit3D 要走 /users/{name}/earnings 才看得到，Gazelle 压根没有这个概念。
	// 这些差异在 PT-depiler 里是「引擎默认 + 逐站覆写」两层（见
	// docs/pt-site-rules-research.md 1.6.1），这里用一档枚举把它显式化，
	// 好处是界面能直接说清「这个数是怎么来的」，而不是给所有站套一条又一条公式。
	BonusEngine string `json:"bonusEngine,omitempty"`

	// BonusCurve 上面那档引擎里，公式用的是哪条曲线：空/atan = 原版 NexusPHP 的
	// B0×(2/π)×atan(A/L)；log = 魔改站（Springsunday）的 B0×ln(1+A/L)。
	//
	// 为什么曲线要单独的字段而不是再开一档引擎：引擎回答「这个站的时魔从哪来」
	// （公式估 / 抄录 / 没有），曲线回答「同一套 A→B 的换算长什么样」。混成一档
	// 会让「估算」这个口径分裂成互斥的两种，界面上就说不清「同样是估算，为什么
	// 这个站没有上限」。
	BonusCurve string `json:"bonusCurve,omitempty"`

	// BonusAModel 单颗 A 值的形态：空/classic = 原版 NPHP 的「周龄乘子 × 体积 × 稀有乘子」；
	// log = 魔改站的「体积 × (0.25+0.32·ln(1+周龄)) × 分档稀缺」。
	//
	// 为什么与 BonusCurve 分开：曲线回答「A 怎么变成 B」，形态回答「A 怎么由体积/周龄/
	// 做种人数算出来」。站点两层都可能魔改——只换曲线不换形态，页面上的 (A = xx.x)
	// 就永远对不上，而 A 恰恰是最灵敏的对账锚点（曲线会把 A 的差压小）。
	BonusAModel string `json:"bonusAModel,omitempty"`

	// BonusManualPerHour 手工抄录的「站点侧时魔」（点/小时）：站点魔力页上那句
	// 「你当前每小时能获取 X」。
	//
	// 这是唯一能和站方对账的读数，也是 PT-depiler 实际显示的那个数；本面板拿不到登录态，
	// 所以只能由用户抄一次。按本站做种体积均摊后即「每 GB 每小时换多少点」。
	BonusManualPerHour float64 `json:"bonusManualPerHour,omitempty"`

	// BonusManualAt 上面那个数的抄录时刻（unix 秒），界面据此标「3 天前抄的」。
	BonusManualAt int64 `json:"bonusManualAt,omitempty"`

	// BonusExtraPct 站点页上「等级奖励 / 二级验证 / 持续在线」等**加成百分比之和**。
	// M-Team 这类站把基本奖励之外的部分按百分比**加法**叠加（如 府尹 6% + 二级验证 10%
	// → 填 16），面板把基本值乘 (1 + 16%) 才等于站点显示的合计。0 = 无加成。
	// 捐赠者的 2 倍单独走 BonusDonorTimes（它是乘法，且站点页单列一行）。
	BonusExtraPct float64 `json:"bonusExtraPct,omitempty"`
	// BonusDonorTimes 捐赠者「N 倍时魔」（NexusPHP $donortimes_bonus）。
	// 默认 0 = 不是捐赠者（按 1 倍算）；是捐赠者就照站点页面写 2（或其他）。
	// 刻意不给默认 2——PT-depiler 的教训：默认 2 之后忘改回 1 的站会双倍（其「常见坑」第 9 条）。
	BonusDonorTimes float64 `json:"bonusDonorTimes,omitempty"`

	// BonusASumObserved 从站点 mybonus.php 页面抄的 `(A = xx.x)` 实测值。
	// 页面把它直接打印在时魔旁边，是**最灵敏**的对账锚点（曲线项会把 A 的差压小，
	// atan 的饱和尤其明显）：本地复刻的 ΣA 与它一致 → 公式参数与做种集合都对；
	// 差得远 → 该站改过公式或数据缺失。
	BonusASumObserved float64 `json:"bonusASumObserved,omitempty"`

	// —— 规则来源与核对时间（对应 tracker-tracker 的适配状态公开标注）——
	RuleSource    string `json:"ruleSource,omitempty"`    // 规则页 URL
	RuleCheckedAt int64  `json:"ruleCheckedAt,omitempty"` // 最后核对时间（unix 秒）

	// Levels 等级阶梯。Alternatives 非空表示「任一满足即可」（如 PTer 的
	// 分享率路径 或 做种积分+发布数路径），这是各站差异最大的一处，必须能表达。
	Levels []SiteLevel `json:"levels,omitempty"`
}

// SiteLevel 站点等级阶梯的一级。全部字段都是「达到本级所需」的门槛。
type SiteLevel struct {
	Name         string      `json:"name"`
	Weeks        float64     `json:"weeks"`               // 注册周数
	DownloadedGb float64     `json:"downloadedGb"`        // 下载量下限
	Ratio        float64     `json:"ratio"`               // 分享率下限
	Bonus        float64     `json:"bonus,omitempty"`     // 魔力/猫粮等货币下限
	SeedBonus    float64     `json:"seedBonus,omitempty"` // 做种积分下限
	Uploads      float64     `json:"uploads,omitempty"`   // 发布数下限
	Kept         bool        `json:"kept,omitempty"`      // 该级封存后不删号
	Alternatives []SiteLevel `json:"alternatives,omitempty"`
}

// PTSettings PT 中心的全局阈值。放宽在 SiteProfile 之外：它们描述的是
// 「这台 NAS 怎么想」，而不是「某个站怎么要求」。
type PTSettings struct {
	// ScarceSeeders 做种人数低于它即视为「稀缺」。默认 10 取自 ptool dynamicseeding
	// 的经验值（<10 视为亟需保种），是可改的参考值而不是站点规则。
	ScarceSeeders int `json:"scarceSeeders"`
	// ReleaseTargetFreeGB 释放目标：磁盘剩余低于它才建议清理，0 = 不判断。
	ReleaseTargetFreeGB float64 `json:"releaseTargetFreeGb"`
}

// MoviePilotSource MoviePilot 只读数据源配置。
//
// 定位：本面板按设计**不登录站点**，所以站点侧的账号数值（上传/下载/魔力/等级/做种数/
// H&R）只能靠手工登记。MoviePilot 是这类数据的专业采集者，且提供 REST API
// （`GET /api/v1/site/statistic` 返回所有已配置站点的最新账号与流量统计）。
// 这里只做**单向只读拉取**：我们从不向 MoviePilot 写任何东西，也不在本地登录站点。
//
// Token 只存本机 `sa-state.json`（0600），对外接口一律只回「是否已配置」。
type MoviePilotSource struct {
	Enabled bool `json:"enabled"`
	// BaseURL MoviePilot 根地址，如 http://192.168.1.10:3000（不要带 /api/v1）
	BaseURL string `json:"baseUrl"`
	// Token MoviePilot 的 API_TOKEN（请求头 Authorization）
	Token string `json:"token"`
	// IntervalMinutes 自动同步间隔（分钟），0 = 用默认值
	IntervalMinutes int `json:"intervalMinutes"`
	// LastSyncAt 最近一次成功同步的时间（epoch 秒）
	LastSyncAt int64 `json:"lastSyncAt"`
	// LastError 最近一次失败原因；成功后清空
	LastError string `json:"lastError"`
	// LastCount 最近一次同步写入的快照条数
	LastCount int `json:"lastCount"`
	// LastMessage 最近一次同步的结果说明（例如「从 /site/userdata/latest 读取 12 个站点，
	// 写入 3 条快照，跳过 9 条」）。写入 0 条时这句话就是唯一的线索——
	// 只在数据源卡片上显示一次失败原因，用户没法判断「连上了但一条都没写」。
	LastMessage string `json:"lastMessage"`
	// LastDataAt 数据源侧最新一条站点读数的采集时间（MoviePilot 的 updated_at 之类，epoch 秒）；
	// 0 = 对方没给这个字段，无从判断新旧。
	//
	// 与 LastSyncAt 是**两件事**：我们可以每 30 分钟同步成功一次，而 MP 那边可能一整天
	// 没刷新站点数据——于是每条快照的数值完全相同，实测时魔（Δ魔力/Δ小时）得不到非零的
	// 增量，界面上就只能显示「—」或 0/h。没有这个字段时，「去重跳过」与「数据源早就不动了」
	// 在用户眼里是同一句话。
	LastDataAt int64 `json:"lastDataAt,omitempty"`
	// UnchangedSyncs 连续「写入 0 条、全部数值未变、且没有解析失败」的同步次数。
	// 用来把「正常的去重心跳」与「数据源一直没刷新」分开说：连续多次全绿却零写入，
	// 就该提示去看 MP，而不是让用户继续等。
	UnchangedSyncs int `json:"unchangedSyncs,omitempty"`
}

// NormalizeSiteHost 把站点名 / announce 主机收敛成可比较的形态：
// 小写、去协议、去路径与查询、去端口、去尾点、去 www. 前缀。
//
// 下载器给的可能是 `http://tracker.m-team.cc:8443/announce`，用户手打的是
// `M-Team` 或 `tracker.m-team.cc`；不做这层归一，三种写法在 map 里就是三个站。
func NormalizeSiteHost(raw string) string {
	h := strings.ToLower(strings.TrimSpace(raw))
	if i := strings.Index(h, "://"); i >= 0 {
		h = h[i+3:]
	}
	if i := strings.IndexAny(h, "/?#"); i >= 0 {
		h = h[:i]
	}
	// 站点简称里不会出现冒号，第一个冒号之后一律是端口
	if i := strings.Index(h, ":"); i > 0 {
		h = h[:i]
	}
	h = strings.TrimPrefix(h, "www.")
	return strings.Trim(h, ".")
}

// siteHostMatch 域名后缀匹配：pattern=`m-team.cc` 命中 `tracker.m-team.cc` / `kp.m-team.cc`，
// 不命中 `m-teambition.com`（裸子串匹配会把后者也算进来）。
func siteHostMatch(host, pattern string) bool {
	if host == "" || pattern == "" {
		return false
	}
	if host == pattern {
		return true
	}
	return strings.HasSuffix(host, "."+pattern)
}

// isSiteTokenBoundary 站点串里的「词边界」：域名分隔符与连字符都算。
// `tracker.m-team.cc` 里的 `m-team` 两侧是 `.`，是完整的一段；`m-teambition.com`
// 里 `m-team` 后面紧跟 `b`，只是前缀，不该被当成同一段。
func isSiteTokenBoundary(b byte) bool {
	switch b {
	case '.', '-', '_', ' ', '/', ':':
		return true
	}
	return false
}

// siteLooseMatch 带词边界的子串匹配（双向由调用方各试一次）。
//
// 为什么不用裸 strings.Contains：规则里写 `m-team` 时，`m-teambition.com` 会被
// 裸子串认成馒头，之后日历、台账、限速全按馒头的义务算——这种错会一路静默传播。
// 加上边界后，`tracker.m-team.cc`（两侧是 `.`）仍然命中，`m-teambition.com`（后面是
// `b`）不再命中。
func siteLooseMatch(s, m string) bool {
	if m == "" || len(m) > len(s) {
		return false
	}
	for i := 0; i+len(m) <= len(s); {
		j := strings.Index(s[i:], m)
		if j < 0 {
			return false
		}
		j += i
		before := j == 0 || isSiteTokenBoundary(s[j-1])
		end := j + len(m)
		after := end == len(s) || isSiteTokenBoundary(s[end])
		if before && after {
			return true
		}
		i = j + 1
	}
	return false
}

// IsHostPlaceholder 这条规则是不是「拿 tracker 主机名当站名」的占位规则。
//
// 「一键生成规则」在没有站点规则时把观察到的站点直接命名为 tracker 主机名
// （`tracker.m-team.cc`），Match 也随之等于该主机名。这种规则只描述“眼下看到过这个域名”，
// 不表达「这个站叫什么」——用户之后新建/绑定的 `m-team` 规则必须能压过它，
// 否则「站点对照」里那行永远不会变成用户认得的站名。判据两条同时成立：
// 名称像域名（含点），且 Match 为空或与名称相同。
func (p SiteProfile) IsHostPlaceholder() bool {
	name := NormalizeSiteHost(p.Name)
	if name == "" || !strings.Contains(name, ".") {
		return false
	}
	m := NormalizeSiteHost(p.Match)
	return m == "" || m == name
}

// matchScore 该规则对 host 的匹配强度，0 = 不匹配。
//
// 分档决定优先级（明确清单 > 模糊串 > 站点名），同档内「模式串更长」取胜——沿用旧行为：
// `m-team` 与 `team` 同时命中时选 `m-team`，否则「team」这类短串会把馒头抢走。
//
// 站点名也参与匹配：用户建站点规则时常常只填「名称」（如 `m-team`）而把匹配串留空，
// 只认 Match/Trackers 会让 `tracker.m-team.cc` 永远认不出这个站。非域名形态的名称
// 按词边界做模糊匹配（`m-team` 命中 `tracker.m-team.cc`，不命中 `m-teambition.com`）。
// 名称本身就是域名时按占位规则降权，让显式登记了该域名的规则优先。
func (p SiteProfile) matchScore(host string) int {
	best := 0
	name := NormalizeSiteHost(p.Name)
	switch {
	case name == "":
	case p.IsHostPlaceholder():
		// 占位规则：只在没有任何规则认领时兜底，不能压过后来明确指向这个站的规则
		if siteHostMatch(host, name) {
			best = max(best, 200+len(name))
		}
	case name == host:
		best = max(best, 1000+len(name))
	case siteLooseMatch(host, name) || siteLooseMatch(name, host):
		best = max(best, 400+len(name))
	}
	for _, tr := range p.Trackers {
		t := NormalizeSiteHost(tr)
		switch {
		case t == "":
		case t == host:
			best = max(best, 900+len(t))
		case siteHostMatch(host, t):
			best = max(best, 800+len(t))
		}
	}
	// 占位规则的 Match 就是它自己的主机名，已经在上面按低权重算过，不能再按「精确匹配串」加一次
	if m := NormalizeSiteHost(p.Match); m != "" && !p.IsHostPlaceholder() {
		switch {
		case m == host:
			best = max(best, 700+len(m))
		// 双向匹配：规则里写站点简称（m-team）要能命中完整主机名（tracker.m-team.cc），
		// 反过来写全主机名时也要能被简称命中——旧配置全靠这一条，不能去掉
		case siteLooseMatch(host, m) || siteLooseMatch(m, host):
			best = max(best, 500+len(m))
		}
	}
	return best
}

// MatchSiteProfile 在站点规则里找最匹配的一条。
//
// 全站唯一的站点规则匹配实现：保种台（释放日历/台账）与做种策略都走它。
// 两处各写一份匹配逻辑，就会出现「日历说可释放、策略却继续攥着」这类互相矛盾的结论。
//
// 匹配顺序：站点名全等 > Trackers 清单（全等 > 域名后缀）> Match 模糊串。
// 一个站因此可以同时拥有 `m-team`、`tracker.m-team.cc`、`kp.m-team.cc` 三个身份。
// Match 仍是双向子串匹配，但要求命中处落在词边界上（`m-team` 命中 `tracker.m-team.cc`，
// 不再命中 `m-teambition.com`）；它排最后，登记过 Trackers 的站不会被别人的模糊串抢走。
func MatchSiteProfile(profiles []SiteProfile, site string) (SiteProfile, bool) {
	host := NormalizeSiteHost(site)
	if host == "" {
		return SiteProfile{}, false
	}
	var best SiteProfile
	bestScore := 0
	for _, p := range profiles {
		if !p.Enabled {
			continue
		}
		if sc := p.matchScore(host); sc > bestScore {
			best, bestScore = p, sc
		}
	}
	if bestScore == 0 {
		return SiteProfile{}, false
	}
	return best, true
}

// ResolveSiteName 把任意一种站点写法收敛成**一个**规范名：命中规则的站取规则名，
// 否则退回归一化后的主机名（`tracker.m-team.cc` 保持原样，不会被猜成别的站）。
//
// 站点分布、站点数据（快照/考核）、刷流看板都用它，否则同一台站在两个页面会有两个
// 名字——「m-team」与「tracker.m-team.cc」各占一行，看起来像两个站。
func ResolveSiteName(profiles []SiteProfile, raw string) string {
	if p, ok := MatchSiteProfile(profiles, raw); ok {
		if name := strings.TrimSpace(p.Name); name != "" {
			return name
		}
	}
	if h := NormalizeSiteHost(raw); h != "" {
		return h
	}
	return strings.TrimSpace(raw)
}

// State 持久化状态
type State struct {
	Servers          []Server          `json:"servers"`
	ActiveServer     int               `json:"activeServer"`
	AutoMoveRules    []AutoMoveRule    `json:"autoMoveRules"`
	SeedPolicyRules  []SeedPolicyRule  `json:"seedPolicyRules"`
	SeedPolicyGuard  SeedPolicyGuard   `json:"seedPolicyGuard"`
	SeedPolicyLogs   []SeedPolicyLog   `json:"seedPolicyLogs"`
	SpeedPolicyRules []SpeedPolicyRule `json:"speedPolicyRules"`
	SpeedPolicyGuard SpeedPolicyGuard  `json:"speedPolicyGuard"`
	// SiteProfiles PT 站点规则（PT 中心用；与做种策略规则相互独立）
	SiteProfiles []SiteProfile `json:"siteProfiles"`
	// PTSettings PT 中心的全局阈值（稀缺人数、释放目标剩余空间）
	PTSettings PTSettings `json:"ptSettings"`
	// MoviePilot MoviePilot 只读数据源：本面板不登录站点，站点侧的账号数值
	// 由 MoviePilot 采集后经其 REST API 提供，这里只存连接配置与最近一次结果
	MoviePilot MoviePilotSource `json:"moviePilot"`
	// SpeedPolicyApplied 引擎最近一轮下发给各种子（方向 down/up）的限速 KB/s，
	// 以及接管前是否跟随全局限速。持久化保存：服务重启后仍能区分
	// 「引擎设定」与「用户手动设定」的限速，只在确认是引擎写入时才释放。
	SpeedPolicyApplied map[int64]SpeedApplied `json:"speedPolicyApplied"`
	ProcessedMoves     map[string]string      `json:"processedMoves"`  // hashString -> time
	ProcessedPolicy    map[string]string      `json:"processedPolicy"` // ruleID+"\x00"+hashString -> time
}

// Applied 返回该种子的接管记录（未接管过返回 ok=false）
func (st *State) Applied(id int64) (SpeedApplied, bool) {
	if st.SpeedPolicyApplied == nil {
		return SpeedApplied{}, false
	}
	a, ok := st.SpeedPolicyApplied[id]
	return a, ok
}

// DiskTotal 第 idx 台服务器手填的磁盘总容量（字节）；越界或未填返回 0。
// API 与 MCP 都拿它补下载器自述里缺失的总容量，判定口径必须一致。
func (st *State) DiskTotal(idx int) int64 {
	if idx < 0 || idx >= len(st.Servers) {
		return 0
	}
	return st.Servers[idx].DiskTotal
}

// AppliedCap 返回引擎在某方向下发给该种子的限速（0 表示该方向未接管）
func (st *State) AppliedCap(id int64, dir string) int64 {
	a, ok := st.Applied(id)
	if !ok {
		return 0
	}
	if dir == SpeedDirectionUp {
		return a.Up
	}
	return a.Down
}

// SetAppliedCap 记录某方向的下发值。种子首次被接管时，honors 写入接管前的原值；
// 已有记录时保留原值不动（后面每轮看到的都是引擎自己关掉的 false）。
func (st *State) SetAppliedCap(id int64, dir string, cap int64, honors bool) {
	if st.SpeedPolicyApplied == nil {
		st.SpeedPolicyApplied = map[int64]SpeedApplied{}
	}
	a, ok := st.SpeedPolicyApplied[id]
	if !ok {
		a = SpeedApplied{Honors: honors}
	}
	if dir == SpeedDirectionUp {
		a.Up = cap
	} else {
		a.Down = cap
	}
	st.SpeedPolicyApplied[id] = a
}

// ClearAppliedDir 清除某方向的接管记录；两个方向都清空时删除整条记录
func (st *State) ClearAppliedDir(id int64, dir string) {
	a, ok := st.Applied(id)
	if !ok {
		return
	}
	if dir == SpeedDirectionUp {
		a.Up = 0
	} else {
		a.Down = 0
	}
	if a.Down <= 0 && a.Up <= 0 {
		delete(st.SpeedPolicyApplied, id)
		return
	}
	st.SpeedPolicyApplied[id] = a
}

// Store JSON 文件存储（线程安全）
type Store struct {
	mu   sync.RWMutex
	path string
	data *State
}

// Load 加载状态文件，不存在时创建默认空状态。
// 文件损坏时不拒绝启动：改名留档后按默认状态继续，用户可自行修好 JSON 再改回原名。
// 直接退出会让 NAS 上整个面板下线，而损坏多半只是磁盘写入中断或手改出错。
func Load(path string) (*Store, error) {
	s := &Store{path: path}
	if data, err := os.ReadFile(path); err == nil {
		var st State
		if err := json.Unmarshal(data, &st); err != nil {
			backup, archiveErr := archiveCorruptStateFile(path, data)
			if archiveErr != nil {
				// 无法保证原始损坏文件得到保留时，不能继续写默认状态。
				return nil, fmt.Errorf("状态文件损坏且无法安全留档：%w", archiveErr)
			}
			slog.Error("状态文件解析失败，已留档并改用默认状态", "file", path, "backup", backup, "err", err)
		} else {
			if st.normalize() {
				if err := s.save(&st); err != nil {
					return nil, fmt.Errorf("持久化服务器身份迁移失败: %w", err)
				}
			}
			s.data = &st
			return s, nil
		}
	} else if !os.IsNotExist(err) {
		return nil, err
	}
	s.data = &State{
		Servers:          []Server{},
		AutoMoveRules:    []AutoMoveRule{},
		SeedPolicyRules:  []SeedPolicyRule{},
		SpeedPolicyRules: []SpeedPolicyRule{},
		SiteProfiles:     []SiteProfile{},
		ProcessedMoves:   map[string]string{},
		ProcessedPolicy:  map[string]string{},
	}
	if err := s.save(s.data); err != nil {
		return nil, err
	}
	return s, nil
}

// archiveCorruptStateFile 将损坏文件复制到同目录下通过 O_EXCL 排他创建的备份，
// 同步并关闭备份后才删除原路径。相比 Stat+Rename，它不会覆盖旧备份；相比硬链接，
// 也兼容不支持 hard link 的 NAS / Windows 文件系统。复制中断时保留原件。
func archiveCorruptStateFile(path string, expected ...[]byte) (string, error) {
	base := path + ".corrupt"
	for i := 0; i < 1000; i++ {
		candidate := base
		if i > 0 {
			candidate = base + "." + time.Now().Format("20060102150405.000000000") + "." + strconv.Itoa(i)
		}
		dst, err := os.OpenFile(candidate, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
		if err != nil {
			if os.IsExist(err) {
				continue
			}
			return "", err
		}

		src, err := os.Open(path)
		if err != nil {
			_ = dst.Close()
			_ = os.Remove(candidate)
			return "", err
		}
		hasher := sha256.New()
		_, copyErr := io.Copy(dst, io.TeeReader(src, hasher))
		srcCloseErr := src.Close()
		if copyErr == nil && len(expected) > 0 {
			want := sha256.Sum256(expected[0])
			if !bytes.Equal(hasher.Sum(nil), want[:]) {
				copyErr = fmt.Errorf("状态文件在读取与归档之间发生变化，拒绝用旧损坏快照替换新文件")
			}
		}
		if copyErr == nil {
			copyErr = dst.Sync()
		}
		dstCloseErr := dst.Close()
		if copyErr == nil {
			copyErr = srcCloseErr
		}
		if copyErr == nil {
			copyErr = dstCloseErr
		}
		if copyErr != nil {
			_ = os.Remove(candidate)
			return "", copyErr
		}
		if err := os.Remove(path); err != nil {
			// 备份已完整同步；原件仍在时保留两份并安全失败。
			return candidate, fmt.Errorf("备份已创建但无法移除原文件 %s：%w", path, err)
		}
		return candidate, nil
	}
	return "", fmt.Errorf("无法分配唯一的损坏状态备份名：%s", base)
}

// normalize 补齐反序列化后可能缺失的映射表、服务器稳定身份，并把下线动作降级到安全一侧。
// 返回值仅表示服务器身份发生变化，Load 据此将迁移结果立即持久化。
func (st *State) normalize() bool {
	serverIDsChanged := false
	seenServerIDs := make(map[string]struct{}, len(st.Servers))
	for i := range st.Servers {
		id := st.Servers[i].ID
		if id == "" {
			id = newServerID()
			st.Servers[i].ID = id
			serverIDsChanged = true
		}
		if _, exists := seenServerIDs[id]; exists {
			id = newServerID()
			st.Servers[i].ID = id
			serverIDsChanged = true
		}
		seenServerIDs[id] = struct{}{}
	}
	if st.ProcessedMoves == nil {
		st.ProcessedMoves = map[string]string{}
	}
	if st.ProcessedPolicy == nil {
		st.ProcessedPolicy = map[string]string{}
	}
	if st.SpeedPolicyRules == nil {
		st.SpeedPolicyRules = []SpeedPolicyRule{}
	}
	if st.SpeedPolicyApplied == nil {
		st.SpeedPolicyApplied = map[int64]SpeedApplied{}
	}
	if st.SiteProfiles == nil {
		st.SiteProfiles = []SiteProfile{}
	}
	// 归档（move）已下线：旧规则改成暂停，避免被引擎静默跳过
	for i := range st.SeedPolicyRules {
		if st.SeedPolicyRules[i].Action == "move" {
			st.SeedPolicyRules[i].Action = PolicyActionPause
		}
	}
	return serverIDsChanged
}

// NewServerID 为新增服务器生成一个独立身份，供启动归一化与保存接口共用。
func NewServerID() string {
	return newServerID()
}

// newServerID 生成独立于连接参数和列表顺序的服务器身份。
func newServerID() string {
	var raw [16]byte
	if _, err := rand.Read(raw[:]); err != nil {
		panic(fmt.Sprintf("生成服务器身份失败: %v", err))
	}
	return hex.EncodeToString(raw[:])
}

// Get 返回当前状态的深拷贝（调用方可自由修改，不影响内部数据）
func (s *Store) Get() State {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return *s.data.clone()
}

// clone 深拷贝状态（内部持有读锁时调用）。
//
// 以前用 JSON 往返（Marshal→Unmarshal）复制，每次 Get 要对整个状态序列化再解析
// （实测 200KB 状态单次分配 1.3MB、耗时近 2ms），而 Get 在引擎循环里每 10s 就要
// 调用一次、每个 HTTP 读写接口也要调用。State 只由值类型、字符串（不可变，可共享）
// 与少量切片 / map / 指针组成，按字段显式复制即可，语义与 JSON 往返一致且不做任何
// 序列化。新增带引用语义的字段时必须在这里同步复制，TestCloneDoesNotShareNestedData 会兜底。
func (st *State) clone() *State {
	cp := *st

	cp.Servers = cloneSlice(st.Servers)

	if st.AutoMoveRules != nil {
		cp.AutoMoveRules = make([]AutoMoveRule, len(st.AutoMoveRules))
		for i, r := range st.AutoMoveRules {
			r.Sites = cloneSlice(r.Sites)
			r.Labels = cloneSlice(r.Labels)
			cp.AutoMoveRules[i] = r
		}
	}

	if st.SeedPolicyRules != nil {
		cp.SeedPolicyRules = make([]SeedPolicyRule, len(st.SeedPolicyRules))
		for i, r := range st.SeedPolicyRules {
			r.Sites = cloneSlice(r.Sites)
			r.Labels = cloneSlice(r.Labels)
			cp.SeedPolicyRules[i] = r
		}
	}

	cp.SeedPolicyGuard.ExcludeSites = cloneSlice(st.SeedPolicyGuard.ExcludeSites)
	cp.SeedPolicyGuard.ExcludeLabels = cloneSlice(st.SeedPolicyGuard.ExcludeLabels)

	if st.SeedPolicyLogs != nil {
		cp.SeedPolicyLogs = make([]SeedPolicyLog, len(st.SeedPolicyLogs))
		for i, l := range st.SeedPolicyLogs {
			l.Reason = cloneSlice(l.Reason)
			cp.SeedPolicyLogs[i] = l
		}
	}

	if st.SpeedPolicyRules != nil {
		cp.SpeedPolicyRules = make([]SpeedPolicyRule, len(st.SpeedPolicyRules))
		for i, r := range st.SpeedPolicyRules {
			r.Sites = cloneSlice(r.Sites)
			r.Labels = cloneSlice(r.Labels)
			cp.SpeedPolicyRules[i] = r
		}
	}

	if st.SiteProfiles != nil {
		cp.SiteProfiles = make([]SiteProfile, len(st.SiteProfiles))
		for i, p := range st.SiteProfiles {
			p.Trackers = cloneSlice(p.Trackers)
			p.Levels = cloneSiteLevels(p.Levels)
			cp.SiteProfiles[i] = p
		}
	}

	if st.SpeedPolicyApplied != nil {
		cp.SpeedPolicyApplied = make(map[int64]SpeedApplied, len(st.SpeedPolicyApplied))
		for id, a := range st.SpeedPolicyApplied {
			if a.ServerIndex != nil {
				idx := *a.ServerIndex
				a.ServerIndex = &idx
			}
			cp.SpeedPolicyApplied[id] = a
		}
	}

	cp.ProcessedMoves = maps.Clone(st.ProcessedMoves)
	cp.ProcessedPolicy = maps.Clone(st.ProcessedPolicy)

	cp.normalize()
	return &cp
}

// cloneSlice 复制切片，保留 nil 与「非 nil 空切片」的区别（JSON 序列化形态不同）。
func cloneSlice[T any](in []T) []T {
	if in == nil {
		return nil
	}
	out := make([]T, len(in))
	copy(out, in)
	return out
}

// cloneSiteLevels 复制等级阶梯；Alternatives 是嵌套切片，需要逐层复制。
func cloneSiteLevels(in []SiteLevel) []SiteLevel {
	if in == nil {
		return nil
	}
	out := make([]SiteLevel, len(in))
	for i, lv := range in {
		lv.Alternatives = cloneSiteLevels(lv.Alternatives)
		out[i] = lv
	}
	return out
}

// Update 在锁内修改状态并持久化
func (s *Store) Update(fn func(*State)) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	// 先在副本上修改并完成持久化，成功后再发布到内存。
	// 磁盘写入失败时，内存状态保持不变，避免运行态与重启后的状态分叉。
	next := s.data.clone()
	fn(next)
	next.normalize()
	if err := s.save(next); err != nil {
		return err
	}
	s.data = next
	return nil
}

// PersistUpdate 与 Update 相同，但把落盘失败记入日志并返回 false。
// 供后台引擎使用：它们没有可回显错误的响应，静默吞掉失败会让「内存已改、
// 文件未改」一直不被发现（磁盘满 / 只读时重启后表现为重复执行或状态回退）
func (s *Store) PersistUpdate(fn func(*State), what string) bool {
	if err := s.Update(fn); err != nil {
		slog.Warn(what, "err", err)
		return false
	}
	return true
}

func (s *Store) save(st *State) error {
	data, err := json.MarshalIndent(st, "", "  ")
	if err != nil {
		return err
	}
	dir := filepath.Dir(s.path)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}

	// 临时文件与目标文件位于同一目录，确保 Rename 在同一文件系统内原子完成。
	// 状态文件含服务器明文密码，文件权限固定为仅属主可读写。
	tmp, err := os.CreateTemp(dir, ".sa-state-*.tmp")
	if err != nil {
		return err
	}
	tmpName := tmp.Name()
	defer os.Remove(tmpName)

	if err := tmp.Chmod(0o600); err != nil {
		_ = tmp.Close()
		return err
	}
	if _, err := tmp.Write(data); err != nil {
		_ = tmp.Close()
		return err
	}
	if err := tmp.Sync(); err != nil {
		_ = tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	if err := os.Rename(tmpName, s.path); err != nil {
		return err
	}

	// Rename 后同步目录项。部分 NAS/文件系统不支持目录 Sync；
	// 此时文件内容已原子替换，记录告警但不让内存回滚到旧版本。
	if d, err := os.Open(dir); err == nil {
		if err := d.Sync(); err != nil {
			slog.Warn("同步状态目录失败，文件已替换", "dir", dir, "err", err)
		}
		_ = d.Close()
	} else {
		slog.Warn("打开状态目录以同步失败，文件已替换", "dir", dir, "err", err)
	}
	return nil
}

// DefaultStatePath 返回默认状态文件路径
func DefaultStatePath(dir string) string {
	if dir != "" {
		return filepath.Join(dir, "sa-state.json")
	}
	return "sa-state.json"
}

// PolicyKey 构造做种策略已处理标记键
func PolicyKey(ruleID, hashString string) string {
	return ruleID + "\x00" + hashString
}

// PolicyKeyHash 从做种策略已处理标记键中还原 hash（键格式异常时 ok=false）
func PolicyKeyHash(key string) (string, bool) {
	_, hash, ok := strings.Cut(key, "\x00")
	return hash, ok
}

// PruneHashMap 删除「关联种子已不存在」的标记（live 为当前全部种子的 hash 集合，
// keyHash 从键中取出关联 hash），返回删除条数。
// 已处理标记只为「避免重复处理已存在的种子」而存在，种子删除后标记再无读者，
// 不清会在状态文件里随种子增删无限堆积，而每次落盘都要重写全表。
func PruneHashMap(m map[string]string, live map[string]struct{}, keyHash func(string) (string, bool)) int {
	removed := 0
	for k := range m {
		h, ok := keyHash(k)
		if !ok {
			continue // 键格式异常：留给人工排查，不猜测
		}
		if _, exist := live[h]; !exist {
			delete(m, k)
			removed++
		}
	}
	return removed
}

// NowUnix 当前 Unix 时间戳
func NowUnix() int64 {
	return time.Now().Unix()
}
