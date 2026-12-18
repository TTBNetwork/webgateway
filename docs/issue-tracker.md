# WebGateway v2 — Features & Issue Tracker

> 生成时间：2026-11-19；更新：2026-11-20、2026-12-03、2026-12-04、2026-12-07、2026-12-10
> 代码基线：master `215e215`；`origin/master` 与本地同步（以 `git log` 为准）。
> 生产已部署 `v0.1.0-preview.17`（`ab718e2`，中国城市详细 + 国外国家）。
> 工作区与 origin 同步。旧原型归档为 `v1`，
> 早期 `feat/*` 分支仍未收敛（U-33）。
> 验证环境：beta PostgreSQL（schema v12）、本地 E2E、GitHub Actions
> 图例：✅ 已完成并验证；⚠️ 可用但有明确限制；❌ 未实现
> 2026-12-04：维护者本轮提出的面板/错误页问题汇总（优先级、批次、已定决策）见 [issue-summary.md](issue-summary.md)，原始记录见根目录 [issue.md](../issue.md)。

---

## 1. 已实现 Features

### 1.1 平台 / 数据库 / 主控

| ID | Feature | 状态 | 说明 |
|---|---|---|---|
| F-01 | Rust workspace | ✅ | crates/shared、dashboard/backend、gateway；edition 2024 |
| F-02 | CI 流水线 | ✅ | fmt、clippy -D warnings、workspace 单测、前端 lint/build；CI run 44545263511 全绿 |
| F-03 | PostgreSQL schema v3 | ✅ | 迁移 0001/0002/0003，schema_state 版本标记，_sqlx_migrations |
| F-04 | 数据库表结构 | ✅ | users/configs/certificates/DNS/websites/gateways、4 张访问日志表、秒/分/日统计表 |
| F-05 | 周分区 | ✅ | access_* 四张表按周分区；迁移预建，主控启动/每小时续建当前周 + 3 周，整周过期分区 DROP |
| F-06 | NOTIFY 触发器 | ✅ | websites/certificates/configurations/dns_providers 的 INSERT/UPDATE/DELETE |
| F-07 | 主控独占迁移 | ✅ | advisory lock；网关只等待 schema_state，不执行 DDL |
| F-08 | 主控 /health | ✅ | 返回数据库状态与 schema 版本 |
| F-09 | 统计 rollup | ✅ | 主控 10s 任务；水位 `stats_state.last_aggregated_at` + 90s 重算；缺口按分钟/秒回填；秒→分→日；事务级 advisory lock |
| F-10 | 网关生命周期 | ✅ | 等待主控、注册 online、10s 心跳、SIGTERM/Ctrl-C offline |
| F-11 | 动态端口 | ✅ | 配置端口 ∪ websites.ports，同步后自动增删监听 |
| F-12 | NOTIFY + 水位同步 | ✅ | LISTEN websites/certificates；重连后比较 (COUNT, MAX(updated_at)) |

### 1.2 协议 / TLS

| ID | Feature | 状态 | 说明 |
|---|---|---|---|
| F-13 | HTTP/1.1 代理 | ✅ | 200/404/502/504、60s 超时 |
| F-14 | HTTPS + HTTP/2 入站 | ✅ | rustls，ALPN h2/http/1.1，E2E 协商 h2 |
| F-15 | TLS SNI | ✅ | 精确 → 通配符 → 默认自签证书（rcgen） |
| F-16 | HTTP/3 入站 | ✅ | quinn/h3/h3-quinn，UDP 监听，TLS 1.3 + ALPN h3 |
| F-17 | HTTP/3 同连接并发 | ✅ | 每个请求独立 spawn；aioquic 单连接 5 请求全部 200 |
| F-18 | 上游 HTTP / HTTPS | ✅ | hyper-rustls HttpsConnector；webpki 根 + 可选 ca_file + 可选 native roots；站点级覆盖 |
| F-19 | gRPC 上游 | ✅ | h2c/TLS、application/grpc 检测、TE: trailers、无 60s 超时；Nezha v2.6.2 + agent v2.4.0 真实 E2E 通过（一元/双向流/trailers） |
| F-20 | WebSocket 升级 | ✅ | h1 Upgrade、101、双向桥接；wss（TLS）+ 后端 base path；MCSManager daemon 4.19.3 的明文 / wss / 带前缀三种场景实测通过 |
| F-21 | CONNECT 隧道 | ⚠️ | h1；authority host 必须命中已配置站点；非 MITM |
| F-22 | PROXY protocol v1/v2 | ✅ | 连接入口解析；站点级 get_request_ip 决定信任 |
| F-23 | 客户端 IP 模式 | ✅ | raw / proxyProtocol / xForwardedFor / xRealIP；E2E 验证 |
| F-24 | 访问日志 | ✅ | 请求/响应/秒级 size 四表；500ms 或 256 条批量；DB now() |
| F-25 | 统计聚合 | ✅ | 主控从日志聚合秒/分/日；E2E 通过 |
| F-26 | HTTP/3 访问日志 | ✅ | http_version=HTTP/3.0，请求/响应字节 |

### 1.3 路由 / 负载均衡 / 请求头

| ID | Feature | 状态 | 说明 |
|---|---|---|---|
| F-27 | Host 路由 | ✅ | 精确 + *.example.com（单 label，最长后缀） |
| F-28 | 多条件路由 | ✅ | match_path + match.path/UA/query/method，组合 AND |
| F-29 | 权重 / 优先级 | ✅ | weight 默认 1；priority 越小越优先；备用组静态 |
| F-30 | 站点 headers | ✅ | set/remove、$remote_addr/$scheme/$host、逐跳头剔除 |
| F-31 | 节点标识头 | ✅ | X-WebGateway-Node: cn-shanghai-<16 hex> |
| F-32 | 缓存 | ✅ | 默认 16MiB LRU（可配）、TTL/类型白名单、ETag/304、HIT/MISS/Age；HTTP/1.1·2·3 共用；stale-while-revalidate + JSON 快照持久化（2026-12-03） |

### 1.4 管理面板

| ID | Feature | 状态 | 说明 |
|---|---|---|---|
| F-33 | 面板 API | ✅ | 读接口 + 证书/站点/网关/用户写接口；错误/校验统一 JSON |
| F-34 | API 鉴权 | ✅ | TOTP + 每用户 JWT（`wg_session` HttpOnly/SameSite=Strict Cookie，响应不返回 token）；admin/user/view RBAC；token_version 撤销（logout/revoke/角色变更/重置 TOTP）；服务令牌恒时比较、多值轮换、视为 admin；无 refresh token / 每用户 API key |
| F-35 | Vue 3 面板 | ✅ | 登录、概览、站点 CRUD、证书 CRUD、网关、日志、用户管理、设置 |
| F-36 | 视觉 / 交互 | ✅ | 深/浅色、中/英、响应式侧栏、统计卡片、SVG 流量图 |
| F-37 | 前端工程 | ✅ | 自写 history router + 原生 fetch；无新增依赖；package/lock 未改 |
| F-38 | 面板验证 | ✅ | Vite 代理 401/200 + 真实数据；format/lint/build 通过 |
| F-53 | 面板会话与响应安全 | ✅ | HttpOnly Cookie 会话、安全响应头（CSP/HSTS/nosniff/DENY/no-store）、内部错误脱敏 + error_id、服务令牌恒时比较多值轮换 |
| F-54 | 生产部署基础 | ✅ | dashboard 静态托管 + SPA 回退（`DASHBOARD_STATIC_DIR`）、路径穿越防护与资源缓存策略、SIGTERM/Ctrl-C 优雅停机（30s）、`deployment.md` 部署指南 |
| F-55 | 密钥静态加密 | ✅ | AES-256-GCM + `enc:v1:` 前缀；`SECRET_ENCRYPTION_KEY`/`_PREVIOUS`；覆盖 TOTP/JWT/客户端 secret、证书私钥、ACME account key、DNS 凭据；启动幂等加密存量明文；gateway 读取时解密 |
| F-56 | Prometheus 指标 | ✅ | dashboard/gateway 独立回环 `/metrics`：请求、h3/WS/CONNECT、缓存命中/eviction/占用、连接/在途、访问日志丢弃与队列、配置同步、证书/路由数、统计水位、登录/API 错误；deployment.md 含抓取与告警示例 |
| F-57 | 每 IP 限流 | ✅ | 令牌桶（rps + burst，16 分片、全局 IP 上限、过期清理、满表 fail-open）；按站点 client_ip 解析客户端 IP；HTTP/1/2/3/WS/CONNECT 统一；429 + Retry-After + 访问日志；指标 `rate_limited_total`/`rate_limit_tracked_ips` |
| F-58 | 上游健康检查 | ✅ | 站点级 `config.health_check`：主动 GET 探测（interval/timeout/阈值）+ 被动失败标记；选择时优先健康后端、全不健康回退完整集合、priority 备用组自动生效；指标 `health_check_*`、`backends_unhealthy` |
| F-59 | HTTP/3 流式响应与停机 drain | ✅ | h3 响应从上游流式转发（不再受 `max_response_body_bytes` 限制）；SIGTERM 先停止接受新 QUIC 连接，在途 h3 请求与 TCP 共享 Inflight 计数（最多 10s）；请求体自 2026-12-03 起也流式转发 |
| F-60 | 缓存 Vary / HEAD / 304 | ✅ | 按 `Vary` 请求头保存多个变体（`*` 不缓存）；HEAD 从缓存 GET 返回（保留 Content-Length、无 body）；GET/HEAD `If-None-Match` 返回 304；LRU 按 (key, variant) 维护 |
| F-61 | 统计准确性与时区 | ✅ | 分钟/日 `total_ips` 从原始日志去重；原始日志保留期可配（7..90 天）；面板“今日”按浏览器时区从原始日志计算（`tz_offset_minutes`，-840..840，响应回显） |
| F-62 | mnt 本地运维 CLI + Docker 打包 | ✅ | `webgateway-mnt` 经 Unix socket（0600）获取管理员 TOTP 验证码/secret；`Dockerfile` + `docker-compose.yml`（dashboard/gateway/mnt，外部 DB） |
| F-63 | 面板 UX 批量改造 | ✅ | 登录 TOTP 提示改为 ? 悬浮、顶部居中 Toast、分组导航 + DNS 服务商页、结构化站点表单、访问日志详情弹窗、全页面自动刷新、自定义下拉 |
| F-64 | 证书申请代理 | ✅ | 设置页保存加密的 ACME HTTP(S) 代理；ACME 客户端经代理，DNS API 直连 |
| F-65 | 网关默认端口 | ✅ | 默认监听 80/443；systemd 使用 CAP_NET_BIND_SERVICE，Docker 用非 root 端口 sysctl |
| F-66 | 面板证书凭据/多 zone | ✅ | DNS 凭据只从面板 provider 读取（禁用 from_env）；provider 可配置多个 zone，同一证书可覆盖多个 zone/通配符 |
| F-67 | HTTPS 上游自签名 | ✅ | `GATEWAY_UPSTREAM_INSECURE=true` 可跳过上游校验（优先 CA 文件）；目标机 Proxmox 8006 已验证 200 |
| F-68 | 访问日志完整性 | ✅ | path 含 query；流式/chunked 响应按实际字节在 body 结束时记录（不再 NULL）；writer 关闭 drain 后 flush |

