package rpc

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"log/slog"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/sushazhi/seedark/backend/internal/driver"
	"github.com/sushazhi/seedark/backend/internal/models"
	"github.com/sushazhi/seedark/backend/internal/qbittorrent"
)

// idShift 聚合模式下种子 ID 的服务器编号位移。
//
// Transmission 与 qBittorrent 各自的 ID 空间互相独立，两台服务器上同为 3 号
// 的种子在合并列表里必须可区分，否则批量暂停会误伤另一台的种子。
// 约定：低 40 位存放「服务器本地 ID」，高位移部分存放「服务器序号 + 1」。
// 40 位 = 1.1 万亿，远超任何一台下载器的种子数；当前活动服务器的种子
// 保持原始 ID（不编码），既有链接、自动化与状态文件都不受影响。
const idShift = 40

// maxLocalID 服务器本地 ID 上限（qBittorrent 的 hash→ID 映射必须落在此范围内）
const maxLocalID = int64(1) << idShift

// ErrTargetsChanged 表示聚合请求执行期间服务器拓扑发生变化，调用方应在下一轮重新拉取。
var ErrTargetsChanged = errors.New("下载器配置已变更，丢弃过期的聚合结果")

// Credentials 当前活动连接的凭据。
// Type 决定用哪个驱动创建后端；既有配置没有该字段，缺省即 Transmission。
type Credentials struct {
	Type driver.Kind
	URL  string
	User string
	Pass string
}

// Target 一台可聚合的下载器（来自持久化的服务器列表）
type Target struct {
	ServerID string
	Index    int
	Kind     driver.Kind
	Name     string
	URL      string
	User     string
	Pass     string
	Enabled  bool
}

// member 聚合成员：一个服务器索引对应一个后端实例。
// backend 惰性创建并复用（qBittorrent 每次新建都要重新登录，
// 频繁重建会打爆它的失败登录计数进而封 IP）。
type member struct {
	target  Target
	backend driver.Backend
}

// aggregateListFlight 合并同一下载器拓扑下重叠的聚合列表刷新。
type aggregateListFlight struct {
	done           chan struct{}
	list           []*models.Torrent
	fetchedVersion uint64
	err            error
	version        uint64
	waiters        int
}

// Manager 管理下载器后端实例，支持运行期热更新连接配置与多服务器聚合。
type Manager struct {
	mu       sync.RWMutex
	client   driver.Backend
	cred     Credentials
	members  map[int]*member // 服务器索引 → 后端（含活动服务器）
	aggIndex []int           // 与 members 在同一把锁下发布的聚合服务器索引（有序）
	lastErr  map[int]string
	lastSeen map[int]time.Time
	// 聚合列表缓存（见 router.go 的 GetTorrents）
	aggList       []*models.Torrent
	aggAt         time.Time
	aggFlight     *aggregateListFlight
	targetVersion uint64 // 每次服务器拓扑/活动连接重建时递增，用于拒绝旧请求结果
}

// NewManager 创建 Manager 并初始化活动后端
func NewManager(cred Credentials) (*Manager, error) {
	cred.Type = driver.NormalizeKind(cred.Type.String())
	c, err := newBackend(cred)
	if err != nil {
		return nil, err
	}
	m := &Manager{
		client:   c,
		cred:     cred,
		members:  map[int]*member{},
		lastErr:  map[int]string{},
		lastSeen: map[int]time.Time{},
	}
	m.aggIndex = []int{}
	return m, nil
}

// NewProbe 按凭据构造一个一次性后端，用于「保存前先探测连通性」。
// 探测成功即可丢弃，不进入 Manager 的连接池。
// 地址为空时同样返回占位后端（Ping 会报 ErrNotConfigured），调用方需保证非空或自行处理该错误。
func NewProbe(cred Credentials) (driver.Backend, error) {
	cred.Type = driver.NormalizeKind(cred.Type.String())
	return newBackend(cred)
}

