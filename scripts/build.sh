#!/usr/bin/env sh
# 构建前端产物并编译 Rust 后端（frontend/dist 在编译期由 include_dir! 内嵌）。
# 用法：scripts/build.sh [额外 cargo build 参数]
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)

# 1. 前端静态产物
cd "$ROOT/frontend"
if [ ! -d node_modules ]; then
    pnpm install
fi
pnpm build

# 2. Rust 后端（内嵌上一步生成的 dist）
cd "$ROOT"
cargo build --release "$@"
