# Context Summary — 2026-12-03T16:45:21Z

## 任务
- 用户要求继续按网关优先级修复。上一轮已修 H3 缓存 + If-None-Match（分支 `feat/gateway-h3-cache`，b529f2f）。
- 本轮处理剩余 P1：HTTP/3 请求体整体缓冲（B-04/P-01），并顺带修复请求体字节重复计数与 431 访问日志。

## 本轮完成（分支 `feat/gateway-h3-request-streaming`，基于 b529f2f）
- `gateway/src/http3.rs`：
  - 新增 `H3RequestBody`（实现 `http_body::Body`），持有 split 后的 QUIC recv half，按 chunk 产出
    `Frame<Bytes>`；超过 `max_request_body_bytes` 时返回错误（上游请求失败 → 502）。
  - `handle_request` 解析请求后 `stream.split()`：send half 写响应，recv half 交给 `proxy::handle_h3`；
    不再 `BytesMut` 整体缓冲。
  - header 超限 431 现在写访问日志（新增 `request_log_for`）。
- `gateway/src/proxy.rs`：
  - `BufferedRequest` → `H3Request`，`body: Bytes` → `body: GatewayBody`；`handle_buffered` → `handle_h3`；
    相关 `buffered_*` 辅助函数改名为 `h3_*`。
  - 声明 `Content-Length` 超限的 413 从 http3.rs 移到 `handle_h3`（站点解析/限流之后），带 website_id、
    client_ip 写访问日志；与 h1/h2 行为对齐。
  - 请求体用 `CountingBody` 包裹后流式送给上游。
  - **修复重复计数**：`request_bytes` 计数器改为从 0 开始；访问日志取 `Content-Length` 与实际消费字节的
    较大值。此前 h1/h2/h3 带 CL 的 POST 会把 body_length 记成 2 倍。
- 文档：`docs/gateway.md`、`docs/issue-tracker.md`、`CHANGELOG.md` 更新；本 summary。

## 验证
- `cargo fmt --all -- --check`、`cargo clippy -p gateway --all-targets --locked -- -D warnings` 通过。
- `cargo test -p gateway --locked`：63 passed。
- beta PostgreSQL + 本地上游 + aioquic：
  - H3 512 KiB Content-Length 上传：上游收到 524288，响应 `upload-ok:524288`，访问日志 body_length=524288。
  - H3 512 KiB chunked（无 CL）上传：上游收到 524288，访问日志 body_length=524288。
  - H3 声明 2 MiB（gateway limit 1 MiB）：413，访问日志 body_length=2097152、website_id 正确，未回源。
  - H3 chunked 2 MiB：流式累计超限，上游请求失败 → 502，网关 WARN。
  - HTTP/1.1 POST 5 字节：访问日志 body_length=5（修复前为 10）。
  - 回归：H3 缓存 GET MISS→HIT、If-None-Match */ETag 304、H1/H2 HEAD HIT 正常。
- 测试站点、gateway 行、访问日志/统计行已清理；未改 schema。

## Gotchas
- `Limited<GatewayBody>` 仍会触发 rustc 的 `From` 未足够通用错误；H3 cache 收集依赖 Content-Length 有界，
  不要改回 `Limited`。
- 流式超限返回 502 而不是 413（声明超限仍是 413），与 h1/h2 chunked 行为一致。
- 早期上游失败（含超限）时访问日志 body_length 可能仍是 0（CountingBody 计数未传回错误路径）；
  正常完成/流式响应结束会记录实际字节。
- H3 请求 trailers 仍未转发；H3 WebSocket/gRPC、0-RTT/连接迁移仍未实现。
- E2E 临时上游脚本在 `.work/tmp/h3-upstream2.py`（19091）；未提交。