### 1.5 测试

| ID | Feature | 状态 | 说明 |
|---|---|---|---|
| F-39 | 网关单测 | ✅ | 36 个；fmt/clippy 全通过 |
| F-40 | shared 测试 | ✅ | 14 单测 + 3 集成（临时库，含 stats 回填/分区回收、schema v7） |
| F-41 | 本地 E2E | ✅ | NOTIFY、headers、PROXY、路由、日志、统计、缓存、TLS、WS、CONNECT、h3、权重、TOTP/JWT；Nezha gRPC 与 MCSManager WS 联调；证书上传与 Let's Encrypt 真实签发；优雅停机 drain + TOTP 重放/限速；body/header/connection 上限；CONNECT 200/403 日志 |

### 1.6 证书管理

| ID | Feature | 状态 | 说明 |
|---|---|---|---|
| F-42 | 证书手动上传 | ✅ | POST /api/certificates；SAN/私钥校验、到期时间解析；入库后网关 NOTIFY 加载 |
| F-43 | ACME 自动签发/续期 | ✅ | ZeroSSL（EAB 优先）→ Let's Encrypt；DNS-01 腾讯云 DNSPod；账户 key 持久化、10 分钟租约、到期前 30 天续期；实测 LE 签发成功 |
| F-44 | 证书面板 | ✅ | 自动/手动添加、重新签发、删除、状态/错误展示 |
| F-45 | 站点/网关 CRUD | ✅ | 站点创建/更新/删除（JSON 后端与配置校验）；网关名称/位置更新与删除 |
| F-46 | 用户管理 / RBAC / 撤销 | ✅ | 用户列表/创建/角色/删除/TOTP 重置/会话撤销；token_version JWT 撤销；admin/user/view 路由级 RBAC；面板用户页 |
| F-47 | TOTP 防重放 / 登录限速 | ✅ | users.last_totp_step 单调 step；用户/IP 失败计数，5 次/5 分钟锁 5 分钟；429 + retry_after |
| F-48 | 优雅停机 / 日志可靠性 | ✅ | SIGTERM 停止 accept → 10s drain in-flight（HTTP/TCP）→ flush access log → offline；批量写失败重试 3 次 + 丢弃计数 |
| F-49 | 请求/响应/连接上限 | ✅ | max_connections / max_header_bytes / max_request_body_bytes / max_response_body_bytes；413/431/丢弃；缓存与 h3 共用响应上限 |
| F-50 | 缓存收集前置检查 | ✅ | 仅 Content-Length 可解析且 ≤ 上限时缓存；chunked 不缓存；避免先 collect 再判断 |
| F-51 | CONNECT 审计与端口白名单 | ✅ | 400/403/502/504/200 全写访问日志；`connect_ports` 默认 [443,80]，可 env 覆盖 |
| F-52 | HTTP/3 Alt-Svc | ✅ | TLS h1/h2 响应带 `h3=":<udp_port>"; ma=86400`；h3/明文不加 |

---

## 2. 部分完成 / 有明确限制

| ID | Feature | 限制 |
|---|---|---|
| P-01 | HTTP/3 | 请求/响应/请求 trailers 均已流式，gRPC over h3 已实现；声明超限 413、流式超限 502；无 0-RTT/连接迁移；h3 已接入共享缓存；WebSocket over h3 未实现；TLS h1/h2 已广播 Alt-Svc |
| P-02 | gRPC | h1/h2/h3 入口均已验证；`grpc-status`/`grpc-message` trailer 会透传并写入访问日志 headers；h3 请求 trailers 也转发；无 gRPC-Web |
| P-03 | WebSocket | 握手后关闭时会追加带总/上行/下行字节与持续时间的关闭记录；无 mTLS / SNI 覆盖；wss 与后端 base path 已支持（2026-11-19） |
| P-04 | CONNECT | 仅 h1；400/403 日志与全局端口白名单已实现；支持站点级 `connect.enabled/ports`；无鉴权 / mTLS；无 HTTP/2 extended CONNECT |
| P-05 | 缓存 | h1/h2/h3 共用；`Vary`/HEAD/`If-None-Match`/`If-Modified-Since`/并发 miss 合并/stale-while-revalidate/单文件持久化已支持；仍无多级缓存；配置同步清空内存缓存 |
| P-06 | 访问日志 | chunked 请求/响应按实际字节记录；WS/CONNECT 关闭行记录字节/时长；headers 重复键仍会被覆盖；已修复 writer 退出 flush |
| P-07 | 统计 | 分钟/日 `total_ips` 已从原始日志去重；原始保留期可配（7..90 天）；sizes 仍依赖日志 Content-Length；边界分区仍逐行 DELETE |
| P-08 | 上游 TLS | webpki + ca_file + 可选 native roots（`native_roots`/`GATEWAY_UPSTREAM_NATIVE_ROOTS`）；无 mTLS/SNI 覆盖 |
| P-09 | 面板 | 站点/证书/用户已可写；网关列表支持 7 天过滤；JWT 已改为 HttpOnly Cookie；访问日志支持服务端筛选/分页；证书签发显示阶段；设置页支持自助 TOTP；无 refresh token/每用户 API key；无静态托管；无前端测试 |
| P-13 | 证书 | 仅腾讯云 DNS-01；一张证书只能一个 DNS zone；ZeroSSL 必须配置 EAB；通配符未实测；ACME account key 可加密存储（需配置 `SECRET_ENCRYPTION_KEY`，否则明文） |
| P-10 | 负载均衡 | priority 为静态备用组；站点级健康检查/失败摘除（主动+被动）、熔断冷却、跨节点健康共享已实现；无请求级半开状态机 |
| P-11 | 管理面 | 无 CRUD、ACME/DNS、审计；有登录但无用户管理/RBAC 细分 |
| P-12 | 可观测性 | dashboard/gateway 已导出 Prometheus 指标；无 tracing 导出/Alertmanager；面板仅有基础统计 |

---

## 3. 未实现 Features

### 3.1 管理面 / 安全

- U-02 JWT refresh token / 短期令牌、每用户 API Key 管理（用户管理、RBAC、撤销已完成）
- U-05 审计日志、操作记录、配置回滚（已实现 2026-12-04：`audit_logs` + 站点 `website_versions` 快照/回滚 + 面板历史）
- U-06 IP / User-Agent 拦截（按用户要求暂缓）
- U-07 限流（每 IP 令牌桶已实现）；WAF/CC/UA 规则按用户要求暂缓，全局配额未实现
- U-08 请求体/头大小限制、连接数限制
- U-09 上游 mTLS、客户端证书
- U-10 面板安全头（API/health 已实现；面板静态 HTML 仍由托管层配置）

### 3.2 协议

- U-11 HTTP/3 流式 body、Alt-Svc、0-RTT、连接迁移
- U-12 WebSocket over HTTP/3（gRPC over h3 已实现；h3 0.0.8 不支持 websocket 扩展 CONNECT）
- U-13 HTTP/2 extended CONNECT / WebSocket over h2
- U-15 gRPC-Web、CONNECT-UDP 等扩展
- U-16 HTTP/3 单连接并发请求限制/流控

### 3.3 可靠性 / 可观测性

- U-17 健康检查/失败自动切换（站点级已实现 2026-11-20；熔断与跨节点健康状态已实现 2026-12-03：
  迁移 0007 `backend_health`、远端 unhealthy 合并、`breaker_cooldown_secs`）
- U-19 Prometheus /metrics（dashboard/gateway 已实现）；tracing 导出与告警后端未实现
- U-20 配置热加载（已实现 2026-12-04，2026-12-05 补齐：SIGHUP 应用 bind/ports/HTTP3/metrics、
  限制、限流、upstream TLS、节点身份、缓存上限/快照配置、错误页署名；新增 GATEWAY_ENV_FILE
  重读与 machine_id 重新注册，不再需要为 env 文件/machine_id 重启）
- U-21 统计保留期配置化（分区自动创建/删除已实现）
- U-22 访问日志落盘/导出指标（已实现重试 3 次 + 丢弃/失败计数并暴露 /metrics；2026-12-05
  新增可选 JSON-lines 文件 sink + 按大小轮转，SIGHUP 可切换）
- U-23 多级缓存、跨实例共享缓存（已实现 2026-12-04：L1 内存 + 可选磁盘 L2 共享目录；
  跨实例 Host tombstone 每 5s 失效 L1/L2；L2 容量上限/按 mtime GC；stale-while-revalidate、
  single-flight、单文件持久化已有；2026-12-05 改为 body 内容寻址去重）
- U-24 OpenAPI / API 文档（已实现 2026-12-10：`GET /api/openapi.json` 受保护，3.1 规范覆盖 32 条路径，设置页可打开）

### 3.4 前端

