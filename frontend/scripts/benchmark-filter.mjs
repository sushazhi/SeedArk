import { createServer } from 'vite'
import React from 'react'
import { renderToString } from 'react-dom/server'
import { fileURLToPath } from 'node:url'
import path from 'node:path'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const iterations = Number(process.env.PERF_ITERATIONS || 20)
const sizes = [10000, 50000]
const vite = await createServer({
  configFile: path.join(root, 'vite.config.ts'),
  root,
  server: { middlewareMode: true },
  appType: 'custom',
  logLevel: 'error',
})

try {
  const { useFilter } = await vite.ssrLoadModule('/src/hooks/useFilter.ts')
  for (const size of sizes) {
    const torrents = Array.from({ length: size }, (_, i) => ({
      id: i + 1,
      name: `SeedArk benchmark torrent ${String(i).padStart(6, '0')}`,
      hashString: `hash-${i}`,
      status: i % 4 === 0 ? 6 : i % 4 === 1 ? 4 : 0,
      error: 0,
      totalSize: (i + 1) * 1024 * 1024,
      percentDone: i % 4 === 0 ? 1 : 0.5,
      rateDownload: i % 4 === 1 ? 1024 : 0,
      rateUpload: i % 4 === 0 ? 2048 : 0,
      uploadRatio: i / 100,
      secondsSeeding: i * 60,
      eta: 0,
      peersSendingToUs: i % 8,
      peersGettingFromUs: i % 5,
      uploadedEver: i * 1000,
      downloadedEver: i * 2000,
      addedDate: 1700000000 + i,
      doneDate: 0,
      trackerStats: [{ host: `tracker-${i % 100}.example`, isBackup: false }],
      labels: i % 10 === 0 ? ['keep'] : ['other'],
      downloadDir: '/downloads',
      serverName: 'benchmark',
      queuePosition: i,
      errorString: '',
      downloadLimited: false,
      downloadLimit: 0,
      fileCount: 1,
      bandwidthPriority: 0,
    }))
    const filters = {
      status: ['seeding', 'downloading'],
      labels: ['keep'],
      sites: [],
      downloadDirs: [],
      error: [],
      servers: [],
      search: '',
    }
    let output = []
    function Harness() {
      output = useFilter(torrents, filters, {}, 'name', 'asc')
      return React.createElement('span', null, String(output.length))
    }
    const samples = []
    for (let i = 0; i < iterations + 3; i++) {
      const start = performance.now()
      renderToString(React.createElement(Harness))
      const elapsed = performance.now() - start
      if (i >= 3) samples.push(elapsed)
    }
    samples.sort((a, b) => a - b)
    const at = (p) => samples[Math.min(samples.length - 1, Math.round((samples.length - 1) * p))]
    console.log(`frontend-filter size=${size} matched=${output.length} iterations=${iterations} median=${at(.5).toFixed(2)}ms p95=${at(.95).toFixed(2)}ms min=${samples[0].toFixed(2)}ms`)
  }
} finally {
  await vite.close()
}
