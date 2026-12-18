# Changelog

## 2026-11-18

### CI 测试流程（已提交并推送，分支 `ci/test-workflow`）
- 新增 `.github/workflows/ci.yml`：detect、rust-fmt、rust-check、frontend-lint、frontend-build、ci-success。
- 新增可复用复合 action：`.github/actions/setup-rust`、`.github/actions/setup-frontend`。
- 前端提交 `dashboard/frontend/pnpm-lock.yaml`，新增 `lint:check` / `format:check` 脚本。
- 新增 `rust-toolchain.toml`（stable + rustfmt/clippy），`.gitignore` 忽略 `target/`。
- 验证：GitHub Actions run 44347070816 通过；Rust 任务因当时没有 `Cargo.toml` 按设计跳过。

### 数据库设计（`database.md`，待确认）
- 新增数据库设计文档：表结构、主控独占初始化、网关等待就绪、迁移与测试方案。
- 按内部 PostgreSQL 镜像（`postgresql-dockerfile`：postgres:18 + Pigsty `pg-uint128`）调整：
  使用 `uint128` 扩展的 `uint2[]` / `uint8` / `uint2` 类型与 `btree_gin`；扩展由主控在迁移开头创建。
- 实测 beta 库（全程 `BEGIN ... ROLLBACK`，未留数据）：PostgreSQL 18.2 空库；`CREATE EXTENSION` 可在事务内执行；
  `uint2[]`、`uint8` 默认值、`uint2 CHECK`、`GIN (TEXT)`（btree_gin）均验证通过。

### 数据库主控（已实施，分支 `feat/database`）
- 新增 Rust workspace：`crates/shared` + `dashboard/backend`，提交 `Cargo.lock`。
- `crates/shared`：`DatabaseConfig`（TOML + `DATABASE_*` 环境变量）、连接池、编译期内嵌 sqlx 迁移、
  主控迁移（advisory lock + `lock_timeout`）、`verify_schema`、`wait_for_master_schema`；日志与错误信息全部英文。
- `crates/shared/migrations/0001_initial_schema.sql`：`uint128` / `btree_gin` 扩展、`schema_state` 就绪标记、
  配置/用户/证书/DNS/站点、`gateways` 上下线注册表、四张周分区访问日志、秒/分/日三级统计表、
  配置表 NOTIFY 通道与 `updated_at` 触发器。不迁移 v1 数据。
- `dashboard` 主控：启动时连接 -> 迁移 -> 校验 -> axum `GET /health`；`config.example.toml`；`config.toml` 已 gitignore。
- `access_response_logs.status` 按用户要求不加 RFC 范围 CHECK。
- 测试：9 个单元测试 + 临时库集成测试（主控初始化、幂等、网关等待超时/就绪）。
- 验证：在 `webgateway_beta_v2` 实际初始化成功（schema version 1、16 张表、4 周分区、两个扩展已装），
  `GET /health` 返回 200 `{"status":"ok","schema_version":1}`。
### 时区与技术栈规则（2026-11-18）
- TimeZone 统一 `UTC+0`：beta 库执行 `ALTER DATABASE webgateway_beta_v2 SET timezone='UTC'`；
  `postgresql-dockerfile` 的 CMD 增加 `-c timezone=UTC`；集成测试断言主控/网关会话均为 UTC。
- 面板后续按用户时区展示（前端换算，服务端不做本地时区换算）。
- 记录网关缓存（主控下发策略：大小上限、文件类型、ETag、TTL 等，细节后续）与 IP/UA 拦截（优先级低）；
  缓存/拦截配置后续放 `websites.config` JSONB，本步不改 schema。
- AGENT.md 增加上述规则；database.md 更新时区约定与 `websites.config` 说明。
### 网关（分支 `feat/gateway`）
- 新增 `gateway` crate：等待主控 schema；`gateways` 注册 online、10s 心跳、SIGTERM/Ctrl-C 优雅 offline。
- 每 10s 全量同步 websites/certificates；监听端口取配置与 `websites.ports` 的并集，随同步增删。
- HTTP/HTTPS 反向代理：Host 精确/通配符路由、`match_path` + 轮询、`X-Forwarded-*`、60s 超时、404/502/504。
- TLS：数据库 PEM 证书 + SNI 解析 + 默认自签证书 + ALPN h2/http1.1（E2E 实测 HTTP/2）。
- 响应增加 `Server: WebGateway` 与 `X-WebGateway-Node: <country-city>`。
- 单元测试 9 个；beta 库 E2E 验证 HTTP/HTTPS/404/在线/心跳/离线（测试数据已清理）。
- 文档 `gateway.md`，`database.md` 更新实施状态。
- 未实现（下一步）：访问日志与统计、缓存、IP/UA 拦截、WebSocket、上游 TLS。
### 网关增强（分支 `feat/gateway-notify`）
- 配置同步改为 LISTEN/NOTIFY：订阅 `websites_updater` / `certificates_updater`；
  迁移 0002 增加配置表 DELETE 通知；监听连接（重）连时用 `(COUNT(*), MAX(updated_at))` 水位对比，
  只有变化才全量同步；**移除 10s 全量轮询**。
- 代理请求头下沉到 `websites.config.headers`（set/remove，占位符 `$remote_addr` / `$scheme` / `$host`）；
  未配置时使用默认四个头，逐跳头始终剔除。
- `X-WebGateway-Node` 改为 `<country-city>-<fnv1a64(location+machine_id) 16hex>`。
- schema version 2（beta 库已由主控应用）；shared 迁移测试与网关单测更新。
- E2E：NOTIFY 增/删 1s 内生效、站点 headers 回显验证、节点哈希；测试数据已清理。
- WebSocket / gRPC / HTTP3 / 特殊 RFC 列为下一阶段（gateway.md 有拆分说明）。
### 网关客户端 IP / PROXY protocol（分支 `feat/gateway-proxy`）
- 新增 PROXY protocol v1/v2 解析（在 TLS/HTTP 之前消费）；站点级 `get_request_ip`：
  `raw` / `proxyProtocol` / `xForwardedFor` / `xRealIP`。
- 解析出的客户端 IP 用于 `$remote_addr` 与上游 X-Real-IP / X-Forwarded-For；CDN 场景可用 XFF/X-Real-IP 模式。
- 实测：无头 / v1 / v2 连接分别得到 127.0.0.1 / 198.51.100.7 / 203.0.113.9。
- 网关单测 19 个；文档更新。gRPC（h2/h2c + trailers）上游传输、path/UA/params 路由列为下一阶段。
### 网关路由与 gRPC 传输（分支 `feat/gateway-routing`）
- 后端匹配规则：`match.path` glob、`match.user_agent` glob、`match.query` map、`match.method`；
  全部 AND，命中轮询，无命中回退全部。
- gRPC：`content-type: application/grpc*` 使用 HTTP/2-only 客户端（h2c），保留 `TE: trailers` 并透传 trailers，
  不套 60s 超时。
- E2E：POST `/api/x?version=v2` + curl UA → upstream-one；version/method/UA 不匹配或 `/web` → upstream-two。
- 单测 23 个；文档更新。WebSocket/HTTP3/特殊 RFC、访问日志/缓存/IP-UA 拦截仍待做。
### 网关访问日志（分支 `feat/gateway-access-logs`）
- 新增 `gateway/src/access.rs`：请求/响应/秒级 size 四张表写入；500ms 或 256 条批量事务；时间取 DB `now()`。
- proxy 覆盖 200/404/502/504 路径，记录 headers JSON、客户端 IP、website_id、status、Content-Length。
- E2E：GET/POST/404 产生 request/response 行；POST 5 字节、响应 12/9 字节，size 表按秒写入。
- 限制：chunked 长度为 0/NULL；writer 退出时最后一批可能丢；`access_stats_*` 聚合与保留期未做。
- 网关单测 26 个；文档更新。
### 网关 WebSocket / CONNECT（分支 `feat/gateway-upgrades`）
- WebSocket：`Upgrade: websocket` 走升级通路；服务端 `serve_connection_with_upgrades`，
  上游 HTTP/1.1 握手 + `.with_upgrades()`，101 后双向桥接；非 101 正常回传。
- CONNECT：authority host 必须命中已配置站点，否则 403；200 后原始 TCP 隧道（非 TLS MITM）。
- 访问日志记录 101/200；E2E WS echo（hello-websocket）与 CONNECT（localhost:9500）通过。
- 网关单测 28 个；未做 HTTP/3、HTTP/2 extended CONNECT、上游 TLS。
### 网关 HTTP/3（分支 `feat/gateway-http3`）
- 引入 quinn/h3/h3-quinn；`[server].http3_ports` / `GATEWAY_HTTP3_PORTS` 开启 UDP 监听；
  TLS 1.3 + ALPN `h3`，复用 SNI 证书存储（含默认自签证书）。
- 请求/响应完整缓冲后经 buffered HTTP/1.1 client 转发上游；访问日志记录 `HTTP/3.0`。
- E2E：aioquic 客户端 GET `/h3` → 200 `http3-upstream-ok`。
- 限制：无流式、单连接串行、WebSocket/gRPC over h3 未做、未调 0-RTT/连接迁移。
- 网关单测 28 个。
### 统计聚合与保留期（分支 `feat/stats-rollup`）
- 主控新增 stats 任务：每 10s、事务级 advisory lock；重算最近 90s（2s lag）秒级统计，UPSERT 幂等。
- 秒 → 分（超过 1 小时）、分 → 日（跨天）用 `DELETE ... RETURNING` 原子归并并删除旧粒度。
- 原始访问日志保留 7 天，主控每小时清理；聚合秒表保留 1 小时、分钟表保留 1 天、日表长期。
- E2E：最近日志秒级 30/150 字节；旧秒归并分钟 70/700；旧分归并日 90/900。
- 说明：`total_ips` 为每秒去重后求和；`backend_error_requests` 以 502/504 计。
### 网关缓存（分支 `feat/gateway-cache`）
- 站点级 `websites.config.cache`：`enabled` / `ttl` / `content_types` / `max_entry_size`。
- 64 MiB 内存 LRU；仅缓存 GET + 200 + 无 Set-Cookie/Vary/no-store|private|no-cache 的响应；
  请求带 Authorization/Cookie 时跳过。
- 命中 `X-WebGateway-Cache: HIT` + `Age`；未命中 `MISS`；ETag/If-None-Match → 304。
- 配置同步（NOTIFY）时清空缓存；E2E：MISS count=1 → HIT count=1 → 304 → 配置更新后 MISS count=2。
- 网关单测 32 个；限制：无持久化、HEAD/POST 不缓存、不支持 stale-while-revalidate/Vary。
### 上游 TLS（分支 `feat/upstream-tls`）
- 用 hyper-rustls `HttpsConnector` 替换 `HttpConnector`；支持 `http://` 与 `https://` 后端，
  ALPN 由 connector 自动配置（h2/http/1.1）。
- `[upstream_tls].ca_file` / `GATEWAY_UPSTREAM_CA_FILE` 追加 PEM CA；webpki 根始终受信。
- gRPC 与 buffered 客户端复用同一 connector，支持 gRPC over TLS / HTTPS 缓冲请求。
- E2E：本地 CA + `https://localhost:9443` 后端 → 200 `upstream-https-ok`。
- 网关单测 32 个；修复 hyper-rustls 预置 ALPN 导致的 panic。
### 后端权重/优先级 + HTTP/3 并发（分支 `feat/backend-weights`）
- 后端新增 `weight`（默认 1）与 `priority`（默认 0，越小越优先）；低优先级组内按权重轮询，
  更高 priority 作为备用组（无自动故障切换）。
- HTTP/3 每个请求独立 spawn，同一 QUIC 连接可并发处理多个流（body 仍缓冲）。
- E2E：40 次请求按 3:1 分到 30/10，备用组 0；HTTP/3 同连接 5 个请求全部 200、按权重 4/1。
- 网关单测 33 个；文档更新。
### 控制面板 v1（分支 `feat/dashboard-panel`）
- 主控新增只读 API：`/api/summary`、`/api/websites`、`/api/certificates`、`/api/gateways`、`/api/logs`；
  设置 `DASHBOARD_API_TOKEN` 后要求 Bearer 令牌。
- Vue 3 + TypeScript 面板：登录、概览（统计卡片 + 24h 流量图）、站点、证书、网关、访问日志、设置。
- 深/浅色、中/英、响应式侧边栏；登录令牌存 localStorage。
- 无新增前端运行时依赖：自写 history router + 原生 fetch，`package.json` / `pnpm-lock.yaml` 未改。
- 验证：Vite 代理 401/200、真实数据、`pnpm format:check` / `lint:check` / `build` 通过；后端 fmt/clippy/test 通过。
- 当前面板只读；CRUD、用户体系、ACME、静态托管后续。
### 面板认证 + 缓存默认值（分支 `feat/dashboard-auth`）
- 主控 TOTP/JWT 登录：空 users 表自动创建默认 admin（TOTP secret 仅首次 WARN 日志打印）；
  `POST /api/auth/login` 校验用户名 + 6 位码，签发每用户 HS256 JWT（默认 7 天）。
- `DASHBOARD_API_TOKEN` 保留为服务令牌；所有 /api 默认需要 JWT 或服务令牌。
- 面板登录改为用户名 + TOTP，JWT/用户信息存 localStorage；设置页显示账号/角色。
- 缓存默认 64 MiB → **16 MiB**，新增 `[server].cache_max_size_bytes` / `GATEWAY_CACHE_MAX_SIZE`。
- 认证限制（TOTP 重放/限速、JWT 撤销/RBAC、secret 明文）已记录到 issue.md。
- 验证：admin + TOTP → JWT → /api/summary；dashboard 2 个单测；前端 build/lint 通过。

## 2026-11-19（实时协议联调）

### Nezha gRPC 与 MCSManager WebSocket 联调（分支 `test/realtime-protocols`）
- 新增 `scripts/e2e/mcsmanager_ws_probe.mjs`：零依赖（Node 全局 WebSocket）Socket.IO v4 探针，
  经网关完成 engine.io 握手、命名空间连接、daemon key 鉴权、`info/overview` 调用，
  并保持连接跨过 engine.io ping 周期（默认 20s），验证长连接与 ping/pong。
- 新增 `scripts/e2e/nezha_grpc_probe.sh`：用真实 nezha-agent 经网关连接 Nezha Dashboard，
  轮询 Dashboard SQLite 的 `servers` / `online_sessions`，确认 gRPC 会话保持 `ongoing = 1` 且无 RPC 错误。
- 新增 `e2e-realtime.md`：完整拓扑、站点配置、复现步骤、实测结果与限制。
- 实测环境与结果：
  - Nezha Dashboard v2.6.2 + agent v2.4.0：gRPC h2c（18080）与 TLS/ALPN h2（18443）均注册成功；
    `ReportSystemInfo2` / `ReportSystemState` / `ReportGeoIP` 返回 200，`RequestTask` 双向流保持打开，
    Dashboard 会话 `ongoing = 1` 约 37s，Agent 停止后正常结束；Go gRPC 客户端未报 trailer 错误。
  - MCSManager v10.22.1（daemon 4.19.3）：升级 101、Socket.IO 握手、daemon key 鉴权、
    `info/overview`（daemon 4.19.3）、45s 内两次 engine.io ping/pong 全部通过。
  - 同一 MCS daemon 开启 SSL 后：直连 wss 成功，经网关失败，复现 B-03（upgrade.rs 走裸 TcpStream，不支持 https 上游）。
- `gateway.md` 更新 WebSocket 限制与验证清单；`issue.md` 将 F-19/F-20 标为已用真实软件验证，
  P-02/P-03/B-03/B-13 补充实测结论。
- 本分支仅新增测试脚本与文档，未改生产代码。

### 统计维护：分区续建 + 水位补算（分支 `feat/stats-maintenance`）
- 迁移 0003 `crates/shared/migrations/0003_stats_maintenance.sql`：`stats_state` 单行水位表
  （created_at/updated_at + 触发器）、`wg_drop_expired_weekly_partitions(days)`（只 DROP 整周都过期的分区，
  < 7 天拒绝）、`wg_ensure_upcoming_weeks(3)`，schema version → **3**。
- 统计任务从 `dashboard/backend/src/stats.rs` 移到 `crates/shared/src/stats.rs`（主控启动，便于集成测试）：
  - 每轮按 `stats_state.last_aggregated_at` 计算窗口，且总是至少重算最近 90s（保留旧行为，延迟批次仍可重放）；
  - 水位缺口超过 1 小时的部分直接按分钟从原始日志回填，最近 1 小时写秒表，随后秒→分→日；
  - 水位推进与所有聚合在同一个事务内提交；首个 tick 立即执行分区续建/回收，之后每小时一次；
  - 原始日志保留 7 天不变：整周过期分区整表 DROP，边界分区仍逐行 DELETE。
