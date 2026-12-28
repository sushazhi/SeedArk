#!/usr/bin/env python3
"""检查平台专属代码是否越过适配层污染通用核心。

SeedArk 同时发行 fnOS 与 Docker/Web 版本：
- fnOS SDK / TRIM_* / 目录授权等逻辑只能出现在前端 platform/fnos* 适配层；
- 后端 fnOS 路由/能力只能出现在 src/platform/fnos 中，由 Platform::register_routes 挂载。

CI 与本地均可直接运行：python3 scripts/check_platform_boundaries.py
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

FRONTEND_PATTERNS = [
    re.compile(r"@trimjs/web-app"),
    re.compile(r"authorize(?:User|Shared)File"),
    re.compile(r"\bTrimApp\b"),
    re.compile(r"\bTRIM_[A-Z0-9_]+\b"),
]

BACKEND_PATTERNS = [
    # 开放 API 网关端点（trim.file.convertPath）与默认 socket 路径
    re.compile(r"trim\.file\."),
    re.compile(r"trim_open_gateway"),
    # 开放 API 鉴权/套接字环境变量（TRIM_APPDEST 属通用平台探测变量，不在此列）
    re.compile(r"\bTRIM_APPNAME\b"),
    re.compile(r"\bTRIM_APP_NAME\b"),
    re.compile(r"\bTRIM_API_TOKEN\b"),
    re.compile(r"\bTRIM_API_SOCKET\b"),
    # 前端 SDK 类名与宿主授权方法（后端理论上不应引用，留作兜底）
    re.compile(r"\bTrimApp\b"),
    re.compile(r"authorize(?:User|Shared)File"),
    # fnOS 适配层模块引用（platform::fnos / platform/fnos）
    re.compile(r"platform::fnos"),
    re.compile(r"platform/fnos"),
]


def rel(path: Path) -> str:
    return path.relative_to(ROOT).as_posix()


def scan(
    base: Path,
    suffixes: tuple[str, ...],
    patterns: list[re.Pattern[str]],
    allow,
) -> list[str]:
    hits: list[str] = []
    if not base.is_dir():
        return hits
    for path in sorted(base.rglob("*")):
        if not path.is_file() or path.suffix not in suffixes:
            continue
        r = rel(path)
        if allow(r):
            continue
        text = path.read_text(encoding="utf-8", errors="ignore")
        for lineno, line in enumerate(text.splitlines(), 1):
            for pat in patterns:
                if pat.search(line):
                    hits.append(
                        f"{r}:{lineno}: 命中平台专属标记 {pat.pattern!r}: {line.strip()[:140]}"
                    )
    return hits


def main() -> int:
    violations: list[str] = []

    violations.extend(
        scan(
            ROOT / "frontend" / "src",
            (".ts", ".tsx", ".js", ".jsx"),
            FRONTEND_PATTERNS,
            # fnOS 平台适配层本身可以引用宿主 SDK；其他通用代码一律不行。
            lambda r: r.startswith("frontend/src/platform/fnos"),
        )
    )
    violations.extend(
        scan(
            ROOT / "src",
            (".rs",),
            BACKEND_PATTERNS,
            # fnOS 适配层自身；以及 main/server 中用于注册平台的装配入口（等价 Go main.go 空导入）。
            lambda r: r.startswith("src/platform/fnos/")
            or r == "src/server/mod.rs",
        )
    )

    if violations:
        print("平台边界检查失败：以下通用代码混入了 fnOS 专属实现，请移到平台适配层。\n")
        print("\n".join(violations))
        return 1
    print("平台边界检查通过：通用前后端未发现 fnOS 专属实现。")
    return 0


if __name__ == "__main__":
    sys.exit(main())
