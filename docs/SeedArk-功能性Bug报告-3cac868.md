# SeedArk 功能性 Bug 汇总报告（提交 3cac868）

- 被测快照：`/home/user/seedark-bughunt/src`（对应提交 `3cac868`，只读，未修改任何源码）
- 测试环境：云主机 `vm`（Linux，2 vCPU / 4GB），各子代理使用独立端口与数据目录；qbmock/trmock 充当假下载器，seedark 真实二进制回环免鉴权运行
- 汇总范围：8 个独立模块测试报告 + 1 份自测（浏览器端建种）
  - `reports/api-core.md`、`qb-driver.md`、`tr-driver.md`、`policy.md`、`pt.md`、`notify.md`、`mcp.md`、`frontend.md`、`create-torrent.md`
  - 测试运行目录：`/home/user/seedark-bughunt/run/<模块>/`；报告目录：`/home/user/seedark-bughunt/reports/`
- 结论总数：**确认缺陷 23 条**（P0 0 / P1 0 / P2 5 / P3 18）；另列各模块「未确认/待排查」及已回归通过范围

> 说明：所有条目均经实跑/抓包/源码核对，根因行号对应上述快照；同一类「保存时省略字段会清空旧配置」在服务器/数据源/Webhook 三个模块分别出现，已按模块保留并在此提示同类性。

---

## P0 / P1

本次未发现可复现的 P0（崩溃/不可启动/数据完全损坏）或 P1（核心主流程失效/严重数据丢失）缺陷。最严重的 P2 为配置读写语义错位、默认保存校验阻断既定功能、编辑快照静默丢字段与本地建种生成非法种子。

---

## P2（5 条）

### 1. [P2][qBittorrent] 会话「空闲做种上限」被错写到「总做种时长」，读写双向错位
- **现象**：设置面板的 `idleSeedingLimit` / `idleSeedingLimitEnabled`（不活跃闲置时长）在 qB 后端实际读写的是 `max_seeding_time` / `max_seeding_time_enabled`（总做种时长），`max_inactive_seeding_time*` 从未被使用；qB 5.x 与 4.x 均受影响。
- **最小复现**：
  `PUT /api/session {"idleSeedingLimitEnabled":true,"idleSeedingLimit":45}` → 200；读取 qbmock `app/preferences` 得 `max_seeding_time=45`、`max_inactive_seeding_time=90`（未变）。反向在 qB 侧改 `max_inactive_seeding_time=20` 后 `GET /api/session` 仍返回 45。
- **实际 / 预期**：实际写入/读取总做种时长；预期读写 `max_inactive_seeding_time` / `max_inactive_seeding_time_enabled`。
- **证据路径**：`reports/qb-driver.md`（QB-1）；`run/qb-driver/`
- **根因**：`backend/internal/qbittorrent/session.go:139-140`（读）、`:254-258`（写）；会话偏好结构体 `:46-47` 缺失 `max_inactive_seeding_time(_enabled)` 字段。

### 2. [P2][Transmission] LPD / UTP 会话开关写入链路被 API 层静默丢弃
- **现象**：前端设置页可见并提交 `utpEnabled` / `lpdEnabled` 开关，接口返回成功，但 Transmission `session-set` 从未收到对应键；重新 GET 仍为开启（同请求内 `pexEnabled` 生效）。
- **最小复现**：
  `PUT /api/session {"utpEnabled":false,"lpdEnabled":false,"pexEnabled":false}` → 200 `{"updated":true}`；抓包代理记录的下游 `session-set` 仅含 `{"pex-enabled":false}`；复读 `utpEnabled=true`、`lpdEnabled=true`。
- **实际 / 预期**：实际两个开关被忽略；预期分别下发 `utp-enabled:false` / `lpd-enabled:false` 并持久化。
- **证据路径**：`reports/tr-driver.md`（确认 Bug 1）；`run/tr-driver/proxy-rpc.log`
- **根因**：`backend/internal/api/session.go:195-245`（`sessionBody` 无这两个字段）与 `:248-296`（`patch()` 未映射）；驱动层 `internal/driver/driver.go:222-223`、`internal/rpc/client.go:810-811` 已接线，缺口只在 API 层。