- `verify_schema` 增加 `stats_state` 表与 `last_aggregated_at` 列检查；单元测试覆盖迁移 0003；
  新增集成测试 `crates/shared/tests/stats_rollup.rs`（3 天缺口回填、最近 10s 进秒表、重复执行不重复计数、
  8 周前分区 DROP、当前周 + 未来 3 周存在）。
- 实测 beta 库：水位回拨 3 小时后，2 小时前的原始日志回填为分钟级 1 请求/1 响应、11/22 字节；
  重启主控后 8 周前分区被 DROP；schema version 3；测试数据已清理。
- 文档：`database.md` 5.2 / 5.4 / 6 / 9 更新；`issue.md` 将 B-01/B-02 标为已修复，
  更新 F-03 / F-05 / F-09 / P-07 / U-21。

### WebSocket 上游 TLS 与 base path（分支 `fix/gateway-websocket-tls`）
- `gateway/src/upgrade.rs` 不再对 https 后端发明文 HTTP：
  - `state.rs` 抽出 `upstream_tls_config()`，HTTP 客户端与 WebSocket 升级共用同一 CA 配置；
  - `AppState` 新增 `websocket_tls`（ALPN http/1.1），wss 后端先 TLS 握手再执行 HTTP/1.1 upgrade；
  - 上游 target 改为 backend base path + 客户端 path/query（`backend_request_target`），
    修复忽略后端路径前缀的问题。
- 新增单测：base path 拼接（带/不带尾斜杠、无 base path）；网关单测 33 → 34。
- E2E（MCSManager daemon 4.19.3）：
  - 明文 ws（`/socket.io`）：PASS；
  - wss（测试 CA 签发的 CA:FALSE leaf，`GATEWAY_UPSTREAM_CA_FILE`）：PASS；
  - wss + 后端 `/mc` base path：客户端 `/socket.io/...` 映射到上游 `/mc/socket.io/...`，PASS。
- 注意：rustls 拒绝 `CA:TRUE` 自签证书作为服务端 leaf（`CaUsedAsEndEntity`），测试证书需由 CA 签发。
- 文档：`gateway.md` 3/5.2/7/8、`e2e-realtime.md`、`issue.md`（B-03 已修复，P-03/U-14 更新）。

### 主控证书管理（分支 `feat/certificates`）
- 迁移 0004 `certificate_issuance.sql`：`certificates.auto_renew` / `dns_zone` / `last_error`，
  续期 partial index；schema version → **4**。
- 新增 `dashboard/backend/src/certificate.rs`：
  - 手动上传：解析 PEM 证书（SAN、notAfter）与私钥，校验 hostname/SAN 覆盖后入库；
  - ACME：每 60s 调度，`signing_started_at` 10 分钟租约 + `FOR UPDATE SKIP LOCKED`；
    到期前 30 天自动续期；ZeroSSL（配置 EAB 时优先）→ Let's Encrypt；DNS-01 腾讯云 DNSPod；
    ACME account key 按 CA 持久化到 `configurations`；失败写 `last_error`，约 10 分钟后重试；
  - API：`POST /api/certificates`（上传）、`POST /api/certificates/issue`、
    `POST /api/certificates/{id}/issue`、`DELETE /api/certificates/{id}`、
    `GET/POST/DELETE /api/dns-providers`（不回显密钥）。
- 面板：证书页新增自动签发 / 手动上传表单、重新签发、删除、pending/error 展示；i18n 中英。
- 凭据：`scripts/source-dnsprovider.sh` 解析 `.secrets/dnsprovider` 的 `NAME = value`
  （空格/引号/export 都支持），`scripts/run-dashboard.sh` 直接启动主控；`.secrets/` 已加入
  .gitignore，值从不打印。支持 `TENCENT_KEY/TENCENT_SECRET` 等别名；ZeroSSL EAB、ACME_EMAIL、
  HTTPS_PROXY、ACME_DNS_PROPAGATION_SECS 均可通过环境变量配置。
- 新增 `vendor/acmex`（0.8.0，MIT OR Apache-2.0），修复上游在真实 CA 上不可用的问题：
  去掉 FIPS feature、JWS JSON 序列化、ES256/EC P-256 账户 key、ECDSA DER→raw、
  newAccount 响应解析、POST-as-GET 空 payload、CSR 空 subject、EAB、DNS-01 按 identifier
  生成 TXT、传播等待与失败清理。
- 实测（beta 库，测试域名 `cert-test2.atxa.top`）：
  - 手动上传证书 → DB → 网关 SNI 返回上传的 CN/SAN；
  - Let's Encrypt DNS-01：账户复用、TXT 创建/删除、订单 ready→valid、签发 90 天证书
    （issuer `C=US, O=Let's Encrypt, CN=YE1`）；网关通过 NOTIFY 加载并由
    `https://cert-test2.atxa.top:18443` 返回 200；
  - ZeroSSL 未配置 EAB，按设计跳过并回退 LE；
  - 面板 format/lint/type-check/build 通过；dashboard 5 单测、shared 12 + 3 集成。
- 文档：新增 `certificates.md`（API、凭据、流程、vendor 补丁、限制）；`database.md` 更新 schema v4；
  `issue.md` 新增 F-42/F-43/F-44、P-13，更新 U-01/U-03/U-25/P-09。

### 管理面：站点/用户 CRUD、RBAC 与 JWT 撤销（分支 `feat/dashboard-rbac`）
- 迁移 0005 `user_token_version.sql`：`users.token_version INTEGER NOT NULL DEFAULT 0`；schema version → **5**。
- `auth.rs`：JWT claims 增加 `token_version`；认证时与数据库比对，logout/管理员撤销/角色变更/TOTP 重置
  都会 bump 版本，旧 JWT 立即 401；新增用户管理（列表/创建/改角色/删除/重置 TOTP/撤销）、
  `is_admin` / `can_write_certificates` 与角色校验；last-admin 保护。
- `router.rs`：路由拆成 read / certificate-write / admin 三组；
  - `view` 只读；`user` 可管理证书；`admin` 全量；服务令牌视为 admin；
  - 新增 `POST /api/auth/logout`、`/api/users`（GET/POST/PATCH/DELETE）、
    `/api/users/{id}/totp`、`/api/users/{id}/revoke`、站点 CRUD、网关更新/删除。
- 新增 `websites.rs`：hosts/ports/backends/config 校验（URL scheme、权重/优先级、JSON 对象）、
  `int[]::uint2[]` 写入、创建/更新/删除。
- 面板：新增用户管理页（admin 导航）、站点新增/编辑/删除表单（仅 admin 显示）、
  退出时先调用服务端 logout 撤销 JWT；i18n 中英。
- 验证（beta 库）：服务令牌创建站点/用户；view JWT 读 200、写 403；revoke/logout 后旧 JWT 401；
  角色更新 bump token_version；禁止删除最后一个 admin；站点创建/更新/删除成功（ports 正确写入）。
- 文档：`database.md` schema v5、`issue.md` F-33/F-34/F-45/F-46、B-30 已修复、P-09/U-01/U-02 更新。

### 认证与可靠性加固（分支 `feat/reliability-hardening`）
- 迁移 0006 `totp_replay.sql`：`users.last_totp_step BIGINT`；schema version → **6**。
- TOTP 防重放：登录时取匹配 step，条件 UPDATE 保证同一 step 只接受一次；重放返回 401。
- 登录限速：进程内按 user+IP 计数，5 次失败/5 分钟锁 5 分钟；登录返回 429 + `retry_after_secs`。
- 访问日志可靠性：
  - 写库失败重试 3 次（200/400ms 退避）；仍失败记录 dropped/failed 计数并 WARN；
  - channel full 每 100 条 WARN；
  - `AccessWriter` 新增显式 shutdown：drain 队列 + flush 后再退出。
- 优雅停机：
  - `Listeners` 增加 watch shutdown + in-flight 计数；SIGTERM 后停止 accept，
    最多等待 10s 让 HTTP/TCP 在途请求完成；
  - 顺序：停止 accept → drain → abort h3 accept → flush access log → offline → 关闭连接池。
- 实测：
  - 同一个 TOTP code 第二次登录 401；连续失败后正确 code 也返回 429；
  - 慢请求（3s）在内置 SIGTERM 后仍返回 200，访问日志写入数据库，gateway exit 0 且 gateways 标记 offline；
  - 日志显示 `access log writer stopped count=1`，无丢失。
- 限制：HTTP/3 在途请求未做 drain（accept loop abort）；日志无落盘 spill/metrics 端点；
  登录限速为单实例内存计数。
- 测试：gateway 36、dashboard 10、shared 14 + 3 集成；clippy/fmt 通过。
- 文档：`database.md` schema v6、`issue.md` B-05/B-06/B-29 更新、F-47/F-48 新增。

### 资源上限：请求体 / header / 连接数（分支 `feat/limits-hardening`）
- 配置新增（`gateway/config.example.toml`）：
  - `max_connections`（默认 4096）：TCP 监听共享信号量，超限直接关闭新连接并 WARN；
  - `max_header_bytes`（默认 32 KiB，最小 8 KiB）：HTTP/1 `max_buf_size` +
    HTTP/2 `max_header_list_size`；
  - `max_request_body_bytes`（默认 64 MiB）：Content-Length 超限转发前 413，
    chunked/无长度用 `Limited` 包装；
  - `max_response_body_bytes`（默认 64 MiB）：缓存与 HTTP/3 缓冲上限。
  - 均支持环境变量 `GATEWAY_MAX_*`。
- 上游 client body 类型改为 boxed body，使请求体可被 `Limited` 包装（不再只能接受 `Incoming`）。
- 缓存修复：仅在响应带 `Content-Length` 且不超过
  `min(cache.max_entry_size, max_response_body_bytes)` 时收集；chunked 响应流式转发、不缓存
  （不再先完整 collect 再判断）。
- HTTP/3：请求体超过上限返回 413（声明/流式累计均检查）；`handle_buffered` 响应超过上限返回 502；
  h3 仍不接入缓存。
- 实测（max_connections=1，max_header_bytes=8192，max_request_body=1024）：
  - 2 KB body → **413 Payload Too Large**；512 B body 正常转发到后端（后端返回 501 属预期）；
  - 20 KB header → **431**；
  - 并发两个请求时第二个被丢弃（curl exit 56），第一个 3 s 慢请求正常 200；
  - 开启站点缓存后首次 MISS（3.0 s），第二次 HIT（0.001 s）→ 缓存未被破坏。
- 限制：站点级覆盖/超时/HTTP/3 连接计数未做；h3 仍无流式与缓存；h3 在途请求不参与停机 drain。
- 测试：gateway 36、dashboard 10、shared 14 + 3 集成；clippy/fmt 通过。
- 文档：`gateway.md` 2.1 资源限制、5.3 HTTP/3；`issue.md` B-04/B-09/B-11、F-49/F-50。

### CONNECT 审计/端口白名单 + HTTP/3 Alt-Svc（分支 `feat/connect-alt-svc`）
- CONNECT 审计：`handle_connect` 在解析 authority 前创建访问日志；400（authority 缺失/非法）、
  403（端口/站点不允许）、502/504（上游失败/超时）、200（隧道建立）全部落库；
  200 行记录 website_id，失败行 website_id 为 NULL。
- CONNECT 端口白名单：新增 `[server].connect_ports`（默认 `[443, 80]`），
  `GATEWAY_CONNECT_PORTS` 覆盖；空列表拒绝全部 CONNECT。端口不在列表直接 403，不再任意端口可隧道。
- HTTP/3 Alt-Svc：配置 `http3_ports` 时，TLS 的 h1/h2 响应自动插入
  `Alt-Svc: h3=":<udp_port>"; ma=86400`（state 构建、listener 注入）；明文 HTTP 与 h3 自身不加。
- `AppState::new` 参数收敛为 `StateLimits`，避免 clippy too_many_arguments。
- 实测：
  - CONNECT `127.0.0.1:18443`（白名单 + 站点）→ 200；
  - `127.0.0.1:18082`（端口不允许）→ 403；
  - `unknown.test:18443`（站点不存在）→ 403；
  - 三条均写入访问日志（200/403/403，body_length 9）。
  - Alt-Svc 单测覆盖值格式；TLS 场景未单独 E2E。
- 测试：gateway 37、dashboard 10、shared 14 + 3 集成；clippy/fmt 通过。
- 文档：`gateway.md` 2.1/5.2/5.3、`gateway/config.example.toml`、`issue.md` B-07/B-12、F-51/F-52。

### 面板会话安全 + 安全响应头 + API 错误脱敏（分支 `feat/dashboard-session-security`）
- 会话改为 HttpOnly Cookie：`POST /api/auth/login` 不再在 JSON 返回 JWT，而是设置
  `wg_session`（HttpOnly、SameSite=Strict、Path=/、Max-Age=会话 TTL）；JWT 不再进入
  localStorage，XSS 无法读取。面板启动时调用 `GET /api/auth/me` 恢复会话。
- `DASHBOARD_TOKEN_EXPIRES`（默认 7 天）改为配置项 `session_ttl_secs`，clamp 到
  300..2592000 秒；签发时同时写入 JWT `exp` 与 Cookie `Max-Age`。
- 服务令牌支持轮换：`[server].api_tokens` / `DASHBOARD_API_TOKENS`（逗号分隔）可与旧
  `api_token` / `DASHBOARD_API_TOKEN` 并存；逐个恒定时间比较（不提前返回），便于新旧令牌重叠过渡。
- 安全响应头（所有 /health 与 /api 响应）：CSP
  `default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'`、
  `X-Content-Type-Options: nosniff`、`X-Frame-Options: DENY`、`Referrer-Policy: no-referrer`、
  `Cache-Control: no-store`、`Permissions-Policy`；`X-Forwarded-Proto: https` 时追加 HSTS 与 Cookie `Secure`。
- 认证失败：带无效/过期/已撤销 Cookie 的 401 同时下发清除 Cookie（Max-Age=0），浏览器不再反复重放失效会话。
- API 错误脱敏：`internal()` 记录完整错误 + `error_id`，客户端只收到
  `{"error":"internal server error","error_id":...}`；`/health` 数据库故障不再返回驱动错误；
  用户/证书接口的校验错误保留原文，数据库错误按 500 脱敏（检测 anyhow 链中的 `sqlx::Error`）。
- 前端：移除 localStorage token 与 Authorization 头，改用同源 Cookie；新增启动引导
  （`session.ready`）避免登录页闪烁；设置页文案更新为 HttpOnly 会话。
- 实测（beta DB，端口 13000）：
  - 登录 200 返回 `user` + `expires_in`，`Set-Cookie` 含 HttpOnly/SameSite=Strict/Max-Age=600，HTTP 下无 Secure；
  - 带 Cookie `GET /api/auth/me` 200；无凭证 401；
  - `X-Forwarded-Proto: https` 时 Cookie 带 Secure 且响应带 HSTS；
  - 两个服务令牌均 200，错误令牌 401；重启后只保留新令牌 → 旧令牌 401、新令牌 200（轮换）；
  - 退出后旧 Cookie 401 且响应清除 Cookie（token_version 提升，该用户所有会话失效）；
  - 校验错误仍返回 400 原文（无效角色、重复用户名）。
- 测试：dashboard 20（新增 router 8 + config 2）、gateway 37、shared 14 + 3 集成；
  fmt/clippy 通过；前端 format/lint/type-check/build 通过。
- 限制：Cookie 认证要求面板与 API 同源（需反向代理）；未实现 refresh token / 每用户 API Key /
  服务令牌过期；面板静态 HTML 的安全头由托管层负责；CSRF 依赖 SameSite=Strict，未额外做 Origin 校验。
- 文档：`issue.md` B-15/B-16/B-27/B-30、F-53、P-09；`dashboard/frontend/README.md`；
  `dashboard/backend/config.example.toml`；`certificates.md` API 认证说明。

### 生产部署：面板静态托管 + SIGTERM 优雅停机（分支 `feat/production-deploy`）
- 新增 `DASHBOARD_STATIC_DIR`（`[server].static_dir`）：dashboard 可直接托管构建后的面板，
  `/api` 与 `/health` 优先，其余路径 SPA 回退到 `index.html`；未知 `/api/*` 仍返回 JSON 404。
- 静态资源安全：路径穿越校验（拒绝 `..`、反斜杠、NUL）；按扩展名设置 Content-Type；
  `/assets/*` 返回 `Cache-Control: public, max-age=31536000, immutable`，`index.html` 为 `no-store`。
- CSP 按响应类型区分：面板 HTML 使用 `default-src 'self'` 策略（同源脚本 + 内联样式），
  JSON API 保持 `default-src 'none'`；静态资源保留自身缓存策略，API 仍 no-store。
