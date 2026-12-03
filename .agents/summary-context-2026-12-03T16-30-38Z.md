# Context Summary — 2026-12-03T16:30:38Z

## 任务
- 用户要求查看剩余问题并按网关优先级修复。仓库当前 `master`（1bfe02d，dashboard 地图/QPS/站点卡片已合入）。
- 从 `docs/issue-tracker.md` 的剩余网关项中选择最高价值的 P1/P2：HTTP/3 未接入缓存（B-04/P-01/P-05）
  与 `If-None-Match: *` 未处理（B-20）。

## 本轮完成（分支 `feat/gateway-h3-cache`）
- `gateway/src/proxy.rs`：抽出 `cache_lookup_allowed(cache, method, headers)`，h1/h2 与 h3 共用。
- HTTP/3 `handle_buffered` 接入共享缓存：
  - GET/HEAD 查缓存，HEAD 从缓存 GET 返回（保留 Content-Length、无 body）；
  - `Vary` 变体、`If-None-Match`/`If-Modified-Since` 304、single-flight 与 h1/h2 一致；
  - 可缓存响应（200 + Content-Length ≤ min(max_entry_size, max_response_body_bytes)）先收集写入，
    其余响应继续流式；MISS 设置 `x-webgateway-cache: MISS` 并写访问日志。
  - 注意：`Limited<GatewayBody>` 会触发 rustc 的 `From` 未足够通用错误；h3 侧改为按 Content-Length
    有界直接 collect（hyper 按 CL 限流），不要改回 Limited。
- `not_modified` 支持 `If-None-Match: *`（任意已缓存表示 → 304）、多行头与 `W/` 弱比较。
- 单测新增：`If-None-Match: *`、弱比较/多行、缓存资格（GET/HEAD/POST/Auth/no-cache/disabled）。
- 文档：`docs/gateway.md` 去掉“h3 不走缓存”，补充协议共用缓存/验证；
  `docs/issue-tracker.md` 更新 F-32/P-01/P-05/B-04/B-20 与新增第 8 节；`CHANGELOG.md` 增加条目。

## 验证
- `cargo fmt --all -- --check` 通过。
- `cargo clippy -p gateway --all-targets --locked -- -D warnings` 通过。
- `cargo test -p gateway --locked`：63 passed。
- beta PostgreSQL（192.168.2.254:7777/webgateway_beta_v2）临时站点 `e2e-h3-cache` + 本地上游：
  aioquic 同一 QUIC 连接 GET MISS→HIT（上游仅一次回源）、`If-None-Match: *`/精确 ETag 返回 304；
  HTTP/1.1/HTTP/2 HEAD 命中缓存返回 Content-Length 且无 body；
  h3 无 body 的 HEAD 缓存命中在 aioquic 客户端没有事件（aioquic 对 HEAD + Content-Length 的解析限制），
  但网关访问日志已记录 HIT 200，h1/h2 实测正常。
- 测试站点、gateway 行、访问日志/统计行已清理；未改数据库结构。

## 剩余（按优先级）
- P1：h3 请求体仍整体缓冲（≤64 MiB/请求）；h3 WebSocket/gRPC、0-RTT/连接迁移未实现。
- P2：缓存持久化/stale-while-revalidate；上游 TLS native roots；跨节点健康/熔断。
- P3：dashboard 服务端分页/排序、CI DB E2E 等（非网关）。

## Gotchas
- 工作区现有 `target/` 与 `.work/tmp` 测试脚本未提交；`.work/tmp/h3-*.py` 是临时 E2E 脚本。
- Git 远端 SSH 可用，但 `.secrets/github_token` API 返回 Bad credentials，无法用 API 建 PR；
  本轮只提交本地分支。