- U-26 高级筛选（服务端分页/排序与 status/host/IP/path/header/时间/invalid_host 筛选已实现，2026-12-04）
- U-28 图表时间范围选择、导出
- U-29 前端单测 / 组件测试 / 浏览器 E2E
- U-30 面板深链部署（已实现：DASHBOARD_STATIC_DIR + SPA history fallback + 路径穿越防护，见 deployment.md）

### 3.5 工程

- U-31 CI 中跑真实 E2E（DB 已接入；HTTP/2/3、WS、gRPC 仍仅本地）
- U-32 cargo audit / 依赖安全扫描（已实现 2026-12-04：CI `dependency-audit` job + `cargo audit` + `pnpm audit --prod`；hickory 0.26/url 2.5.9/curve25519 5.1.0/pin-project-lite 0.2.19 升级，PEM 改用 rustls-pki-types）
- U-33 分支收敛/合并策略（已解决，2026-12-10）：9 个 feature 分支已清理，map 分支内容已由
  `1bfe02d` 落地并打 `archive/feat/dashboard-map-qps-site`；保留 `master`/`v1`。规则见
  `docs/branch-strategy.md`，审计用 `scripts/branch-audit.sh`。
- U-34 PostgreSQL 18 beta + uint128 扩展的生产兼容性方案

---

## 4. Bugs / 风险

### P0 — 线上故障级

#### B-01 周分区只在迁移时创建（已修复）
- 症状：部署运行超过约 2 周后，新一周 access_* 分区不存在，日志 INSERT 失败。
- 原因：迁移 0001 仅在应用时执行一次 wg_ensure_upcoming_weeks(2)；运行期无定时调用。
- 修复：迁移 0003 新增 `wg_drop_expired_weekly_partitions()`；`shared::stats` 在启动后的第一个 tick
  以及随后每小时执行 `wg_ensure_upcoming_weeks(3)` + `wg_drop_expired_weekly_partitions(7)`。
- 验证：beta 库重启主控后 8 周前分区被整周 DROP，当前周 + 未来 3 周分区存在；
  集成测试 `crates/shared/tests/stats_rollup.rs` 覆盖。
- 位置：crates/shared/migrations/0003_stats_maintenance.sql、crates/shared/src/stats.rs

#### B-02 统计停机超过 90s 永久丢聚合（已修复）
- 症状：主控/统计任务停止超过约 90s，gap 内原始日志不再进入 access_stats_*；7 天后原始日志被删，统计永久缺失。
- 原因：秒级 rollup 只扫 now()-90s 到 now()-2s，无水位/补算。
- 修复：迁移 0003 新增 `stats_state`；每轮从 `LEAST(水位, now-90s)` 开始，缺口超过 1 小时的部分
  直接按分钟从原始日志回填，最近 1 小时写入秒表，然后正常归并；水位在同一事务内推进。
- 验证：beta 库把水位回拨 3 小时后，2 小时前的日志回填为分钟级 1 请求/1 响应/11、22 字节；
  集成测试覆盖 3 天缺口与重复执行不重复计数。上限为原始日志保留期 7 天。
- 位置：crates/shared/migrations/0003_stats_maintenance.sql、crates/shared/src/stats.rs

### P1 — 功能错误 / 数据 / 内存风险

#### B-03 WebSocket 到 https 后端不可用（已修复）
- 症状：backend URL 为 https 时 WS 握手失败；同时忽略 backend base path。
- 原因：upgrade.rs 使用裸 TcpStream::connect，不走 TLS；路径只用客户端 path。
- 修复：`AppState` 新增 `websocket_tls`（复用上游 CA 配置，ALPN 固定 http/1.1）；
  upgrade.rs 在 https 后端上做 TLS 握手后再执行 HTTP/1.1 upgrade；上游 target 由
  backend base path + 客户端 path/query 拼接（`backend_request_target`）。
- 验证（MCSManager daemon 4.19.3）：明文 ws、wss（测试 CA）、wss + 后端 `/mc` base path
  三种场景均完成 Socket.IO 握手/鉴权/`info/overview`/ping-pong；网关 34 个单测通过。
- 位置：gateway/src/upgrade.rs、gateway/src/state.rs

#### B-04 HTTP/3 流式 / 缓存 / 停机（已修复，2026-12-03）
- 已修复：请求体从 QUIC recv half 流式转发给上游；声明 `Content-Length` 超限返回 413，
  无长度/chunked 流式累计超限中止上游请求并返回 502（与 h1/h2 一致），两种结果都写访问日志。
- 已修复（本轮）：响应改为从上游流式转发（h3 下载不再整体缓冲，`max_response_body_bytes`
  不再限制 h3 响应）；SIGTERM 时停止接受新 QUIC 连接并等待在途 h3 请求（与 TCP 共享 Inflight，
  上限 10s）。
- 已修复（2026-12-03）：h3 GET/HEAD 接入共享缓存（含 Vary、HEAD、304、single-flight），
  可缓存响应在 `max_entry_size` 上限内先缓冲后写入；未缓存响应继续流式。
- 仍未做：WS/gRPC over h3；0-RTT/连接迁移；请求 trailers 未转发。
- 实测：h3 请求 64 KiB 响应（网关 max_response_body=1 KiB）返回 200 且字节完整；
  3s 慢 h3 请求在 SIGTERM 后仍返回 200，gateway exit 0 并 offline。
- 位置：gateway/src/http3.rs、gateway/src/proxy.rs（handle_h3/H3RequestBody）、gateway/src/main.rs

#### B-05 停机丢日志 / 丢在途请求（已修复，2026-11-19）
- 修复：SIGTERM 后停止 accept → 用 Inflight 计数等待在途 HTTP/TCP 请求（上限 10s）→
  access writer 显式 shutdown 并 flush → 标记 offline → 关闭连接池。
- 实测：慢请求（3s）在内置 SIGTERM 后仍返回 200，访问日志入库，gateway 正常 exit 0 并 offline。
- 限制：HTTP/3 在途请求 drain 已在 B-04 修复（SIGTERM 停止接受新 QUIC 连接，最多等 10s）。
- 位置：gateway/src/listeners.rs、gateway/src/access.rs、gateway/src/main.rs

#### B-06 日志通道满/批量失败丢数据（部分修复，2026-11-19）
- 已修复：写库失败重试 3 次（200/400ms 退避）；仍失败则记录 dropped/failed 计数并 WARN；
  channel full 每 100 条 WARN；优雅停机时 drain + flush。
- 仍未做：落盘 spill、Prometheus /metrics、告警；重启前最后一批仍可能丢失。
- 位置：gateway/src/proxy.rs（log_event）、gateway/src/access.rs

#### B-07 CONNECT 400/403 不记日志 + 端口开放（已修复，2026-11-20）
- 修复：handle_connect 在解析 authority 前创建 RequestLog；400/403/502/504/200 全部写访问日志；
  新增 `[server].connect_ports`（默认 `[443, 80]`，`GATEWAY_CONNECT_PORTS` 覆盖），
  端口不在白名单直接 403；空列表拒绝全部 CONNECT。
- 实测：`127.0.0.1:18443`（允许+站点命中）→ 200；`:18082`（端口不允许）→ 403；
  `unknown.test:18443`（站点不存在）→ 403；三条都有 CONNECT 访问日志（200/403/403）。
- 仍未做：CONNECT 鉴权 / mTLS；HTTP/2 extended CONNECT。
- 位置：gateway/src/upgrade.rs、gateway/src/config.rs、gateway/src/state.rs

### P2 — 行为 / 安全 / 统计偏差

#### B-08 统计 total_ips / sizes / 保留期偏差（大部分修复，2026-11-20）
- 已修复：分钟级在秒→分归并时、日级在跨天归并时从原始日志重新计算
  `COUNT(DISTINCT remote_addr)`；原始日志已过保留期的历史缺口才回退为聚合值。
- 已修复：原始访问日志/周分区保留期可配置（`[stats].raw_retention_days` /
  `STATS_RAW_RETENTION_DAYS`，7..90 天，默认 7）。
- 已修复：chunked 请求按上游实际消费字节、流式响应按实际传输字节写入日志；
  剩余重试/关闭场景的尺寸精度仍取决于 body 是否被完整消费。
- 仍存在：秒/分/日表的保留期（1h/1d/长期）仍硬编码；边界分区仍逐行 DELETE。
- 实测：同一分钟内 1 个 IP 两次 + 另一个 IP → minute total_ips=2；跨两个分钟的同一天
  2 个不同 IP → daily total_ips=2（集成测试断言）。
- 位置：crates/shared/src/stats.rs、dashboard/backend/src/stats.rs、database.md 5.4

#### B-09 缓存行为限制（大部分修复，2026-11-20）
- 已修复：缓存只在响应带 `Content-Length` 且不超过
  `min(cache.max_entry_size, max_response_body_bytes)` 时收集；chunked 响应流式转发、不缓存。
- 已修复（本轮）：`Vary` 变体缓存（`Vary: *` 不缓存）；HEAD 从缓存的 GET 返回
  （保留 Content-Length、无 body）；`If-None-Match` 对 GET/HEAD 返回 304。
- 已修复：`If-Modified-Since`（无 If-None-Match 时按 Last-Modified 返回 304）；
  同一 cache key 的并发 miss 由单飞 leader 填充，follower 等待后重查。
- 已修复（2026-12-03）：`stale_while_revalidate`（stale 命中立即返回 + 后台 single-flight 回源）与
  单文件 JSON 快照持久化（启动加载、周期/停机保存、0600 权限）。
- 仍存在：任意配置/证书 NOTIFY 清空全部内存缓存；持久化快照不跨实例共享。
- 实测：gzip/br/无编码三个变体分别 MISS 并缓存各自 body，gzip 重复请求 HIT；
  HEAD 命中返回 HIT + Content-Length=8 且无 body；GET/HEAD + If-None-Match 均 304。
- 位置：gateway/src/cache.rs、gateway/src/proxy.rs