- 优雅停机：dashboard 同时处理 SIGTERM 与 Ctrl-C，停止 accept 并最多等待 30 秒；随后退出调度任务。
- 配置校验：`DASHBOARD_STATIC_DIR` 必须存在且包含 `index.html`，否则启动失败；`tokio` 增加 `fs` feature。
- 实测（端口 13000/13001）：
  - `/` 200 HTML + 面板 CSP + `no-store`；`/websites` SPA 回退 index；`/assets/*.js` immutable；
  - `/api/nope` 404 JSON；`/assets/../../Cargo.toml` 不泄露文件（返回 index）；
  - SIGTERM 后 exit 0、8ms 退出、端口释放，日志记录 received SIGTERM / dashboard stopped。
- 新增 `deployment.md`：拓扑、构建、数据库备份/迁移、环境变量表、nginx/systemd 示例、
  首次上线检查表与已知生产限制清单。
- 测试：dashboard 23（新增 3）；fmt/clippy 通过。
- 文档：`issue.md` B-26/B-27/U-04、F-54；`dashboard/backend/config.example.toml`；
  `dashboard/frontend/README.md`。

### 密钥静态加密 + 修复 dashboard 停机超时（分支 `feat/production-deploy`）
- 新增 `shared::crypto`：AES-256-GCM（ring），存储格式 `enc:v1:<base64url(nonce||ciphertext)>`；
  密钥来自 `SECRET_ENCRYPTION_KEY`（64 hex 或 base64 的 32 字节），`SECRET_ENCRYPTION_KEY_PREVIOUS`
  仅用于解密过渡；未配置密钥时保持明文并 WARN。
- 加密范围：`users.totp_secret` / `users.jwt_secret`、`users_client_secrets.secret`、
  `certificates.private_key`（`fullchain` 公开不加密）、`configurations` 的 `acme_account:*` key_pem、
  `dns_providers.provider` 的 `secret_id`/`secret_key`。
- dashboard 启动执行幂等迁移 `secrets::encrypt_legacy_secrets`，把历史明文一次性加密
  （日志 `encrypted plaintext secrets count=N`）；gateway 读取证书前解密，失败时跳过并告警。
- 修复本轮 E2E 发现的回归：dashboard 的 30s 停机超时误包住了整个 serve 生命周期，
  导致无信号时启动 30s 后必退；现在超时只作用于收到 SIGTERM 后的 drain。
- 实测（beta DB）：
  - 先以无密钥启动写入 2 用户 / 1 证书 / 1 DNS provider（全部明文），重启带密钥 → `count=4`，
    DB 全部 `enc:v1:`，DNS JSON 中明文 secret_id 消失；admin 登录（TOTP/JWT 解密）200；
  - gateway 带密钥启动 → `certificate_hosts=1`，`curl --resolve` 200，证书 `CN=secure-test.atxa.top`；
  - gateway 无密钥 → `cannot decrypt the certificate key`，证书数 0，回落到 rcgen 自签；
  - dashboard 无密钥访问已加密数据 → 登录 500 + error_id，日志 `failed to decrypt the TOTP secret`；
  - 修复后 dashboard 持续运行超过 30s（旧实现会自行退出）。
- 测试：shared 18（+4 crypto）、dashboard 23、gateway 37；fmt/clippy 通过。
- 文档：`deployment.md` 4.1 密钥加密与迁移顺序/轮换、gateway 环境变量、首次上线检查表；
  `issue.md` B-31/P-13、F-55；`certificates.md`、两个 `config.example.toml`。

### Prometheus 指标（分支 `feat/observability`）
- 新增 `gateway/src/metrics.rs`：独立 plain-HTTP `/metrics` 监听（`metrics_port` /
  `GATEWAY_METRICS_PORT`，`metrics_bind` 默认 `127.0.0.1`），不占用站点端口、无需认证。
  指标：请求/HTTP3/WS/CONNECT 计数、缓存 hit/miss/expired/store/eviction/rejected/clears 与
  entries/bytes/max、活跃连接与在途请求、访问日志 dropped/failed/queue、配置同步成功/失败、
  路由/证书 host 数、`webgateway_info`。
- 新增 `dashboard/backend/src/metrics.rs`：独立 `/metrics` 监听（`DASHBOARD_METRICS_PORT`，
  默认回环），输出 `dashboard_info`、database_up、uptime、站点/证书/网关/用户计数、
  证书 30 天内到期数、统计水位与 lag、登录失败/限流、API 内部错误计数。
- 计数器为进程内 AtomicU64；缓存计数在 `cache.rs` 内记录，连接数在 listener 生命周期记录，
  同步结果在 gateway 主循环记录，dashboard 登录/错误计数在 router 记录。
- 新增 `deployment.md` 第 11 节：抓取配置、指标清单、告警规则示例（DashboardDown/GatewayDown/
  AccessLogDropping/ConfigSyncFailing/CacheHitRatioLow/StatsLagging/CertificateExpiring 等）。
- 实测：
  - dashboard `/metrics` 绑定 127.0.0.1:19100，`dashboard_database_up 1`、`dashboard_info{schema_version="6"}`；
    错误 TOTP 后 `dashboard_auth_failures_total 1`；
  - gateway `/metrics` 绑定 127.0.0.1:19101；同一站点请求两次 → `cache_misses_total 1`、
    `cache_hits_total 1`、`cache_stores_total 1`、`requests_total 2`、`route_hosts 1`；
  - 监控端口只监听回环，未出现在公网 listener。
- 测试：gateway 39（+2）、dashboard 25（+2）；fmt/clippy 通过。
- 文档：`deployment.md` 环境变量/限制/监控章节、`gateway.md` 2.2、两个 `config.example.toml`、
  `issue.md` B-25/P-12/U-19、F-56。

### 每客户端 IP 限流（分支 `feat/rate-limit`）
- 新增 `gateway/src/ratelimit.rs`：令牌桶限流，配置 `[server.rate_limit]`
  （`enabled` / `requests_per_second` / `burst` / `max_tracked_ips`），
  环境变量 `GATEWAY_RATE_LIMIT_RPS`（>0 自动启用）、`_BURST`、`_MAX_TRACKED`。
- 客户端 IP 使用站点 `client_ip` 配置解析（raw / proxyProtocol / xForwardedFor / xRealIP），
  与访问日志 `remote_addr` 一致；在站点命中后、缓存/上游之前执行。
- HTTP/1.1、HTTP/2、HTTP/3、WebSocket、CONNECT 全部接入；超限返回 **429** +
  `Retry-After: <秒>`，并写访问日志（status=429）。
- 状态：16 个分片 `Mutex<HashMap<IpAddr, Bucket>>`，全局 tracked 计数；表满时先清理
  >60s 未访问条目，仍满则放行（fail-open），避免误伤全部流量。`burst=0` 默认 `ceil(rps)`，
  `max_tracked_ips` 下限 1024；非法配置启动失败。
- 指标：新增 `webgateway_rate_limited_total`、`webgateway_rate_limit_tracked_ips`。
- 实测（GATEWAY_RATE_LIMIT_RPS=1、BURST=2）：
  - 同一 IP 连续 4 次 → 200/200/429/429，429 带 `Retry-After: 1`；
  - 换源 IP（127.0.0.2）→ 200，说明桶按 IP 隔离；
  - 指标 `rate_limited_total 3`、`tracked_ips 2`，访问日志出现 status=429。
- 测试：gateway 39 → 45（限流 6 个单测：burst/refill、IP 隔离、全局跟踪、过期清理、配置校验）；
  fmt/clippy 通过。
- 限制：单节点计数，多节点需在边缘外做全局配额；限流配置不支持 NOTIFY 热更新。
- 文档：`gateway.md` 2.3 与配置/环境变量、`deployment.md`、`config.example.toml`、
  `issue.md` U-07/F-57。

### 上游健康检查与失败摘除（分支 `feat/health-checks`）
- 新增 `gateway/src/health.rs`：站点级 `websites.config.health_check`
  （enabled / path / interval_secs / timeout_secs / unhealthy_threshold / healthy_threshold，
  默认关闭；非法 path/interval/timeout 会 WARN 并禁用该站点检查）。
- 主动探测：调度器每秒扫描启用检查的站点，按 interval 对每个 backend 发 GET
  `<backend><path>`；状态码 <500 视为健康，连接失败/超时/5xx 计失败。
- 被动标记：请求路径上的连接失败/超时计入失败（仅健康检查开启的站点），恢复由主动探测完成。
- 后端选择：优先健康后端，保持原有 path/rules/weight/priority 语义；
  若候选全部不健康则回退完整集合，避免全站 502；priority 备用组在首选组不健康时自动生效。
- 状态：进程内 `BackendHealth`（site id + backend URL 为 key，原子计数），配置同步/删除站点后清理；
  探测任务随停机 abort；未探测过的后端默认 healthy。
- 指标：`webgateway_health_check_success_total`、`webgateway_health_check_failure_total`、
  `webgateway_backends_unhealthy`。
- 实测（gateway 端口 18085/18086/18087，死后端 18081、活后端 18080）：
  - 开启健康检查的站点 6 次请求 **全部 200**（死后端被摘除）；
  - 未开启健康检查的对照站点 6 次请求 **502/200 交替**（证明死后端平时会被选中）；
  - 日志出现 `upstream health check failed backend=http://127.0.0.1:18081/`；
    指标 `health_check_success_total 3`、`failure_total 3`、`backends_unhealthy 2`。
- 测试：gateway 45 → 51（+6 health 单测：阈值/恢复、失败重置、探测间隔、清理、配置校验）；
  fmt/clippy 通过。
- 限制：健康状态单节点、无跨节点共享/熔断/半开；探测为 GET，可能在上游产生访问记录；4xx 视为健康。
- 文档：`gateway.md` 2.2/5.5/8、`deployment.md` 限制与告警/上线检查表、`issue.md` P-10/U-17/F-58。

### HTTP/3 流式响应 + 停机 drain（分支 `feat/h3-streaming`）
- h3 响应改为从上游**流式转发**：`handle_buffered` 返回 `Response<GatewayBody>`，
  HTTP/3 端逐帧 `send_data`，不再整体 collect；大下载内存占用为单 chunk。
  `max_response_body_bytes` 不再限制 h3 响应（缓存路径仍使用该上限）。
- h3 请求路径改用 `state.client`（支持流式响应体），请求体仍完整缓冲并受
  `max_request_body_bytes` 限制（超限 413）。
- 停机 drain：新增 `http3::Http3` 句柄（endpoints + accept loop tasks）；SIGTERM 时先
  `stop_accepting`（停止新 QUIC 连接，不断开在途流），h3 请求与 TCP 连接共享
  `listeners::Inflight` 计数，`shutdown` 最多等待 10s，随后 `endpoint.close()` 并 abort accept loop。
- 实测：
  - h3 GET 64 KiB 响应（`GATEWAY_MAX_RESPONSE_BODY=1024`）→ **200 + 完整 65536 字节**
    （旧实现会 502）；
  - 3s 慢 h3 请求在 1s 后收到 SIGTERM：客户端 **200 + 7 字节**，gateway exit 0，
    日志 `shutdown signal received`、access log flush 后 offline，端口释放。
- 限制：h3 请求体仍整体缓冲；h3 仍不走缓存；WS/gRPC over h3、0-RTT/连接迁移未实现。
- 测试：gateway 51（现有 h3/代理/限流/健康检查单测全部通过）、dashboard 25、shared 18 + 3；
  fmt/clippy 通过。
- 文档：`gateway.md` 5.3、`deployment.md` 限制表、`issue.md` P-01/B-04/F-59。

### 缓存 Vary / HEAD / 304（分支 `feat/cache-vary`）
- `gateway/src/cache.rs` 重构为按 `Vary` 变体存储：
  - 条目携带响应 `Vary` 列出的请求头值（规范化为小写 HeaderName + 请求值），查找时逐项比较；
  - 同一 key 可保存多个变体（gzip/br/无编码等），LRU 顺序按 `(key, token)` 维护；
  - `Vary: *` 直接拒绝缓存（计入 `cache_rejected_total`）；替换/淘汰/清空/占用统计均按变体计数。
- `proxy.rs`：
  - GET 与 HEAD 都查缓存；仅 GET 响应写入缓存，HEAD 从缓存的 GET 返回（保留 Content-Length 等头、body 为空）；
  - `If-None-Match` 对 GET 与 HEAD 都返回 304；
  - 响应 `Vary` 不再整体禁止缓存（`Set-Cookie` 等规则不变）。
- 实测（站点缓存 ttl=60）：
  - gzip：首次 MISS body=enc=gzip，重复 HIT body 一致；
  - br：MISS body=enc=br（未误用 gzip 变体）；无 Accept-Encoding：MISS body=enc=none；
  - HEAD（Accept-Encoding: gzip）：HIT + Content-Length=8，响应无 body；
  - /page 首次 200，带 If-None-Match 重复请求 304；HEAD + If-None-Match 也 304；
  - 指标：hits 5、misses 4、stores 4、entries 4（3 个 /vary 变体 + 1 个 /page）。
- 测试：gateway 51 → 53（新增 Vary 变体隔离、Vary:* 不缓存；现有缓存/代理测试更新签名）；
  dashboard 25、shared 18 + 3；fmt/clippy 通过。
- 限制：仍无 single-flight、`If-Modified-Since`、stale-while-revalidate、持久化；配置同步仍清空全部缓存。
- 文档：`gateway.md` 5.4、`deployment.md` 限制表、`issue.md` P-05/B-09/F-60。

### 统计准确性 + 面板时区（分支 `feat/stats-accuracy`）
- `total_ips`：`MINUTE_ROLLUP` 在秒→分归并时、`DAILY_ROLLUP` 在跨天归并时，对本次归并窗口
  从原始访问日志重新计算 `COUNT(DISTINCT remote_addr)`；只有原始日志已过保留期的缺口
  才回退为秒/分聚合值。`BULK_MINUTE_ROLLUP` 本来就直接从原始日志按分钟去重。
- 保留期配置化：新增 `[stats].raw_retention_days` / `STATS_RAW_RETENTION_DAYS`
  （7..90 天，默认 7，低于 7 会 WARN 并夹到 7）；分区 DROP、边界 DELETE 和日志清理都使用该值。
- 面板时区：`GET /api/summary?tz_offset_minutes=<分钟>`（-840..840），按浏览器时区从原始
  访问日志计算“今日”请求/响应/4xx/5xx/字节数，响应回显 `timezone_offset_minutes`；
  前端 `api.summary()` 自动发送 `-new Date().getTimezoneOffset()`。
- 实测（beta 库）：
  - 插入“本地昨天 UTC、+08 今天”的 1 请求/1 响应(503)/12、34 字节：
    `tz_offset_minutes=480` → requests=1、responses=1、e5xx=1、sizes 12/34；
    `tz_offset_minutes=0` → 全部 0；5000 夹到 840；非数字返回 400；
  - `STATS_RAW_RETENTION_DAYS=3` → 启动 WARN 夹到 7，rollup 正常；
  - 统计集成测试新增断言：同一分钟 2 个不同 IP（3 次请求）→ minute total_ips=2；
    同一天跨两个分钟的 2 个不同 IP → daily total_ips=2。
- 测试：shared 18 → 19（+保留期 clamp）、dashboard 25 → 26（+时区 clamp）、gateway 53；
  3 个集成测试通过；fmt/clippy 通过。
- 仍未做：请求/响应 sizes 仍依赖 Content-Length（chunked 为 0/NULL）；秒/分/日表保留期
  （1h/1d/长期）仍硬编码；边界分区仍逐行 DELETE。
- 文档：`database.md` 5.4、`deployment.md` 环境变量/限制表、`issue.md` P-07/B-08/B-14/F-61、
  `dashboard/backend/config.example.toml`。
### 生产就绪收尾（2026-11-20）
- 6 个批次的最终分支栈（每批均含测试、文档、提交、CI）：
  `feat/dashboard-session-security`（1d0ba33/005bfff）→
  `feat/production-deploy`（ac74a83/340d3c4/27b92f6）→ `feat/observability`（a54eb85）→
  `feat/rate-limit`（ad4196f）→ `feat/health-checks`（9fb72f1）→ `feat/h3-streaming`（30ac6b0）→
  `feat/cache-vary`（61d6c0b）→ `feat/stats-accuracy`（4a0450b）。
- 最终验证：gateway 53、dashboard 27、shared 19 + 3 集成；fmt/clippy 通过；
  前端 format/lint/type-check/build 通过；四个 head CI 全绿；
  叠加 smoke（加密证书 + h3 流式 + 缓存 + 健康检查 + 面板静态托管 + 指标 + 双端 SIGTERM）通过。
- 生产清单：`deployment.md` 第 9/12 节、`issue.md` 第 7 节。
- 生产清单：`deployment.md` 第 9/12 节、`issue.md` 第 7 节。

### 仓库主线整理（2026-11-20）
- 旧 `master`（原型 7ee8c9a）重命名为 `v1`；在原 `v2` 提交（c34922e）上建立新的 `master`，
  并快进合并全部 31 个 feature 分支到 `de1da22`；GitHub 默认分支为 `master`。