### 3. [P2][做种策略] 「继承站点要求」规则（自身阈值全 0）被后端保存校验拒绝
- **现象**：规则开启 `inheritSite=true` 且自身 `minRatio/minSeedDays/minUploadGB` 全 0 时，引擎 `effectiveRule` 与前端表单都允许（前端仅在 `!inheritSite` 时拦截），但 `POST/PUT /api/seedpolicy` 返回 400，纯继承规则无法保存。
- **最小复现**：
  `POST /api/seedpolicy {"name":"inherit-only","action":"pause","inheritSite":true}` → 400 `{"code":1,"message":"至少设置一个达标条件（分享率 / 做种天数 / 上传量）"}`；带 `labels` 同样被拒。
- **实际 / 预期**：实际 400 无法落盘；预期允许保存，运行时由 `effectiveRule` 按匹配站点 SiteProfile 补齐阈值（无匹配站点则不命中）。
- **证据路径**：`reports/policy.md`（Bug 1）；`run/policy/`
- **根因**：`backend/internal/api/seedpolicy.go:83-85` 校验未豁免 `rule.InheritSite`，与 `internal/seedpolicy/service.go:315-331` 的继承语义冲突。

### 4. [P2][保种台 PT] 编辑快照整段抹掉数据源来源、采集时间、域名及附属字段（已落盘丢失）
- **现象**：对 MoviePilot 自动采集的 auto 快照做一次只带 `site/uploaded/bonus` 的编辑后，`source`、`sourceAt`、`domain` 变为空/0 并落盘；`seedBonus/levelName/hnrUnsatisfied/hnrPreWarning/seedingCount/seedingSize/note` 同样被未提供的空值覆盖。
- **最小复现**：
  1) `POST /api/pt/source` 配置假 MoviePilot 并 `POST /api/pt/source/sync` 写入 auto 快照（含 `sourceAt/domain`）；
  2) `PUT /api/pt/snapshots/id/<id>` body `{"site":"open-mirror.net","uploaded":1000000000,"bonus":120}` → 200；
  3) `GET /api/pt/snapshots` 与 `data/pt/site-snapshots.json` 中 `source=""`、`sourceAt=0`、`domain=""`，附属字段被清零。
- **实际 / 预期**：实际整体替换旧记录；预期只覆盖请求显式提供的字段，未提供的元数据沿用旧值。
- **证据路径**：`reports/pt.md`（Bug 1）；`run/pt/`
- **根因**：`backend/internal/pt/snapstore.go:296-321`（`snapStore.update` 直接 `Items[i] = snap`，未合并旧字段）；`internal/pt/snapshots.go:40-60` 入参缺省即空串。

### 5. [P2][前端/建种] 本地建种多选文件生成非法 .torrent（所有文件 path 为空数组、种子名取首个文件名）
- **现象**：「创建种子 → 本地文件 → 添加文件」选择框支持多选（`multiple`），多选后 `sources` 的 `path` 是裸文件名；`createTorrent()` 按多文件种子处理却把每个 path 的首段切掉，导致 `info.files[].path=[]`、`info.name="a.txt"`。混合添加文件与目录时同样出现空 path。
- **最小复现**：用 Node 22 直接调用真实前端函数：
  `createTorrent([{path:'a.txt',file:new File(['aaa'],'a.txt')},{path:'b.txt',file:new File(['bbb'],'b.txt')}],{pieceLength:16})` → 解码得 `info.name="a.txt"`、`info.files=[{"length":3,"path":[]},{"length":3,"path":[]}]`。
- **实际 / 预期**：实际 `path` 为空数组，不符合 BEP 3，客户端无法正确解析/落盘；预期每个文件 path 至少包含文件名组件（或 UI 限制只能单文件/自动生成顶层目录名）。
- **证据路径**：`reports/create-torrent.md`（CT-1）；`run/own/test.ts`
- **根因**：`frontend/src/utils/createTorrent.ts:64-68`（`isMulti` 判断及 `slice(1)` 假设所有 source 带顶层目录，但文件选择框生成 `path=f.name`，见 `frontend/src/components/CreateTorrentDialog/index.tsx:225-234`）；文件名展示取首个 source 见 `:140-146`。

