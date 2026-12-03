# Context Summary — 2026-12-03T17:42:08Z

## 任务
- 剩余 5 项中的第 2 项：上游 TLS native roots。

## 完成（分支 feat/gateway-upstream-native-roots，基于 7d32de9）
- 新增依赖 `rustls-native-certs = 0.8.5`（lock 已有传递依赖）。
- `UpstreamTlsProfile` 增加 `native_roots: bool`；`upstream_tls_config(ca_file, insecure, native_roots)`
  在 webpki 根之后加载 `rustls_native_certs::load_native_certs()`，逐条 add 并 WARN 失败项。
- 全局 `[upstream_tls].native_roots` / `GATEWAY_UPSTREAM_NATIVE_ROOTS`（默认 false）；
  站点级 `websites.config.upstream_tls.native_roots` 可覆盖，未配置继承全局。
- `AppState::new` 增加 native flag；`sync.rs` 的 `SiteUpstreamTlsRow` 增加可选字段。
- `config.example.toml`、`docs/gateway.md`、`docs/issue-tracker.md`、`CHANGELOG.md` 已更新。

## 验证
- gateway 66 单测（新增 `upstream_tls_config_accepts_the_native_roots_flag`）、clippy、fmt。
- E2E：openssl 生成测试 CA + localhost 证书；Python HTTPS 上游 19443；
  `SSL_CERT_FILE=.../ca.pem` + `GATEWAY_UPSTREAM_NATIVE_ROOTS=true` → 200 `native-root-ok`，
  日志 `added native root certificates for upstream TLS added=1`；
  同一 CA、`native_roots=false` → 502。
- 测试站点/日志/gateway 行/证书目录已清理。

## Gotchas
- 必须重新 `cargo build` 后测试，否则旧二进制没有 native_roots 分支。
- `rustls-native-certs` 会受 `SSL_CERT_FILE` / `SSL_CERT_DIR` 影响；生产使用系统证书库。
- 仍无上游 mTLS / SNI 覆盖。

## 下一项
- 跨节点健康状态 / 熔断（第 3 项）。