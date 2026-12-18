#!/usr/bin/env bash
set -euo pipefail

BASELINE_DIR="${1:-baseline}"
OPTIMIZED_DIR="${2:-optimized}"
REPORT="${3:-performance.txt}"
DURATION="${PERF_LOAD_DURATION:-20s}"
CONCURRENCY="${PERF_LOAD_CONCURRENCY:-25}"
SEED_COUNT="${PERF_SEED_COUNT:-1000}"
PERF_BIN="${PERF_BIN:-./optimized/seedark-perf}"
MOCK_BIN="${MOCK_BIN:-./optimized/seedark-trmock}"

active_pids=()
load_failures=0
cleanup() {
  for pid in "${active_pids[@]:-}"; do
    kill "$pid" 2>/dev/null || true
  done
  for pid in "${active_pids[@]:-}"; do
    wait "$pid" 2>/dev/null || true
  done
}
trap cleanup EXIT

build_version() {
  local dir="$1"
  echo "Building frontend and server: $dir"
  (cd "$dir/frontend" && pnpm run build)
  mkdir -p "$dir/backend/web/dist"
  rm -rf "$dir/backend/web/dist/"*
  cp -a "$dir/frontend/dist/." "$dir/backend/web/dist/"
  (cd "$dir/backend" && go build -o ../seedark-server ./cmd/server)
}

sample_process() {
  local pid="$1"
  local output="$2"
  local hz page_size prev_ticks prev_time ticks rss_pages now
  hz=$(getconf CLK_TCK)
  page_size=$(getconf PAGESIZE)
  read -r prev_ticks rss_pages < <(awk '{print $14 + $15, $24}' "/proc/$pid/stat")
  prev_time=$(date +%s%N)
  : > "$output"
  while kill -0 "$pid" 2>/dev/null; do
    sleep 1
    [[ -r "/proc/$pid/stat" ]] || break
    read -r ticks rss_pages < <(awk '{print $14 + $15, $24}' "/proc/$pid/stat")
    now=$(date +%s%N)
    awk -v delta_ticks="$((ticks - prev_ticks))" -v hz="$hz" \
      -v delta_ns="$((now - prev_time))" -v pages="$rss_pages" \
      -v page_size="$page_size" 'BEGIN {
        cpu = delta_ns > 0 ? (delta_ticks / hz) / (delta_ns / 1000000000) * 100 : 0
        rss = pages * page_size / 1024
        printf "%.2f %.0f\n", cpu, rss
      }' >> "$output"
    prev_ticks="$ticks"
    prev_time="$now"
  done
}

resource_summary() {
  local label="$1"
  local samples="$2"
  awk -v label="$label" '
    NF >= 2 {
      cpu += $1; rss += $2; n++
      if ($1 > maxcpu) maxcpu = $1
      if ($2 > maxrss) maxrss = $2
    }
    END {
      if (!n) {
        printf "resource version=%s samples=0 unavailable\n", label
        exit 1
      }
      printf "resource version=%s avg_cpu_pct=%.2f max_cpu_pct=%.2f avg_rss_kb=%.0f max_rss_kb=%.0f samples=%d\n",
        label, cpu/n, maxcpu, rss/n, maxrss, n
    }
  ' "$samples" | tee -a "$REPORT"
}

