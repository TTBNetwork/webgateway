# Context Summary — 2026-12-03T14:56:17Z

## 当前状态
- 原分支 `feat/ui-rewrite-v1-safeline` 被外部切换；当前从 `master`（abca652）新建
  `feat/dashboard-map-qps-site`，正在提交本轮概览/站点改动。
- 仓库已重组：changelog 为 `CHANGELOG.md`，部署文档为 `docs/deployment.md`；
  旧路径 `changelog.md` / `deployment.md` 不存在。
- 工作区遗留 `AGENT.md` 修改和未跟踪 `RECOVER-WORKSPACE.md`？当前 master 工作区仅本分支改动；
  不要提交与本功能无关的文件。

## 本轮完成
- 地理图：世界/中国切换；中国地图按 GeoLite2 省级 subdivisions 聚合（港澳台单列）；
  `public/echarts/china.js` 取自 python-openbmclapi（MIT，基于 Apache ECharts 地图），
  NOTICE 已记录；来源排行改为地图右侧静态面板，窄屏排到地图下方。
- 概览筛选栏：站点范围（全局/仅存在站点/单独站点）+ 时间范围（24h/7d/30d）；
  用 `SelectField` 放在页面顶部右侧。筛选状态传给 summary、geo、qps。
- 后端过滤：`SummaryQuery` 增加 `days` / `website_id` / `only_sites`；
  `/api/summary` 改为滚动时间窗并返回 `ip_traffic` / `retention_days`；
  `/api/geo`、`/api/qps` 同样支持站点过滤。
- 趋势图：原 24h 请求流量图改为“独立 IP 请求数”（24h 按小时，7d/30d 按天，
  `count(DISTINCT remote_addr)`）。
- 站点卡片：SafeLine 版式，左侧图标/反向代理标签/今日请求/今日流量，右侧标题/详情/更多菜单/
  域名/端口/缓存/健康检查/后端标签。`/api/websites` 增加 `today_requests` / `today_traffic`。
  v2 无 WAF 拦截数据，使用今日流量，不伪造拦截/CC/BOT/攻击。
- QPS：SVG renderer；柱状配置对齐 python-openbmclapi：
  `barGap:'0'`、`barMinHeight:4`、不设 barWidth（ECharts 自动）、`borderRadius:[2,2,0,0]`。
  两个 SafeLine 风格内联 SVG 动图：3 柱循环图标 + 右上环形旋转图标。
- 文档：`CHANGELOG.md`、`docs/deployment.md` 已更新；新增本 summary。

## 验证
- `cargo fmt --all -- --check`、`cargo clippy -p dashboard --all-targets --locked -D warnings`、
  `cargo test -p dashboard --locked` 28/28 通过。
- 前端 `format:check`、`lint:check`、`build` 通过。
- 用 beta PostgreSQL 实测：summary（全局/only_sites/单站）、ip_traffic、geo、qps、
  per-site 聚合 SQL 语法均可执行。
- Playwright：筛选 URL（only_sites/website_id/days）、世界/中国切换、排行非浮层
  （parent=geo-body/position=static）、QPS SVG 存在、两个图标 transform 帧变化、
  390/768/1024/1920 无横向溢出。
- 截图：`.tools/tmp/final-ui/`、`.tools/tmp/locale-check/`。

## Gotchas
- 30d 覆盖受 `STATS_RAW_RETENTION_DAYS`（默认 7 天）限制；页面筛选栏显示保留期提示。
- summary 现在扫描 raw logs 两次（总数 + IP 趋势），30d 高流量环境需关注性能。
- QPS 图表刻意不设 barWidth，遵循 openbmclapi 的自动宽度；若视觉上仍偏宽，改的是两边共同配置而不是前端硬编码。
- 站点卡片“今日”统计按浏览器时区切日（`tz_offset_minutes`）；概览筛选是滚动窗口。