---

## P3（18 条）

### 6. [P3][qBittorrent] 加密枚举语义倒置：qB「禁用加密(2)」↔ TR `tolerated`
- **现象**：`mapEncryption(2)` 返回 `tolerated`，`unmapEncryption("tolerated")` 写回 `2`；qB 枚举 0=Prefer / 1=Require / 2=Disable，`tolerated` 意为允许加密+明文，被写成强制纯明文。
- **最小复现**：`PUT /api/session {"encryption":"tolerated"}` → 200；mock 偏好 `encryption=2`；`GET /api/session` 回读仍显示 `tolerated`。
- **实际 / 预期**：实际把 `tolerated` 写成 Disable 并把 Disable 读成 `tolerated`；预期 `tolerated` 写 `0`（Prefer），`2` 不归于 `tolerated`（最接近 `preferred` 并标注差异）。
- **证据路径**：`reports/qb-driver.md`（QB-2）；`run/qb-driver/`
- **根因**：`backend/internal/qbittorrent/session.go:418-427`、`:430-439`。

### 7. [P3][qBittorrent] 文件「高优先级」写入错误编码 2，回读被判为低优先级
- **现象**：写侧把 `PriorityHigh` 下发为 `2`，读侧 `mapFilePriority` 按现代规范把 `2` 判为 `-1`（低）、`6/7` 判为高；高优先级设置经一轮往返变成低优先级。
- **最小复现**：`PUT /api/torrents/<id> {"priorityHigh":[0]}` → 200；qbmock 文件优先级落为 `2`；`GET` 详情 `fileStats[0].priority=-1`。
- **实际 / 预期**：实际写入 `2` 且回读低优先级；预期 High 下发 `6`，回读为高（与仓库测试 `mapFilePriority(6)=1` 对齐）。
- **证据路径**：`reports/qb-driver.md`（QB-3）；`run/qb-driver/`
- **根因**：`backend/internal/qbittorrent/torrent.go:1185-1192`（写 High→2）；对照 `internal/qbittorrent/mapper.go:194-205` 与 `qbittorrent_test.go:118-125`。

### 8. [P3][保种台 PT] 保存 MoviePilot 数据源未带地址会清空已存 BaseURL
- **现象**：`POST /api/pt/source` 对 token 是「空值沿用旧值」，对 `baseUrl` 却无条件覆盖；只提交 `{"enabled":false}` 就把已保存地址清空，再启用时报「尚未配置 MoviePilot 地址」。
- **最小复现**：先 `POST /api/pt/source {"enabled":true,"baseUrl":"http://127.0.0.1:22152/api/v1/mcp","token":"t"}`；再 `POST /api/pt/source {"enabled":false}`；`GET /api/pt/source` 得 `baseUrl=""`。
- **实际 / 预期**：实际空地址覆盖旧地址；预期未显式提供 baseUrl 时沿用旧值（与 token 口径一致）。
- **证据路径**：`reports/pt.md`（Bug 2）；`run/pt/`
- **根因**：`backend/internal/pt/mpsource.go:163-166`（`st.MoviePilot.BaseURL = base` 无条件写）；对照 `:167-171` token 保留分支。

### 9. [P3][保种台 PT] 复活不存在的档案返回 HTTP 502 而非 404
- **现象**：`POST /api/pt/vault/<id>/revive` 对不存在档案返回 502 Bad Gateway，把资源不存在误报为上游故障。
- **最小复现**：`POST /api/pt/vault/nope/revive` → `502 {"code":1,"message":"档案不存在"}`；预期 404。
- **实际 / 预期**：实际 502；预期区分档案不存在（404）与下载器/上游失败（502）。
- **证据路径**：`reports/pt.md`（Bug 3）；`run/pt/`
- **根因**：`backend/internal/api/pt.go:99-107`（`ptVaultRevive` 所有 Revive error 一律 `respondError(c, http.StatusBadGateway, ...)`）。