// newBackend 按类型构造驱动实例，调用方负责先把 cred.Type 归一化。
// 地址为空表示尚未配置下载器，返回不发起任何网络请求的占位后端，
// 等用户在界面中添加服务器后再通过 Reconfigure 换成真实驱动。
func newBackend(cred Credentials) (driver.Backend, error) {
	kind := cred.Type
	if strings.TrimSpace(cred.URL) == "" {
		return newDormantBackend(kind), nil
	}
	// 凭据在此登记，后续错误文本回传时按值抹除（见 SanitizeClientMsg）
	RegisterSecret(cred.Pass)
	switch kind {
	case driver.KindQBittorrent:
		return qbittorrent.New(cred.URL, cred.User, cred.Pass)
	default:
		return New(cred.URL, cred.User, cred.Pass)
	}
}

// Client 获取当前活动后端
func (m *Manager) Client() driver.Backend {
	m.mu.RLock()
	defer m.mu.RUnlock()
	return m.client
}

// Reconfigure 使用新配置重建活动后端
func (m *Manager) Reconfigure(cred Credentials) error {
	cred.Type = driver.NormalizeKind(cred.Type.String())
	c, err := newBackend(cred)
	if err != nil {
		return err
	}
	m.mu.Lock()
	m.client = c
	m.cred = cred
	// 凭据变了，缓存的成员实例整体作废（下次聚合时按新目标重建），
	// 各成员的历史拉取错误也随之作废，否则界面上会挂着已删除服务器的报错
	m.members = map[int]*member{}
	m.lastErr = map[int]string{}
	// 成员实例和聚合索引必须在同一临界区内一起清空，避免读到混合状态。
	m.aggIndex = nil
	m.aggList = nil
	m.aggAt = time.Time{}
	m.targetVersion++
	m.mu.Unlock()
	return nil
}

// Credentials 返回当前活动连接配置
func (m *Manager) Credentials() Credentials {
	m.mu.RLock()
	defer m.mu.RUnlock()
	return m.cred
}

// SetTargets 同步参与聚合的服务器列表。
// 由 API 层在服务器增删改、切换活动服务器后调用；索引变化或凭据变化的条目
// 会重建实例，其余沿用（避免每次都重新登录 qBittorrent）。
func (m *Manager) SetTargets(targets []Target) {
	next := make(map[int]*member, len(targets))
	index := make([]int, 0, len(targets))
	m.mu.Lock()
	// 错误表按当前服务器索引展示，重建配置时清除旧索引上的错误，避免重排后
	// 把上一台服务器的错误提示显示到另一台服务器上；本轮连接失败会重新写入。
	m.lastErr = make(map[int]string)
	// 先按持久化 ID 建立旧成员索引。服务器重排会改变面板索引，但不应因此
	// 丢弃已登录的后端实例并重新认证（qBittorrent 可能累计失败登录并封 IP）。
	oldByServerID := make(map[string]*member, len(m.members))
	for _, old := range m.members {
		if old != nil && old.target.ServerID != "" {
			oldByServerID[old.target.ServerID] = old
		}
	}
	// 已认领的旧成员不能再次复用，否则两行会指向同一个 *member，target/归属互相覆盖。
	claimed := make(map[*member]bool, len(m.members))
	for _, t := range targets {
		if !t.Enabled || t.URL == "" {
			continue
		}
		idx := t.Index
		index = append(index, idx)
		old := oldByServerID[t.ServerID]
		if old != nil && claimed[old] {
			old = nil
		}
		if old == nil {
			fallback := m.members[idx]
			if fallback != nil && !claimed[fallback] {
				old = fallback
			}
		}
		if old != nil && sameTarget(old.target, t) {
			// 连接参数未变：沿用已登录实例，只更新索引、身份和展示信息。
			claimed[old] = true
			old.target = t
			next[idx] = old
			delete(m.lastErr, idx)
			continue
		}
		b, err := newBackend(Credentials{
			Type: driver.NormalizeKind(t.Kind.String()),
			URL:  t.URL,
			User: t.User,
			Pass: t.Pass,
		})
		if err != nil {
			// 单台不可达不影响其它成员：记下原因，聚合时跳过
			m.lastErr[idx] = err.Error()
			continue
		}
		delete(m.lastErr, idx)
		next[idx] = &member{target: t, backend: b}
	}
	sort.Ints(index)
	// 单台服务器不启用聚合视图，但仍保留成员元数据供单服务器种子打上稳定归属 ID。
	// members 与 aggIndex 作为同一个状态快照发布，读者不会观察到新旧配置混合。
	aggIndex := index
	if len(aggIndex) < 2 {
		aggIndex = nil
	}
	m.members = next
	m.aggIndex = aggIndex
	// 服务器列表的增删、禁用、重排会改变聚合 ID 的编码索引及归属信息。
	// 不能让 GetTorrents 在 TTL 内继续返回旧列表，否则后续写操作可能按新索引
	// 把旧列表中的种子 ID 路由到另一台下载器。
	m.aggList = nil
	m.aggAt = time.Time{}
	m.targetVersion++
	m.mu.Unlock()
}

