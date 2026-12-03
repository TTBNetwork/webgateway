# Context Summary — 2026-12-03T17:53:31Z

## 任务
- 剩余 5 项中的第 5 项：dashboard 服务端分页/排序 + CI DB E2E。

## 完成（分支 feat/dashboard-pagination-ci-db，基于 524869b）
- `dashboard/backend/src/router.rs`：
  - 新增 `PageQuery`、`page_window`、`list_limit`、`order_clause`（排序字段白名单）。
  - `websites` 改用 `WebsiteQuery`（tz + page/page_size/sort/order），`certificates`/`gateways`/`logs`
    支持 page/page_size/sort/order；返回 `items/total/page/page_size`。
  - `page_size=0` 保持旧的全量行为；`logs` 默认 50、最大 500；未知排序字段回退默认列。
- `dashboard/frontend/src/api.ts`：新增 `Paged<T>` 与 `logsPage(limit,page)`。
- `LogsView.vue`：`page`/`total`/`pages`，上一页/下一页按钮，limit 改变重置 page；轮询当前页。
- `main.css` 增加 `.pager` 样式。
- `.github/workflows/ci.yml` 新增 `rust-db-e2e` job：构建 postgresql-dockerfile 镜像、启动 PostgreSQL、
  设置 DATABASE_URL 跑 `cargo test -p shared --locked`，并加入 `ci-success.needs`。
- 文档：`docs/issue-tracker.md`、`docs/deployment.md`、`CHANGELOG.md`。

## 验证
- dashboard 29 单测（新增 page_window/order_clause 测试）、clippy、fmt。
- 前端 format:check、lint:check、build 通过（pnpm 的只读 lock 警告不影响命令结果）。
- beta 库 API：`/api/websites?page=1&page_size=2&sort=name&order=asc` → total=3/A/B；
  page=2 → C；page_size=0 → 3；logs limit=1/page=1 → total=91/1 条；certificates/gateways 分页正常。
- `DATABASE_URL` 下 `cargo test -p shared`：20 单测 + 2 database_init + 1 stats_rollup 通过。
- 测试站点 page-a/b/c、dashboard 创建的 admin 已删除；测试 dashboard 已停止。

## Gotchas
- 分页默认 page_size=0（全量）以兼容旧前端；Logs 默认 50。
- 排序只能使用白名单字段，传入未知 key 回退默认，不会拼接进 SQL。
- CI 只把 shared DB 集成测试接入；HTTP/3/WS/gRPC 协议 E2E 仍需本地/人工。
- dashboard 启动会创建默认 admin（若不存在），测试后已删除；生产首次启动需保留。

## 状态
- 5 项全部完成（第 4 项 WebSocket over h3 / 0-RTT 为明确未实现限制）。
- 未推送分支、未触发 Release/发版（按用户要求）。