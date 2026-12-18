#!/usr/bin/env bash
# 定期检查 qBittorrent / Transmission 上游是否发布了高于当前适配基线的新版本。
# 用法：
#   bash scripts/check-upstream-compat.sh
# 在 GitHub Actions 中运行时会自动写入 job summary，并创建去重的跟踪 issue。
set -euo pipefail

# 适配基线：升级 qbmock / trmock 对齐版本时同步更新这两个值。
QB_BASELINE="${QB_BASELINE:-5.3.1}"
TR_BASELINE="${TR_BASELINE:-4.1.5}"

api_get() {
  local token="${GITHUB_TOKEN:-${GH_TOKEN:-}}"
  if [ -n "$token" ]; then
    curl -fsSL \
      -H "Accept: application/vnd.github+json" \
      -H "User-Agent: seedark-upstream-compat-check" \
      -H "Authorization: Bearer $token" \
      "$1"
  else
    curl -fsSL \
      -H "Accept: application/vnd.github+json" \
      -H "User-Agent: seedark-upstream-compat-check" \
      "$1"
  fi
}

latest_release_tag() {
  local repo="$1"
  api_get "https://api.github.com/repos/${repo}/releases/latest" |
    python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("tag_name") or "")'
}

normalize_version() {
  local v="$1"
  v="${v#v}"
  v="${v#release-}"
  v="${v#transmission-}"
  printf '%s' "$v"
}

is_newer() {
  local candidate="$1" baseline="$2"
  [ "$candidate" != "$baseline" ] || return 1
  [ "$(printf '%s\n%s\n' "$baseline" "$candidate" | sort -V | tail -n1)" = "$candidate" ]
}

SUMMARY_FILE="${GITHUB_STEP_SUMMARY:-}"
drift=0
check_failed=0
qb_latest="unknown"
tr_latest="unknown"

check_project() {
  local name="$1" repo="$2" baseline="$3" latest_var="$4"
  local tag latest
  if ! tag="$(latest_release_tag "$repo" 2>/dev/null)"; then
    echo "::warning::${name}: 无法查询 ${repo} 的最新 release（可能是网络或 API 限流）"
    check_failed=1
    return
  fi
  latest="$(normalize_version "$tag")"
  if [ -z "$latest" ]; then
    echo "::warning::${name}: ${repo} 最新 release 缺少 tag"
    check_failed=1
    return
  fi
  printf -v "$latest_var" '%s' "$latest"
  if [ "$latest" = "$baseline" ]; then
    echo "✅ ${name}: ${latest}（与 mock 适配基线一致）"
  elif is_newer "$latest" "$baseline"; then
    echo "::warning title=${name} 上游新版本::上游 ${name} 已发布 ${latest}，当前 mock 适配基线为 ${baseline}"
    drift=1
  else
    echo "ℹ️ ${name}: 上游最新 release 为 ${latest}，低于适配基线 ${baseline}（预发布/回退版本，仅记录）"
  fi
}

check_project "qBittorrent" "qbittorrent/qBittorrent" "$QB_BASELINE" "qb_latest"
check_project "Transmission" "transmission/transmission" "$TR_BASELINE" "tr_latest"

if [ -n "$SUMMARY_FILE" ]; then
  {
    echo "## 上游兼容性检查"
    echo
    echo "| 项目 | 上游最新 release | 当前适配基线 | 状态 |"
    echo "| --- | --- | --- | --- |"
    echo "| qBittorrent | ${qb_latest} | ${QB_BASELINE} | $([ "$qb_latest" = "$QB_BASELINE" ] && echo 一致 || echo 需检查) |"
    echo "| Transmission | ${tr_latest} | ${TR_BASELINE} | $([ "$tr_latest" = "$TR_BASELINE" ] && echo 一致 || echo 需检查) |"
  } >>"$SUMMARY_FILE"
fi

if [ "$check_failed" -ne 0 ] && [ "$drift" -eq 0 ]; then
  echo "上游版本查询失败，本次未完成检查。" >&2
  exit 1
fi

if [ "$drift" -eq 0 ]; then
  echo "上游版本与适配基线一致。"
  exit 0
fi

body="检测到上游发布了高于当前 mock 适配基线的版本：

- qBittorrent：上游最新 \`${qb_latest}\` / 适配基线 \`${QB_BASELINE}\`
- Transmission：上游最新 \`${tr_latest}\` / 适配基线 \`${TR_BASELINE}\`

请按以下步骤完成适配性检查：

1. 查看上游 release notes 的 WebAPI / RPC 变更，重点核对必填参数、端点改名与响应字段。
2. 下载对应版本源码，核对 \`backend/internal/qbittorrent\`、\`backend/internal/rpc\` 实际调用的端点与参数。
3. 更新 \`qbmock\` / \`trmock\` 对齐新版本并补契约测试，运行适配器测试：
   \`cd backend && go test ./internal/qbittorrent/... ./internal/qbmock/... ./internal/rpc/... ./cmd/trmock/...\`
4. 更新 \`scripts/check-upstream-compat.sh\` 中的基线版本与 README 中的 mock 对齐版本。"

title="上游兼容检查：qBittorrent ${qb_latest} / Transmission ${tr_latest}"

if [ -n "${GH_TOKEN:-}" ] && command -v gh >/dev/null 2>&1; then
  existing="$(gh issue list --state open --search "${title} in:title" --json number --jq '.[0].number // empty' 2>/dev/null || true)"
  if [ -z "$existing" ]; then
    gh issue create --title "$title" --body "$body" >/dev/null && echo "已创建跟踪 issue：${title}" || echo "::warning::创建跟踪 issue 失败，请手动查看本次工作流日志"
  else
    echo "已存在跟踪 issue #${existing}，跳过重复创建。"
  fi
fi

echo "存在上游新版本，需要检查适配性。" >&2
exit 1