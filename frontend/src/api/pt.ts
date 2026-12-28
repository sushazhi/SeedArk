import { client, request } from './client'
import type {
  PTActivity,
  PTCalendar,
  PTContract,
  PTContractRequest,
  PTEviction,
  PTExam,
  PTExams,
  PTFarmReport,
  PTLedger,
  PTLone,
  PTMatrix,
  PTMPSourceConfig,
  PTMPSourceStatus,
  PTMPSyncResult,
  PTOverview,
  PTSettings,
  PTSiteProfile,
  PTSiteRegistry,
  PTSitesResponse,
  PTSnapshot,
  PTSnapshots,
  PTVaultDetail,
  PTVaultList,
  PTVaultReviveResult,
} from '@/types/pt'

// PT 中心接口。除种子文件下载（二进制 blob）外都走统一 ApiResponse 解包。
export const ptApi = {
  overview: () => request<PTOverview>(client.get('/pt/overview')),
  ledger: () => request<PTLedger>(client.get('/pt/ledger')),
  calendar: (month?: string) => request<PTCalendar>(client.get('/pt/calendar', { params: month ? { month } : {} })),
  vault: (q?: string) => request<PTVaultList>(client.get('/pt/vault', { params: q ? { q } : {} })),
  vaultDetail: (id: string) => request<PTVaultDetail>(client.get(`/pt/vault/${encodeURIComponent(id)}`)),
  vaultRevive: (id: string) => request<PTVaultReviveResult>(client.post(`/pt/vault/${encodeURIComponent(id)}/revive`)),
  vaultRemove: (id: string) => request<{ deleted: boolean }>(client.delete(`/pt/vault/${encodeURIComponent(id)}`)),
  // 留档种子的二进制下载：必须走 axios 才能带上鉴权头，不能用 <a href>
  vaultTorrent: async (id: string) => {
    const resp = await client.get(`/pt/vault/${encodeURIComponent(id)}/file`, { responseType: 'blob' })
    return resp.data as Blob
  },
  matrix: () => request<PTMatrix>(client.get('/pt/matrix')),
  sites: () => request<PTSitesResponse>(client.get('/pt/sites')),
  saveSite: (profile: PTSiteProfile) => request<PTSiteProfile>(client.post('/pt/sites', profile)),
  deleteSite: (id: string) => request<{ deleted: boolean }>(client.delete(`/pt/sites/${encodeURIComponent(id)}`)),
  seedSites: () => request<{ created: number }>(client.post('/pt/sites/seed')),
  // 站点对照表（tracker 主机 ↔ 站点）：读一份归属关系，绑定只写站点规则的 Trackers 清单
  siteRegistry: () => request<PTSiteRegistry>(client.get('/pt/sites/registry')),
  bindTracker: (site: string, host: string) =>
    request<PTSiteProfile>(client.post('/pt/sites/trackers/bind', { site, host })),
  unbindTracker: (site: string, host: string) =>
    request<PTSiteProfile>(client.post('/pt/sites/trackers/unbind', { site, host })),
  sample: () => request<{ sampled: boolean; count: number }>(client.post('/pt/sample')),
  // 保种契约：只写「承诺」，不触发暂停/删除
  setContract: (body: PTContractRequest) => request<PTContract>(client.post('/pt/contract', body)),
  deleteContract: (hash: string) => request<{ deleted: boolean }>(client.delete(`/pt/contract/${encodeURIComponent(hash)}`)),

  // —— v3：全部只输出建议或记录用户录入，没有任何一条会删种 ——
  eviction: (freeGb?: number, limit?: number) =>
    request<PTEviction>(
      client.get('/pt/eviction', {
        params: { ...(freeGb ? { freeGb } : {}), ...(limit ? { limit } : {}) },
      }),
    ),
  activity: () => request<PTActivity>(client.get('/pt/activity')),
  lone: () => request<PTLone>(client.get('/pt/lone')),
  snapshots: () => request<PTSnapshots>(client.get('/pt/snapshots')),
  addSnapshot: (body: Partial<PTSnapshot> & { site: string }) => request<PTSnapshot>(client.post('/pt/snapshots', body)),
  updateSnapshot: (id: string, body: Partial<PTSnapshot> & { site: string }) =>
    request<PTSnapshot>(client.put(`/pt/snapshots/id/${encodeURIComponent(id)}`, body)),
  deleteSnapshot: (id: string) => request<{ deleted: boolean }>(client.delete(`/pt/snapshots/id/${encodeURIComponent(id)}`)),
  clearSiteSnapshots: (site: string) =>
    request<{ deleted: boolean }>(client.delete(`/pt/snapshots/site/${encodeURIComponent(site)}`)),
  importSnapshots: (items: PTSnapshot[]) =>
    request<{ imported: number }>(client.post('/pt/snapshots/import', { items })),
  // 站点刷流看板：按站点 × 自然日的实测上传/下载增量。range 为闭区间，优先后端校验。
  farmTraffic: (days?: number, range?: { from: string; to: string }) =>
    request<PTFarmReport>(
      client.get('/pt/traffic/sites', {
        params: { ...(days ? { days } : {}), ...(range?.from && range?.to ? { from: range.from, to: range.to } : {}) },
      }),
    ),
  exams: () => request<PTExams>(client.get('/pt/exams')),
  saveExam: (body: PTExam) => request<PTExam>(client.post('/pt/exams', body)),
  deleteExam: (site: string) => request<{ deleted: boolean }>(client.delete(`/pt/exams/${encodeURIComponent(site)}`)),
  settings: () => request<PTSettings>(client.get('/pt/settings')),
  saveSettings: (body: PTSettings) => request<PTSettings>(client.post('/pt/settings', body)),
  // 数据源（MoviePilot）：只读拉取站点侧账号数值 → 写快照（source=auto）
  mpSource: () => request<PTMPSourceStatus>(client.get('/pt/source')),
  saveMPSource: (body: PTMPSourceConfig) => request<PTMPSourceStatus>(client.post('/pt/source', body)),
  syncMPSource: () => request<PTMPSyncResult>(client.post('/pt/source/sync')),
}