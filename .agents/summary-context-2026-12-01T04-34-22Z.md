# Context Summary — 2026-12-01T04:34:22Z

## 最终状态
- 分支 `feat/ui-rewrite-v1-safeline`，在已有 UI 重写与后续 Docker/部署提交之上继续。
- 本会话仅补概览页数据能力：地理图范围、UV、QPS 桶宽/动图；没有数据库结构变更。
- 工作区仍保留用户既有 `AGENT.md` 修改与未跟踪 `RECOVER-WORKSPACE.md`，不要提交/还原。

## 本会话完成
- 地理图：
  - `/api/geo?days=` 从 1..7 扩到 1..30；响应新增 `retention_days`。
  - 面板增加 24h / 7d / 30d 分段按钮；切换时重新请求并丢弃过期响应。
  - 当 days > retention_days 时，图例显示“原始日志仅保留 N 天”；默认保留 7 天，需要 30 天历史时提高
    `STATS_RAW_RETENTION_DAYS`（最大 90）。
  - 地图仍是按国家聚合的请求访问数量；排行条、tooltip 与底部汇总均使用请求数。
- UV：
  - `/api/summary` 新增 `uv_today`，SQL 为 `count(DISTINCT (remote_addr, COALESCE(headers->>'user-agent','')))`。
  - 概览第一张双列指标卡改为“请求次数 / 独立访客(UV)”，UV 下方以 hint 显示独立 IP。
- QPS：
  - `/api/qps` 从 5 秒桶改为 10 秒桶（requests / 10）。
  - QpsPanel 改为最近 5 分钟 30 个槽位，10 秒轮询一次；QpsChart 使用更宽柱
    （barCategoryGap 28%、barMaxWidth 10）和更新动画。
  - QPS 标题徽标加入 `QpsLiveIcon.vue`：4 根柱循环缩放的内联 SVG 动画，无新增依赖。
  - SafeLine 调研：其 QPS 标题旁是 14px Lottie 动画（`assets/animated-svg-DA1mKWt1.js`，
    导出 X = analytics-solid 等），不是独立 SVG；本项目未引入 245KB Lottie 运行时不搬运
    GPLv3 资源，改为同视觉的轻量 SVG。临时调研文件在 `.tools/tmp/chaitin/`，不提交。

## 验证
- 前端：`pnpm format:check`、`lint:check`、`build` 通过。
- 后端：`cargo fmt --all -- --check`、`cargo clippy -p dashboard --all-targets --locked -D warnings`、
  `cargo test -p dashboard --locked` 27/27 通过。
- SQL：用 `.tools/pq.py` 连接 beta PostgreSQL 实测 UV、10 秒 QPS、30 天 geo 查询语法均通过。
- Playwright（生产 `vite preview` + mock API）：
  - 深/浅色 24h 与 30d、移动端 390、英文 768/1024/1920 截图；
  - 30d 请求确认 `/api/geo?days=30`，按钮 active 状态正确，底部保留期提示出现；
  - QPS 图标两帧 computed transform 不同（动画运行）；UV hint 正确；
  - 无横向溢出/运行时错误（仅登录 mock 401 控制台记录）。
- 截图：`.tools/tmp/final-ui/`、`.tools/tmp/locale-check/`。

## Gotchas
- 30d 地图仍扫描 raw logs，未新增 country 日聚合表；覆盖范围严格受 `STATS_RAW_RETENTION_DAYS` 限制。
- QPS 前后端桶宽必须同时发布（10s）；只升级一侧会错位。
- `GeoSummary.retention_days` 为新增字段；旧后端前端会以 0 处理，不显示保留期提示。