// targetIdentity 优先使用持久化服务器 ID；旧调用方未提供 ID 时回退到配置摘要。
// 持久化 ID 不受服务器重排、地址/用户名/密码轮换影响。
func targetIdentity(t Target) string {
	if t.ServerID != "" {
		return t.ServerID
	}
	// 兼容未携带持久化 ID 的调用方；新配置路径始终优先使用 ServerID。
	sum := sha256.Sum256([]byte(t.Kind.String() + "\x00" + t.URL + "\x00" + t.User))
	return hex.EncodeToString(sum[:])
}

// sameTarget 两个目标是否复用同一个后端实例。
// 索引、稳定 ID 和展示名都不是连接参数；身份/位置变化不应触发无意义的重新登录。
func sameTarget(a, b Target) bool {
	return a.Kind == b.Kind && a.URL == b.URL && a.User == b.User &&
		a.Pass == b.Pass && a.Enabled == b.Enabled
}

// AggregateEnabled 是否开启了聚合视图
func (m *Manager) AggregateEnabled() bool {
	m.mu.RLock()
	defer m.mu.RUnlock()
	return len(m.aggIndex) > 0
}

// AggregateIndexes 参与聚合的服务器索引（有序）
func (m *Manager) AggregateIndexes() []int {
	m.mu.RLock()
	defer m.mu.RUnlock()
	return append([]int(nil), m.aggIndex...)
}

// aggregateSnapshotVersion 一次性读取聚合索引、成员和拓扑版本，保证来自同一快照。
func (m *Manager) aggregateSnapshotVersion() ([]int, map[int]member, int, uint64) {
	m.mu.RLock()
	defer m.mu.RUnlock()
	indexes := append([]int(nil), m.aggIndex...)
	members := make(map[int]member, len(indexes))
	activeIdx := -1
	for _, idx := range indexes {
		if mb, ok := m.members[idx]; ok && mb != nil {
			members[idx] = *mb
			if activeIdx < 0 && sameBackend(mb.target, m.cred) {
				activeIdx = idx
			}
		}
	}
	return indexes, members, activeIdx, m.targetVersion
}

// aggregateSnapshot 保留原有接口供只读聚合查询使用。
func (m *Manager) aggregateSnapshot() ([]int, map[int]member, int) {
	indexes, members, activeIdx, _ := m.aggregateSnapshotVersion()
	return indexes, members, activeIdx
}

// AggregateErrors 各成员最近一次准备失败的原因（供界面提示）
func (m *Manager) AggregateErrors() map[int]string {
	m.mu.RLock()
	defer m.mu.RUnlock()
	out := make(map[int]string, len(m.lastErr))
	for k, v := range m.lastErr {
		out[k] = v
	}
	return out
}

// BackendAt 取指定服务器索引的聚合成员后端（未聚合或不含该成员时返回 false）。
// 供「按服务器读写会话配置」使用：聚合视图下每台服务器的设置面板各自读写，
// 不经过活动后端，避免一次保存改掉所有下载器的配置。
func (m *Manager) BackendAt(idx int) (driver.Backend, bool) {
	m.mu.RLock()
	defer m.mu.RUnlock()
	mb, ok := m.members[idx]
	if !ok {
		return nil, false
	}
	return mb.backend, true
}

// EncodeID 把某台服务器上的本地 ID 编码为面板全局 ID。
// idx 为服务器索引（与 SetTargets 传入的一致）。
func EncodeID(idx int, localID int64) int64 {
	return int64(idx+1)<<idShift | (localID & (maxLocalID - 1))
}

