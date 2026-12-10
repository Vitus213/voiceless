# Tasks

## 1. 按日统计（核心）

- [x] 1.1 先为 `HistoryStore::daily_stats` 写失败的单元测试（空库、按日聚合、时区偏移、连续天数与中断、今天或昨天的规则），确认失败后实现，测试通过
- [x] 1.2 先为手动打字文件的解析写失败的单元测试（文件缺失、格式错误、分项求和），确认失败后实现，测试通过

## 2. 统计端点

- [x] 2.1 在 `rust/tests/console.rs` 先写失败的测试（`GET /api/stats` 的字段、范围回显、缺令牌 403、空库），再注册路由并实现处理函数，测试通过
- [x] 2.2 在 `docs/console-api.md` 增加该端点并注明时区口径，核对文档与实现一致

## 3. 总览页

- [x] 3.1 实现 `frontend/src/overview.ts` 并注册到导航，补齐英文词条，`npm --prefix frontend run build` 通过
- [x] 3.2 先写 `frontend/e2e/overview.spec.ts`（写入种子历史后断言标题、导航当前项、统计卡、热力图格数、复制最近听写），确认实现前失败，实现后通过
- [x] 3.3 在端到端测试里断言 390 CSS 像素宽时没有横向滚动，热力图格子可以聚焦且有可访问名称

## 4. 文档与验证

- [x] 4.1 更新 `CHANGELOG.md`，以及 `docs/architecture.md` 和中文版的控制台一节
- [x] 4.2 `just lint`、`just test`、`just e2e` 全部通过
