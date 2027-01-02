#!/usr/bin/env python3
"""检查平台专属代码是否越过适配层污染通用核心。

SeedArk 同时发行 fnOS 与 Docker/Web 版本：
- fnOS SDK / TRIM_* / 目录授权等逻辑只能出现在前端 platform/fnos* 适配层；
- 后端 fnOS 路由/能力只能出现在 internal/platform/fnos 中，由 Platform.RegisterRoutes 挂载。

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
    # 具体应用包名/仓库属于打包渠道信息，不得写进通用界面或文案
    re.compile(r"fnos-transmission"),
]

BACKEND_PATTERNS = [
    re.compile(r"internal/platform/fnos"),
    re.compile(r"trim\.file\."),
    re.compile(r"fnos-transmission"),
]


def rel(path: Path) -> str:
    return path.relative_to(ROOT).as_posix()


def scan(base: Path, suffixes: tuple[str, ...], patterns: list[re.Pattern[str]], allow) -> list[str]:
    hits: list[str] = []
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
                    hits.append(f"{r}:{lineno}: 命中平台专属标记 {pat.pattern!r}: {line.strip()[:140]}")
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
            ROOT / "backend",
            (".go",),
            BACKEND_PATTERNS,
            # fnOS 适配层自身，以及 main.go 中用于注册平台的空导入。
            lambda r: r.startswith("backend/internal/platform/fnos/")
            or r == "backend/internal/platform/fnos.go"
            or r == "backend/cmd/server/main.go",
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