// DecodeID 把面板全局 ID 还原为「服务器索引 + 本地 ID」。
// 未编码的 ID（低于位移量）返回 idx=-1，表示属于当前活动服务器。
func DecodeID(id int64) (idx int, localID int64) {
	if id < maxLocalID {
		return -1, id
	}
	return int(id>>idShift) - 1, id & (maxLocalID - 1)
}

// BackendFor 按种子 ID 路由到对应后端，并返回该后端视角的本地 ID。
// 未编码的 ID（idx=-1）属于当前活动服务器，交给 ActiveBackend 解析到正确实例；
// 编码 ID 指向的服务器不可用时返回错误——绝不能回落到活动服务器：
// 各服务器本地 ID 空间互相独立，「3 号服务器的 9 号种子」与「当前服务器的 9 号种子」
// 是两颗不同的种子，回落会把删除/暂停等操作施加到错误的种子上（fail closed）。
func (m *Manager) BackendFor(id int64) (driver.Backend, int64, error) {
	idx, localID := DecodeID(id)
	if idx < 0 {
		return m.ActiveBackend(), localID, nil
	}
	m.mu.RLock()
	mb, ok := m.members[idx]
	m.mu.RUnlock()
	if !ok {
		return nil, 0, fmt.Errorf("种子 %d 所属的服务器 %d 未启用或已移除", id, idx+1)
	}
	return mb.backend, localID, nil
}

// GroupIDs 把一批 ID 按目标后端分组（批量操作一次分发到各服务器）。
// 返回顺序与输入一致，调用方据此拼装响应；任一 ID 指向不可用的服务器时
// 整体报错而不部分执行，避免用户看到「一半成功一半静默跳过」的混乱结果。
func (m *Manager) GroupIDs(ids []int64) ([]IDGroup, error) {
	if len(ids) == 0 {
		return nil, nil
	}
	// 保持输入顺序，避免响应里的 id 列表与请求错位
	order := make(map[driver.Backend]int)
	var groups []IDGroup
	for _, id := range ids {
		b, local, err := m.BackendFor(id)
		if err != nil {
			return nil, err
		}
		i, ok := order[b]
		if !ok {
			i = len(groups)
			order[b] = i
			groups = append(groups, IDGroup{Backend: b})
		}
		groups[i].IDs = append(groups[i].IDs, local)
	}
	return groups, nil
}

// IDGroup 同一后端上的一批本地 ID
type IDGroup struct {
	Backend driver.Backend
	IDs     []int64
}

// AggregateTorrents 并发拉取所有聚合成员的种子并合并为一张列表。
// 非活动服务器的种子 ID 会被编码（EncodeID），保证跨服务器唯一；
// 每颗种子同时带上归属字段（服务器索引 / 名称 / 下载器类型）。
// 单台失败只记日志并跳过，不让一台挂掉拖垮整个列表。
func (m *Manager) AggregateTorrents(ctx context.Context) ([]*models.Torrent, error) {
	list, _, err := m.aggregateTorrentsVersion(ctx)
	return list, err
}

// aggregateTorrentsVersion 仅允许同一拓扑版本的RPC结果更新成员错误和返回给缓存层。
func (m *Manager) aggregateTorrentsVersion(ctx context.Context) ([]*models.Torrent, uint64, error) {
	indexes, members, activeIdx, version := m.aggregateSnapshotVersion()
	if len(indexes) == 0 {
		list, err := m.ActiveBackend().GetTorrentsFresh(ctx)
		tagged := m.tagSingle(list)
		m.mu.RLock()
		current := m.targetVersion
		m.mu.RUnlock()
		if current != version {
			return nil, version, ErrTargetsChanged
		}
		return tagged, version, err
	}
	type result struct {
		idx      int
		torrents []*models.Torrent
		err      error
	}
	results := make([]result, len(indexes))
	var wg sync.WaitGroup
	for i, idx := range indexes {
		mb, ok := members[idx]
		if !ok {
			results[i] = result{idx: idx, err: fmt.Errorf("服务器 %d 未就绪", idx+1)}
			continue
		}
		wg.Add(1)
		go func(i, idx int, b driver.Backend, target Target) {
			defer wg.Done()
			list, err := b.GetTorrentsFresh(ctx)
			results[i] = result{idx: idx, torrents: m.tagTorrentsWithTarget(list, idx, idx == activeIdx, target), err: err}
		}(i, idx, mb.backend, mb.target)
	}
	wg.Wait()

	m.mu.Lock()
	defer m.mu.Unlock()
	if m.targetVersion != version {
		return nil, version, ErrTargetsChanged
	}
	out := make([]*models.Torrent, 0, 128)
	for _, r := range results {
		if r.err != nil {
			m.lastErr[r.idx] = r.err.Error()
			slog.Warn("聚合拉取失败，已跳过该服务器", "server", r.idx+1, "err", r.err)
			continue
		}
		delete(m.lastErr, r.idx)
		m.lastSeen[r.idx] = time.Now()
		out = append(out, r.torrents...)
	}
	return out, version, nil
}