- 删除远端/本地全部已合并 feature 分支；远端只保留 `master` 与 `v1`。
- 备注：GitHub 的 `v2 → master` 重命名 API 返回 `New branch already exists`，改用
  “在 v2 提交创建 master → 切换默认分支 → 删除 v2”的等价流程。
- 决策记录：WAF/CC 暂缓；告警保留本地抓取；DNS provider 凭据由面板设置（仍受
  `SECRET_ENCRYPTION_KEY` 保护）；chunked sizes 实际字节统计列为下一编码批次。
### mnt 运维 CLI + Docker 打包（2026-11-20）
- 新增 `mnt/` crate（`webgateway-mnt`）：通过 dashboard 的 Unix socket 获取管理员 TOTP；
  默认输出当前 6 位验证码，`--secret` 输出 secret 与 otpauth URI（首次绑定用）。
- dashboard 新增 `mnt` socket 服务：默认 `/run/webgateway/mnt.sock`，可用 `MNT_SOCKET` 覆盖，
  权限 0600；socket 随进程退出清理。验证：socket mode 600、mnt code 登录 200、`--secret` 与 env 一致。
- 仓库根目录新增 `Dockerfile`、`docker-compose.yml`、`docker/entrypoint.sh`、`docker.env.example`、
  `.dockerignore`：多阶段构建 dashboard/gateway/mnt 与面板；compose 含 dashboard、gateway、mnt-init、
  mnt（tools profile），数据库使用外部 PostgreSQL。
- 文档：`deployment.md` 第 13/14 节、`issue.md` F-62。

### 面板 UX 批量改造 + 网关默认 80/443（2026-11-20）
- 登录页 TOTP 说明改为“?”悬浮提示；登录失败与所有 API 错误统一在顶部居中 Toast 展示，成功操作也有提示。
- 侧栏改为分组菜单（总览 / 站点与流量 / 基础设施 / 系统），新增 DNS 服务商页面；移除概览页快捷入口。
- 站点新增/编辑改为结构化表单：Host、端口、后端 URL/权重/优先级、缓存（TTL/类型）、健康检查（路径/间隔/超时/阈值），
  高级 JSON 保留未暴露字段；不再要求用户手写整段配置。
- 访问日志点击行弹出详情（请求/响应头、客户端、协议、大小、站点、时间）；日志接口补 headers/website_id。
- 证书表单增加 DNS 服务商选择；设置页增加“证书申请代理”（加密存储，仅 ACME CA 请求使用，DNS API 直连）。
- 所有列表页改为 15–30s 自动刷新（页面隐藏时暂停），移除手动刷新/重试按钮；日志条数切换立即重新加载。
- 所有原生 select 替换为自定义下拉组件（用户角色、日志条数、DNS 类型）。
- gateway 部署默认端口改为 80/443：systemd 单元加 CAP_NET_BIND_SERVICE，Docker compose 映射 80/443 并用
  net.ipv4.ip_unprivileged_port_start=0 允许非 root 用户绑定；目标机已切换并验证 80/443 监听。
- 验证：frontend format/lint/type-check/build 通过；backend 26/53/19+3 测试通过；目标机新面板资源加载正常，
  /api/logs 返回 headers，ACME 代理设置可读写且密文以 enc:v1: 存储，80/443 返回 404（无匹配站点）而面板 200。
- 文档：deployment.md 第 6/12/13/14 节、issue.md F-63/F-64/F-65。

### 证书多 zone / HTTPS 上游 / 访问日志 / v1 菜单（2026-11-20）
- 证书 DNS 凭据只从面板 `dns_providers` 读取；`from_env` provider 直接拒绝，旧环境变量（TENCENT_* 等）不再参与签发。
- provider 可配置多个 zone；同一证书的 hostnames 可跨 zone（如 `*.ttb-network.top;*.txit.top;*.local.atxa.top`），
  按每个 identifier 所属 zone 生成 DNS-01 记录；`dns_zone` 仅作单 zone 提示，跨 zone 时自动留空。
- gateway 新增 `GATEWAY_UPSTREAM_INSECURE=true`（或 `[upstream_tls].insecure`）跳过上游证书校验；
  目标机 Proxmox `https://192.168.2.254:8006` 由 502 变为 200（生产建议改用 `ca_file`）。
- 访问日志：path 记录 query；流式/chunked 响应在 body 结束或断开时按实际字节写日志，响应大小不再 NULL。
- 左侧菜单改为 v1 风格可折叠菜单：统计 / 网站管理（站点/证书/DNS/日志）/ 节点管理 / 系统设置，二级菜单缩进。
- 前端：证书表单必须选择 DNS provider；DNS 表单移除 from-env 选项；证书 zone 提示更新。
- 校验：Rust 27/53/19+3 测试通过，clippy/fmt 通过；前端 format/lint/type-check/build 通过；
  目标机新面板加载、from_env 拒绝、无 provider/跨 zone 错误、流式日志大小、Proxmox 200 均已实测。

### Chaitin SafeLine 风格主题与布局（2026-11-20）
- 参考 https://demo.waf-ce.chaitin.cn:9443/ 的视觉：近黑背景、暖米色主色、细线图标、扁平卡片、
  左侧填充式选中菜单、顶部面包屑。
- 主题：主色改为 #f4d1b4 / #ebbb97；按钮、选中菜单、Segment 改为米色填充 + 深色文字；
  卡片改为无模糊、细边框的扁平表面；登录页光晕同步改为暖色/青色。
- 图标：新增 NavIcon 细线图标集（统计/站点/证书/节点/DNS/日志/用户/设置/盾牌），侧栏与 KPI 卡片使用。
- 布局：KPI 改为 3 列 × 2 行紧凑卡；顶栏改为面包屑（WebGateway / 分区），页面标题只在内容区出现；
  侧栏 228px、菜单项更紧凑；移动端 KPI 单列、顶部栏与内容内边距收紧。
- 验证：Headless Chromium 截图检查登录、概览、站点、证书、DNS、日志、设置和移动端；
  前端 format/lint/type-check/build 通过。

### 地理图、QPS 柱状图与 light 主题修正（2026-11-20）
- 新增 `/api/geo`：按国家聚合访问来源，支持可选 `GEOIP_MMDB`（GeoLite2-City）；
  未配置时明确返回 `configured:false`，私有/内网地址单列 `unknown`，不伪造地理数据。
- Dashboard 新增世界地图卡片：国家热度着色、来源排行、网关节点标记、Natural Earth 底图；
  地图每 60s 刷新，避免每次 15s 汇总轮询都扫描 IP。
- 概览新增实时 QPS 柱状图（最近 60 分钟，直接按原始请求日志聚合），布局调整为
  地图 + QPS/今日明细 + 24h 流量，贴近 SafeLine 的大地图 + 右侧指标卡结构。
- 修正 light 主题：主色由棕色改为青绿色，选中菜单/按钮/图表/Segment/来源国家同步；
  去掉主题切换时统计卡与地图国家的颜色过渡，避免出现短暂黑块。
- GeoIP 数据库不随仓库分发（MaxMind 许可），部署文档和 Docker Compose 增加挂载说明。

### 地图按请求次数着色、5 秒 QPS 与默认健康检查（2026-11-20）
- 地理图不再只是“有/无来源”：国家填充深浅、来源点半径、排行条均按请求次数缩放；
  副标题明确为“请求访问次数”。
- QPS 改为最近 5 分钟、每 5 秒一个柱（最多 60 柱），值仍是每秒请求数；
  前端固定 60 个时间槽，单个流量尖峰不会拉成一整根宽柱。
- 新建站点默认勾选“启用主动健康检查”；旧站点若没有 health_check 配置也默认勾选，
  显式 enabled:false 的站点仍保持关闭。
- light 下禁用输入框不再使用浏览器默认灰底，改为主题面板色 + 边框；
  配合健康检查默认开启，避免打开表单时出现大片灰色不可编辑区域。

### 独立 QPS 轮询、SafeLine 风格开关与 #f8f8f8 light（2026-11-20）
- Dashboard 不再整体 15s 轮询：summary 和 geo 只在进入页面时加载一次；只有 QPS 卡片自行刷新。
- 新增轻量 `/api/qps`，按浏览器 5s 墙钟边界（:02.5、:07.5…）轮询最近 5 分钟，
  前端固定补成 60 个槽位。

### 网关：站点级 CONNECT 策略（2026-11-20）
- 站点 config 新增 `connect: {enabled, ports}`：可完全禁用 CONNECT，或只允许指定端口；
  未配置时保持全局 `connect_ports` 行为。
- 目标机实测：初始 200；`enabled:false` → 403；`enabled:true, ports:[443]` 访问 80 → 403；
  恢复配置后 200。

## 2026-11-29

### 控制面板 UI 重写：v1 布局 × SafeLine 表面（分支 `feat/ui-rewrite-v1-safeline`）
- 壳层重写：全宽顶栏（品牌 / 面包屑 / 主题 / 语言 / 退出）+ 左侧 v1 分组菜单；
  桌面 sticky、移动端抽屉；移除内容页脚与重复的页面标题层级。
- 设计系统重写：v1 深色 `#181818 / #232323`、浅色 `#f7f8fa / #ffffff`，
  深色暖米色 / 浅色青绿色主色，8px 卡片圆角、细边框、v1 表格头与表单控件。
- 站点页改为 SafeLine / v1 卡片网格：名称、域名、端口、后端（多后端 `+N`）、缓存/健康检查标签与编辑删除；
  添加/编辑仍使用结构化表单（Host、端口、多后端、缓存、健康检查、高级 JSON）。
- 证书页改为表单弹窗，保留自动签发 / 手动上传与 DNS provider；证书状态列显示剩余/已过期天数。
- 日志页保留搜索、条数与行点击详情；详情弹窗改为 v1 风格键值/请求头两栏。
- 用户、设置、DNS、节点页面统一卡片/表格/弹窗规范；登录页恢复 v1 居中登录卡片。
- 清除页面内的副标题、自动刷新提示、脚注等冗余文案；表单帮助改为悬浮问号，不新增额外说明。
- 首屏按 `wg.theme` 提前设置主题，避免浅色用户刷新时闪黑。
- 验证：`pnpm format`、`lint:check`、`type-check`、`build` 通过；
  Headless Chromium 在 mock API 下检查深/浅色、登录、五类弹窗、390/768/1024/1440/1920 与英文布局，
  无横向溢出与前端运行时错误（仅 mock 的 401 控制台记录）。
- 未改后端；站点卡片暂不展示 per-site 今日指标（当前 /api/websites 不返回该数据）。

### 部署到 192.168.2.8（2026-11-29 17:03Z）
- 目标机 `webgateway`（192.168.2.8，Ubuntu 26.04，systemd）：dashboard :3000、gateway 80/443，
  外部 PostgreSQL `192.168.2.254:7777/webgateway_local`，schema 6 未变，本次无数据库迁移。
- 备份：`/opt/webgateway/backup/20261129T170327Z/`（dashboard/gateway/webgateway-mnt、panel.tar.gz、
  dashboard.env、gateway.env、SHA256SUMS）；切换前的面板另保留为 `panel.old-*`。
- 部署内容：HEAD `c6cadba` 的 release dashboard/gateway 与前端 dist；
  dashboard `62597d51…`、gateway `5fbfded…`；面板资源 `index-DrKfRflI.js` / `index-DiuQGAbp.css`。
- 修复：面板 CSP 为 `script-src 'self'`，`index.html` 的主题预加载内联脚本被浏览器拦截
  （控制台 CSP 报错，浅色用户仍会闪黑）。改为同源外部脚本 `public/theme-init.js`，在 bundle 前同步执行；
  实测阻断 bundle 后 `data-theme=light` 仍生效。
- 重启顺序：dashboard → `/health` 2s 内 `status=ok` / schema 6（迁移幂等）→ gateway →
  `dashboard_gateways_online=1`，配置同步 6 hosts / 1 certificate。
- 验证：Playwright 真实登录（面板 TOTP）并遍历总览、站点、证书、DNS、日志、节点、用户、设置，
  打开站点新增弹窗、切换深/浅色；无 JS 运行时错误（仅登录前 `/api/auth/me` 的预期 401），各页无横向溢出。
  gateway `alist.local.atxa.top` HTTP 200、HTTP/2 200、证书 `*.local.atxa.top` 正常解密加载；
  未知 Host 404；访问日志丢弃、配置同步失败、后端不健康计数均为 0；两端 `NRestarts=0`。
- 回滚：停止 gateway → 用备份恢复 bin 与 panel.tar.gz → 启动 dashboard（校验 schema）→ 启动 gateway。

## 2026-11-30

### 一键部署脚本 `.work/compose.sh`
- 新增 `.work/compose.sh`：本地构建 release dashboard/gateway/webgateway-mnt 与面板，
  校验目标机目录/单元/密钥/静态目录/磁盘，按时间戳备份后原子切换，dashboard → gateway 顺序重启并健康校验；
  任一步失败自动恢复备份，成功后清理本地与远端临时目录。
- 支持 `--panel-only`（默认不重启）、`--binaries-only`、`--no-build`、`--tests`、`--no-restart`、
  `--dry-run`、`--keep`、`--status`、`--rollback [TS]`；目标/路径/服务名可用环境变量覆盖。
- 验证：对 192.168.2.8 实测完整部署、panel-only、binaries-only、`--tests`、`--status`、
  `--rollback`；每次均通过健康、面板资源、80/443 与 systemd 校验，临时目录已清理。
- 文档：`deployment.md` 第 15 节。

### Docker 发布流程与生产 Compose 示例
- `Dockerfile` 改为运行时镜像，**不在 Docker 内编译**：遵循 v1 的“runner 构建 + ADD 产物”模式，
  `scripts/package-docker.sh` 在宿主/CI 构建 release 二进制与面板并压缩为
  `release/webgateway-linux-amd64.tar.gz`，Dockerfile 仅 `ADD` 该归档；保留 OCI 版本/修订标签、
  非 root UID/GID 10001、只读 `/app`、`curl` 健康检查依赖与 `STOPSIGNAL`。
- 新增 `scripts/package-docker.sh`：构建/压缩发布产物，支持 `--no-build` 复用 `target/release` 与
  `dist`，生成确定性 tar.gz 与 sha256。
- 运行时 base 改为 Debian 13（trixie，glibc 2.41）：Ubuntu 24.04/26.04 构建的二进制在
  bookworm（glibc 2.36）上会报 `GLIBC_2.38 not found`；CI smoke 实际执行
  dashboard/gateway 捕获此类不兼容。
- 新增 `docker-compose.example.yml`：面向 GHCR 镜像的生产示例，包含
  dashboard/gateway/mnt-init/mnt 与内置 PostgreSQL 18（`postgresql-dockerfile`，含
  `uint128`/`btree_gin`、`pgdata` 卷、健康检查依赖）；另有健康检查、`read_only`、
  `cap_drop: ALL`、mnt socket 卷、指标端口与 HTTP/3 UDP 说明。
- 扩充 `docker.env.example`：镜像 tag、`POSTGRES_*`/`DATABASE_URL`、面板/网关端口、
  节点身份、连接/缓存/请求体限制、指标与 GeoIP。
- 新增 `.github/workflows/docker.yml`：`package` job 在 runner 上构建并压缩产物，
  `image` job 仅用运行时 Dockerfile 打包，并额外构建 PostgreSQL 镜像、检查
  `uint128`/`btree_gin` 扩展文件；push/PR 构建 smoke（不推送），
  `v*` 标签推送到 GHCR，生成 semver、major/minor、major、latest 与 sha 标签。
- `deployment.md` 第 13 节重写：镜像发布/本地构建、compose 部署、服务端口、升级回滚备份、
  健康检查/TOTP/本地部署；`.dockerignore` 排除 `.work`。
- 预发布 tag（如 `v0.1.0-preview.2`）只生成精确版本、`preview` 与 `sha-` 标签，
  不移动 `latest`、`0.1`、`0`；stable tag 仍按 semver 发布。
- 验证：分支 `10f800b` 的 Docker workflow（package、运行时镜像、PostgreSQL 扩展 smoke）
  与 CI 通过；GHCR 预览发布见下。

### 预览发布 v0.1.0-preview.2（2026-11-30）
- 从 `10f800b` 发布；镜像由 `package` job 构建的
  `release/webgateway-linux-amd64.tar.gz` 经运行时 Dockerfile 打包，Docker 内不编译。
- GHCR 标签：`0.1.0-preview.2`、`preview`（已移动到该镜像）、`sha-10f800b`；
  digest `sha256:e9102f86902ba288ea540bcb6e8060a7d0ba6091e56661a1ef9f7a1e619e5526`；
  未生成 `latest`/`0.1`/`0`。
- Docker tag run：https://github.com/TTBNetwork/webgateway/actions/runs/46476796726
  （CI tag run：https://github.com/TTBNetwork/webgateway/actions/runs/46476796694）。
- 旧 `0.1.0-preview.1`（早期 Docker 内构建的测试镜像）仍保留；部署请用 `preview` 或
  `0.1.0-preview.2`。

## 2026-12-01