run_version() {
  local label="$1"
  local dir="$2"
  local app_port="$3"
  local mock_port="$4"
  local data_dir="$PWD/.perf-data-$label"
  local log_file="$PWD/.perf-$label.log"
  local sample_file="$PWD/.perf-$label-resources.txt"
  local version_failures=0

  rm -rf "$data_dir"
  mkdir -p "$data_dir"

  "$MOCK_BIN" -addr "127.0.0.1:$mock_port" -seed "$SEED_COUNT" -tick 1s > "$PWD/.perf-$label-mock.log" 2>&1 &
  local mock_pid=$!
  active_pids+=("$mock_pid")

  local server_bin="$PWD/$dir/seedark-server"
  (
    cd "$dir/backend"
    SA_TYPE=transmission \
    SA_URL="http://127.0.0.1:$mock_port/transmission/rpc" \
    SERVER_HOST=127.0.0.1 \
    SERVER_PORT="$app_port" \
    API_TOKEN="" \
    SA_DATA_DIR="$data_dir" \
    POLL_INTERVAL=1s \
    LOG_LEVEL=error \
    exec "$server_bin"
  ) > "$log_file" 2>&1 &
  local server_pid=$!
  active_pids+=("$server_pid")

  local ready=0
  for _ in $(seq 1 60); do
    if curl --silent --show-error --fail "http://127.0.0.1:$app_port/api/torrents" >/dev/null 2>&1; then
      ready=1
      break
    fi
    if ! kill -0 "$server_pid" 2>/dev/null; then
      cat "$log_file"
      echo "SeedArk $label server exited before becoming ready" >&2
      return 1
    fi
    sleep 1
  done
  if [[ "$ready" != "1" ]]; then
    cat "$log_file"
    echo "SeedArk $label server did not become ready" >&2
    return 1
  fi

  sample_process "$server_pid" "$sample_file" &
  local sampler_pid=$!
  active_pids+=("$sampler_pid")

  echo "=== $label HTTP SERVICE LOAD ===" | tee -a "$REPORT"
  local http_output
  if http_output=$("$PERF_BIN" -mode http -url "http://127.0.0.1:$app_port/api/torrents" \
    -concurrency "$CONCURRENCY" -duration "$DURATION" 2>&1); then
    printf '%s\n' "$http_output" | tee -a "$REPORT"
    if ! grep -Eq 'operations=[1-9][0-9]* errors=0' <<<"$http_output"; then
      echo "HTTP load produced no successful requests or reported errors" | tee -a "$REPORT"
      load_failures=$((load_failures + 1))
      version_failures=$((version_failures + 1))
    fi
  else
    printf '%s\n' "$http_output" | tee -a "$REPORT"
    load_failures=$((load_failures + 1))
    version_failures=$((version_failures + 1))
  fi

  echo "=== $label WEBSOCKET SERVICE LOAD ===" | tee -a "$REPORT"
  local ws_output
  if ws_output=$("$PERF_BIN" -mode ws -url "ws://127.0.0.1:$app_port/ws" \
    -concurrency "$CONCURRENCY" -duration "$DURATION" 2>&1); then
    printf '%s\n' "$ws_output" | tee -a "$REPORT"
    if ! grep -Eq 'messages=[1-9][0-9]* connections=[1-9][0-9]*' <<<"$ws_output"; then
      echo "WebSocket load did not receive any messages or establish connections" | tee -a "$REPORT"
      load_failures=$((load_failures + 1))
      version_failures=$((version_failures + 1))
    fi
  else
    printf '%s\n' "$ws_output" | tee -a "$REPORT"
    load_failures=$((load_failures + 1))
    version_failures=$((version_failures + 1))
  fi

  kill "$sampler_pid" 2>/dev/null || true
  wait "$sampler_pid" 2>/dev/null || true
  resource_summary "$label" "$sample_file"
  if (( version_failures > 0 )); then
    echo "=== $label SERVER LOG (LOAD ERRORS) ===" | tee -a "$REPORT"
    cat "$log_file" | tee -a "$REPORT"
    echo "=== $label MOCK LOG (LOAD ERRORS) ===" | tee -a "$REPORT"
    cat "$PWD/.perf-$label-mock.log" | tee -a "$REPORT"
  fi

  kill "$server_pid" "$mock_pid" 2>/dev/null || true
  wait "$server_pid" "$mock_pid" 2>/dev/null || true
  active_pids=()
}

echo "=== LOCAL SERVICE LOAD TEST CONFIG ===" | tee -a "$REPORT"
echo "duration=$DURATION concurrency=$CONCURRENCY mock_seed_count=$SEED_COUNT repetitions=${PERF_LOAD_REPETITIONS:-3}" | tee -a "$REPORT"

build_version "$BASELINE_DIR"
build_version "$OPTIMIZED_DIR"

REPETITIONS="${PERF_LOAD_REPETITIONS:-3}"
if ! [[ "$REPETITIONS" =~ ^[1-9][0-9]*$ ]]; then
  echo "PERF_LOAD_REPETITIONS must be a positive integer" >&2
  exit 2
fi

for round in $(seq 1 "$REPETITIONS"); do
  echo "=== MATCHED LOAD ROUND $round/$REPETITIONS ===" | tee -a "$REPORT"
  if (( round % 2 == 1 )); then
    echo "order=baseline_then_optimized" | tee -a "$REPORT"
    run_version baseline "$BASELINE_DIR" 18201 19201
    run_version optimized "$OPTIMIZED_DIR" 18202 19202
  else
    echo "order=optimized_then_baseline" | tee -a "$REPORT"
    run_version optimized "$OPTIMIZED_DIR" 18202 19202
    run_version baseline "$BASELINE_DIR" 18201 19201
  fi
done

grep -q '^=== baseline HTTP SERVICE LOAD ===$' "$REPORT"
grep -q '^=== optimized HTTP SERVICE LOAD ===$' "$REPORT"
grep -q '^=== baseline WEBSOCKET SERVICE LOAD ===$' "$REPORT"
grep -q '^=== optimized WEBSOCKET SERVICE LOAD ===$' "$REPORT"
grep -q '^resource version=baseline ' "$REPORT"
grep -q '^resource version=optimized ' "$REPORT"
if (( load_failures > 0 )); then
  echo "load_test_failures=$load_failures" | tee -a "$REPORT"
  exit 1
fi