### 10. [P3][保种台 PT] 快照不存在时编辑返回 400、删除返回 404，状态码不一致
- **现象**：同一不存在快照 ID，`PUT /api/pt/snapshots/id/nope` 返回 400「快照不存在」，`DELETE` 返回 404。
- **最小复现**：`PUT /api/pt/snapshots/id/nope {"site":"x"}` → 400；`DELETE /api/pt/snapshots/id/nope` → 404。
- **实际 / 预期**：实际两套状态码；预期统一 404（或统一 400）。
- **证据路径**：`reports/pt.md`（Bug 4）；`run/pt/`
- **根因**：`backend/internal/pt/snapshots.go:56-58` 返回 `errBadSnapshot`；`internal/api/pt_v3.go:149-155` 将其映射为 400；删除路径显式 404。

### 11. [P3][核心 API] 更新/批量更新种子未校验空 location，与移动接口校验不一致
- **现象**：`PUT /api/torrents/:id`、`POST /api/torrents/update` 对 `location:""` 或纯空白返回 200 并透传下载器；`/move` 同条件返回 400。
- **最小复现**：`PUT /api/torrents/<id> {"location":""}` → 200；`POST /api/torrents/move {"ids":[<id>],"location":""}` → 400「缺少 location」。
- **实际 / 预期**：实际空目录被接受；预期同样 TrimSpace 判空并返回 400。
- **证据路径**：`reports/api-core.md`（AC-1）；`run/api-core/evidence.txt`
- **根因**：`backend/internal/api/torrent.go:860-866`、`:900-909` 未判空；对照 `:724-725`、`:939-940`。

### 12. [P3][核心 API] 不存在种子的写操作返回 502，与单查 GET 的 404 语义不一致
- **现象**：不存在的 ID 做 start/stop/verify/reannounce/delete/update/queue 一律 502「种子不存在（可能已删除）」，而 `GET /api/torrents/:id` 返回 404；客户端无法区分资源不存在与上游故障。
- **最小复现**：`GET /api/torrents/999999999999` → 404；`POST /api/torrents/999999999999/start` → 502；`DELETE /api/torrents/999999999999` → 502。
- **实际 / 预期**：实际写路径统一 502；预期识别「种子不存在」映射 404（与 GET 对齐），其余上游错误走 502。
- **证据路径**：`reports/api-core.md`（AC-2）；`run/api-core/evidence.txt`
- **根因**：`backend/internal/api/torrent.go:621/635/649/663/677/703/866/907` 统一 `respondError(..., StatusBadGateway, ...)`；对照 `:90-97`。

### 13. [P3][核心 API] 保存服务器时未携带 username 被覆盖为空，密码却被保留
- **现象**：重存服务器配置未带 `user` 时用户名被写成空串，而 `pass` 用 `*string` 保留了旧值，凭据语义不对称。
- **最小复现**：保存 `{"user":"admin","pass":"pw123"}`；再 `POST /api/servers` 不带 user/pass（仅 name/type/url/enabled）→ `GET /api/servers` 得 `user=""`、`hasPass=true`。
- **实际 / 预期**：实际用户名丢失；预期缺省沿用旧 user，显式清空才置空（与 Pass 一致）。
- **证据路径**：`reports/api-core.md`（AC-3）；`run/api-core/evidence.txt`
- **根因**：`backend/internal/api/servers.go:50`（`User string`）、`:115`（无条件 `User: in.User`）；对照 `:51`、`:144-147`。

### 14. [P3][分组限速] 带宽组 PUT 接受并持久化负数 KB/s 限速
- **现象**：`PUT /api/session/groups` 只校验组名，负 `downKB/upKB` 原样落库并从 GET 回显；speedpolicy 保存时会把负限速钳到 0，口径不一致。
- **最小复现**：`PUT /api/session/groups {"name":"g-neg","downKB":-5,"upKB":-3,"downEnabled":true,"upEnabled":true}` → 200；`GET` 返回 `downKB:-5, upKB:-3`。
- **实际 / 预期**：实际负值被持久化并下发给下载器；预期钳 0 或 400。
- **证据路径**：`reports/policy.md`（Bug 2）；`run/policy/`
- **根因**：`backend/internal/api/groups.go:66-71` 缺 `<0` 判定/钳制。

