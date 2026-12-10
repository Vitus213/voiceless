# Proposal

## Why

控制台目前只有历史列表和全库三项合计（记录数、字数、时长），没有按天的统计，也不显示手动打字。用户想知道今天和本周输入了多少、语音占多少、连续用了几天，只能依靠独立的桌面窗口或顶栏面板。旧控制台上的总览仪表盘随旧界面一起被替换，这些能力需要在现行控制台里重新提供。

## What Changes

- 新增 `GET /api/stats`：按请求的时区和天数返回每日识别次数、字数、时长，连续使用天数、活跃天数，以及按识别后端和模式的次数；同时返回输入法桥接记录的每日手动打字统计。
- 历史存储增加按日聚合查询。查询属于核心代码，不依赖控制台。
- 控制台新增「总览」页：今日（语音、手动、语音占比）、近 7 天（与上周对比）、连续天数、累计；活跃度热力图（90 天、半年、全年）；14 天趋势；识别后端占比；最近听写（可复制）。
- 「总览」进入导航栏，位于「听写」之前。首次访问的默认页面保持不变。
- `docs/console-api.md` 增加该端点。

## Capabilities

### New Capabilities

- `usage-statistics`: 语音听写与手动打字的按日统计，以及这些统计在控制台总览页的呈现。

### Modified Capabilities

无。导航栏多一个入口不改变 `web-console` 现有的要求。

## Impact

- Rust：`rust/src/history.rs`（按日聚合与连续天数）、`rust/src/console/`（新端点及其处理函数）、`rust/tests/console.rs`。
- 读取 `$XDG_DATA_HOME/voiceless/typing_stats.json`。该文件由输入法桥接写入，只含按天的聚合计数，不含输入内容。
- 前端：`frontend/src/overview.ts`、`frontend/src/main.ts`、`frontend/src/strings.en.json`、`frontend/src/style.css`、`frontend/e2e/overview.spec.ts`。
- 没有破坏性变更。新端点受现有的回环 `Host` 校验和令牌校验保护，并可在没有守护进程的 `voiceless history serve` 下使用。