#### B-10 上游 TLS 信任范围（大部分修复，2026-12-03）
- 已修复：`[upstream_tls].native_roots` / `GATEWAY_UPSTREAM_NATIVE_ROOTS` 可加载操作系统 root store
  （含 `SSL_CERT_FILE`/`SSL_CERT_DIR`），站点级 `upstream_tls.native_roots` 可覆盖；webpki + ca_file 行为不变。
- 仍未做：mTLS、SNI 覆盖。
- 位置：gateway/src/state.rs（upstream_connector）

#### B-11 无请求体/头/连接数限制（已修复全局层，2026-11-20）
- 修复：`max_connections`（TCP 全局信号量，超限丢连接）、`max_header_bytes`
  （HTTP/1 `max_buf_size` / HTTP/2 `max_header_list_size`）、`max_request_body_bytes`
  （Content-Length 超限 413 + `Limited` 流式包装）、`max_response_body_bytes`（缓存/h3 缓冲上限）。
- 实测：2 KB body → 413；20 KB header → 431；max_connections=1 时第二个连接被丢弃，第一个正常 200。
- 仍未做：站点级覆盖、连接/请求超时、HTTP/3 连接计数。
- 位置：gateway/src/config.rs、gateway/src/listeners.rs、gateway/src/proxy.rs、gateway/src/http3.rs

#### B-12 HTTP/3 无 Alt-Svc（已修复，2026-11-20）
- 修复：配置 `http3_ports` 时，TLS 的 HTTP/1.1 与 HTTP/2 响应自动带
  `Alt-Svc: h3="<udp_port>"; ma=86400`；明文 HTTP 与 h3 响应不加。
- 单测覆盖值格式（`h3=":8443"; ma=86400`）；TLS 场景未单独 E2E。
- 位置：gateway/src/state.rs、gateway/src/listeners.rs

#### B-13 gRPC 真实 E2E（已解决，2026-11-19）
- 已用 Nezha Dashboard v2.6.2 + agent v2.4.0 验证：h2c 与 TLS/ALPN h2 入口均注册成功，
  `ReportSystemInfo2` / `ReportSystemState` / `ReportGeoIP` 返回 200，`RequestTask` 双向流保持打开，
  Dashboard 会话 `ongoing = 1` 直到 Agent 停止；Go gRPC 客户端未报 trailer 错误。
- 仍无 CI 级 gRPC E2E（依赖外部软件，见 U-31）；访问日志只有 HTTP 200，不记录 grpc-status。

#### B-14 面板“今日”按 UTC 日界（已修复，2026-11-20）
- 修复：`GET /api/summary?tz_offset_minutes=<分钟>`（-840..840，前端传浏览器时区偏移）；
  “今日”按该偏移从原始访问日志计算，避免 UTC 日界与跨日聚合。
- 前端 `api.summary()` 自动发送 `-new Date().getTimezoneOffset()`；响应回显
  `timezone_offset_minutes`。
- 实测：UTC+8 偏移下，本地位于“昨天 UTC、今天 +08”的 1 请求/1 响应/1×5xx 被计入
  （12/34 字节），UTC 偏移下为 0；5000 被夹到 840，非数字返回 400。
- 位置：dashboard/backend/src/router.rs、dashboard/frontend/src/api.ts

#### B-15 面板认证安全（大部分修复，2026-11-20）
- 已修复：JWT 改为 `wg_session` HttpOnly + SameSite=Strict Cookie，不再进入 localStorage，
  登录 JSON 不再返回 token；面板启动用 `GET /api/auth/me` 恢复会话。
- 已修复：服务令牌使用恒定时间比较，支持 `[server].api_tokens` / `DASHBOARD_API_TOKENS`
  多令牌轮换（与旧 `api_token` 合并）。
- 已修复：/api 与 /health 响应带 CSP、nosniff、X-Frame-Options、Referrer-Policy、no-store；
  `X-Forwarded-Proto: https` 时追加 HSTS 与 Cookie `Secure`。
- 仍未做：服务令牌无过期/自动轮换；refresh token / 每用户 API Key；CSRF 仅依赖
  SameSite=Strict（未做 Origin 校验）；面板静态 HTML 的安全头由托管层配置。
- 位置：dashboard/backend/src/router.rs、config.rs；dashboard/frontend/src/session.ts、App.vue

#### B-29 TOTP 无重放保护/速率限制（已修复，2026-11-19）
- 修复：users.last_totp_step（迁移 0006）；登录用条件 UPDATE 保证同一 step 只接受一次，重放返回 401。
- 限速：进程内按 user+IP 计数，5 次失败/5 分钟锁 5 分钟，登录返回 429 + retry_after_secs。
- 实测：同 code 第二次 401；连续失败后即使 code 正确也 429。
- 限制：限速计数在进程内，多主控实例不共享；TOTP skew 内仍按 step 单调。

#### B-30 JWT 无撤销、RBAC 不细化（已修复，2026-11-19）
- 修复：users.token_version（迁移 0005）+ JWT claims 版本校验；logout/管理员 revoke/角色变更/重置 TOTP 都会 bump 版本，旧 JWT 立即 401。
- RBAC：admin（全部）、user（证书写）、view（只读）；路由分组 + 中间件强制。
- 仍需：服务令牌过期/自动轮换（多令牌手工轮换已支持）；refresh token / 每用户 API Key。

#### B-31 认证密钥暴露面（部分修复，2026-11-20）
- 已修复：users.totp_secret / jwt_secret、users_client_secrets.secret、证书私钥、ACME account key、
  DNS provider 凭据支持 AES-256-GCM 加密存储（`enc:v1:`，密钥来自 `SECRET_ENCRYPTION_KEY`）；
  dashboard 启动幂等加密历史明文，`SECRET_ENCRYPTION_KEY_PREVIOUS` 支持轮换期间解密。
- 仍未做：未设置密钥时保持明文；轮换后不自动重加密旧密文；默认管理员 TOTP secret 仍打印到
  WARN 日志一次；JWT secret 无过期/轮换策略。
- 位置：crates/shared/src/crypto.rs、dashboard/backend/src/secrets.rs、auth.rs、certificate.rs、
  gateway/src/sync.rs

#### B-16 面板 API 错误泄露（已修复，2026-11-20）
- 修复：internal() 记录完整错误 + 随机 error_id，客户端只收到
  `{"error":"internal server error","error_id":"..."}`；/health 数据库故障不再返回驱动错误。
- sqlx 错误链（anyhow chain 中的 sqlx::Error）一律 500 脱敏；用户/证书的校验错误保留原文。
- 实测：无效角色、重复用户名均为 400 原文；单测覆盖 internal()/auth_error() 脱敏。
- 位置：dashboard/backend/src/router.rs

#### B-17 面板服务端分页/排序（已修复，2026-12-03）
- `websites`/`certificates`/`gateways`/`logs` 支持 `page`/`page_size`/`sort`/`order`，
  返回 `total`/`page`/`page_size`；排序字段白名单，未知字段回退默认。
- `page_size=0` 保留旧的全量行为；`logs` 默认 50，最大 500，前端 Logs 页增加上一页/下一页。
- 位置：dashboard/backend/src/router.rs、dashboard/frontend/src/api.ts、LogsView.vue。

#### B-32 面板问题批次 A-01～A-14（已修复，2026-12-04）
- 布局：概览指标区右侧改为「字节卡 + 实时 QPS」固定列；地图与独立 IP 卡片补 `min-width: 0` 与 1320px 断点；
  统一 `.card-header` 高度，避免 1600×900/1280×800 横向溢出。
- 地理分布：新增请求量 min/max 区间过滤（不改地图缩放），过滤空坐标与 (0,0)；容器改 `aspect-ratio: 16/9`
  （窄屏 4/3），footer 移除第三方品牌，仅保留 Apache ECharts。
- 证书：迁移 0008 增加 `issuance_stage`/`issuance_stage_at`；vendor acmex 增加可选进度回调；
  面板展示 account → order → challenge → dns → validation → issue → download 步骤条。
- 访问日志：`/api/logs` 支持 status/host/remote_addr/path/website_id/invalid_host/header/from/to 服务端筛选，
  用 `count(*) OVER ()` 保持单次查询 + 服务端分页；前端改为筛选表单。
- 节点：`/api/gateways?active_days=` 默认 7 天、`0` 返回全量；卡片显示可复制节点 ID；
  最后心跳显示本地绝对时间 + 每秒刷新的相对时间（不额外请求）。
- 设置：左锚点 + 右行式分区；新增 `GET /api/auth/totp/status` 与 `POST/DELETE /api/auth/totp/bind`，
  自助绑定独立 `users_client_secrets` 记录（可解绑，不复用创建账号时的 TOTP；管理员重置 TOTP 会清空自助绑定）。
- 导航/外壳：访问日志拆为独立「访问情况」；header 分隔线与侧栏边框对齐；新增桌面折叠 + `wg.sidebar` 记忆。
- 图表：`chartTheme()` 统一 `palette`（`--chart-1..6`/`--chart-grid`），移除 QpsChart 内联颜色。
- 验证：cargo fmt/clippy/test、前端 type-check/lint/build 通过；迁移在下一次 dashboard 启动时自动升级到 schema v8。
- 测试环境（192.168.2.8）：从生产 10.240.0.1 只读导出恢复到测试库后升级到 schema v8（6 站点 / 2 证书 /
  6 节点 / 4.7 万日志）；Playwright 在 1600×900 与 1280×800 验证无横向滚动、地图 16:9、QPS 右列、
  节点历史 6→7、日志 status 过滤、TOTP 绑定/解绑、证书 7 步进度条。
- 性能：日志 status 过滤改为先按 response status 索引取 id 再查请求，47k 行下 478ms → 3.9ms；
  host 过滤走 `lower(host)` 索引，未匹配站点走部分索引。修复日志/节点轮询与筛选的响应竞态；
  `invalid_host` 接受 1/0/true/false。验证用临时数据已删除。