### 概览：地理图范围、UV 与更粗的 QPS（分支 `feat/ui-rewrite-v1-safeline`）
- `/api/geo` 的 `days` 范围从 1..7 扩到 1..30；响应新增 `retention_days`。
  面板地理图增加 `24h / 7d / 30d` 切换，切换时按范围重新请求并只应用最新响应。
  当范围超过 `STATS_RAW_RETENTION_DAYS`（默认 7 天）时，图例显示“原始日志仅保留 N 天”，
  避免把 7 天数据伪装成 30 天。
- `/api/summary` 新增 `uv_today`（按 `remote_addr + User-Agent` 去重）；概览第一张指标卡
  改为“请求次数 / 独立访客(UV)”，UV 下方显示独立 IP，保留原有 v1 双列指标布局。
- `/api/qps` 改为 10 秒桶（QPS = 10 秒请求数 / 10）；前端 QPS 卡改为最近 5 分钟 30 根宽柱，
  图表更新动画加长，避免原来 60 根细柱的梳齿感。
- QPS 标题徽标加入内联 SVG 动图（4 根柱循环缩放）；SafeLine 原图是 14px Lottie 动画，
  本项目未引入 245KB Lottie 运行时不搬运 GPL 资源，改用无依赖的同视觉 SVG 动画。
- 验证：前端 format/lint/type-check/build 通过；dashboard fmt/clippy/27 tests 通过；
  Headless Chromium 检查 30d/7d 切换、UV/IP、QPS 动图帧变化、深/浅色与 390/768/1024/1440/1920 布局。
- 未改数据库结构；30d 的历史覆盖仍取决于原始日志保留期，需要更长历史时请提高
  `STATS_RAW_RETENTION_DAYS`（最大 90）。

## 2026-12-02

### 文件整理与文档索引
- 根目录文档归入 `docs/`：部署 `deployment.md`、数据库 `database.md`、网关 `gateway.md`、
  证书 `certificates.md`、实时联调 `e2e-realtime.md`、backlog `issue-tracker.md`；
  v1 总结移到 `docs/reference/v1-implementation.md`。
- 新增 `README.md`（项目概览、快速开始、下载/发布入口、文档索引、仓库结构）与
  `docs/README.md`（文档索引）；新增 `docs/archive/` 存放历史快照，并加“已归档”提示。
- 根目录 `changelog.md` 改为 `CHANGELOG.md`；更新 AGENT、Cargo 注释、前端 README 的引用。
- `.work/compose.sh` 提升为 `scripts/deploy-remote.sh`（仍用 `.work/tmp` 与
  `.work/.compose.lock`），`docs/deployment.md` 第 15 节同步更新。

### 发布流程与 GitHub Release
- `scripts/package-docker.sh` 重命名为 `scripts/package-release.sh`（职责是打包发布产物，
  不是构建 Docker 镜像）；Dockerfile 与文档引用同步。
- `.github/workflows/docker.yml` 重命名为 `release.yml`，workflow 名称改为 `Release`：
  push/PR 仍只构建与冒烟；`v*` tag 依次执行 `package` → `image` → `github-release`。
- 新增 `github-release` job：用 `changelogithub-chinese@1.0.9` 按 Conventional Commits
  生成与 `TTB-Network/python-openbmclapi` 相同风格的 release note（✨/🐛/🏎/🧹/♻️/🚨），
  创建或更新 GitHub Release，并上传 `webgateway-linux-amd64.tar.gz` 与 `.sha256`；
  预发布 tag 自动标记 pre-release。
- 支持 `workflow_dispatch` + `tag` 输入补发历史 tag；该模式跳过镜像推送，只重新打包与发布
  GitHub Release。
- 新增 `docs/release.md`：版本/tag 规则、Commit 约定、发布前检查、发布/验证、release note
  格式、补发、回滚、权限与当前发布记录；`docs/deployment.md` 第 13.1 节改为引用该文档。
- 验证：workflow YAML 解析通过；本地 `scripts/package-release.sh --version 0.1.0-preview.4`
  生成 13 MiB 归档，sha256 `5ade2b98f8409eef2eec2d7c7c5aa5baba5bd3f54cb7399ab2d565fdaf666aa9`；
  `npx changelogithub-chinese@1.0.9 --dry` 预览 v0.1.0-preview.4 note 通过。

### 预览版 GitHub Release 补发（2026-12-02）
- 为 `v0.1.0-preview.1` ~ `v0.1.0-preview.4` 创建 GitHub pre-release；
  note 由 `changelogithub-chinese@1.0.9` 按 Conventional Commits 生成，包含
  `@tianxiu2b2t`、commit 短链与 compare 链接，格式与 `python-openbmclapi` 一致。
  链接：`https://github.com/TTBNetwork/webgateway/releases/tag/<tag>`。
- `v0.1.0-preview.4` 由 workflow 从 tag `c043b4e` 重新打包并附加
  `webgateway-linux-amd64.tar.gz`（14,382,873 bytes，sha256
  `c9fc4902625b428e392292a875e99ea58e334a34a4fa5fcdf769cdad100e7dc4`）与 `.sha256`；
  更早的 preview 只补发 note，未回填历史二进制。
- 验证：`workflow_dispatch` run 46922352437 的 `package` 与 `github-release` 均成功
  （`image` 按设计跳过）；下载 Release asset 后 `sha256sum -c` 通过，
  归档内 `VERSION` 为 `0.1.0-preview.4`。
- 分支 push 的 Release run 46921751017（`package` + 运行时镜像 smoke）与
  CI run 46921750972 均通过；旧 tag 补发时 workflow 自动回退到旧脚本名
  `scripts/package-docker.sh`。

### Gateway HTML 错误页与 GeoIP 验证（2026-12-02）
- 新增 `gateway/src/error_page.rs`：浏览器 `Accept: text/html` 返回自带样式的错误页，
  `Accept-Language: zh*` 用中文，否则英文；API/gRPC/升级请求和默认 `*/*` 仍返回纯文本。
  覆盖 400/403/404/413/429/502/504，页面只含内联 CSS，无外部资源。
- 错误页响应带 `Cache-Control: no-store`、`X-Content-Type-Options: nosniff`；
  HTML 额外带严格 CSP、`Referrer-Policy: no-referrer`、`X-Frame-Options: DENY`，
  底部显示 `x-webgateway-node`。gateway 单测新增内容协商、HTML 转义与中文文案 4 个用例。
- 面板地理图确认使用 SafeLine/Apache ECharts 的 `public/echarts/world.js` 与
  `world-map.json`；页脚标注由 `Natural Earth` 改为 `SafeLine 2D · Apache ECharts`。
- 生产 `10.240.0.1` 的临时改动已完整回滚（`DASHBOARD_BIND`、GeoIP 文件、容器绑定），
  恢复为原来的 `127.0.0.1:3000`，未保留任何生产数据变更。
- 测试只在 `192.168.2.8` 临时实例进行：把生产库只读导出到独立库
  `webgateway_prod_copy_20261202`，用临时 dashboard :13001 + gateway :18080/18443 验证。
  `/api/geo` 返回 `configured=true`、36 个国家、`retention_days=7`；
  浏览器 404/502 返回 HTML 错误页（中文/英文），默认 `curl` 返回
  `text/plain`（`Not Found` / `Bad Gateway`）；CSP 与 no-store 头实测存在。
  测试实例未使用生产 `SECRET_ENCRYPTION_KEY`，因此日志出现证书解密告警，不影响错误页与地图验证。

### Gateway 二进制热更新（2026-12-02）
- TCP 监听改为 `TcpSocket` + `SO_REUSEPORT`，新进程可以在旧进程仍服务时绑定同一批端口；
  监听 socket 改为在 `Listeners::reconcile` 中同步绑定，绑定失败可在写 ready 标记前退出。
- 新增 `scripts/gateway-supervisor.sh` 并打入发布包 `bin/gateway-supervisor`：
  初始子进程 + 失败自动重启；收到 `SIGUSR2`（`systemctl reload`）时启动新 gateway，
  等其写 ready 文件后给旧进程发 SIGTERM，旧进程停止 accept 并按
  `GATEWAY_DRAIN_TIMEOUT_SECS`（supervisor 默认 300s）排空。
- gateway 支持 `GATEWAY_READY_FILE`，在 TCP/HTTP/3 监听绑定和首次配置同步完成后写入 PID；
  新增 `GATEWAY_DRAIN_TIMEOUT_SECS`，默认 10s，supervisor 下默认 300s。
- 修复热更新时旧进程把新进程标记 offline：`gateways.started_at` 作为实例令牌返回并保存，
  `mark_offline` 只在 `started_at` 仍属于自己时更新；旧进程日志
  `gateway superseded by a newer instance; leaving it online`。
- metrics 监听也使用 `SO_REUSEPORT`，否则新进程启动时会因 127.0.0.1:9102/9103 被旧进程占用而失败。
- 2.8 实测：`webgateway_hot_test` 独立库、supervisor + gateway :18080/18443；热更新期间连续
  300 次请求全部返回 404，无连接失败；旧进程正常 drain 并报告 superseded，新进程继续监听。
- 限制：只交接 TCP；`GATEWAY_HTTP3_PORTS` 非空时 supervisor 拒绝热更新，HTTP/3 需冷重启；
  首次从没有 `SO_REUSEPORT` 的旧 gateway 升级也需要一次冷重启。

### Docker gateway 热更新（2026-12-02）
- `docker/entrypoint.sh` 的 `gateway` 分支改为运行 `gateway-supervisor`（compose 的
  `init: true` 下 PID 1 是 docker-init，supervisor 是主子进程）；
  镜像内 `/app/bin/gateway` 作为初始回退，`GATEWAY_UPDATE_BIN` 指向挂载的
  `/app/update/gateway`，每次启动子进程时重新解析，因此放入新二进制后无需重建容器。
- `docker-compose.yml` / `docker-compose.example.yml` 增加
  `${GATEWAY_BIN_DIR:-./gateway-bin}:/app/update:ro` 挂载，gateway 的
  `stop_grace_period` 改为 360s；`docker.env.example` 增加 `GATEWAY_BIN_DIR`，
  `.gitignore`/`.dockerignore` 排除 `gateway-bin/`。
- 新增 `scripts/hot-update-gateway-docker.sh`：校验容器内运行 supervisor、从
  `/app/update` 挂载反查宿主目录、备份 `gateway.previous`、原子替换二进制、发送
  `docker kill --signal=USR2`、等待 `hot update complete` 或新进程 `is ready`（旧进程
  后台排空）；失败自动恢复 previous。
  `--rollback` 可回滚。
- gateway 的 machine_id 增加 `GATEWAY_MACHINE_ID` / `GATEWAY_MACHINE_ID_FILE` 覆盖；
  compose 把宿主机 `/etc/machine-id` 只读挂到 `/run/host-machine-id`，容器重建或热更新后
  节点 ID 不再变化。同一宿主多个 gateway 容器需用 `GATEWAY_MACHINE_ID` 显式区分。
- 首次切换需要冷重建一次容器（旧 entrypoint 没有 supervisor，直接发 SIGUSR2 会终止进程）；
  之后只替换宿主目录里的二进制即可。Docker 的容器重建仍会中断连接，不能用于二进制热更。
- 2.8 没有 Docker，Docker 容器切换未做实机验证；compose YAML、entrypoint、更新脚本已做
  语法/结构校验。systemd 路径已在 2.8 实机验证。

## 2026-12-03

### 概览筛选、世界/中国地图、独立 IP 趋势与 SafeLine 站点卡片（分支 `feat/dashboard-map-qps-site`）
- 地理图拆成“世界/中国”两种视图；中国地图按 GeoLite2 的省级 subdivisions 聚合，
  港澳台单独列出。中国地图数据取自 python-openbmclapi（MIT）的 ECharts 地图资源，
  页面继续复用 SafeLine/Apache ECharts 世界底图；来源与许可见
  `dashboard/frontend/public/echarts/NOTICE.md`。
- 来源排行从地图画布上的浮层改为地图右侧的静态面板；窄屏时排到地图下方，不再遮挡地图。
- 概览新增筛选栏：
  - 站点范围：全局 / 仅存在站点（`website_id IS NOT NULL`）/ 单个站点；
  - 时间范围：24h / 7d / 30d。
  - 总数指标与地图、独立 IP 趋势按时间/站点过滤；QPS 保持实时 5 分钟并按站点过滤。
  - 30d 超过原始日志保留期时，页面筛选栏显示保留期提示。
- 原来 24h 请求流量图改为“独立 IP 请求数”：按 1h（24h）或 1d（7d/30d）分桶统计
  `count(DISTINCT remote_addr)`。
- `/api/summary` 改为滚动时间窗并接受 `days` / `website_id` / `only_sites`，
  返回 `ip_traffic` 与 `retention_days`；`/api/geo` 与 `/api/qps` 增加同样的站点过滤。
- 站点卡片按 SafeLine 版式重做：左侧图标/反向代理标签/今日请求与今日流量，右侧标题、
  详情、更多菜单、域名、端口与缓存/健康检查/后端标签；`/api/websites` 新增
  `today_requests` / `today_traffic`（今日原始日志聚合，按浏览器时区切日）。
  v2 没有 WAF 拦截数据，因此左侧第二项使用“今日流量”而不是伪造“今日拦截”，
  底部标签也只展示缓存/健康检查/后端，不伪造 CC/BOT/攻击等能力。
- QPS 趋势图改为 SVG renderer，柱状参数对齐 python-openbmclapi：
  `barGap: '0'`、`barMinHeight: 4`、不指定 barWidth（ECharts 自动宽度）、
  `borderRadius: [2,2,0,0]`、x/y 轴隐藏。
- QPS 卡片恢复 SafeLine 的两个动图：标题徽标的 3 柱循环动画和右上角的环形旋转图标；
  两者均为无依赖内联 SVG 动画。
- 验证：dashboard `fmt` / `clippy` / 28 tests 通过；前端 `format:check` / `lint:check` /
  `build` 通过；用 beta PostgreSQL 实测 summary/geo/qps/per-site SQL；Headless Chromium
  验证筛选 URL、世界/中国切换、排行静态布局、QPS SVG/DOM 动图、站点卡片与 390–1920 布局。
- 未改数据库结构；30d 历史仍受 `STATS_RAW_RETENTION_DAYS` 限制。

### 网关 HTTP/3 缓存与 If-None-Match（分支 `feat/gateway-h3-cache`）
- HTTP/3 的 GET/HEAD 接入与 HTTP/1.1/HTTP/2 相同的进程内缓存、`Vary` 变体与 single-flight；
  可缓存响应按 `Content-Length` 且在 `min(cache.max_entry_size, max_response_body_bytes)` 内
  先收集后写入，未缓存响应继续流式。HEAD 从缓存 GET 返回（保留 `Content-Length`、无 body），
  `If-None-Match`/`If-Modified-Since` 返回 304。
- `If-None-Match: *` 按 RFC 9110 匹配任意已缓存表示返回 304；支持多行头部与弱比较。
- 验证：gateway 63 单测 + `clippy -D warnings`；beta 库临时站点用 aioquic 在同一个 QUIC 连接
  验证 GET MISS→HIT（上游仅一次回源）、`If-None-Match: *`/精确 ETag 304；
  HTTP/1.1/HTTP/2 HEAD 命中缓存；测试站点、网关与访问日志已清理。
- 限制：h3 WebSocket/gRPC 与 0-RTT/连接迁移未实现；缓存仍无持久化/stale-while-revalidate。

### 网关 HTTP/3 请求体流式与请求字节修复（分支 `feat/gateway-h3-request-streaming`）
- HTTP/3 不再整体缓冲请求体：解析请求后 split QUIC stream，recv half 通过自定义 `Body` 直接作为
  上游 HTTP/1.1 请求体流式转发，send half 负责响应；大上传的内存占用降为单个 chunk。
- 声明 `Content-Length` 超限仍在转发前返回 413；无长度/chunked 流式累计超限中止上游请求并返回
  502（与 h1/h2 的 chunked 行为一致），两种结果都写访问日志。
- 修复请求体字节重复计数：`CountingBody` 计数器从 0 开始，访问日志取 `Content-Length` 与实际
  消费字节的较大值；h1/h2/h3 带 `Content-Length` 的 POST 不再把 body_length 记成两倍。
- H3 header 超限 431 现在写访问日志；H3 声明超限 413 改走共享 h3 handler，带 website_id/client_ip。
- 验证：gateway 63 单测 + clippy；beta 库 + aioquic：512 KiB `Content-Length` 与 chunked 上传均完整
  到达上游、访问日志请求字节 524288；2 MiB 声明返回 413、2 MiB chunked 返回 502；
  HTTP/1.1 POST 5 字节日志为 5；缓存 MISS→HIT/304 回归通过；测试数据已清理。
- 限制：h3 WebSocket/gRPC、0-RTT/连接迁移、请求 trailers 转发仍未实现。