### 15. [P3][自动归档] 规则 labels/sites 未去空白/归一化，带空格标签的规则永远不命中
- **现象**：保存 automove 规则未做 `TrimSpace`/小写化，且 `matchRule` 对标签做精确、大小写敏感比较；如 `labels:[" video "]` 保存成功，但对实际标签 `video` 永远不命中且无报错。
- **最小复现**：`POST /api/automove {"name":"ws","enabled":true,"labels":[" video "],"targetDir":"/volume1/video"}` → 200，GET 原样回显 `" video "`；种子标签为 `video` 时每轮评估均不命中。
- **实际 / 预期**：实际静默失效；预期保存时清理列表并采用与 seedpolicy 一致的匹配口径（小写化、双向子串）。
- **证据路径**：`reports/policy.md`（Bug 3）；`run/policy/`
- **根因**：`backend/internal/api/automove.go:19-31` 未调用 `cleanList`；`internal/automove/service.go:238-254` 精确比较未小写化。

### 16. [P3][MCP] `set_session_config` 未校验数值上下界，非法/负数设置透传并持久化
- **现象**：仅校验 `encryption` 与 `peerPort`；`altSpeedTimeBegin`（schema 自述 0–1439）、`downloadQueueSize`、`peerLimitGlobal` 等负值/越界值被接受并写进下载器。
- **最小复现**：MCP `tools/call set_session_config {"altSpeedTimeBegin":9999}` → `{"updated":true}`，qB 偏好 `schedule_from_hour=166, schedule_from_min=39`；`{"downloadQueueSize":-50}` → `max_active_downloads=-50`；`{"peerLimitGlobal":-7}` 同样接受。
- **实际 / 预期**：实际越界透传；预期 MCP 层按 schema 范围拒绝并返回参数错误。
- **证据路径**：`reports/mcp.md`（B1）；`run/mcp/`
- **根因**：`backend/internal/mcpserver/tools.go:1049`（`setSessionConfig`）、仅 `:1092-1103` 两处校验、`:1107` 直接 `s.manager.SetSession`。

### 17. [P3][MCP] 下载器断开时错误文本泄露内部地址/端口/路径
- **现象**：下载器不可达时工具原样返回原始网络错误，暴露下载器主机、端口、API 路径及 dial 错误；`SanitizeClientMsg` 只抹凭据，不收敛主机与路径。
- **最小复现**：停掉 qbmock 后 MCP 调用 `list_torrents` → 文本 `Get "http://127.0.0.1:22170/api/v2/torrents/info": dial tcp 127.0.0.1:22170: connect: connection refused`（`isError:true`）。
- **实际 / 预期**：实际泄露内部拓扑与原始网络错误；预期返回收敛后的「下载器连接失败」类错误，细节只记服务端日志。
- **证据路径**：`reports/mcp.md`（B2）；`run/mcp/`
- **根因**：`backend/internal/mcpserver/tools.go:259` 等多处直接包装 `manager` 错误；`backend/internal/rpc/sanitize.go:50-63` 仅处理 knownSecrets 与 URL userinfo。

### 18. [P3][MCP] 未知 JSON-RPC 方法返回 HTTP 400 纯文本，而非 JSON-RPC 错误对象
- **现象**：`POST /mcp {"jsonrpc":"2.0","id":9,"method":"foo/bar"}` 返回 `400 text/plain`、`JSON RPC not handled: "foo/bar" unsupported`，不符合 JSON-RPC `-32601` 错误响应。
- **最小复现**：上述请求即可复现；严格 MCP 客户端无法按错误对象解析。
- **实际 / 预期**：实际 400 纯文本（来自 go-sdk streamable 默认分支）；预期 JSON-RPC 错误对象（code -32601）。
- **证据路径**：`reports/mcp.md`（B3）；`run/mcp/`
- **根因**：`backend/internal/mcpserver/server.go:70-75` 直接装配 SDK handler，未在 MCP 层包装不支持方法；SDK `streamable.go` 默认 `http.Error`。

