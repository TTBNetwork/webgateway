# Context Summary — 2026-12-04T12-18-11Z

## 任务
- 维护者：查看 `docs/`，实现面板问题（A-01～A-14）。E-01/E-02 不在本轮范围。

## 完成
- 概览（A-01/A-02）：QPS 移入指标区右侧固定列，字节卡两列紧凑；`.dashboard-map-grid` 子项 min-width:0，
  1320px 堆叠；`.card-header` 统一高度；指标卡自动拉伸。
- 地理分布（A-03/A-14）：min/max 请求量区间过滤（不改地图缩放，重置恢复全量），过滤空/(0,0) 坐标；
  `aspect-ratio: 16/9`（窄屏 4/3）；footer/注释移除第三方品牌。
- 证书阶段（A-05）：迁移 0008 + vendor acmex `with_progress`；阶段单调写入；面板步骤条。
- 日志筛选（A-06）：`/api/logs` 服务端 status/host/remote_addr/path/website_id/invalid_host/header/from/to；
  `count(*) OVER ()` 保持单次查询；前端筛选表单；迁移 0008 索引。
- 节点（A-07/A-08/A-09）：`active_days` 默认 7/0 全量 + 开关；节点 ID 可复制；心跳绝对 + 每秒相对时间。
- 设置/TOTP（A-10/A-11）：左锚点 + 右行式分区；`/api/auth/totp/status` 与 `POST/DELETE /api/auth/totp/bind`，
  独立 `users_client_secrets`，可解绑；管理员重置 TOTP 时一并清除。
- 导航/外壳（A-04/A-13）：`/logs` 独立「访问情况」；header 分隔线与侧栏对齐；桌面折叠 + `wg.sidebar`。
- 图表（A-12）：`--chart-1..6`/`--chart-grid` palette，移除内联颜色。

## 关键决策 / 实现细节
- 证书阶段来源：vendor acmex 增加可选进度回调（account/order/challenge/dns/validation/issue/download/done），
  dashboard 在回调里 spawn 异步 UPDATE；SQL 用 `array_position` 保证阶段只前进，`done` 只在成功存储后写入。
- TOTP “已绑定”定义为 `users_client_secrets` 存在记录，创建账号时 `users.totp_secret` 不计入；绑定会轮换旧的自助 secret。
- 日志筛选单查询：`count(*) OVER ()`（窗口在 LIMIT 前计算）返回过滤后总数。
- 迁移：`0008_panel_followups.sql`（schema v8），下一次 dashboard 启动自动应用。

## 验证
- `cargo fmt --all`、`cargo clippy --workspace --all-targets`（无 warning）、
  `cargo test -p dashboard -p shared`（dashboard 32、shared 21 + 集成 3）通过。
- 前端 `vue-tsc --build`、oxlint、eslint、prettier、`vite build` 通过。

## 状态 / 下一步
- 本轮改动未提交/未推送（工作区：面板代码、迁移 0008、vendor acmex、docs/CHANGELOG）。
- 待维护者确认后：新建分支提交、推送触发 CI；在 beta 库观察 schema v8 迁移。
- 仍待办：E-01（站点级自定义错误页，依赖 features P0 静态资源通道）、E-02（错误页署名），
  以及 docs/issue-tracker.md 中原有技术债。
