#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
BACKEND="$ROOT/backend"
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
OUT="${PERF_OUT:-$ROOT/perf-results/$STAMP.txt}"
COUNT="${PERF_COUNT:-5}"
BENCHTIME="${PERF_BENCHTIME:-2s}"
mkdir -p "$(dirname "$OUT")"

echo "SeedArk CLI benchmark" | tee "$OUT"
echo "commit: $(git -C "$ROOT" rev-parse --short HEAD 2>/dev/null || echo unknown)" | tee -a "$OUT"
echo "go: $(go version)" | tee -a "$OUT"
echo "host: $(uname -a)" | tee -a "$OUT"
echo "count=$COUNT benchtime=$BENCHTIME" | tee -a "$OUT"
echo | tee -a "$OUT"

cd "$BACKEND"
go test ./internal/pt ./internal/api ./internal/rpc ./internal/qbittorrent \
  -run '^$' -bench 'Benchmark(MeasuredBonusBySite|MarshalTorrentBodies|AggregateRefresh|TorrentListRefresh)$' \
  -benchmem -benchtime="$BENCHTIME" -count="$COUNT" | tee -a "$OUT"

echo | tee -a "$OUT"
echo "report: $OUT"
