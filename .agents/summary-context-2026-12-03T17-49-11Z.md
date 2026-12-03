# Context Summary — 2026-12-03T17:49:11Z

## 任务
- 剩余 5 项中的第 4 项：H3 WebSocket/gRPC、0-RTT、请求 trailers。
- 结论：gRPC + 请求/响应 trailers 已实现；WebSocket over h3 受 h3 0.0.8 限制；0-RTT 未启用。

## 完成（分支 feat/gateway-h3-grpc-trailers，基于 fb7927e）
- `http3.rs`：
  - `H3RequestBody` 增加 `data_done`；DATA 结束后 `poll_recv_trailers`，产出 `Frame::trailers`。
  - 响应循环识别 `frame.trailers_ref()`，调用 `send_stream.send_trailers` 后再 `finish`。
- `proxy.rs` `handle_h3`：
  - `is_grpc(&headers)` 检测 `application/grpc*`；gRPC 请求 version=HTTP_2，插入 `TE: trailers`。
  - gRPC 使用 `state.clients_for(site).grpc_client`，不套 60s 超时；普通请求仍 HTTP/1.1 + 60s。
- WebSocket over h3：h3 0.0.8 `ext::Protocol` 只有 WEB_TRANSPORT / CONNECT_UDP，`into_request_parts`
  不保留任意 `:protocol=websocket`，无法在不 fork h3 的前提下实现；已写入文档/限制。
- 0-RTT：未启用（需要应用层重放保护与配置开关，避免安全回归）。
- 文档：`docs/gateway.md`、`docs/issue-tracker.md`、`CHANGELOG.md`。

## 验证
- gateway 68 单测、clippy、fmt（无新增单测，E2E 覆盖）。
- E2E：Node h2c `http2.createServer` 测试服务 19096；站点 e2e-grpc-h3 端口 18447；
  aioquic h3 客户端 POST `application/grpc` + `te: trailers`：
  - 响应 `:status 200`，body `00000000050102030405`；
  - 响应 trailers `grpc-status: 0`、`grpc-message: ok`；
  - 发送 trailing HEADERS `x-request-trailer: yes`，Node 服务记录到 request trailers。
- 测试站点/日志/gateway 行已清理。

## Gotchas
- h3 gRPC 上游必须支持 h2c/h2；普通 HTTP 后端仍走 HTTP/1.1。
- 响应 trailers 通过 h3 `send_trailers` + `finish`；访问日志由 LoggedBody 收集 grpc-status/message。
- WebSocket over h3 / 0-RTT 仍是明确限制，不要声称已支持。

## 下一项
- dashboard 服务端分页/排序 + CI DB E2E（第 5 项）。