### 网关缓存持久化与 stale-while-revalidate（分支 `feat/gateway-cache-persist`）
- 站点 `websites.config.cache.stale_while_revalidate`（秒）启用 stale-while-revalidate：条目超过 TTL
  后仍返回旧响应（带 `Age`、`X-WebGateway-Cache: HIT`），同时按 cache key single-flight 后台回源；
  刷新失败保留旧条目，下一次请求继续尝试。
- 新增 `webgateway_cache_stale_hits_total`；过期条目在 stale 窗口结束后才真正删除。
- `[server].cache_persist_path` / `GATEWAY_CACHE_PERSIST` 启用 JSON 快照持久化；
  `cache_persist_interval_secs` / `GATEWAY_CACHE_PERSIST_INTERVAL` 控制周期（默认 60s，最小 5s）。
  快照原子写入、权限 0600，优雅停机再写一次；启动时在首次配置同步后加载（避免被 `apply_config` 清空），
  丢弃超过 stale 窗口的条目。
- 验证：gateway 65 单测 + clippy；beta 库 + 本地上游：TTL=1s/stale=30s 时过期请求立即返回 cache-2、
  后台回源后下一请求得到 cache-3；快照文件 0600，重启日志 `loaded the persistent cache snapshot restored=1`，
  GET HIT（Age=17）。测试站点/日志/快照已清理。
- 限制：快照是单文件，不支持多实例共享；配置 NOTIFY 同步仍清空内存缓存（不重载旧快照）；无多级缓存。

### 网关上游 TLS native roots（分支 `feat/gateway-upstream-native-roots`）
- 新增 `[upstream_tls].native_roots` / `GATEWAY_UPSTREAM_NATIVE_ROOTS`：在 webpki 根之外加载
  操作系统 native root store（支持 `SSL_CERT_FILE` / `SSL_CERT_DIR`），用于企业内网 CA。
- 站点级 `websites.config.upstream_tls.native_roots` 可覆盖全局值，未配置时继承全局。
- 验证：gateway 66 单测 + clippy；beta 库 + 本地 HTTPS 上游（测试 CA + `SSL_CERT_FILE`）：
  native_roots=true 时返回 200 `native-root-ok`，同一 CA、native_roots=false 返回 502。
- 限制：无上游 mTLS / SNI 覆盖；native roots 依赖宿主机证书库。

### 网关跨节点健康与熔断（分支 `feat/gateway-cross-node-health`）
- 迁移 0007 新增 `backend_health`（website/backend/gateway + healthy/checked_at，FK cascade）；
  网关每次主动探测 upsert 本地结果，每 5s 读取其他节点 30s 内的 unhealthy 行并合并到后端选择。
- `health_check.breaker_cooldown_secs`（默认 30，0 关闭）：标记 unhealthy 后在该窗口内忽略恢复信号，
  冷却结束后的成功探测仍需达到 `healthy_threshold` 才恢复；被动失败同样计入。
- 新增指标 `webgateway_backends_unhealthy_remote`；本地 `webgateway_backends_unhealthy` 保留。
- 验证：gateway 68 单测 + clippy；beta 库 + 两个本地后端：10 次请求 5/5 分流；
  插入 peer 的 backend2 unhealthy 行后 7s 内 remote gauge=1，后续 10/10 请求只命中 backend1。
  测试站点/backend_health/日志已清理。
- 限制：没有请求级半开探测/熔断计数；跨节点状态依赖 DB 轮询，窗口 30s；探测仍会在上游留访问记录。

### 网关 H3 gRPC 与 trailers（分支 `feat/gateway-h3-grpc-trailers`）
- HTTP/3 `content-type: application/grpc*` 请求改用 HTTP/2-only 上游 client（h2c/TLS），
  不套 60s 超时，保留 `TE: trailers`。
- `H3RequestBody` 在请求 DATA 结束后读取 trailing HEADERS，作为 `Frame::trailers` 交给上游；
  响应 trailers 通过 h3 `send_trailers` 返回，并合并进访问日志 headers。
- 验证：gateway 68 单测 + clippy；beta 库 + Node h2c gRPC 测试服务：h3 gRPC POST 返回 200、
  响应 body 与 `grpc-status: 0`/`grpc-message: ok` trailers；请求 trailer `x-request-trailer` 到达上游。
- 限制：WebSocket over h3 未实现（h3 0.0.8 仅识别 webtransport/connect-udp，不支持 `:protocol=websocket`）；
  0-RTT/连接迁移未启用（需要重放保护设计）。

### 面板分页/排序与 CI DB E2E（分支 `feat/dashboard-pagination-ci-db`）
- `websites`/`certificates`/`gateways`/`logs` API 支持 `page`/`page_size`/`sort`/`order`，
  返回 `total`/`page`/`page_size`；排序字段白名单，未知字段回退默认，防 SQL 注入。
  `page_size=0` 保持旧的全量返回；`logs` 默认 50、最大 500。
- Logs 页接入服务端分页（上一页/下一页 + total），前端 `api.logsPage`；API 类型新增 Paged<T>。
- `.github/workflows/ci.yml` 新增 `rust-db-e2e`：构建带 uint128/btree_gin 的 PostgreSQL 镜像，
  启动后设置 `DATABASE_URL` 跑 `cargo test -p shared --locked`，并加入 ci-success 依赖。
- 验证：dashboard 29 单测 + clippy；前端 format/lint/build；beta 库 API 实测
  `/api/websites?page=1&page_size=2&sort=name&order=asc` → total=3/A/B，page=2 → C；
  `DATABASE_URL` 下 shared 集成测试 3/3 通过。
- 限制：高级筛选未实现；CI 仍不跑 HTTP/3/WS/gRPC 协议 E2E。

## 2026-12-04

### 新增 Features 规划（docs/features.md）
- 新增 `docs/features.md`：把维护者新增的三个想法（静态托管/Worker、WAF/CC/CVE、媒流体转发）
  拆成 NF-01a/01b/02/03，与 `issue-tracker.md` 的未实现项、已知缺口合并排序。
- 现状结论：v2 是纯反向代理，三个 feature 分别缺「存储/计算」「规则引擎/挑战页」「Range/大对象缓存/流协议栈」；
  列出 14 项缺口与代码位置，给出 P0–P5 路线图与估时。
- 重新排期：U-06/U-07（IP/UA 拦截、WAF/CC）解除暂缓；U-05 审计、U-20 热加载、U-23 多级缓存提前为前置条件。
- 文档索引 `docs/README.md` 增加 features.md 条目；根目录 `features.md` 增加指向正式规划的链接。

### Features 规划按维护者决策修订（docs/features.md）
- 决策落档：Worker 兼容 Cloudflare Workers API + 部分 Node.js（D-1）；静态内容存数据库、启动/同步下发到节点磁盘（D-2）；
  每站点静态内容 ≤16 MiB（D-3）；媒体改为**音频推流**并按站点配置转发（D-4）；
  Worker/静态托管挂在网站配置上按 path 匹配，不新增独立静态站点（D-5）；流量计费/配额暂不做（D-6）。
- 文档重写：NF-01 站点级静态托管（`website_assets` 表 + 16 MiB 约束 + 原子切换 + GC）、
  NF-02 站点级 Worker（`deno_core`，CF API + Node 子集）、NF-03 WAF/CC/CVE、NF-04 音频推流（RTMP publish 透传）。
- 缺口由 14 项收敛为 12 项：Range/206、大对象缓存、B-19 字节统计降级为可选增强（16 MiB + 音频推流后不再阻塞）。
- 路线图：P0 地基 2–3 周 → P1 静态 2.5–4 周 → P2 Worker 9–12 周 → P3 WAF 8–10 周 → P4 音频推流 3.5–5 周。

### 问题汇总（issue.md）
- 新增根目录 `issue.md`：汇总维护者本轮提出的 13 条面板问题（A-01～A-13）与 2 条错误页问题（E-01～E-02），
  每条含代码位置核实、建议做法、优先级与估时；并合并 issue-tracker 的 8 组既有未解决项与 7 条规划待确认项。
- 结论：无 P0 线上故障；11 条为纯前端或小改 API，A-10（TOTP 绑定状态）与 E-01（自定义错误页）需后端改动；
  A-04/A-07/A-10 需要先澄清；E-01 建议复用 features P0 的静态资源通道（`website_assets`）。
- 给出 4 个处理批次（1–2 天 / 1 周 / 1–1.5 周 / 2–3 天）与验收口径；`docs/issue-tracker.md` 顶部增加指向 `issue.md` 的链接。

### 问题汇总迁移与决策落档（docs/issue-summary.md）
- 新增 `docs/issue-summary.md`（从根目录 `issue.md` 迁移并补全）：15 条 UI 问题、8 组既有未解决项、2 条待确认。
- 落档 5 项决策：访问情况为独立页面（D-A1）、TOTP 建议绑定可跳过（D-A2）、地理分布增加 zoom-range（D-A3）、
  节点默认隐藏 7 天且提供过滤按钮（D-A4）、错误页未配置回退全局内置、配置则站点级（D-A5）。
- 根目录 `issue.md` 恢复为维护者原始记录 + 指向 `issue-summary.md` 的链接；`docs/README.md` 增加索引；
  `docs/issue-tracker.md` 顶部指针改为 issue-summary.md。
- `docs/features.md`：WAF 增加 BlazeHTTP 回归测试（33,669 条黑白样本，检出率/误报率/准确率/耗时），
  新增 W-9（1–1.5 周）与 CI 阈值门禁；P3 估时 8–10 周 → 10–12 周、总量 6–8 → 7–9 个月；U-31 备注可先接 CI。

### 问题汇总修订：zoom-range 与心跳刷新
- A-03 澄清：zoom-range 是**数值区间过滤**（按请求量 min/max 过滤显示的区域/节点），不是地图缩放；
  地图保持不缩放，同时过滤 (0,0) 与空坐标。D-A3 与验收口径同步更新。
- A-09 调整为相对时间每 1s 本地刷新（不额外请求），节点列表 20s 轮询保持不变。

### 决策收尾：音频推流暂缓、16 MiB 口径确认、新增 A-14
- docs/features.md：NF-04 音频推流标记**暂缓**（D-4），P4 从路线图移除；总量 7–9 → **6–7 个月**；
  §8 的音频协议问题标记搁置。D-3 确认为「每站点静态资源**总量** 16 MiB」。
- docs/issue-summary.md：Q-1/Q-2 关闭（§4 改为已确认），新增 **A-14**：地理图宽高比难受 +
  `GeoMap.vue:301` 的「SafeLine 2D」品牌字样需去掉；UI 问题 15 → 16 条，批次 1 与验收口径同步。
- 根目录 issue.md 原始记录追加第 14 条。

### 面板问题 A-01～A-14 实现（2026-12-04）
- 概览布局（A-01/A-02）：指标区右侧改为「请求/响应字节卡 + 实时 QPS」固定列；字节卡两列紧凑排布；
  `.dashboard-map-grid` 子项补 `min-width: 0` 并在 1320px 断点堆叠；统一 `.card-header` 高度。
- 地理分布（A-03/A-14）：新增请求量 min/max 区间过滤（两段 slider，不改地图缩放，重置恢复全量），
  过滤空坐标与 (0,0) 光点；容器固定 `aspect-ratio: 16/9`（窄屏 4/3），footer 仅保留 `Apache ECharts`，
  注释中的第三方品牌一并移除。
- 证书签发阶段（A-05）：迁移 0008 增加 `certificates.issuance_stage`/`issuance_stage_at`；
  vendor acmex 增加可选 `with_progress` 回调（account/order/challenge/dns/validation/issue/download/done），
  阶段写入单调递增；证书页展示步骤条与阶段更新时间。
- 访问日志筛选（A-06）：`/api/logs` 新增 `status`、`host`、`remote_addr`、`path`、`website_id`、
  `invalid_host`、`header`、`from`、`to`，保留服务端分页（`count(*) OVER ()` 单次查询）；
  前端改为服务端筛选表单并移除客户端过滤；迁移 0008 增加 host、未匹配站点与 headers GIN 索引。
- 节点（A-07/A-08/A-09）：`/api/gateways` 默认 `active_days=7`、`0` 返回全量，前端「显示历史节点」开关；
  卡片名称为标题、节点 ID 为可复制副行；最后心跳显示本地绝对时间 + 每秒本地刷新的相对时间。
- 设置与 TOTP（A-10/A-11）：设置页改为左侧分组锚点 + 右侧行式表单；新增
  `GET /api/auth/totp/status`、`POST/DELETE /api/auth/totp/bind`，自助绑定独立
  `users_client_secrets`（可解绑；创建账号时的 TOTP 不计为“已绑定”；管理员重置 TOTP 会同时清除自助绑定）。
- 导航与外壳（A-04/A-13）：访问日志从「网站管理」拆出为独立「访问情况」菜单；
  header 分隔线与侧栏边框对齐；新增桌面侧栏折叠按钮并以 `wg.sidebar` 记忆。
- 图表主题（A-12）：`chartTheme()` 增加 `--chart-1..6`/`--chart-grid` 两套 palette，所有图表使用统一调色板，
  QpsChart tooltip 改为纯文本，移除内联颜色字符串。
- 文档：`docs/issue-summary.md` 将 A-01～A-14 标记完成并更新批次；`docs/issue-tracker.md` 新增 B-32，
  更新 P-09 / U-26 / schema v8。
- 验证：`cargo fmt --all`、`cargo clippy --workspace --all-targets`、`cargo test -p dashboard -p shared`、
  `vue-tsc --build`、oxlint/eslint、prettier、`vite build` 全部通过。

### 面板问题测试环境验证（192.168.2.8，2026-12-04）
- 数据：从生产 10.240.0.1 只读导出（`pg_dump -Fc`）并恢复测试库 `webgateway_local`；仅读取生产库，
  未在生产执行任何写操作。测试库由 schema 6 升级到 8（迁移 0007/0008），保留 6 站点 / 2 证书 / 6 节点 /
  约 4.7 万条访问日志。恢复前已备份原测试库到 `/opt/webgateway/backup/`。
- 部署：systemd 替换 `/opt/webgateway/bin/{dashboard,gateway,webgateway-mnt}` 与 `panel/`，
  旧二进制/面板/环境文件均备份；测试环境沿用生产 `SECRET_ENCRYPTION_KEY` 以解密导入的 TOTP/证书/DNS 凭据。
- Playwright 验收（1600×900、1280×800）：无横向滚动；地图 16:9 且无 SafeLine 字样；QPS 位于指标区右列；
  字节卡在 1280 宽下改为单列、数值不截断；节点「显示历史节点」6 → 7；日志 `status=502` 过滤后 1 条 /
  总数 1；TOTP 绑定 → 已绑定 → 解绑 → 未绑定四态通过；待签发证书显示 7 步进度条。
- EXPLAIN：`status=502` 改为先取匹配 response id 再按 id 查请求，47k 日志下 478ms → **3.9ms**，
  使用 `access_response_logs_*_status_responsed_at_idx`；`lower(host)` 走新表达式索引
  `access_request_logs_*_lower_requested_at_idx`；`website_id IS NULL` 走未匹配站点部分索引。
- 修复验证中发现的问题：日志/节点轮询与筛选请求竞态（旧响应覆盖新结果）、`invalid_host=1` 参数解析
  （现同时接受 1/0/true/false）、窄屏字节卡截断。
- 清理：删除验证用的临时 pending 证书与历史节点；删除本地/测试机上的原始 dump 与临时脚本；生产数据副本
  仅保留在测试库。

### 面板布局与 QPS / 地理图微调（2026-12-04）
- 概览：流量拆成「请求流量」「响应流量」两张独立卡片；QPS 仍在指标区右列（2 card 高 × 1 card 宽）；
  「独立 IP 请求数」移到地图右侧，与 QPS 同一列，宽度严格对齐。
- 顶部/底部共用同一套栅格轨道 `1.25fr / 1fr / 0.8fr / 1.2fr`：请求卡 > 错误卡 > 流量卡，QPS/IP 为最右列；
  1600 宽实测 QPS/IP 均为 363px（QPS 高 225px = 两行指标卡），IP 高 494px = 地图高；1280 宽均为 272px。
- 地理分布：区间控件改回 ECharts 内置 continuous visualMap（`calculable`，图内滑杆）；
  拖动后通过 `datarangeselected` 同步排行与页脚；移除来源/节点光点，区域、独立 IP 折线与 QPS 统一主题色。
- QPS：后端改为 5 秒桶（请求数除以 5），前端 5 秒轮询、60 个柱（5 分钟窗口）；`axisPointer` 改为虚线，
  修复悬停柱子被阴影矩形压成黑色的问题。
- 测试环境 192.168.2.8 已重新部署并验证：QPS API 60 点 / 5s 间隔；visualMap 拖拽后来源国家 35→2、
  请求 5,736→4,632；1600/1280 下 QPS 与 IP 同宽（321/241px），无横向滚动。

