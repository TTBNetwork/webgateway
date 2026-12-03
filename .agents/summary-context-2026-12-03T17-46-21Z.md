# Context Summary — 2026-12-03T17:46:21Z

## 任务
- 剩余 5 项中的第 3 项：跨节点健康状态 + 熔断。

## 完成（分支 feat/gateway-cross-node-health，基于 60f9107）
- 迁移 `crates/shared/migrations/0007_backend_health.sql`：backend_health（website_id/backend_url/gateway_id
  PK，healthy、checked_at、updated_at，FK websites ON DELETE CASCADE，partial unhealthy 索引，
  updated_at 触发器，wg_mark_schema_version(7)）。shared 测试增加 0007 断言。
- `health.rs`：
  - BackendHealth 增加 remote_unhealthy 集合；is_healthy 同时看本地和远端；
  - `breaker_cooldown_secs`（默认 30）熔断冷却，`record_failure_for` 设置 open_until，
    冷却内 record_success 不恢复；
  - `spawn(state, database)` 每 5s 查询其他 gateway 30s 内的 unhealthy 行（排除自己），
    合并到 remote 集合；每次主动探测 upsert backend_health；
  - 新增 `webgateway_backends_unhealthy_remote` 指标。
- `main.rs` 把 database 传入 health::spawn；`config.rs`/`sync.rs` 支持 breaker_cooldown_secs。
- 文档：`docs/gateway.md`、`docs/database.md`、`docs/issue-tracker.md`、`docs/deployment.md`、`CHANGELOG.md`。

## 验证
- gateway 68 单测（remote unhealthy、cooldown）、clippy、fmt。
- beta 库已应用迁移 0007（schema v7）；dashboard 启动时应用，产生的测试 admin 已删除。
- E2E：两个后端 19094/19095，站点 e2e-health 端口 18446；10 次请求 5/5 分流；
  插入 peer-node 对 backend2 的 unhealthy 行后 7s 内 `backends_unhealthy_remote=1`，
  后续 10/10 请求全部 b1；本地 backend_health 行由网关写入。
- 测试站点/backend_health/日志/gateway 行已清理。

## Gotchas
- 迁移已写入 `_sqlx_migrations`，后续 dashboard 启动不会重复应用。
- 跨节点状态是 DB 轮询（5s 读取、30s 新鲜度），不是实时推送；节点崩溃后行自动失效。
- 熔断是冷却 + 探测恢复，不是请求级半开状态机；全部 unhealthy 时仍回退完整候选集。

## 下一项
- H3 WebSocket/gRPC、0-RTT/连接迁移、请求 trailers（第 4 项）。