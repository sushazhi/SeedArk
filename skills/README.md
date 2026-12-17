# SeedArk Skills

给 AI 客户端的「怎么用这个面板」说明书。与 [MoviePilot 的 `skills/`](https://github.com/jxxghp/MoviePilot) 同一个思路：
**能力已经在 MCP 里了，缺的是一份让智能体知道自己能做什么、以及什么不许做的契约。**

## 放置方式

任选其一：

- **Claude / Qoder / Cursor 等支持 Skills 目录的客户端**：把本目录整份拷进它的 skills 目录（或在本仓库里直接指向）。
- **任意 MCP 客户端**：只要接上 SeedArk 的 `/mcp` 端点即可，本文件当作人读的提示词参考。

```json
{
  "mcpServers": {
    "seedark": {
      "url": "http://<面板地址>:8200/mcp",
      "headers": { "Authorization": "Bearer <MCP 接入令牌>" }
    }
  }
}
```

> 令牌在「设置 → 自动化 → MCP 服务」里配置；`MCP_TOKEN` 与 `API_TOKEN` 互不相干。
> 未配置令牌时 `/mcp` 不启鉴权，仅建议在回环 / 内网使用。

## 目录

| 技能 | 内容 |
|:--|:--|
| [`seedark/SKILL.md`](seedark/SKILL.md) | 总入口与任务路由、通用安全规则 |
| [`seedark-troubleshooting/SKILL.md`](seedark-troubleshooting/SKILL.md) | 下载器、Tracker、磁盘与数据源诊断 |
| [`seedark-operations/SKILL.md`](seedark-operations/SKILL.md) | 查询、分页、批量操作预览与高危操作边界 |
| [`seedark-pt-analytics/SKILL.md`](seedark-pt-analytics/SKILL.md) | 保种台账、释放日历、档案与重复内容分析 |

## 为什么值得放一份

MoviePilot 把这件事做成了交付物：它的 `skills/` 里带 `downloader-operation`、
`mediaserver-operation`、`feedback-issue` 等 16 个技能，别的智能体一条命令就能获得操作能力。
SeedArk 的 MCP 工具集已包含风险分级与高危开关。按诊断、操作、保种分析拆分后，智能体可以只加载当前任务需要的工作流，减少无关上下文并降低误操作风险。