### 错误页项目出处（E-02，2026-12-04）
- 网关 HTML 错误页 footer 增加 `Powered by WebGateway` + GitHub 链接（`rel="noopener noreferrer"`）；
  节点信息与署名分列显示，节点为空时仅显示署名。
- 新增 `[server].error_page_attribution` / `GATEWAY_ERROR_PAGE_ATTRIBUTION`（默认 true），
  自托管部署可关闭外链；`config.example.toml`、`docker.env.example`、`docs/gateway.md` 已同步。
- 测试：gateway 70 个单测通过；测试环境 192.168.2.8 重启 gateway 后，`Accept: text/html` 的未知 Host
  返回带署名的 HTML，`Accept: */*` 仍返回纯文本 `Not Found`。

### 技术债：审计日志 / 配置热加载 / 依赖审计（U-05、U-20、U-32，2026-12-04）
- **U-05 审计日志**：迁移 0009 新增 `audit_logs`（user_id 可空、无外键，保存用户名/角色快照）；
  受保护路由的 POST/PUT/PATCH/DELETE 在响应后异步记录操作者、方法、路径、状态码与来源 IP，
  登录成功/失败/限流单独记录；新增 `GET /api/audit-logs`（仅 admin）与面板「审计日志」页
  （用户名/动作/搜索/时间筛选、分页、自动刷新）。测试环境验证登录 + TOTP 绑定/解绑生成 5 条记录。
- **U-20 配置热加载**：gateway 收到 SIGHUP 后重读 `config.toml`，现在可热应用 bind/ports、
  HTTP/3 端口与并发、metrics、max_connections/header/body/connect_ports、rate limit、
  upstream TLS（重建客户端并重读 CA）、节点身份（同步 gateways 行）、cache_max_size_bytes、
  cache_persist_path/interval、error_page_attribution；证书/站点仍走 PostgreSQL NOTIFY。
  TCP 与 HTTP/3 共享可伸缩连接上限，bind 变更先停旧 accept loop、失败恢复旧监听，
  网站贡献的端口在替换配置端口时保留。仅 machine_id 与 env 文件修改仍需重启
  （SIGHUP 不重读 env 文件）。
  临时 gateway 实测端口/bind/HTTP3/metrics/节点/限流/错误页署名切换均生效，bind 失败可恢复。
- **U-32 依赖审计**：CI 新增 `dependency-audit` job：`cargo audit` + `pnpm audit --prod --audit-level high`；
  `.cargo/audit.toml` 记录两条未编译进二进制的 SQLx 可选驱动告警（rsa 0.9.10 / libsqlite3-sys）。
  依赖升级：hickory-resolver/proto 0.25.2 → 0.26.4（acmex 适配新 API）、url 2.5.8 → 2.5.9、
  curve25519-dalek 5.0.0 → 5.1.0、pin-project-lite 0.2.19；PEM 解析从 unmaintained 的
  `rustls-pemfile` 迁移到 `rustls-pki-types`；`cargo audit` 退出 0 且无警告，`pnpm audit` 无已知漏洞。
- 验证：workspace clippy/tests（dashboard 32、gateway 74、shared 22 + 3 集成）、前端
  type-check/lint/build 通过；测试环境 schema 9、审计页无横向滚动。

### 站点级自定义错误页与站点资源（E-01，2026-12-04）
- 迁移 0010 新增 `website_assets`：站点资源（BYTEA + content_type + etag + size），
  主键 `(website_id, path)`，单资源 16 MiB；API 事务内按站点锁校验 16 MiB 总量。
- API：资源列表、下载、PUT 原始 body 上传、DELETE；写接口要求 admin/user，自动进审计日志；
  写入后 bump `websites.updated_at`，网关复用现有 NOTIFY/水位同步。
- 网关：配置同步加载站点资源与 `config.error_pages`（400–599 → 资源路径）；
  TCP/HTTP 与 HTTP/3 响应后按状态码替换为站点资源（保留状态码，补 content-type/etag，
  清理 content-encoding/range，HEAD 只发头）；未配置或资源缺失时保持原响应。
- 面板：站点编辑弹窗新增「自定义错误页」映射与「站点资源」上传/列表/删除/占用进度。
- 验证：测试环境 schema 10；临时站点自定义 404 返回 CUSTOM-404-OK，HEAD content-length=80、
  body 为空；删除资源后回退；面板显示 404→/.wg/404.html 与 80 B 资源。
- 测试：dashboard 39、gateway 89、shared 23 + 3 集成；前端 type-check/lint/build 通过。

### 静态托管完整版（S-1/S-2/S-3 + PR-1/PR-3，2026-12-04）
- 站点 `config.static` 支持 enabled/index/spa/cache_control；网关在站点解析后、缓存/上游前直接返回
  命中站点资源的 GET/HEAD，支持路径归一化、目录 index、SPA 无扩展名回退；HTTP/3 也走同一处理器。
- Range/206：单区间 `bytes=start-end` / `start-` / `-suffix`，`If-Range` 强 ETag 匹配，
  非法/多区间 416 + `Content-Range: bytes */total`；HEAD 保留 206/416 头。
- 预压缩：优先 `/path.br`，其次 `/path.gz`（Accept-Encoding/q），自动加 Content-Encoding 与
  Vary；直接 .br/.gz 请求不重复编码。
- 静态指标：`webgateway_static_hits_total`、`static_not_modified_total`、`static_not_found_total`、
  `static_range_total`、`static_precompressed_total`。
- 纯静态站点允许空 backends（面板/API 校验）；纯静态非 GET/HEAD 返回 405。
- 可选磁盘镜像：`[server].static_dir` / `GATEWAY_STATIC_DIR`，按站点/版本 SHA-256 写
  `<root>/<site_id>/<version>/`，原子 current symlink，GC 旧版本与已删除站点；目录 0700/文件 0600。
  服务仍从内存读取；systemd `ProtectSystem=strict` 需 `ReadWritePaths`。
- 验证：测试环境静态站点 Range 206、416、gzip 变体、纯静态 405、磁盘 current/权限/GC 均通过。
- 测试：dashboard 39、gateway 89、shared 23 + 3 集成；前端 type-check/lint/build 通过。

### 两步 TOTP 绑定（2026-12-04）
- 迁移 0011 新增 `users_totp_pending`；`POST /api/auth/totp/bind` 只生成待确认 secret + QR SVG，
  返回 `bound:false`，旧 secret 继续有效；`POST /api/auth/totp/confirm` 输入 6 位码验证后才原子替换。
- 10 分钟过期、5 次错误上限；确认成功消费 TOTP step，避免同一验证码重放登录；解绑/管理员重置清 pending。
- 面板：二维码 + secret/otpauth + 验证码输入；确认前不显示「已绑定」，关闭/取消不再误报成功。
- 验证：API bind→confirm→status→unbind；Playwright 验证 QR、确认前未绑定、确认后已绑定。
- 测试：dashboard 41、shared 24 + 3 集成。

### 静态资源磁盘 serving（2026-12-04）
- 配置 `static_dir` 后，静态 GET/Range 优先从 `current` 版本目录读取；Range 直接 seek，
  不再整文件读入；文件缺失或长度与 DB 元数据不一致时回退内存副本。
- 全量/预压缩/HEAD/304 行为不变；磁盘与内存保持同一 ETag/content-type。
- 验证：测试环境改磁盘文件后 Range 返回磁盘内容；无磁盘文件时回退内存。

### 多级共享缓存 L2（U-23，2026-12-04）
- 新增 `[server].cache_dir` / `GATEWAY_CACHE_DIR`：L1 未命中时从按 cache key SHA-256 分目录的
  共享磁盘 L2 读取并回填；写入临时文件 + rename、0600，按 Vary 变体分文件。
- 跨实例可共享同一目录；L2 失效在本实例执行，其他实例 L1 到 TTL/stale 窗口失效。
- 指标 `webgateway_cache_l2_hits_total` / `webgateway_cache_l2_stores_total`。
- 验证：L2 站点 MISS→HIT，重启网关后首个请求仍 HIT（L1 空、L2 命中）。
- 测试：gateway 103。

### 站点配置历史与回滚（U-05，2026-12-04）
- 迁移 0012 `website_versions`：create/update/delete/rollback 完整快照，每站点保留 50 条；
  无 FK，删除站点/用户后历史保留。
- API 版本列表 + 回滚；回滚从服务端快照重新校验并 bump `websites.updated_at`，网关精确失效/同步。
- 面板站点卡片「历史」弹窗、恢复确认；view 角色隐藏恢复。
- 验证：创建→更新→回滚名称恢复；删除站点历史保留。
- 测试：dashboard 48（含真实 PG 集成）、shared 25。

### 跨实例缓存失效 + L2 容量（U-23，2026-12-04）
- `remove_hosts` 写 Host tombstone；各实例每 5s 轮询，仅失效对应 Host 的 L1/L2。
- `cache_dir_max_bytes`（默认 512 MiB，0 不限）写入后按 mtime 回收旧 L2 文件；SIGHUP 可更新上限。
- 指标 `cache_l2_evictions_total` / `cache_l2_remote_invalidations_total`。
- 验证：跨实例 tombstone、通配符、容量回收单测；gateway 108。

### 精确缓存失效（PR-5，2026-12-04）
- `Site.updated_at` 来自 `websites.updated_at`；配置同步只失效 revision 变化站点、删除站点、
  Host 改绑/移除涉及的缓存；证书-only 同步不清缓存。
- `Cache::remove_hosts` 归一化大小写/端口/尾点，支持通配符子域与所有 Vary 变体，并维护 LRU/size/指标。
- 验证：两个缓存站点 A/B 均 HIT；更新 A 后 A 变 MISS、B 仍 HIT。
- 测试：gateway 102。

## 2026-12-05

### L2 缓存内容寻址去重（U-23 后续）
- 共享磁盘 L2 改为索引 + 内容寻址 body：索引 `<sha256(key)>/<vary>.json` 只存元数据，
  body 以原始字节存放在 `.objects/<sha256(body)>`，同一响应体只落盘一份。
- 多 Host/多 key/Vary 的重复 body（如各站点同一静态资源）共享同一文件；不再 base64 内联，
  磁盘占用减少约 33% 的编码膨胀。
- 失效/删除 Host 后扫描索引，回收无引用 body；容量仍按 mtime 回收索引与 body 文件。
- body 缺失时索引按 miss 处理并自动删除，不返回错误数据。
- L2 格式版本升到 2；旧 v1 条目不再读取，由容量回收或同 key 重写淘汰。
- 测试：gateway 112（新增去重、body 缺失、clear 回收、旧格式忽略 4 个单测）。

### ETag / Age 校正与面板 API 基址（B-18/B-20，2026-12-05）
- 上游无 ETag 时生成的弱 ETag 改用 SHA-256 前 128 位，替换非加密的 DefaultHasher，跨重启稳定。
- 缓存命中 `Age` = 上游 `Age`/`Date` 校正后的初始年龄 + 驻留时间（RFC 9111）；
  该初始年龄随 L1 快照与 L2 索引保存，旧快照缺省为 0。
- 面板 API 基址改为构建期 `VITE_API_BASE`（默认同源 `/api`），不再写死前缀。
- B-19 复核：WS/CONNECT 已有隧道关闭行字节统计（握手行 0 属预期），不重复实现。
- 测试：gateway 114（新增弱 ETag 稳定性、Age 校正 2 个单测）；前端 format/type-check/lint/build 通过。

### 访问日志落盘与 env/machine_id 热加载（U-22/U-20，2026-12-05）
- 新增可选 JSON-lines 访问日志文件（`access_log_file` / `GATEWAY_ACCESS_LOG_FILE`），
  每事件一行、权限 0600，与数据库重试互相独立；按大小轮转并保留 N 个 `.N` 文件。
- `GATEWAY_ENV_FILE`：启动与 SIGHUP 都重新解析 env 文件（KEY=VALUE，文件值覆盖进程环境），
  修改 `/etc/webgateway/gateway.env` 后 SIGHUP 即可生效。
- `machine_id` / `machine_id_file` 可在 SIGHUP 时重新解析；变化时旧 gateways 行标记 offline
  并注册新行，心跳使用新 id；`DATABASE_*` 仍需要重启（连接池不重建）。
- 测试：gateway 120（新增文件 sink 3 个、env 文件 2 个、machine_id 替换 1 个单测）。
- 验证（preview 192.168.2.8，commit 4f19219）：access.log 写入 JSON 行并 0600；SIGHUP 修改
  `GATEWAY_ACCESS_LOG_FILE` 后立即切换、恢复后切回；L2 `.objects/<sha256>` 与 ETag 一致，
  临时启用缓存站点验证 HIT 与配置回滚后的条目/body 回收（站点配置已还原）。

### 静态站点路由判存与路径重写（2026-12-05）
- SPA 回退不再吞掉后端路由：只有无扩展名、未命中资源、未命中 rewrite、未命中显式后端规则的
  路径才返回首页；命中显式后端规则的请求交给代理。
- 新增站点 `rewrites`：`/api/{name}/*` → `/api/method?name={name}&params=*` 这类路径/查询重写，
  支持方法过滤、单段/剩余路径捕获，在静态查找前执行（缓存键仍用原始 URL）。
- 匹配采用 FastAPI/Starlette 路径参数：`{name}`、`{name:path}`、`{name:int}`、
  `{name:float}`、`{name:uuid}`；尾部 `*` 等价 `{rest:path}`；字面文本转义、整段锚定、
  参数名唯一，未知转换器报错。
- 正则匹配：`match` 含 `(?P<name>...)`/`(?<name>...)` 时自动当正则（或 `regex: true`），
  命名组在 `target` 用 `{name}` 复用；可选组未参与时为空串。
- 解析/校验抽到 `shared::rewrite`，gateway 与 dashboard API 共用。
- 面板站点表单新增“路由重写”编辑（含正则开关）；API 校验非法正则/规则与无后端配置。
- 测试：shared 34、gateway 130、dashboard 53；前端 format/type-check/lint/build。
- 验证（preview 192.168.2.8，commit cec0295）：`/rx/(?P<name>[^/]+)/(?P<rest>.*)` 命名组
  重写返回 manifest JSON、`regex:true` 的 `/plain/.*` 命中 robots、可选组 `/opt/a` 生效，
  `/rx/a`/`/missing` 静态 404；测试后配置已还原。
- 验证（preview 192.168.2.8，commit 9e942da）：`{file_path:path}` 捕获多段路径、
  `{id:int}` 过滤非数字、`{id:uuid}` 校验 UUID，非法值均静态 404；测试后配置已还原。

### 静态资源 MIME 与 SPA + API 项目托管（2026-12-05）
- dashboard 资源 MIME 推断补充 xml/webmanifest/wasm/map/字体/媒体/markdown 等；面板上传在
  浏览器不知道类型时不再强制 `application/octet-stream`，交给后端按扩展名推断。
- `docs/deployment.md` 新增 7.1：Vue history SPA + FastAPI 后端的托管配方（static/spa、
  `/api/*` → `/api/v0/*`、`/api/changelog` → `/update.md`、可选 `/docs`/`/openapi.json`、
  SSE、16 MiB 资源配额与上传方式）。
- 验证（preview hmos 站点）：上传 33 个资源（1.33 MiB）后，SPA 路由、assets MIME、
  `/api/market_info`、`/api/changelog`、SSE `/api/sync_status/stream` 均正常。
- 验证（preview 192.168.2.8，commit 9c0ce1d）：临时给 storage 站点启用 static+spa，并配置
  后端 rule `/robots.txt` 与 rewrite `/wgtest/{name}/*` → `/manifest.json?name={name}&rest=*`：
  `/robots.txt` 200 走后端、`/wgtest/a/b` 返回 manifest JSON、`/wgtest/a` 与 `/manifest.json`
  静态 404、访问日志保留原始路径；测试后配置已还原。

## 2026-12-07

### 站点控制台与文件管理
- 站点列表不再用大弹窗编辑：新增独立控制台 `/websites/{id}`（新建为 `/websites/new`），
  左侧一级菜单保持「站点」不变；控制台分「配置 / 文件管理 / 历史」三个视图。
- 控制台头部新增 `SwitchBar` 滑动分段控件（与看板中国/世界切换同类）切换三个视图；
  基础信息字段改用 `InputEdit` 浮动标签输入，原 hint 保留为 title 提示。
- 新增站点请求头编辑器：`config.headers.set/remove`，`SwitchBar` 切换设置/移除，
  `InputEdit` 编辑名称/值；支持 `$remote_addr`/`$scheme`/`$host`，可恢复默认四个头；
  启用后不再自动补默认头，名称/重复/设置-移除冲突/换行在前端与 dashboard API 两侧校验。
- 配置页：左侧基础信息、后端匹配规则、路由重写、缓存/健康检查、静态托管、错误页；
  右侧概览（站点 ID/创建更新时间/后端数/资源占用）；保留未保存提示与离开确认。