// activeIndex 当前活动连接对应的服务器索引。
// 以「连接凭据」与聚合成员逐一比对得出，不依赖 state 里的 ActiveServer：
// 状态文件与运行配置可能不同步（切换时写盘失败），按状态猜会把归属标到另一台上。
// 匹配不到（仅 .env 配置、或该台已被删除/停用）时返回 -1，调用方按「无归属」处理。
func (m *Manager) activeIndex() int {
	m.mu.RLock()
	defer m.mu.RUnlock()
	for idx, mb := range m.members {
		if sameBackend(mb.target, m.cred) {
			return idx
		}
	}
	return -1
}

// sameBackend 目标与当前凭据是否指向同一台下载器
func sameBackend(t Target, c Credentials) bool {
	return t.URL == c.URL && t.User == c.User && t.Kind == driver.NormalizeKind(c.Type.String())
}

// tagTorrents 给一台服务器的种子打上「归属 + 全局 ID」。
//
// 活动服务器的种子 ID 不编码（保持原始值），其余成员编码；无论哪种情况都必须
// 写上归属字段，否则合并列表里无法区分哪个是 TR、哪个是 QB（活动服务器恰恰是
// 唯一「ID 看起来正常」的那台，光看 ID 反而更容易认错）。
func (m *Manager) tagTorrents(list []*models.Torrent, idx int, active bool) []*models.Torrent {
	return m.tagTorrentsWithTarget(list, idx, active, m.targetAt(idx))
}

func (m *Manager) tagTorrentsWithTarget(list []*models.Torrent, idx int, active bool, t Target) []*models.Torrent {
	name := t.Name
	if name == "" {
		name = fmt.Sprintf("服务器 %d", idx+1)
	}
	out := make([]*models.Torrent, 0, len(list))
	for _, item := range list {
		if item == nil {
			continue
		}
		// 复制一份再改，绝不就地改写：这台驱动返回的切片同时是它的 TTL 列表缓存
		// （见 rpc/client.go 的 getTorrents 与 listCache「共享只读」约定）。就地写入
		// 编码后的 ID 会留在缓存里，等这台成为活动服务器且聚合被关闭时，缓存会把
		// 编码 ID 当原始 ID 交出去，写操作随即被路由到别的下载器上。
		cp := *item
		if !active {
			cp.ID = EncodeID(idx, cp.ID)
		}
		// 每颗种子取自己的一份地址：共用 &idx 会让后续改一台的归属串改整批种子
		owner := idx
		cp.ServerIndex = &owner
		cp.ServerKey = targetIdentity(t)
		cp.ServerName = name
		cp.Kind = t.Kind.String()
		out = append(out, &cp)
	}
	return out
}

// targetAt 取某台服务器的聚合目标（不存在时返回零值，调用方按需兜底）
func (m *Manager) targetAt(idx int) Target {
	m.mu.RLock()
	defer m.mu.RUnlock()
	if mb, ok := m.members[idx]; ok {
		return mb.target
	}
	return Target{Index: idx}
}

// Label 该成员的展示名（未命名时回落到「服务器 N」）
func (t Target) Label() string {
	if t.Name != "" {
		return t.Name
	}
	return fmt.Sprintf("服务器 %d", t.Index+1)
}