- 位置：crates/shared/migrations/0008_panel_followups.sql、dashboard/backend/src/{router,auth,certificate}.rs、
  dashboard/frontend/src/**、vendor/acmex/src/client.rs

#### B-41 站点配置历史与回滚（U-05，已实现 2026-12-04）
- 迁移 0012 `website_versions`：完整站点快照、create/update/delete/rollback、每站点保留 50 条；
  无 FK，删除站点/用户后历史仍保留。
- `GET /api/websites/{id}/versions` 分页历史；`POST .../versions/{vid}/rollback` 从服务端快照
  重新校验并更新站点，bump `websites.updated_at`，记录 rollback 版本；不信任客户端快照。
- 面板站点卡片「历史」弹窗；恢复按钮对 admin/service/user 可见，view 隐藏。
- 验证：创建→更新→回滚名称恢复；版本列表 rollback/update/create；删除站点历史保留。
- 测试：dashboard 48（含真实 PG 集成）、shared 25。

#### B-42 跨实例缓存失效与 L2 容量（U-23，已实现 2026-12-04）
- `remove_hosts` 写 `.invalidations/<sha256(host)>` tombstone；各实例 5s 轮询，只失效对应 Host 的
  L1/L2；自身 tombstone 不重复应用。
- `cache_dir_max_bytes`（默认 512 MiB，0 不限）写入后按 mtime 回收最旧 L2 条目；SIGHUP 可更新上限。
- 指标 `cache_l2_evictions_total`、`cache_l2_remote_invalidations_total`。
- 验证：单测跨实例 tombstone、通配符、容量回收；gateway 108。

#### B-43 L2 重复 body 去重（U-23 后续，已实现 2026-12-05）
- 共享 L2 由“每 key/Vary 一个内嵌 base64 body 的 JSON”改为“索引 + 内容寻址 body”：
  `.objects/<sha256(body)>` 存原始字节，索引只存元数据，跨 key/Vary/Host 的相同 body 只存一份。
- 删除 Host 条目后扫描剩余索引回收无引用 body；容量按 mtime 回收索引与 body；body 缺失按 miss 处理。
- L2 版本 v2；v1 条目不再读取。
- 验证：跨实例写同一 body 只有 1 个 body 文件；失效一个 Host 保留共享 body、失效最后一个即回收；
  body 被删后索引自动清理；容量回收仍保留 tombstone。测试 gateway 112。

#### B-44 访问日志文件落盘（U-22，已实现 2026-12-05）
- 新增可选 JSON-lines 文件 sink（`access_log_file` / `GATEWAY_ACCESS_LOG_FILE`）：每个事件一行，
  含时间戳、请求/响应字段与 headers JSON，权限 0600；与数据库重试互相独立。
- 按 `access_log_max_bytes`（默认 64 MiB，0 不限）轮转，保留 `access_log_keep_files`
  （默认 5，1..100）个 `access.log.N`；SIGHUP 可切换路径与轮转参数。
- 验证：单测追加 JSON 行/0600/轮转保留数；DB 故障不影响文件写入，文件失败不影响入库。
- 测试：gateway 120。

#### B-45 env 文件与 machine_id 热加载（U-20 收尾，已实现 2026-12-05）
- `GATEWAY_ENV_FILE` 指向 gateway.env；每次 `Config::load`（启动 + SIGHUP）解析 KEY=VALUE
  （注释/空行/export/引号），文件值覆盖进程环境，从而编辑 env 文件后 SIGHUP 即可生效。
- `machine_id` / `machine_id_file` 可在 SIGHUP 时重新解析；变化时先把旧 machine_id 的
  gateways 行标记 offline，再注册新行，心跳自动跟随新 id。
- 限制：`DATABASE_*` 仍只在启动时生效（连接池不重建）。
- 验证：env 文件解析/覆盖、machine_id 替换单测；SIGHUP 后 `webgateway_info` 的 machine_id 更新。
- 测试：gateway 120。

#### B-46 静态 SPA 路由判存与路径重写（2026-12-05）
- SPA 回退改为“判存后回退”：无扩展名、未命中资源、未命中 rewrite、未命中显式后端规则才返回
  `index`；命中显式后端规则（path/query/method/UA）的请求交给代理，不再被首页吞掉。
- 新增站点 `config.rewrites`：`{match, target, methods}`；`target` 可省略，省略查询时保留
  原查询串；查询占位符 percent-encode；rewrite 在静态查找前执行，缓存键仍用客户端原始 URL。
- 匹配采用 FastAPI/Starlette 路径参数：`{name}`（`[^/]+`）、`{name:path}`（`.*`）、
  `{name:int}`、`{name:float}`、`{name:uuid}`、`{name:str}`；`*` 是 `{rest:path}` 的旧写法。
  参数名唯一、未知转换器报错、字面文本转义、整段锚定。
- 正则匹配：`match` 含命名组 `(?P<name>...)`/`(?<name>...)` 时自动当正则（或 `regex: true`
  强制），命名组在 `target` 用 `{name}` 复用；可选组未参与时按空串处理。
  Rust `regex` 不支持 lookaround/反向引用。
- 解析/校验逻辑放在 `shared::rewrite`，gateway 与 dashboard API 共用同一实现。
- 面板站点表单新增“路由重写”编辑行（含正则开关）；API 校验非法规则/正则、未知转换器、
  未知占位符、无后端时的 rewrite。
- 限制：WebSocket/CONNECT 升级连接不应用 rewrite。
- 测试：shared 34、gateway 130、dashboard 53；前端 format/type-check/lint/build。

#### B-47 静态资源 MIME 与 SPA + API 托管配方（2026-12-05）
- 资源 MIME 推断补充 xml/webmanifest/wasm/map/字体/媒体/markdown；面板上传未知类型时不再
  强制 octet-stream，由后端按扩展名推断。
- deployment.md 新增 7.1：Vue history SPA + FastAPI 后端配方（静态托管 + SPA、rewrite 顺序、
  `/api/changelog`、docs/openapi、SSE、16 MiB 配额、上传方式）。
- 验证：preview hmos 站点 33 个资源（1.33 MiB），SPA/assets/API/changelog/SSE 全部通过。
- 测试：shared 34、gateway 130、dashboard 53。

#### B-40 静态磁盘 serving + 共享 L2（2026-12-04）
- 静态请求优先读 `static_dir/<site>/current`，Range 直接 seek；缺失/长度不符回退内存。
- `cache_dir` / `GATEWAY_CACHE_DIR` 共享磁盘 L2：按 key SHA-256 目录、Vary 分文件、临时文件
  + rename、0600；L1 未命中回填；L2 失效本实例执行。
- 指标 `cache_l2_hits_total` / `cache_l2_stores_total`。
- 验证：磁盘 Range 读磁盘；L2 重启后首个请求 HIT；测试 gateway 108。
- 位置：gateway/src/{proxy,cache,config,state,main,metrics}.rs。

#### B-39 精确缓存失效（PR-5，已实现 2026-12-04）
- `websites.updated_at` 写入 `Site.updated_at`；`apply_config` 对比新旧 routing，只失效
  revision 变化站点、删除站点、Host 改绑/移除涉及的缓存；证书-only 同步保留缓存。
- `Cache::remove_hosts` 支持 Host 大小写/端口/尾点归一化、通配符子域、所有 Vary 变体；
  同步维护 size/order 与 eviction 指标。
- 验证：测试环境两个缓存站点 A/B 均 HIT，更新 A 后 A 变 MISS、B 仍 HIT。
- 位置：gateway/src/{cache,state,sync}.rs；测试 gateway 108。

#### B-38 两步 TOTP 绑定 + 扫码确认（已实现 2026-12-04）
- 迁移 0011 `users_totp_pending`（user_id PK、sealed secret、attempts、10 分钟 expires_at）。
- `POST /api/auth/totp/bind` 只生成 pending secret + QR SVG/otpauth，返回 `bound:false`，
  旧 `users_client_secrets` 保持有效；`POST /api/auth/totp/confirm` 验证 6 位码后才原子替换。
- 错误码：no pending / binding expired / invalid TOTP code（5 次后 too many attempts）；
  确认成功消费 TOTP step，避免同一验证码立刻重放登录。
- 面板：二维码 + secret/otpauth + 验证码输入；确认前不显示“已绑定”；关闭/取消不再误报成功。
- 验证：API bind→confirm→status→unbind；Playwright 验证 QR 存在、确认前未绑定、确认后已绑定。
- 位置：crates/shared/migrations/0011_totp_pending.sql、dashboard/backend/src/{auth,router}.rs、
  dashboard/frontend/src/views/SettingsView.vue；测试 dashboard 48、shared 25。

#### B-37 静态托管完整版（S-1/S-2/S-3 + PR-1/PR-3，已实现 2026-12-04）
- 站点 `config.static`：enabled/index/spa/cache_control；TCP/HTTP/2/HTTP/3 在站点解析后、
  缓存/上游前处理 GET/HEAD；路径归一化、目录 index、SPA 无扩展名回退。
- Range/206：单区间、If-Range 强 ETag、416 + `Content-Range: bytes */total`；HEAD 保留状态/长度头。
- 预压缩：`.br` 优先、`.gz` 次之，Accept-Encoding/q，Content-Encoding/Vary；直接压缩文件不重复编码。
- 静态指标：hit/304/404/206/precompressed；面板新增静态开关/index/SPA/Cache-Control 与资源管理。
- 纯静态站点允许空 backends；非 GET/HEAD 返回 405；可选 `static_dir` 磁盘镜像按版本目录 +
  原子 `current` symlink + 旧版本/已删除站点 GC（目录 0700/文件 0600）。
- 验证：测试环境 Range 206/416、gzip 变体、纯静态 405、磁盘 current/权限/GC 均通过。
- 测试：dashboard 48、gateway 108、shared 25 + 3 集成；前端 type-check/lint/build 通过。
- 位置：gateway/src/{proxy,metrics,sync,state,config,main}.rs、dashboard/backend/src/websites.rs、
  dashboard/frontend/src/views/WebsitesView.vue。

#### B-36 站点级自定义错误页 / 站点资源通道（E-01，已实现 2026-12-04）
- 迁移 0010 新增 `website_assets`（website_id + path 主键、BYTEA、content_type、etag、size），
  单资源上限 16 MiB；API 以站点行锁 + 事务校验每站点 16 MiB 总量，写入后 bump
  `websites.updated_at`，复用 websites_updater / 水位同步。
- API：`GET /api/websites/{id}/assets`、`GET|PUT|DELETE .../assets/{*path}`；写接口要求
  admin/user，PUT 使用原始 body，DELETE/PUT 自动进审计日志。
- 网关：sync 加载每个站点资源与 `config.error_pages`（400–599 → 资源路径），
  TCP/HTTP 与 HTTP/3 在响应后按状态码替换为站点资源，保留状态码并补 content-type/etag，
  HEAD 只发头；未配置/资源缺失时保持原响应/内置页。
- 面板：站点编辑弹窗新增「自定义错误页」映射和「站点资源」上传/列表/删除/占用进度（16 MiB）。
- 验证：测试环境 schema 10；临时站点自定义 404（CUSTOM-404-OK）、HEAD content-length/空 body、
  删除资源后回退、面板显示错误页映射与 80 B 资源；审计记录写入。
- 位置：crates/shared/migrations/0010_website_assets.sql、dashboard/backend/src/assets.rs、
  gateway/src/{state,sync,proxy,listeners,http3}.rs、dashboard/frontend/src/views/WebsitesView.vue。

#### B-33 错误页缺少项目出处（已实现，2026-12-04）
- 网关 HTML 错误页 footer 增加 `Powered by WebGateway` + GitHub 链接（`rel="noopener noreferrer"`）；
  节点信息与署名分列，节点为空时只显示署名。
- 开关 `[server].error_page_attribution` / `GATEWAY_ERROR_PAGE_ATTRIBUTION`（默认 true），
  自托管可关闭外链；config 示例、docker env、gateway.md 已同步。
- 验证：gateway 70 个单测；测试环境 192.168.2.8 重启 gateway 后，`Accept: text/html` 的未知 Host
  返回带署名 HTML，`Accept: */*` 仍为纯文本 `Not Found`。

#### B-34 技术债批次：U-05 审计 / U-20 热加载 / U-32 依赖审计（2026-12-04）
- U-05：迁移 0009 新增 `audit_logs`；受保护路由的 POST/PUT/PATCH/DELETE 响应后异步记录，
  登录成功/失败/限流单独记录；`GET /api/audit-logs`（仅 admin）+ 面板「审计日志」页（筛选/分页）。
- U-20：gateway 收到 SIGHUP 后重读 `config.toml`，热应用 bind/ports、HTTP/3 端口与并发、
  metrics、max_connections/header/body/connect_ports、rate limit、upstream TLS（含 CA 重读）、
  节点身份、cache_max_size_bytes、cache_persist_path/interval、error_page_attribution；
  bind 失败会恢复旧监听。2026-12-05 起 env 文件与 machine_id 也由 SIGHUP 应用（见 B-44/B-45）。
- U-32：CI 新增 `dependency-audit` job（`cargo audit` + `pnpm audit --prod --audit-level high`）；
  hickory-resolver/proto 升级到 0.26.4（acmex 适配）、url 2.5.9、curve25519-dalek 5.1.0、
  pin-project-lite 0.2.19；PEM 解析从 rustls-pemfile 迁移到 rustls-pki-types；
  `.cargo/audit.toml` 忽略两条未编译进二进制的可选 SQLx 驱动告警（rsa 0.9.10 / libsqlite3-sys）。
- 验证：workspace clippy/tests（dashboard 32、gateway 74、shared 22 + 3 集成）通过，含 PEM 证书/私钥解析测试；
  测试环境 schema 9；登录 + TOTP bind/unbind 生成 5 条审计记录并在面板展示；SIGHUP 日志确认热加载；
  临时 gateway 实测 bind/ports、HTTP/3 18443→18444、metrics 19102→19103、http3 并发数、节点身份、
  rate limit、错误页署名与限制值均生效；bind 失败后旧监听恢复；`cargo audit` 退出 0 且无警告；
  `pnpm audit --prod --audit-level high` 无已知漏洞。
- 位置：crates/shared/migrations/0009_audit_logs.sql、dashboard/backend/src/{audit,router}.rs、
  dashboard/frontend/src/views/AuditLogsView.vue、gateway/src/{main,cache,state}.rs、
  .cargo/audit.toml、.github/workflows/ci.yml、vendor/acmex。

#### B-18 面板硬编码版本信息（已修复，2026-12-05）
- 面板当前不再展示硬编码 schema/版本；API 基址改为构建期 `VITE_API_BASE`（默认同源 `/api`）。

#### B-19 升级连接无字节统计（已实现，2026-11-19；计费暂不做）
- 握手行 `body_length=0` 属预期；WS/CONNECT 隧道关闭时追加 `x-webgateway-tunnel-*` 访问行，
  带上下行字节、总字节与持续时间（`upgrade.rs::log_tunnel_close`）。

#### B-20 ETag/缓存校验限制（已修复，2026-12-05）
- 弱 ETag 改为 SHA-256 前 128 位（跨重启稳定、抗碰撞）。
- 缓存命中 `Age` 叠加上游 `Age` 与 `Date` 校正后的初始年龄（RFC 9111），随持久化/L2 条目保存。
- 已支持 If-Modified-Since 与 `If-None-Match: *`（任一已缓存表示返回 304，2026-12-03）。

### P3 — 工程 / 运维

- B-21 分支堆叠未合并（已解决，2026-11-20）：旧 master 重命名为 v1；在原 v2 提交上建立 master 并
  快进合并全部 31 个 feature 分支（de1da22），随后删除远端/本地 feature 分支；默认分支为 master。
- B-22 CI 不跑 DB E2E（已修复，2026-12-03）：新增 `rust-db-e2e` job 构建 PostgreSQL 扩展镜像并设置
  `DATABASE_URL` 跑 `cargo test -p shared`；HTTP/3/WS/gRPC/CONNECT 仍仅本地/人工验证。
- B-23 无 cargo audit / 前端依赖审计。
- B-24 PostgreSQL 18 beta + uint128 扩展的生产兼容/升级风险。
- B-25 无 metrics/告警（部分修复，2026-11-20）：dashboard/gateway 已导出 Prometheus 指标
  （缓存命中、日志丢弃、配置同步、连接、统计水位、登录失败等），并给出抓取与告警规则示例；
  仍未内置 Alertmanager/tracing 导出，上游错误率尚无独立指标。按用户决定：告警保留本地抓取，
  不内置集中告警后端。位置：gateway/src/metrics.rs、dashboard/backend/src/metrics.rs、
  deployment.md 第 11 节。
- B-26 面板静态托管/SPA fallback（已修复，2026-11-20：`DASHBOARD_STATIC_DIR` 直接托管面板；nginx 仍可作为替代）。
- B-27 无 CSP/HSTS/X-Frame-Options 等安全响应头（已修复，2026-11-20：API/health 与 dashboard 托管的面板均带安全头；外置 nginx 托管需自行配置）。
- B-28 无 OpenAPI/接口契约测试（OpenAPI 文档与解析测试已实现 2026-12-10；前端类型仍手工维护）。

---

## 5. 当前状态

> 滚动更新，最后更新 2026-12-10。历史日期段落保留作为当时的验证记录，不要据此判断当前基线。

- 主线：master `215e215`（`origin/master` 与本地同步）。站点控制台 + PDF 预览安全 +
  滑动切换/浮动输入 + 请求头编辑器 + API 校验 + 面板统一/OpenAPI + 确认弹窗/悬浮提示 +
  日志地理位置（中国城市详细）已完成；生产已部署 `v0.1.0-preview.17`（`ab718e2`）；
  工作区与 origin 同步。
  分支已收敛（U-33）：仅保留 `master`、`v1` 与归档 tag，规则见
  `docs/branch-strategy.md`。
- 测试：gateway 130、dashboard 59、shared 34 + 3 集成（含 crypto、stats 回填/分区回收、rewrite 规则）；
  前端 format/lint/type-check/build 通过
- 数据库：schema v12（0008 面板跟进、0009 审计日志、0010 站点资源、0011 TOTP pending、0012 站点版本）；
  测试环境 `192.168.2.8` 健康检查 200、schema 12；2026-12-04 起使用生产数据只读副本验证。
- 管理面：站点/网关/用户 CRUD + admin/user/view RBAC + token_version 撤销；
  站点列表 + 独立控制台（配置/文件管理/历史）；站点资源支持上传/预览/下载/删除；
  会话改为 HttpOnly Cookie + 安全响应头，服务令牌可多值轮换，内部错误统一脱敏；
  dashboard 可直接托管面板（SIGTERM 30s drain），控制面 secret 支持 AES-256-GCM 静态加密；
  dashboard/gateway 提供 Prometheus `/metrics`（默认回环）
- 运维：`webgateway-mnt` 本地 Unix socket 获取管理员 TOTP（默认验证码，`--secret` 输出 secret+URI）；
  仓库提供 Dockerfile / docker-compose.yml / docker.env.example
- 面板：登录 TOTP 提示（? 悬浮）+ 顶部 Toast；v1 风格可折叠左侧菜单；DNS 服务商页；
  站点列表 + 独立控制台（配置/文件管理/历史，左侧一级菜单不变）；访问日志详情弹窗；
  所有列表自动刷新；自定义 Select；设置页可配 ACME 代理；审计日志页（筛选/分页）。
- 网关数据面：默认监听 80/443；每 IP 令牌桶限流、站点级上游健康检查/失败摘除、HTTP/3 流式响应与停机 drain、
  自签名 HTTPS 上游可配置跳过校验；访问日志记录 query 与实际流式响应字节；
  缓存 Vary/HEAD/304（HTTP/1.1·2·3 共用）、资源上限（连接/header/body）、CONNECT 白名单与 Alt-Svc
- 证书：手动上传 + ACME（Let's Encrypt 实测签发；ZeroSSL 需 EAB）→ 网关 SNI 加载验证通过，见 `certificates.md`
- 实时协议：Nezha gRPC（h2c/TLS/双向流）与 MCSManager WS（101/鉴权/长连接）已用真实软件验证，见 `e2e-realtime.md`
- 统计：`total_ips` 分钟/日按原始日志去重；原始保留期可配；面板“今日”按浏览器时区
- 最终叠加 smoke（2026-11-20）：加密证书 HTTPS 200、h3 64 KiB 流式 200、cache MISS→HIT、
  死后端被摘除、面板静态托管 200 + 面板 CSP、慢 h3 请求 SIGTERM 后 200、dashboard SIGTERM exit 0

## 6. 建议优先级

1. ~~B-01 / B-02：分区续建 + 统计补算（P0）~~ ✅
2. ~~面板 CRUD + 用户管理/RBAC/JWT 撤销（U-01/U-02）~~ ✅；~~B-15/B-16/B-27（Cookie 会话、安全头、错误脱敏）~~ ✅；
   ~~B-31/P-13（密钥静态加密）~~ ✅（剩 refresh token / 每用户 API Key / 服务令牌过期 / 自动重加密）
3. ~~B-03~~ ✅ / ~~B-05~~ ✅ / ~~B-06~~ ✅ / ~~B-11~~ ✅ / ~~B-07~~ ✅ / ~~B-12~~ ✅ /
   ~~B-04 h3 流式请求/响应 + drain + 缓存~~ ✅
4. U-11/U-13：h3 流式/Alt-Svc 已完成；剩 h2 extended CONNECT / WebSocket over h2/h3、0-RTT
5. ~~U-19 metrics~~ ✅；~~U-07 每 IP 限流~~ ✅（WAF/CC 未做）；~~U-17 站点级健康检查 + 熔断 + 跨节点~~ ✅；
   ~~U-23：缓存持久化/stale-while-revalidate~~ ✅（多级缓存未做）
6. ~~B-08/B-14 统计准确性 + 时区~~ ✅（sizes 精度仍为 CL 估算）；
7. ~~B-21：合并分支、清理 PR 栈~~ ✅（master / v1 重整完成，feature 分支已删除）
8. 剩余增强：B-30 refresh token / 每用户 API Key / 服务令牌过期；多级缓存；
   WAF/CC（按用户要求暂缓）；CI DB E2E；
   统计 sizes 精度（含 chunked 实际字节统计，v1 已实现——下一编码批次）
---

## 7. 生产就绪汇总（2026-11-20）

本轮 6 个批次（每批测试/文档/提交/CI）收敛的生产阻断项：

| 领域 | 状态 | 分支 / 提交 | 验证 |
|---|---|---|---|
| 面板会话与安全头（B-15/B-16/B-27） | ✅ | feat/dashboard-session-security（1d0ba33/005bfff） | Cookie 属性、401 清 Cookie、错误脱敏 |
| 生产部署与停机（U-04/B-26） | ✅ | feat/production-deploy（ac74a83） | 静态面板/SPA/CSP、SIGTERM 30s drain |
| 密钥静态加密（B-31/P-13） | ✅ | feat/production-deploy（340d3c4/27b92f6） | 明文迁移、登录、gateway 解密证书、缺密钥回退 |
| Prometheus 指标（B-25/U-19） | ✅ | feat/observability（a54eb85） | 两端 /metrics 回环绑定、缓存/日志/健康计数 |
| 每 IP 限流（U-07） | ✅ | feat/rate-limit（ad4196f） | 200/200/429、Retry-After、IP 隔离 |
| 上游健康检查（P-10/U-17） | ✅ | feat/health-checks（9fb72f1） | 死后端摘除、对照 502、指标 |
| HTTP/3 流式 + drain（B-04/P-01） | ✅ | feat/h3-streaming（30ac6b0） | 64 KiB h3 流式、慢请求 SIGTERM 后 200 |
| 缓存 Vary/HEAD/304（B-09） | ✅ | feat/cache-vary（61d6c0b） | 三变体隔离、HEAD HIT、GET/HEAD 304 |
| 统计 distinct/保留期/时区（B-08/B-14） | ✅ | feat/stats-accuracy（4a0450b） | minute/daily distinct、tz offset、保留期 clamp |

- 仓库主线：master（de1da22）+ v1（7ee8c9a），31 个 feature 分支已合并删除；默认分支 master。
- 四个历史 head CI 均绿：a5aee76 / 30ac6b0 / 88b0191 / b22c12b。
- 最终全量：gateway 53、dashboard 27、shared 19 + 3 集成；前端 format/lint/type-check/build 通过。
- 叠加 smoke 通过（加密证书 + h3 + 缓存 + 健康检查 + 面板托管 + 指标 + 双端 SIGTERM）。

**结论**：代码层面已具备生产部署条件（单 dashboard 实例、TLS 反向代理、所有节点同一 `SECRET_ENCRYPTION_KEY`、
按 `deployment.md` 第 8 节上线）。B-21 已完成（master/v1 重整）；剩余为增强项（见第 6 节第 8 项）
与外部接入（如需集中告警、CI DB E2E）。

## 8. 2026-12-03 网关增量

- **缓存持久化与 stale-while-revalidate（U-23/P-05/B-09）**：站点 `cache.stale_while_revalidate`
  （秒）让过期条目在窗口内立即返回并后台 single-flight 回源；`[server].cache_persist_path` /
  `GATEWAY_CACHE_PERSIST` 启用 JSON 快照（0600，周期/停机保存，启动首次同步后加载），
  超过 stale 窗口的条目丢弃。新增 `webgateway_cache_stale_hits_total`。
- **跨节点健康 + 熔断（P-10/U-17）**：迁移 0007 新增 `backend_health`；网关主动探测 upsert，
  每 5s 读取其他节点 30s 内的 unhealthy 行并合并到选择逻辑；`breaker_cooldown_secs`（默认 30）
  在标记 unhealthy 后忽略恢复信号。新增 `webgateway_backends_unhealthy_remote`。
- **上游 TLS native roots（B-10/P-08）**：`[upstream_tls].native_roots` / `GATEWAY_UPSTREAM_NATIVE_ROOTS`
  加载操作系统 root store（支持 `SSL_CERT_FILE`/`SSL_CERT_DIR`）；站点级 `upstream_tls.native_roots` 可覆盖。
- **面板服务端分页/排序（B-17/U-26）**：websites/certificates/gateways/logs 支持 `page`/`page_size`/
  `sort`/`order`，返回 `total`；排序白名单防注入，`page_size=0` 保持旧全量行为；Logs 页加上一页/下一页。
- **CI DB E2E（B-22/U-31）**：新增 `rust-db-e2e` job，构建带 uint128/btree_gin 的 PostgreSQL 镜像，
  设置 `DATABASE_URL` 跑 `cargo test -p shared`（迁移/统计集成测试）；协议 E2E 仍本地。
- **HTTP/3 gRPC + trailers（P-01/P-02/U-12）**：`application/grpc*` 走 h2c/h2 上游 client、
  不套 60s 超时；请求 trailing HEADERS 由 `H3RequestBody` 转发；响应 trailers 通过 h3
  `send_trailers` 返回并合并进访问日志。WebSocket over h3 受 h3 0.0.8 限制未实现；0-RTT 未启用。
- **HTTP/3 请求体流式（B-04/P-01）**：split QUIC stream 后把 recv half 直接作为上游请求体；
  声明超限 413、流式超限 502；请求字节按上游实际消费计数。
- **HTTP/3 缓存（B-04/P-01/P-05）**：h3 的 GET/HEAD 进入与 h1/h2 相同的缓存、
  `Vary` 变体与 single-flight；可缓存响应按 `Content-Length` 且在
  `min(cache.max_entry_size, max_response_body_bytes)` 内先收集后写入，未缓存响应继续流式；
  HEAD 命中从缓存 GET 返回、`If-None-Match`/`If-Modified-Since` 返回 304。
- **`If-None-Match: *`（B-20）**：按 RFC 9110 视为匹配任意已缓存表示，返回 304；
  同时支持多行 `If-None-Match` 的弱比较。
- 验证：gateway 63 单测、`cargo clippy -p gateway --all-targets --locked -- -D warnings`；
  beta 库临时站点 + aioquic：同一 QUIC 连接 GET MISS→HIT（上游仅一次回源）、
  `If-None-Match: *`/精确 ETag 304；512 KiB Content-Length 与 chunked 上传均完整到达上游，
  访问日志请求字节 524288；声明 2 MiB 返回 413、chunked 2 MiB 返回 502；
  HTTP/1.1/HTTP/2 HEAD 命中缓存；TTL=1s + stale=30s 时过期请求返回旧条目并后台回源；
  快照重启后 `restored=1` 且 GET HIT（Age=17）；`SSL_CERT_FILE` 测试 CA + native_roots=true
  → 200，native_roots=false → 502；两后端 5/5 分流，插入 peer unhealthy 行后 7s 内
  `backends_unhealthy_remote=1`、10/10 请求只命中健康后端；
  h3 gRPC POST → h2c 上游返回 200 + `grpc-status: 0` trailers，请求 trailer 到达上游；
  `/api/websites?page=1&page_size=2&sort=name&order=asc` 返回 total=3/A/B，page=2 返回 C；
  shared DB 集成测试在 `DATABASE_URL` 下 3/3 通过；测试行已清理。
- 仍未做：h3 WebSocket/gRPC、0-RTT/连接迁移、请求 trailers、缓存持久化与
  stale-while-revalidate。

## 9. 2026-12-07 站点控制台与文件管理

- **独立站点控制台**：站点列表不再用大弹窗承载全部编辑；新增 `/websites/{id}`（编辑）
  与 `/websites/new`（新建）页面，左侧一级菜单保持「站点」不变。控制台分
  「配置 / 文件管理 / 历史」三个标签，配置页为左侧表单 + 右侧概览，保留未保存提示与离开确认。
- **控制台交互**：页面头部使用 `SwitchBar` 滑动分段控件切换「配置/文件管理/历史」；
  基础信息字段使用 `InputEdit` 浮动标签输入（原 hint 保留为 title）。
- **请求头编辑**：`config.headers.set/remove` 可视化编辑；`SwitchBar` 切换设置/移除，
  `InputEdit` 编辑名称/值，支持 `$remote_addr`/`$scheme`/`$host`，可恢复默认四个头；
  启用后不再自动补默认头；前端与 dashboard API 均校验名称、重复、设置/移除冲突与换行。
- **单站点 API**：新增 `GET /api/websites/{id}`（任意已登录角色可读），只返回持久化配置与
  时间戳，不包含今日流量统计，供控制台直接打开/刷新；列表接口仍是统计数据的来源。
- **文件管理**：目录过滤 + 路径搜索；上传单文件/整目录；文本、图片、PDF、音频、视频预览；
  下载与删除；复用 `website_assets` 与 16 MiB/站点配额。当前不支持在线编辑、重命名、移动。
- **PDF 预览安全**：仅站点资源的 `application/pdf` 放宽为 `frame-ancestors 'self'` +
  `X-Frame-Options: SAMEORIGIN`；上传的 HTML 资源仍走 deny-all CSP，避免同源脚本执行。
- **权限**：配置保存沿用 admin/service；文件写入沿用 admin/service/user；view 只读。
- **验证**：`cargo fmt`、`cargo clippy --workspace --all-targets -- -D warnings`、
  `cargo test --workspace`（dashboard 56、gateway 130、shared 34 + 3 集成）通过；
  前端 `prettier`、`oxlint`、`eslint`、`vue-tsc`、`vite build` 通过。
  按维护者要求当时未部署；**2026-12-11 已部署并完成浏览器 smoke**（见 §13）。
- **文档/规则**：修正 `RECOVER-WORKSPACE.md` 基线、本节 U-17 与 §5 当前状态；
  `AGENT.md` 新增站点控制台/文件管理/文档一致性/hmos/协议优先级约束。
## 10. 2026-12-10 面板视觉统一 + OpenAPI

- **页面头部统一**：概览、站点、证书、DNS、节点、访问情况、审计、用户、设置均使用
  「标题 + 副标题 + page-actions」；站点卡片“打开”改为标准文本按钮。
- **站点列表菜单**：三点菜单只保留删除，不再出现与独立页面重复的“编辑”入口。
- **设置 API 文档**：新增「API 文档」分区，链接到受保护的 `/api/openapi.json`。
- **OpenAPI 3.1**：`dashboard/backend/openapi.json` 覆盖 32 条路径，包含 cookie
  `wg_session` 与 service bearer 两种安全方案；`GET /api/openapi.json` 经过常规登录/
  服务令牌授权，编译期内嵌，文档解析测试防止规范与路由脱节。
- **验证**：dashboard 56、gateway 130、shared 34 + 3 集成；前端 prettier/oxlint/eslint/
  vue-tsc/vite build 通过。`672bb7b` 计划随 preview.14 发布。

## 11. 2026-12-10 确认弹窗与悬浮提示

- **确认弹窗**：新增全局 `confirmAction()` + `ConfirmHost`（AppModal），替换全部
  `window.confirm`（站点/证书/DNS/用户/TOTP 解绑/资源删除/历史回滚/未保存离开）；
  支持标题、危险色、确认/取消文案与异步结果。
- **悬浮提示**：`InfoTip` 改为 Teleport 到 body 的 fixed 气泡，按视口自动上下翻转、
  左右夹取、箭头跟随；不再被 card/overflow/stacking context 裁剪；滚动/缩放/Escape 关闭。
- **验证**：前端 prettier/oxlint/eslint/vue-tsc/vite build 通过；dashboard 56 / gateway 130 /
  shared 34 + 3 集成保持通过。本提交计划随 preview.15 发布。

## 12. 2026-12-10 日志客户端地理位置：中国详细 + 国外国家

- **API**：`/api/logs` 每条记录增加
  `geo: {country,country_name,province,city,isp} | null` 与顶层 `geo_configured`；
  查询时解析，不写回日志表。
- **中国详情**：ip2region v4/v6 xdb 返回省/市/ISP（港澳台按中国城市处理）；
  **国外**：只返回国家，MMDB 作为国家兜底，避免免费库城市字段误报。
- **面板**：IP 下显示「国家 · 省 · 市」，详情额外显示运营商；未配置/私网显示未知。
- **部署**：`IP2REGION_XDB` / `IP2REGION_XDB_V6` + `GEOIP_MMDB`；数据不随仓库分发，
  生产默认挂载 `./data/geoip:/opt/webgateway/assets/ipdb`。
- **验证**：dashboard **59** / gateway 130 / shared 34 + 3 集成；前端
  prettier/oxlint/eslint/vue-tsc/vite build 通过。已随 preview.17 发布。

## 13. 2026-12-11 文件管理专项 / GeoIP 运维 / 契约

- **文件管理（P1-12）**：面包屑、当前目录/总数、类型筛选、子目录卡片、新建空目录
  （隐藏标记 `.wg-folder`）；重命名/移动/复制（含递归目录）、批量删除/下载、拖拽上传、
  覆盖确认；≤1 MiB 文本在线编辑，保存前 diff 确认，`If-Match` ETag 冲突返回 409。
  API 新增 `/assets/move`、`/assets/copy`、`/assets/delete`；OpenAPI 同步。
- **GeoIP（P1-1～P1-7）**：显式路径失败后回退默认路径；`/api/geo` 与 `/api/logs` 增加
  `source`/`database_date`（日志为 `geo_source`/`geo_database_date`）；新增
  `scripts/update-geoip.sh`（DB-IP + ip2region，校验/原子替换/manifest）与 `docs/geoip.md`；
  面板展示数据源/日期与 ip2region、DB-IP 回链；新增数据存在才运行的真实库测试。
- **契约/前端（P1-8～P1-10）**：OpenAPI 新增 GeoLocation/AccessLog/AccessLogPage/GeoNode/
  GeoSummary；路由层全局未保存导航守卫（侧栏/面包屑/浏览器后退 + 确认框）；新增
  `scripts/smoke-browser.mjs` TOTP 登录/控制台/日志/设置浏览器 smoke。
- **CI（P1-11）**：新增 report-only `branch-audit` job。
- **环境**：生产两个已退出的旧 dashboard 容器已备份 inspect 后删除；`webgateway_v1` 的
  `webgateway-gateway`/`webgateway-pg` 保留。生产只读浏览器 smoke 通过。
- **验证**：dashboard 61、gateway 130、shared 34 + 3 集成；cargo fmt/clippy 通过；
  前端 prettier/oxlint/eslint/vue-tsc/vite build 通过；测试环境部署后复跑 smoke。
- **发布**：commit `12476ef`，tag `v0.1.0-preview.18`；生产已部署
  `webgateway:0.1.0-preview.18-release`，备份 `release-0.1.0-preview.18-20261211T141314Z`；
  生产浏览器 smoke 通过；GeoIP country + xdb，RSS 约 57 MB。

## 14. 2026-12-13 WAF/CC 最小试点

- **配置**：`websites.config.waf`（`enabled`/`ip`/`ua`/`cc`），随站点历史保存/回滚，无新表。
- **网关**：IP/CIDR 与 UA 子串黑/白名单、每站点+每 IP 固定窗口 CC；
  IP/UA 命中 403，CC 超限 403/429；响应头 `X-WebGateway-WAF`，CC 带 `Retry-After`。
- **面板**：独立一级「网站防护」页（`/protection` 列表 + `/protection/{id}` 编辑），支持模式、
  规则多行输入、CC 上限/窗口/状态码；站点控制台头部只保留入口，不再内嵌表单。
- **审计/指标**：拒绝写访问日志（可过滤响应头）；`webgateway_waf_blocked_{ip,ua,cc}_total`。
- **2026-12-18 修复**：WS/CONNECT 纳入 WAF（先于限流/上游）；上游 `X-WebGateway-WAF` 剥离；
  `/api/waf/summary` 排除已删除站点。
- **边界**：HTTP/1.1/2/3/WS/CONNECT 均覆盖；上游伪造的 `X-WebGateway-WAF` 会被剥离；
  不做 JS challenge/CAPTCHA/全局配额。
- **验证**：gateway 135、dashboard 62；测试环境 UA/IP/CC/关闭/审计端到端 smoke 通过。
- **发布**：commit `637a888`，tag `v0.1.0-preview.19`；生产已部署，面板 `index-DTwLo0p2.js`；
  生产 WAF UA/IP/CC/关闭/审计 smoke 通过；nftables DNAT 保留外部源 IP（实测 `remote_addr=10.240.0.3`），
  仅宿主机回环请求显示 `172.18.0.1`；IP 规则可直接用 raw，前置 CDN/反代再用 `get_request_ip`。
- **独立页发布**：commit `fa13b32`，tag `v0.1.0-preview.20`；生产面板 `index-EY9a53cg.js`；
  浏览器 smoke 覆盖「网站防护」列表与编辑页。
- **2026-12-18 发布**：commit `321cc44`，tag `v0.1.0-preview.23`；生产已部署，WS/CONNECT
  403 `ua` 与 `/api/waf/summary` 排除已删除站点均已实测。

## 15. 2026-12-14 WAF 可见性 / 前端单测

- **防护列表/编辑页**：每站点近 24 小时 IP/UA/CC 拦截数；编辑页最近 20 条拒绝记录
  （时间、状态码、原因、客户端、请求、UA）。
- **接口**：`GET /api/waf/summary?days=1`；`/api/logs` 支持 `blocked`/`waf` 过滤并返回 `waf_reason`。
- **访问日志页**：WAF 下拉筛选、原因徽标、详情 WAF 原因/UA。
- **原因**：ip/ua/cc 三类规则；不包含 SQLi/XSS 漏洞特征检测。
- **测试**：前端新增 Vitest 13 个单测（`src/lib/files.test.ts`、`src/lib/waf.test.ts`）；
  CI 增加 `frontend-test` job。
- **发布**：commit `1cc7c8b`，tag `v0.1.0-preview.22`（含 ecdsa 0.17.1 安全修复）；
  生产面板 `index-Ck3sdd92.js`，WAF 汇总/拦截日志接口已实测。