- 历史页：原站点历史弹窗迁移到页面，仍支持分页与回滚。
- 新增 `GET /api/websites/{id}`：只返回持久化配置与时间戳（不含今日统计），供控制台直接打开/刷新。
- 文件管理：
  - 目录过滤 + 路径搜索；单文件/整目录上传；文本、图片、PDF、音频、视频预览；
    下载与删除；复用 `website_assets` 与 16 MiB/站点配额。
  - 文本预览上限 1 MiB；HTML/JS 按文本渲染，PDF 用同源 iframe；二进制类型引导下载。
  - PDF 站点资源单独放宽 `frame-ancestors 'self'` + `X-Frame-Options: SAMEORIGIN`；
    上传的 HTML 资源仍走 deny-all CSP（不内嵌执行）。
  - 暂不支持在线编辑、重命名、移动（按维护者要求）。
- 权限沿用原接口：配置保存 admin/service，文件写入 admin/service/user，view 只读。
- 测试：dashboard 56、gateway 130、shared 34 + database_init 2 + stats_rollup 1；`cargo fmt`、
  `clippy -D warnings` 通过；前端 prettier/oxlint/eslint/vue-tsc/vite build 通过。
- 按维护者要求**未部署**测试环境；下次部署需同时更新 dashboard 二进制（新 API）和面板。
- 文档：修正 `RECOVER-WORKSPACE.md` 基线、`docs/issue-tracker.md` 当前状态与 U-17 矛盾；
  `AGENT.md` 增加站点控制台/文件管理/文档一致性/hmos/协议优先级约束。

## 2026-12-10

### 面板视觉统一与 OpenAPI（下一轮）
- 页面头部统一为「标题 + 副标题 + page-actions」：概览、站点、证书、DNS、节点、访问情况、
  审计日志、用户、设置都补齐副标题与操作区；站点卡片的“打开”改用标准文本按钮。
- 站点列表三点菜单只保留删除，不再出现与页面编辑重复的“编辑”入口；点击标题/打开进入独立控制台。
- 设置页新增「API 文档」分区，链接到受保护的 `/api/openapi.json`。
- 新增 `GET /api/openapi.json`：需要 dashboard 会话或服务令牌；文档编译期内嵌
  `dashboard/backend/openapi.json`，覆盖 32 条 API 路径与 cookie/bearer 两种安全方案。
- 增加 OpenAPI 文档解析测试，防止路由增删后规范未同步。
- 测试：dashboard 56、gateway 130、shared 34 + database_init 2 + stats_rollup 1；
  前端 prettier/oxlint/eslint/vue-tsc/vite build 通过。
### 确认弹窗与悬浮提示（2026-12-10）
- 新增全局确认服务 `confirmAction()` + `ConfirmHost`：所有删除/撤销/重置/回滚/放弃修改等
  `window.confirm` 全部替换为项目内 `AppModal`，支持标题、危险色、确认/取消文案与异步结果。
- 覆盖站点、证书、DNS、用户、TOTP 解绑、站点资源删除、历史回滚、未保存离开等操作。
- `InfoTip` 改为 Teleport 到 body 的 fixed 气泡：按视口自动上下翻转、左右夹取、
  箭头跟随触发点；不再被 card/overflow/stacking context 裁剪，滚动/缩放/Escape 自动关闭。
- 测试：前端 prettier/oxlint/eslint/vue-tsc/vite build 通过；dashboard 56 / gateway 130 /
  shared 34 + 3 集成测试保持通过。

### 日志客户端地理位置：中国详细 + 国外国家（2026-12-10）
- 地理位置改为「ip2region xdb + MMDB」：中国（含港澳台）返回省/市/ISP，
  非中国只返回国家，避免免费库城市字段造成误报。
- `/api/logs` 每条记录附加 `geo: { country, country_name, province, city, isp } | null`
  与顶层 `geo_configured`；查询时解析，不写回日志表。
- 日志表格 IP 下显示「国家 · 省 · 市」，详情额外显示运营商；未配置/私网显示未知。
- 新增 `IP2REGION_XDB` / `IP2REGION_XDB_V6`；`GEOIP_MMDB` 作为国家兜底。
  数据文件不随仓库分发（ip2region Apache/MIT，MMDB 按各自许可）。
- 测试：dashboard **59**、gateway 130、shared 34 + 3 集成；前端
  prettier/oxlint/eslint/vue-tsc/vite build 通过。

### 分支收敛与合并策略（2026-12-10）
- 清理 9 个历史 feature 分支（本地/远端）；`feat/dashboard-map-qps-site` 的内容已由
  `1bfe02d` squash 落地，分支 tip 保留为 `archive/feat/dashboard-map-qps-site` tag。
- 现仅保留 `master`、冻结的 `v1` 与归档 tag；新增 `docs/branch-strategy.md` 和
  `scripts/branch-audit.sh`，统一 squash merge、合并即删、已落地分支先归档的规则。
- U-33 标记为完成。
## 2026-12-11

### 文件管理专项（P1-12）
- 信息架构：面包屑、当前目录/总文件数、类型筛选（文本/图片/音视频/PDF/其他）、
  子目录卡片与目录进入；新建空文件夹用隐藏标记 `.wg-folder` 表示，列表不把标记当文件。
- 操作：重命名、移动、复制（文件与递归目录）、批量选择删除、批量下载、目录删除；
  上传前/目录上传前显示目标路径并确认覆盖；拖拽文件上传到当前目录。
- 在线编辑：文本资源（≤1 MiB）在控制台内编辑；保存前显示新增/删除行数确认；
  使用 `If-Match` ETag 做乐观并发，冲突返回 409 并提示是否强制覆盖。
- API：新增 `POST /api/websites/{id}/assets/move`、`/copy`、`/delete`；
  `PUT .../assets/{path}` 支持 `If-Match` 与 `If-None-Match: *`，冲突 409；
  OpenAPI 同步新增 `AssetMutation`/`AssetDeleteRequest` 与操作路径。
- 安全边界不变：路径 normalize、每站点 16 MiB、admin/service/user 可写、view 只读；
  文本编辑仍按纯文本保存，HTML/JS 不作为可执行页面预览。
- 前端样式：面包屑、批量条、目录卡片、勾选框、拖拽提示、编辑器与路径弹窗；沿用项目 CSS。

### GeoIP 数据源与运维（P1-1～P1-7）
- GeoIP 加载改为“显式路径失败后继续尝试默认路径”，不再因一个错误的环境变量静默关闭全部地理数据；
  新增 `geo_source`、`geo_database_date` 与每个数据库实际路径（`/api/geo` 同时返回）。
- 新增 `scripts/update-geoip.sh`：默认下载 DB-IP **country** Lite（CC BY 4.0，约 8 MB，
  自动回退前两个月；`MMDB_VARIANT=city` 可换 125 MB 城市库）与 ip2region v4/v6，
  校验 gzip/MMDB 元数据/xdb 版本，原子替换并生成
  `geoip-manifest.json`（大小、SHA-256、来源、版本、安装时间）。
- 新增 `docs/geoip.md`：更新步骤、环境变量、默认搜索顺序、内存与许可署名。
- 面板地理卡片显示数据源/日期；启用 ip2region/DB-IP 时展示对应回链（DB-IP CC BY 4.0）。
- 新增可选真实数据测试：只有 `data/geoip` 存在对应文件时才验证中国省市/国外国家/MMDB 国家，
  CI 未安装数据时自动跳过。

### 契约、导航守卫与 CI（P1-8～P1-11）
- OpenAPI 增加 `GeoLocation`、`AccessLog`、`AccessLogPage`、`GeoNode`、`GeoSummary`，
  `/api/logs` 与 `/api/geo` 不再使用不透明 object；契约测试断言这些 schema 与引用。
- 路由层新增全局 `setNavigationGuard`：站点控制台有未保存修改时，侧栏/面包屑/浏览器后退
  都走同一确认框；登录失效与主动登出跳过守卫。
- CI 新增 report-only `branch-audit` job：输出未合并分支但不阻断 `ci-success`。
- 新增 `scripts/smoke-browser.mjs`（puppeteer-core + 本地 Chrome）：TOTP 登录、
  概览、站点列表、控制台三视图、访问日志、设置页只读 smoke，输出截图与页面/控制台错误。

### 环境与验证
- 生产 orphan 容器 `webgateway-dashboard-backend`/`webgateway-dashboard-frontend`
  （2026-10-02 创建、已退出、无端口/卷）先导出 inspect 备份再删除；`webgateway_v1`
  项目的 `webgateway-gateway`/`webgateway-pg` 保留（旧 v1 数据卷）。
- 生产浏览器只读 smoke 通过：登录、概览、站点列表、控制台三视图、日志筛选、设置均无页面错误。
- 生产/测试 GeoIP 数据更新为 DB-IP country 2026-12 + ip2region v4/v6；生产 dashboard
  RSS 由约 114 MB 降到约 60 MB（`/api/geo` 70 个国家，chart 正常）。
- 测试环境部署后浏览器 smoke 通过（新文件管理面包屑/三视图），health 200/schema 12。
- 文件 API 端到端 smoke：临时站点创建 → 上传 → `If-Match` 冲突 409 →
  `If-None-Match: *` 冲突 409 → 正确 ETag 保存 → 移动 → 复制 → 列表 → 批量删除 →
  删除站点；全部通过并清理临时数据。

### 生产 preview.18 发布（2026-12-11）
- 提交 `12476ef`，tag `v0.1.0-preview.18`；CI（master 与 tag）通过，GitHub Release 产出
  `webgateway-linux-amd64.tar.gz`。
- 生产 image `webgateway:0.1.0-preview.18-release`；备份
  `/opt/webgateway/backup/release-0.1.0-preview.18-20261211T141314Z`；dashboard 重建、
  gateway 热更新、`/health` 200/schema 12；面板 `assets/index-WL0VyecK.js`。
- 生产 GeoIP 切到 DB-IP country 2026-12 + ip2region xdb；`geo_source=ip2region+mmdb`、
  `geo_database_date=2026-12-11`；dashboard RSS 约 57 MB。
- 生产浏览器 smoke 通过（登录/概览/站点/控制台三视图/文件管理面包屑/日志/设置，0 页面错误）。
- 发布时 GitHub Release 资源下载在本机与生产均超时（SSL EOF/极慢）；改用本地
  `package-release.sh --version 0.1.0-preview.18` 生成等价归档，上传后执行 release 脚本的
  远端部署段；镜像 `/app/VERSION` 与归档 `VERSION` 均校验为 `0.1.0-preview.18`。
- `release-prod.sh` 新增 `--asset PATH` / `RELEASE_ASSET`，可直接复用本地
  `package-release.sh` 归档（仍校验 sha256 与 VERSION），避免 Release 资源不可达时卡住。

## 2026-12-13

### WAF/CC 最小试点（P2）
- 站点配置新增 `websites.config.waf`（无新表/迁移）：`enabled`、IP/CIDR 名单、
  User-Agent 子串名单、每站点+每客户端 IP 的固定窗口 CC。
- 网关在限流/静态/缓存/上游之前执行：IP/UA 命中 403，CC 超限 403 或 429；
  响应带 `X-WebGateway-WAF: ip|ua|cc`，CC 带 `Retry-After`，拒绝正常写访问日志。
- 新增 `gateway/src/waf.rs`（CIDR/UA 匹配、进程内 CC 计数、内存上限）；
  dashboard API 校验模式、CIDR、规则数量/长度、CC 窗口/状态码；OpenAPI 预览沿用 config object。
- 指标：`webgateway_waf_blocked_{ip,ua,cc}_total`。
- 面板新增 WAF/CC 编辑表单（启用开关、IP/UA 模式与规则、CC 上限/窗口/状态码）。
- 文档：`docs/waf.md`；AGENT 增加 WAF 约束。
- 测试：gateway **135**、dashboard **62**；WAF 端到端 smoke（UA/IP/CC/关闭/审计）通过。
- **发布**：commit `637a888`，tag `v0.1.0-preview.19`；生产 image
  `webgateway:0.1.0-preview.19-release`，备份
  `release-0.1.0-preview.19-20261213T183600Z`；面板 `assets/index-DTwLo0p2.js`。
  本次用 `release-prod.sh --asset` 复用本地归档；生产 WAF UA/IP/CC/关闭/审计 smoke 通过，
  `/api/logs` 返回 `geo_source=ip2region+mmdb`、dashboard RSS 约 59 MB。
- 生产 nftables 将 80/443 DNAT 到 gateway 容器，保留源 IP；外部请求实测
  `remote_addr=10.240.0.3`，因此 IP 规则可直接用 raw；仅宿主机回环请求显示 `172.18.0.1`。

### 独立「网站防护」页（2026-12-13）
- 新增一级菜单「网站防护」：`/protection` 列表显示所有站点的启用状态、IP/UA 规则数与 CC 摘要；
  `/protection/{id}` 为单站点防护编辑页（整页，复用站点 PUT，只改 `config.waf`）。
- 站点控制台移除内嵌 WAF 表单，头部增加「网站防护」入口；避免两处编辑同一配置。
- 权限沿用 admin/service 可写、view 只读；未保存离开走全局导航确认。
- 测试：前端 type-check/lint/build 通过（99 modules）；浏览器 smoke 覆盖列表/编辑页。
- **发布**：commit `fa13b32`，tag `v0.1.0-preview.20`；生产 image
  `webgateway:0.1.0-preview.20-release`，备份
  `release-0.1.0-preview.20-20261213T185156Z`；面板 `index-EY9a53cg.js`；
  生产浏览器 smoke 覆盖「网站防护」列表与编辑页。

## 2026-12-14

### WAF 拦截可见性 + 前端单测/CI（P1-10 部分）
- 网站防护列表显示每个站点近 24 小时的 IP/UA/CC 拦截数；编辑页显示汇总与最近 20 条
  拒绝记录（时间、状态码、原因、客户端、请求、User-Agent）。
- 新增 `GET /api/waf/summary?days=1`：按站点与原因聚合 `X-WebGateway-WAF` 拒绝。
- `/api/logs` 新增 `blocked=true` 与 `waf=ip|ua|cc` 过滤，每条记录返回 `waf_reason`。
- 访问日志页新增 WAF 筛选（全部/仅拦截/IP/UA/CC）、状态原因徽标、详情原因/UA。
- 原因说明：`ip`=IP/CIDR 名单、`ua`=User-Agent 名单、`cc`=每 IP 限流；当前不含 SQLi/XSS 漏洞特征检测。
- 前端逻辑抽到 `src/lib/files.ts`、`src/lib/waf.ts`；新增 Vitest 单测 13 个；
  CI 增加 `frontend-test` job（加入 `ci-success`）。
- 浏览器 smoke 增加网站防护列表/编辑页/拒绝记录与日志 WAF 筛选检查。
- 测试：gateway 135、dashboard 62、前端 Vitest 13；fmt/clippy、prettier/oxlint/eslint/
  vue-tsc/vite build 通过。
- **依赖修复**：ecdsa 0.17.0 → 0.17.1（RUSTSEC-2026-0675，P-521 签名 nonce 复用）；
  修复后 `dependency-audit` 重新通过。
- **发布**：commit `1cc7c8b`，tag `v0.1.0-preview.22`；生产 image
  `webgateway:0.1.0-preview.22-release`，备份
  `release-0.1.0-preview.22-20261214T175334Z`；面板 `index-Ck3sdd92.js`；
  生产浏览器 smoke 通过，`/api/waf/summary` 与 `/api/logs?blocked=true` 返回 IP/UA/CC 明细。
- 中间 tag `v0.1.0-preview.21` 因 ecdsa advisory 的 CI 失败未部署，已删除该 tag 与 GitHub Release。

## 2026-12-18

### WAF 覆盖升级请求 + 标记防伪造
- WebSocket 握手与 CONNECT 隧道现在在站点解析后、限流/上游之前执行站点 WAF；
  拒绝时同样返回 `X-WebGateway-WAF`，并写访问日志与 `webgateway_waf_blocked_*`。
- 上游响应中的 `X-WebGateway-WAF` 会被剥离，避免后端伪造拦截结果或污染
  `/api/waf/summary` 与访问日志筛选。
- `/api/waf/summary` 仅统计仍存在的站点，避免已删除站点的历史拦截混入总数。
- 测试：gateway **136**、dashboard **62**；测试环境验证 WS/CONNECT 均 403 `ua`、
  日志方法/原因正确、汇总排除已删除站点。
- **发布**：commit `321cc44`，tag `v0.1.0-preview.23`；生产 image
  `webgateway:0.1.0-preview.23-release`，备份
  `release-0.1.0-preview.23-20261218T141559Z`；面板 `index-Ck3sdd92.js`；
  生产浏览器 smoke 通过，WS/CONNECT 实测 403 `ua`，summary 已排除已删除站点。
- **发布脚本修复**：`release-prod.sh` 的 GitHub API 调用增加 `--connect-timeout 10` /
  `--max-time 30`，避免轮询 API 挂住；本次轮询挂住后改用 `--deploy-only` 完成部署。
