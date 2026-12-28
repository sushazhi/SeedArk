# syntax=docker/dockerfile:1
# SeedArk Rust 版多阶段构建：前端（Node + pnpm）→ 后端（Rust，内嵌前端产物）→ 最小运行镜像
# 支持 linux/amd64、linux/arm64（由 buildx 按目标平台原生/模拟编译）。
#
# 构建：docker build -t seedark .
# 运行：docker run -d -p 8200:8200 -e API_TOKEN=xxx -e SA_URL=http://host:9091/transmission/rpc seedark

# ---------- 1. 构建前端 ----------
FROM node:24-alpine AS web
WORKDIR /src

# pnpm 12（与仓库 pnpm-workspace.yaml 的 allowBuilds 配置一致，需要 pnpm 11+）
RUN corepack enable && corepack prepare pnpm@12 --activate

# 先只复制清单文件，依赖未变动时可命中缓存层
COPY frontend/package.json frontend/pnpm-lock.yaml frontend/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile

COPY frontend/ ./
RUN pnpm build

# ---------- 2. 编译 Rust 后端（include_dir! 内嵌 frontend/dist） ----------
FROM rust:1-bookworm AS server
WORKDIR /src

ARG TARGETARCH
# 复制源码与编译期配置；frontend/dist 在编译前由上一阶段产物覆盖
COPY Cargo.toml Cargo.lock ./
COPY .cargo ./.cargo
COPY src ./src
COPY tests ./tests
COPY --from=web /src/dist ./frontend/dist

RUN --mount=type=cache,target=/usr/local/cargo/registry,id=cargo-registry-${TARGETARCH} \
    --mount=type=cache,target=/src/target,id=cargo-target-${TARGETARCH} \
    cargo build --release --locked --bin seedark --bin trmock --bin qbmock \
    && mkdir -p /out \
    && cp target/release/seedark /out/seedark

# ---------- 3. 运行镜像 ----------
# Rust 使用 glibc 动态链接（rustls 不依赖 OpenSSL），因此运行基础镜像用 debian slim 而非 alpine
FROM debian:bookworm-slim
LABEL org.opencontainers.image.title="seedark" \
      org.opencontainers.image.description="现代化下载器 Web 管理面板（Rust + React，专为 fnOS 设计）" \
      org.opencontainers.image.source="https://github.com/sushazhi/SeedArk" \
      org.opencontainers.image.licenses="MIT"

# ca-certificates：访问 https 形式的 RPC / GitHub Release / GeoIP 下载需要
# tzdata：允许通过 -e TZ=Asia/Shanghai 得到本地时区日志
# wget：仅用于 HEALTHCHECK
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tzdata wget \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -g 10001 app \
    && useradd -u 10001 -g app -M -s /usr/sbin/nologin app \
    && mkdir -p /data && chown -R app:app /data

COPY --from=server /out/seedark /usr/local/bin/seedark

# 容器内必须监听 0.0.0.0；非回环地址 + 未设置 API_TOKEN 时服务会拒绝启动并给出提示
ENV SERVER_HOST=0.0.0.0 \
    SERVER_PORT=8200 \
    SA_DATA_DIR=/data

USER app
WORKDIR /app
VOLUME ["/data"]
EXPOSE 8200

# 首页属于静态资源，不受 API_TOKEN 鉴权影响，可直接作为健康检查端点
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
  CMD wget -q -O /dev/null http://127.0.0.1:8200/ || exit 1

ENTRYPOINT ["/usr/local/bin/seedark"]