### 19. [P3][通知/安全] 通知渠道敏感凭据在设置接口明文回显并明文落盘
- **现象**：`GET /api/notifications/settings` 原样返回 `botToken/appSecret/secret/apiKey/clientSecret` 等；`data/notifications.json` 同样明文保存，与 `/api/settings` 不回显口令的口径不一致。
- **最小复现**：`PUT /api/notifications/settings` 保存 telegram `botToken` 与 webhook `secret`；`GET` 响应原样回显；检查 `data/notifications.json` 明文可见。
- **实际 / 预期**：实际全量回显/明文落盘；预期敏感字段掩码或省略，前端按「留空沿用旧值」兼容。
- **证据路径**：`reports/notify.md`（B1）；`run/notify/`
- **根因**：`backend/internal/notify/channels.go:264`（`Channels()` 直接克隆全量 `Config`）；落盘 `backend/internal/notify/service.go:451`。

### 20. [P3][通知] 通用 Webhook 保存时省略 secret 会静默清空旧密钥
- **现象**：先保存带 `secret` 的 webhook，再次保存只提交 `url`（省略 secret）后，旧 secret 从内存与磁盘均被删除，后续推送不再带 `X-SeedArk-Secret`。
- **最小复现**：`PUT /api/notifications/settings` 保存 `{"type":"webhook","config":{"url":"...","secret":"abc123"}}`；再 PUT 仅 `{"config":{"url":"..."}}`；GET 与 `data/notifications.json` 中 secret 消失。
- **实际 / 预期**：实际空值丢失旧密钥；预期未提供字段沿用旧值（或显式清空动作）。
- **证据路径**：`reports/notify.md`（B2）；`run/notify/`
- **根因**：`backend/internal/notify/channels.go:333-345`（`normalizeChannel` 丢弃空值）+ `:310`（`SaveChannels` 整表替换）；`preserveManagedChannelConfig`（`:285` 调用）不覆盖通用 webhook。

### 21. [P3][前端/后端安全策略] CSP `script-src 'self'` 阻断内联缓存自愈脚本，自愈路径永不执行
- **现象**：页面每次加载控制台稳定报 CSP 违规，`frontend/index.html` 第 31 行的中毒缓存检测/清理内联脚本被浏览器拦截，`sessionStorage` 键 `tm-cache-heal-v2` 不会写入；缓存中毒时无法自愈。
- **最小复现**：打开 `http://127.0.0.1:22181/` 观察 DevTools Console：`Executing inline script violates ... 'script-src 'self'`（截图 `run/frontend/shots/26-csp-blocked.png`）；检查 `window.caches` 可用但内联逻辑未执行。
- **实际 / 预期**：实际脚本被阻断；预期自愈脚本可执行（抽为独立静态 JS 或为 script-src 加该脚本 sha256 hash）。
- **证据路径**：`reports/frontend.md`（B1）；`run/frontend/shots/26-csp-blocked.png`
- **根因**：`backend/internal/platform/platform.go:95` 设置 `script-src 'self'`；被阻断脚本在 `frontend/index.html:31`（构建产物 `backend/web/dist/index.html:31`）。

### 22. [P3][前端/建种] 本地建种顶层时间键名写成 `creationdate`，不符合 `creation date` 规范
- **现象**：浏览器端建种生成的 torrent 顶层字典使用 `creationdate`（无空格），标准字段为 `creation date`；后端服务器建种正确写成 `creation date`。
- **最小复现**：用 `createTorrent([{path:'a.txt',file:...}],{...})` 生成后解码顶层键得到 `creationdate`；对照 `internal/torrentcreate/creator.go:388` 为 `creation date`。
- **实际 / 预期**：客户端元信息缺少标准创建时间字段；预期使用 `creation date`。
- **证据路径**：`reports/create-torrent.md`（CT-2）；`run/own/test.ts`
- **根因**：`frontend/src/utils/createTorrent.ts:88`。

### 23. [P3][前端/建种] 本地多文件建种进度百分比失真
- **现象**：`totalSize` 在处理每个文件时才累加，处理第一个文件后 `onProgress(processed,totalSize)` 即到 100%，处理后续文件时百分比先降后升。
- **最小复现**：对两个各 3 字节文件调用 `createTorrent(..., {pieceLength:16})` 并记录 `onProgress` 回调，可见 `processed/totalSize` 在第一个文件结束时已为 1，随后 totalSize 增加导致比例回落。
- **实际 / 预期**：实际进度条误导；预期预先汇总全部文件总大小后再计算。
- **证据路径**：`reports/create-torrent.md`（CT-3）；`run/own/test.ts`
- **根因**：`frontend/src/utils/createTorrent.ts:43-59`。

---

## 未确认 / 待排查（不计入确认缺陷）

- **TR `default-trackers` 序列化为 JSON 数组**：抓包实见 `{"default-trackers":["udp://..."]}`，而 Transmission RPC 规范该字段为换行字符串；trmock 宽容，真机是否忽略/报错未验证（`reports/tr-driver.md` 待排查 2，`run/tr-driver/proxy-rpc.log:198-200`）。
- **TR 加密第三态 `tolerated` 与 4.1 `allowed` 枚举、`group-set` 的 `honorsSessionLimits` 键名**：抓包字段已取，缺真机确认（`reports/tr-driver.md` 待排查 3/4）。
- **qB 队列位置可能 off-by-one**：前端两处对 `queuePosition` 再 +1，qB mapper 直接透传 `priority`（疑似 1-based）；缺真实 qB 会话确认（`reports/frontend.md` U1，`run/frontend/shots/23-detail-queue.png`）。
- **MCP `get_torrent` 断开时误报「种子不存在」**：驱动缓存为空即报不存在，未区分连接失败；REST 同口径（`reports/mcp.md` D1）。
- **`get_torrent`/MCP D2 qB reannounce 404 归类、D3 Transmission `SA_URL` 需带 `/transmission/rpc` 路径**：待真机/配置归一化确认（`reports/mcp.md` D2/D3）；本次独立复测 REST 对有效 ID `reannounce` 返回 200，D2 未复现为产品缺陷。
- **PT 多服务器复活落点、删除失败留下孤儿档案、站点规则参数下界、automove 站点匹配大小写**：见 `reports/pt.md`、`reports/policy.md` 待排查段。
- **traffic 单方向计数器回退丢另一方向增量、聚合模式接管记录迁移**：见 `reports/policy.md` 待排查。
- **通知去重状态仅内存态重启失效、webhook 明文 secret 传输方式、部分扫码渠道未联网联调**：见 `reports/notify.md` 待排查。
- **保存服务器清空全部服务器后的活动后端残留、更新接口异常数值下限**：见 `reports/api-core.md` 待排查。
- **前端多服务器聚合与写操作路由未完成浏览器验证**：见 `reports/frontend.md` U2；后端聚合路由/统计已由 API 报告验证通过。

---

## 测试覆盖与已回归通过（摘要）

- **核心 API/多服务器**：列表/单查/添加/批量/路由/真实 mock 聚合（两台 qB + 一台 TR 共 99 条合并与按编码 ID 路由）、鉴权/WS 票据一次性、设置/系统/路径校验、非法 JSON 扫描均通过。
- **qBittorrent**：5.x/4.x/API Key 三组实例，登录/鉴权、列表与详情、添加、操作、4.x 回退链、tracker 错误回填、限速换算、端口测试、free-space、501 语义通过。
- **Transmission**：409 握手、Basic 鉴权、状态/详情映射、添加/操作/删除、会话、groups、多服务器路由、tracker 回填回归均通过。
- **策略/自动化/流量**：seedpolicy 执行/留档/通知/guard、automove 正常移动与失败重试、speedpolicy 组预算与释放、traffic 24h/7d/30d 桶聚合与持久化通过。
- **保种台 PT**：快照/契约/考核/矩阵/档案库/时魔/数据源/重启持久化等主路径通过（除上述 4 项）。
- **通知/日志**：通知 CRUD/分页/未读/重启持久化、级别与分类过滤、断连/恢复/完成事件、8 类 HTTP 渠道 payload 与错误分支、日志查询/清空/持久化、设置热更新通过。
- **MCP**：鉴权/开关热更新/直连一致性、协议协商、工具清单自适应（qB 32 / TR 35）、批量任务、 高危操作默认关闭、参数校验通过。
- **前端 E2E**：列表排序/搜索/筛选/选择批量/添加/详情/通知中心/渠道配置/策略/PT 9 个 tab/移动端/断连/右键菜单/快捷键/格式化工具均通过。