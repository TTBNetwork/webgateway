# WebGateway v2 生产部署指南

本文面向运维/部署：说明当前代码已具备的生产能力、必需的配置与已知限制。
代码位置与行为以仓库为准；标注 ⚠️ 的条目是**上线前必须确认**的限制。

## 1. 部署拓扑

```text
                    TLS 反向代理（nginx / Caddy）
外部用户 ────────────────► dashboard :3000（控制面 + 面板 + /api）
                                   │
                                   ▼
                            PostgreSQL 18（uint128/btree_gin）
                                   ▲
用户域名 ──► gateway :80/:443 (+UDP 443 h3) ──► 源站
```

- **dashboard（主控）必须是单实例**：它独占 schema 迁移、统计 rollup、证书续期与分区维护；
  多实例只会增加 advisory lock 竞争，登录限流与服务令牌计数也不共享。
- **面板与 `/api` 必须同源**：登录会话是 HttpOnly Cookie（SameSite=Strict），跨源时浏览器不会携带。
  dashboard 自带静态托管（`DASHBOARD_STATIC_DIR`）即可满足；若由 nginx 托管面板，必须把 `/api` 与
  `/health` 反代到同一个 origin。
- **gateway 需要绑定 80/443**：用 systemd `AmbientCapabilities=CAP_NET_BIND_SERVICE`，不要用 root 运行。
- HTTP/3 需要 UDP 端口（默认同 443），并在防火墙放行 UDP。

## 2. 构建

```bash
# Rust（推荐 release）
cargo build --release -p dashboard -p gateway

# 面板
cd dashboard/frontend
pnpm install --frozen-lockfile
pnpm build          # 产物在 dist/
```

> 面板默认请求同源 `/api`；若 API 挂在其他前缀（仍须同源），构建时设置 `VITE_API_BASE`，
> 例如 `VITE_API_BASE=/panel-api pnpm build`。

部署目录建议：

```text
/opt/webgateway/bin/{dashboard,gateway}
/opt/webgateway/panel/            # dashboard/frontend/dist
/etc/webgateway/{dashboard.env,gateway.env,gateway.toml}
```

## 3. 数据库

- PostgreSQL 18 + `uint128`、`btree_gin` 扩展（镜像见仓库根目录 `postgresql-dockerfile`）。
  扩展由 dashboard 在迁移开始时创建，数据库用户需要建扩展权限。
- dashboard 首次启动会自动迁移并把版本写入 `schema_state`；**gateway 不执行 DDL**，
  启动时等待主控发布 schema 版本，因此必须先启动 dashboard。
- 升级顺序：备份 → 启动新 dashboard（迁移）→ 滚动重启 gateway。
  迁移目前不可回退，升级前务必 `pg_dump -Fc`：

```bash
pg_dump -Fc --no-owner --dbname="$DATABASE_URL" -f webgateway-$(date -u +%Y%m%dT%H%M%SZ).dump
```

- 访问日志按周分区自动续建与 DROP（保留 7 天）；统计保留策略仍是硬编码（B-08）。

## 4. dashboard 配置

配置文件默认读取进程工作目录下的 `config.toml`（可忽略），环境变量优先。示例见
`dashboard/backend/config.example.toml`。

| 变量 | 必填 | 说明 |
|---|---|---|
| `DATABASE_URL` | 是 | PostgreSQL 连接串 |
| `DASHBOARD_API_PORT` | 否 | 监听端口，默认 3000 |
| `DASHBOARD_STATIC_DIR` | 推荐 | 构建后的面板目录；设置后 dashboard 直接托管面板与 SPA 回退 |
| `DASHBOARD_METRICS_PORT` | 推荐 | Prometheus 指标端口；不设则不启用 |
| `STATS_RAW_RETENTION_DAYS` | 否 | 原始访问日志/周分区保留天数（7..90，默认 7） |
| `DASHBOARD_METRICS_BIND` | 否 | 指标监听地址，默认 `127.0.0.1` |
| `DASHBOARD_API_TOKENS` | 推荐 | 服务令牌，逗号分隔；轮换期间可同时配置新旧两个 |
| `DASHBOARD_API_TOKEN` | 兼容 | 单个服务令牌（已弃用，仍会合并到列表） |
| `DASHBOARD_TOKEN_EXPIRES` | 否 | 面板会话秒数，默认 604800，范围 300..2592000 |
| `DASHBOARD_ADMIN_TOTP_SECRET` | 首次 | 空库创建默认管理员时使用；不设则随机生成并只打印一次 |
| `DASHBOARD_ADMIN_USERNAME` | 否 | 默认管理员用户名，默认 `admin` |
| `DASHBOARD_JWT_SECRET` | 否 | 默认管理员的 JWT 密钥；不设则随机生成后入库 |
| `SECRET_ENCRYPTION_KEY` | 生产必填 | 32 字节密钥（64 hex 或 base64），加密数据库中的控制面 secret |
| `SECRET_ENCRYPTION_KEY_PREVIOUS` | 轮换时 | 旧密钥，仅用于解密过渡 |
| `ACME_EMAIL` | 否 | 证书申请联系邮箱的兜底值 |
| `IP2REGION_XDB` | 否 | ip2region v4 xdb 路径；中国省市/ISP 详细定位，缺省自动查找 `data/geoip` / `/opt/webgateway/assets/ipdb` |
| `IP2REGION_XDB_V6` | 否 | ip2region v6 xdb 路径；可选，提供 IPv6 中国城市定位 |
| `GEOIP_MMDB` | 否 | GeoLite2/DB-IP MMDB 路径；用于非中国国家兜底与地理图。数据库许可/署名要求见下文；不设置且无 xdb 时地图显示“未配置地理位置” |
| `RUST_LOG` | 否 | 建议 `dashboard=info,shared=info` |

首次启动要点：

1. 空 `users` 表会创建默认管理员；TOTP secret 只在 WARN 日志中出现一次。
   生产建议先设置 `DASHBOARD_ADMIN_TOTP_SECRET`（base32）再启动，直接保存到密码管理器。
2. `DASHBOARD_API_TOKENS` 请生成高熵随机值（例如 `openssl rand -hex 32`），不要复用开发令牌。
3. 密钥加密见 4.1；未设置 `SECRET_ENCRYPTION_KEY` 时 secret 仍会明文入库。
4. 地理位置库可选，推荐「ip2region + MMDB」组合：
   - **中国城市详情**：从 [ip2region](https://github.com/lionsoul2014/ip2region) 下载
     `ip2region_v4.xdb` / `ip2region_v6.xdb`（Apache-2.0 OR MIT），放到
     `/opt/webgateway/assets/ipdb/`，设置
     `IP2REGION_XDB=/opt/webgateway/assets/ipdb/ip2region_v4.xdb`，
     IPv6 再设置 `IP2REGION_XDB_V6=.../ip2region_v6.xdb`。
     中国地址返回省/市/ISP；港澳台按中国城市处理。
   - **非中国国家兜底**：下载 DB-IP Lite City 或 GeoLite2 City 的 MMDB，设置
     `GEOIP_MMDB=...`。非中国地址只返回国家，不展示可能不准确的城市；
     DB-IP Lite 为 CC BY 4.0，需要在展示结果处保留
     “IP Geolocation by DB-IP”回链；GeoLite2 按 MaxMind 许可使用。
   - 两者都没有时，地图/日志显示未知；提供 xdb 但没有 MMDB 时，非中国国家由
     ip2region 返回英文国家名。
   - 内网/私有地址不计入国家，会单列为“未知/内网”。地理图支持世界/中国切换：
     中国地图按 ip2region 省级名称聚合，港澳台单列。
   - 概览时间范围 24h/7d/30d；30d 的覆盖范围受 `STATS_RAW_RETENTION_DAYS`（默认 7 天）
     限制，超过保留期时页面筛选栏会提示。站点范围（全局/仅存在站点/单独站点）会同时
     作用于总数、地图、QPS 与独立 IP 趋势；时间范围作用于总数、地图与独立 IP 趋势
     （QPS 保持实时 5 分钟）。
   - 开发环境把文件放到 `data/geoip/` 即可；dashboard 会依次尝试环境变量、
     `data/geoip`、`assets/ipdb`、v1 的 `old_project` 路径和 `/opt/webgateway`。
   - 启动后确认日志出现 `ip2region xdb loaded` 或 `GeoIP mmdb database loaded`
     （`docker compose logs dashboard | grep -E 'ip2region|GeoIP mmdb'`）。
     若出现 `could not be read` / `is invalid`，说明路径或文件不对，先修正再重启。

### 4.1 密钥静态加密

- 设置 `SECRET_ENCRYPTION_KEY` 后，以下字段以 AES-256-GCM 加密存储（`enc:v1:` 前缀）：
  `users.totp_secret`、`users.jwt_secret`、`users_client_secrets.secret`、`certificates.private_key`、
  `configurations` 中的 ACME account key、`dns_providers.provider` 的 `secret_id`/`secret_key`。
  `certificates.fullchain` 是公开证书链，保持明文。
- dashboard 每次启动会把仍是明文的存量数据加密（幂等，日志 `encrypted plaintext secrets count=N`）。
- **上线/升级顺序**：先在 dashboard 和**所有 gateway** 配置同一个密钥，再重启 dashboard 触发加密。
  gateway 没有密钥时会打印 `cannot decrypt the certificate key` 并跳过该证书，回落到默认自签证书。
- **轮换**：新密钥放 `SECRET_ENCRYPTION_KEY`，旧密钥放 `SECRET_ENCRYPTION_KEY_PREVIOUS`；
  旧密文仍可解密，但不会自动重加密（后续任务）。
- 密钥只存在环境变量中，不写数据库/仓库；请纳入备份与密钥管理系统。密钥丢失会导致登录 500、
  证书无法加载，且无法恢复。

## 5. TLS 与反向代理

dashboard 只监听明文 HTTP，Cookie 的 `Secure` 与 HSTS 依赖代理发送 `X-Forwarded-Proto: https`。
nginx 最小示例：

```nginx
server {
    listen 443 ssl;
    http2 on;
    server_name panel.example.com;

    ssl_certificate     /etc/letsencrypt/live/panel.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/panel.example.com/privkey.pem;

    client_max_body_size 2m;

    location / {
        proxy_pass http://127.0.0.1:3000;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto https;
    }
}
```

- 若使用 `DASHBOARD_STATIC_DIR`，nginx 只需把全部请求反代到 dashboard，面板、SPA 回退、
  安全头（CSP/HSTS/nosniff）都由 dashboard 负责。
- 若由 nginx 自行托管 `dist/`，需要自己配置 `try_files $uri /index.html`、`/api` 反代，
  以及等价安全响应头；否则 B-27 的安全头只覆盖 API。
- 面板构建产物带 hash 的资源可长期缓存，`index.html` 必须 `no-store`。

## 6. systemd 示例

`/etc/systemd/system/webgateway-dashboard.service`：

```ini
[Unit]
Description=WebGateway dashboard
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=webgateway
Group=webgateway
WorkingDirectory=/opt/webgateway
EnvironmentFile=/etc/webgateway/dashboard.env
ExecStart=/opt/webgateway/bin/dashboard
Restart=on-failure
RestartSec=3
KillSignal=SIGTERM
TimeoutStopSec=45
RuntimeDirectory=webgateway
RuntimeDirectoryMode=0750
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadOnlyPaths=/opt/webgateway

[Install]
WantedBy=multi-user.target
```

`/etc/systemd/system/webgateway-gateway.service`：

```ini
[Unit]
Description=WebGateway edge node
After=network-online.target webgateway-dashboard.service
Wants=network-online.target

[Service]
Type=simple
User=webgateway
Group=webgateway
WorkingDirectory=/opt/webgateway
EnvironmentFile=/etc/webgateway/gateway.env
# Lets SIGHUP re-read that file instead of requiring a restart (U-20).
Environment=GATEWAY_ENV_FILE=/etc/webgateway/gateway.env
ExecStart=/opt/webgateway/bin/gateway-supervisor /opt/webgateway/bin/gateway
ExecReload=/bin/kill -USR2 $MAINPID
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
Restart=on-failure
RestartSec=3
KillMode=mixed
KillSignal=SIGTERM
TimeoutStopSec=360
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadOnlyPaths=/opt/webgateway
# Required when GATEWAY_STATIC_DIR, GATEWAY_CACHE_DIR or an access log file
# under /var/lib or /var/log is enabled:
# ReadWritePaths=/var/lib/webgateway/static /var/lib/webgateway/cache-l2 /var/log/webgateway

[Install]
WantedBy=multi-user.target
```

dashboard 收到 SIGTERM/Ctrl-C 后停止 accept，最多等待 30 秒；gateway 由 supervisor 管理，
收到 SIGTERM 后停止 accept、drain 在途 HTTP/TCP 请求（默认最多 300 秒，可由
`GATEWAY_DRAIN_TIMEOUT_SECS` 覆盖）、flush 访问日志并标记 offline；systemd 的
`TimeoutStopSec=360` 作为最终兜底。

发布包已包含 `bin/gateway-supervisor`；首次把单元切换到 supervisor 时需要
`systemctl daemon-reload` 并冷重启一次 gateway。

`gateway-supervisor` 还处理 `SIGUSR2`：收到 `systemctl reload webgateway-gateway` 时，
先用 `SO_REUSEPORT` 启动新 gateway，等新进程完成端口绑定和首次配置同步后，再给旧进程发
SIGTERM 排空连接。旧进程如果发现数据库里的 `started_at` 已被新进程覆盖，不会把节点标记为
offline。首次从旧版 gateway 切换时需要一次冷重启，因为旧进程还没有 `SO_REUSEPORT`；之后
即可热更新。HTTP/3（`GATEWAY_HTTP3_PORTS`）暂不支持套接字交接，supervisor 会拒绝热更新，
请改用冷重启。

## 7. gateway 配置

`gateway.toml` 示例见 `gateway/config.example.toml`；环境变量覆盖：

| 变量 | 说明 |
|---|---|
| `DATABASE_URL` | 必需，与主控同一个库 |
| `GATEWAY_PORTS` | 逗号分隔的 TCP 监听端口，默认 80,443 |
| `GATEWAY_HTTP3_PORTS` | 逗号分隔的 UDP 端口；空表示禁用 HTTP/3 |
| `GATEWAY_HTTP3_MAX_CONCURRENT_STREAMS` | 每个 HTTP/3 连接的并发双向流上限，默认 100 |
| `GATEWAY_BIND` | 监听地址，默认 0.0.0.0 |
| `GATEWAY_NODE_NAME` / `_COUNTRY` / `_CITY` / `_ADDRESS` | 节点元数据，面板展示与 `X-WebGateway-Node` |
| `GATEWAY_MACHINE_ID` / `GATEWAY_MACHINE_ID_FILE` | 节点 ID 及其文件；SIGHUP 变更会重新注册 gateways 行 |
| `GATEWAY_ENV_FILE` | 可选 env 文件路径；SIGHUP 重新读取并覆盖进程环境中的同名变量 |
| `GATEWAY_CONNECT_PORTS` | CONNECT 允许的目标端口，默认 443,80；空列表全部拒绝 |
| `GATEWAY_CACHE_MAX_SIZE` | 每节点缓存上限（字节），默认 16 MiB |
| `GATEWAY_MAX_CONNECTIONS` | TCP 并发连接上限，默认 4096 |
| `GATEWAY_MAX_HEADER_BYTES` | 请求头上限，默认 32 KiB（最小 8 KiB） |
| `GATEWAY_MAX_REQUEST_BODY` / `GATEWAY_MAX_RESPONSE_BODY` | 请求/响应体上限，默认 64 MiB |
| `GATEWAY_UPSTREAM_CA_FILE` | 额外信任的上游 CA PEM |
| `GATEWAY_UPSTREAM_INSECURE` | `true` 时跳过上游证书校验（仅可信实验环境；优先用 CA 文件） |
| `GATEWAY_METRICS_PORT` | Prometheus 指标端口；不设则不启用 |
| `GATEWAY_METRICS_BIND` | 指标监听地址，默认 `127.0.0.1` |
| `GATEWAY_RATE_LIMIT_RPS` | 每客户端 IP 每秒请求数；>0 时启用限流 |
| `GATEWAY_RATE_LIMIT_BURST` | 令牌桶容量，默认 `ceil(rps)` |
| `GATEWAY_RATE_LIMIT_MAX_TRACKED` | 跟踪的客户端 IP 上限，默认 100000 |
| `GATEWAY_ACCESS_LOG_FILE` | 可选 JSON-lines 访问日志文件；空值禁用 |
| `GATEWAY_ACCESS_LOG_MAX_BYTES` | 轮转阈值，默认 64 MiB；0 不轮转 |
| `GATEWAY_ACCESS_LOG_KEEP` | 保留的轮转文件数，默认 5（1..100） |
| `SECRET_ENCRYPTION_KEY` | 与 dashboard 相同的密钥；读取已加密的证书私钥时必须设置 |
| `SECRET_ENCRYPTION_KEY_PREVIOUS` | 轮换期间用于解密旧密文 |
| `RUST_LOG` | 建议 `gateway=info,shared=info` |

同一台机器跑多个 gateway 时必须使用不同的 `machine_id`（不同用户/容器），否则会争用同一节点记录与端口。

### 7.1 托管 SPA + 后端 API 项目（Vue / FastAPI 风格）

以 `harmony_markget_frontend`（Vue 3 history 路由 + FastAPI 后端）为例：

1. 构建（history 路由需要网关开启 SPA 回退）：

   ```bash
   VITE_SITE_URL=https://hmos.example.com pnpm build
   ```

   `VITE_SITE_URL` 决定 canonical/sitemap，必须与实际域名一致；产物 `dist/` 需包含
   `index.html` 与全部 `assets/`。

2. 站点配置（面板或 API）：

   - `backends`：`[{"url":"https://api.example.com:10003","weight":1}]`
   - `config.static`：`{"enabled":true,"index":"/index.html","spa":true,"cache_control":"public, max-age=60"}`
   - `config.rewrites`（顺序敏感）：

     | match | target | 作用 |
     |---|---|---|
     | `/api/changelog` | `/update.md` | 后端根路径的更新日志 |
     | `/api/v0/{rest:path}` | `/api/v0/{rest}` | Swagger/OpenAPI 的绝对 API 路径 |
     | `/api/{rest:path}` | `/api/v0/{rest}` | 前端 `/api/*` → 后端 `/api/v0/*` |
     | `/docs` | `/docs` | 可选 Swagger 页面 |
     | `/openapi.json` | `/openapi.json` | 可选 OpenAPI JSON |

   后端若校验 Host，可加站点头规则 `"headers": {"set": {"host": "api.example.com:10003"}}`。

3. 上传 `dist`：面板「站点资源」选择目录上传（会保留相对路径），或
   `PUT /api/websites/{id}/assets/{path}`（需要 admin/user 会话；service token 没有站点写权限）。
   每站点资源配额 16 MiB；面板在浏览器不知道 MIME 时交给后端按扩展名推断
   （xml/webmanifest/wasm/字体/媒体等）。

4. 验证：

   - `/`、`/dashboard`、`/app/x` 返回 `index.html`；
   - `/assets/*.js|css` 返回 200 且 Content-Type 正确；
   - `/api/market_info` 返回 JSON（被重写到 `/api/v0/market_info`）；
   - `/api/changelog` 返回 markdown；
   - `/api/sync_status/stream` 返回 200 `text/event-stream`，网关流式转发且不缓存。

5. 注意：

   - SPA 回退只对“无扩展名、未命中资源/rewrite/显式后端规则”的路径生效；缺失的
     `.js/.css` 等仍返回 404，不会误回首页。
   - WebSocket/CONNECT 升级连接不应用 rewrite；需要时用普通后端路径或反向代理。
   - 资源配额 16 MiB 是每站点总量；超出时需拆分站点、精简包体或提高配额（当前无按站点配置项）。
   - 纯静态站点 `backends: []` 也可运行，但 `/api/*` 类请求需要配置后端与 rewrite。

## 8. 首次上线检查表

1. 数据库建库、扩展权限、`pg_dump` 基线备份。
2. 生成 `SECRET_ENCRYPTION_KEY`（`openssl rand -hex 32`）并分发到 dashboard 与所有 gateway。
3. 部署 dashboard + `panel/`，配置 `DASHBOARD_STATIC_DIR`、`DASHBOARD_API_TOKENS`、TOTP secret。
4. 启动 dashboard，`curl -fsS https://panel.example.com/health` 返回 `status=ok`、schema 版本符合预期。
5. 浏览器登录面板（用户名 + TOTP），确认会话 Cookie 为 HttpOnly/Secure。
6. 面板中创建 DNS provider、证书（手动上传或 ACME）、站点与上游。
7. 启动 gateway（同样的 `SECRET_ENCRYPTION_KEY`），确认 `gateways.status = online` 且 10 秒内有心跳。
8. 域名解析指向 gateway，验证 HTTPS 证书、路由、访问日志与统计入库。
9. 打开站点缓存后验证 MISS→HIT；验证 413/431 等上限行为。
10. 给关键站点配置 `health_check`，故意停一个后端，确认请求只落到健康后端且
    `webgateway_backends_unhealthy` 归零/恢复。
11. 做一次 `systemctl restart webgateway-dashboard` 和 `kill -TERM` gateway，确认无异常退出。
12. 在主机运行 `webgateway-mnt admin-totp`（Docker：`docker compose --profile tools run --rm mnt admin-totp`）
    确认能取到当前 TOTP；首次绑定用 `--secret` 获取 secret/otpauth URI。

## 9. 已知生产限制（上线前必须评估）

| 级别 | 限制 | 说明 |
|---|---|---|
| — | 发布准备 | 主线已整理：master = 原 v2 + 全部 feature 分支（de1da22），旧原型 = v1；按第 8 节完成环境/密钥/域名切换即可发布 |
| P1 | 密钥依赖环境变量 | 未设置 `SECRET_ENCRYPTION_KEY` 时仍明文入库；密钥丢失不可恢复；无自动重加密（B-31/P-13） |
| P2 | 告警在本地 | 指标由本地 Prometheus 抓取/告警（按用户决定，不内置 Alertmanager/集中告警）；配置见第 11 节 |
| P2 | 认证增强 | 无 refresh token、每用户 API Key、服务令牌过期/自动轮换（B-30 剩余） |
| P2 | 健康状态 | 站点级主动探测 + 被动失败标记 + 熔断冷却 + 跨节点 unhealthy 共享已实现；无请求级半开状态机（P-10/U-17 大部分修复） |
| P3 | WAF/CC 暂缓 | 已有每客户端 IP 令牌桶限流（429 + Retry-After）；WAF/CC/UA 规则按用户要求暂缓，全局配额未实现 |
| P2 | HTTP/3 剩余项 | 请求/响应已流式、已参与停机 drain、已接入共享缓存；仍无 h3 WebSocket/gRPC、0-RTT/连接迁移、请求 trailers 转发（B-04/P-01 剩余） |
| P2 | 缓存剩余项 | `Vary`/HEAD/`If-None-Match`/`If-Modified-Since`/single-flight/stale-while-revalidate/单文件持久化已支持；仍无多级缓存或跨实例共享（B-09/U-23 剩余） |
| P2 | 登录限流单实例 | 进程内计数，多实例不共享（B-29） |
| P2 | CI 协议 E2E | DB 集成测试已接入 CI；h3/WS/gRPC 仍仅本地验证（U-31/B-22 剩余） |
| P2 | 版本与分页 | 面板版本/schema 硬编码、列表无服务端分页（B-17/B-18） |
| P2 | 统计 sizes | 今日统计/时区、`total_ips`、原始保留期已修；请求/响应 sizes 仍依赖 Content-Length（chunked 为 0/NULL），需补流式路径的 chunked 实际字节统计（v1 有该能力，下一批次） |
| P3 | 协议扩展 | h2 extended CONNECT / WebSocket over h2、gRPC-Web、h3 请求体流式（U-13/U-15） |
| P3 | 依赖审计 | 无 cargo audit / 前端依赖审计（B-23） |

## 10. 运维手册（当前能力）

- 健康检查：`GET /health`（数据库 + schema 版本）。节点在线状态看 `gateways.status` 与
  `last_seen_at`（心跳 10s，面板按 30s 判定在线）。
- 日志：stdout/stderr 交给 journald；`RUST_LOG` 控制级别；访问日志写库，不落盘。
- 备份：`pg_dump -Fc` 全库；恢复后先启动 dashboard 校验 schema。
- 证书续期：dashboard 调度器在到期前 30 天自动续期（`auto_renew` 行）；手写上传证书不自动续期。
- 缓存：任意配置/证书 NOTIFY 会清空节点缓存，属预期行为。
- 升级：先 dashboard 后 gateway；gateway 滚动重启会 drain HTTP 与 HTTP/3 在途请求（最多 10s）。
- 指标：dashboard 与 gateway 各自在独立回环端口暴露 `/metrics`，见第 11 节。
- 限流：`GATEWAY_RATE_LIMIT_RPS` 启用每客户端 IP 令牌桶；超限返回 429 + `Retry-After`，
  计数见 `webgateway_rate_limited_total`。单节点计数，多节点需在边缘外做全局配额。
## 11. 监控与告警

两个进程都暴露 Prometheus 文本指标。指标监听默认只绑定回环地址，不经过公网 listener：

| 服务 | 环境变量 | 默认 | 说明 |
|---|---|---|---|
| dashboard | `DASHBOARD_METRICS_PORT` | 关闭 | 设置后启用 `/metrics` |
| dashboard | `DASHBOARD_METRICS_BIND` | `127.0.0.1` | 指标监听地址 |
| gateway | `GATEWAY_METRICS_PORT` | 关闭 | 设置后启用 `/metrics` |
| gateway | `GATEWAY_METRICS_BIND` | `127.0.0.1` | 指标监听地址 |

Prometheus 抓取示例（与实例同机；跨机请用 SSH 隧道或内网，不要把端口暴露到公网）：

```yaml
scrape_configs:
  - job_name: webgateway-dashboard
    static_configs:
      - targets: ["127.0.0.1:9103"]
  - job_name: webgateway-gateway
    static_configs:
      - targets: ["127.0.0.1:9102"]
```

主要指标：

- gateway（数据面）：
  - 请求：`webgateway_requests_total`、`webgateway_http3_requests_total`、
    `webgateway_websocket_requests_total`、`webgateway_connect_requests_total`；
  - 缓存：`webgateway_cache_hits_total`、`webgateway_cache_misses_total`、`webgateway_cache_expired_total`、
    `webgateway_cache_stores_total`、`webgateway_cache_evictions_total`、`webgateway_cache_rejected_total`、
    `webgateway_cache_clears_total`、`webgateway_cache_entries`、`webgateway_cache_bytes`、
    `webgateway_cache_max_bytes`；
  - 连接：`webgateway_connections_active`、`webgateway_requests_in_flight`；
  - 日志：`webgateway_access_log_dropped_total`、`webgateway_access_log_failed_batches_total`、
    `webgateway_access_log_queue_available`；
  - 配置：`webgateway_config_sync_success_total`、`webgateway_config_sync_failures_total`、
    `webgateway_route_hosts`、`webgateway_certificate_hosts`；
  - 健康检查：`webgateway_health_check_success_total`、`webgateway_health_check_failure_total`、
    `webgateway_backends_unhealthy`；
  - 限流：`webgateway_rate_limited_total`、`webgateway_rate_limit_tracked_ips`；
  - 构建：`webgateway_info{machine_id,node,version}`。
- dashboard（控制面）：
  - `dashboard_up`、`dashboard_database_up`、`dashboard_uptime_seconds`；
  - `dashboard_websites_total`、`dashboard_certificates_total`、`dashboard_certificates_expiring_total`、
    `dashboard_gateways_online`、`dashboard_gateways_total`、`dashboard_users_total`；
  - `dashboard_stats_ready`、`dashboard_stats_lag_seconds`；
  - `dashboard_auth_failures_total`、`dashboard_auth_throttled_total`、`dashboard_api_errors_total`；
  - `dashboard_info{schema_version}`。

告警规则示例（阈值按业务调整）：

```yaml
groups:
  - name: webgateway
    rules:
      - alert: DashboardDown
        expr: up{job="webgateway-dashboard"} == 0
        for: 2m
      - alert: GatewayDown
        expr: up{job="webgateway-gateway"} == 0
        for: 1m
      - alert: DashboardDatabaseDown
        expr: dashboard_database_up == 0
        for: 2m
      - alert: AccessLogDropping
        expr: increase(webgateway_access_log_dropped_total[5m]) > 0
      - alert: ConfigSyncFailing
        expr: increase(webgateway_config_sync_failures_total[10m]) > 0
      - alert: BackendsUnhealthy
        expr: webgateway_backends_unhealthy > 0
        for: 5m
      - alert: RateLimitingActive
        expr: increase(webgateway_rate_limited_total[5m]) > 100
      - alert: CacheHitRatioLow
        expr: sum(rate(webgateway_cache_hits_total[10m])) / clamp_min(sum(rate(webgateway_cache_hits_total[10m])) + sum(rate(webgateway_cache_misses_total[10m])), 0.001) < 0.5
        for: 15m
      - alert: StatsLagging
        expr: dashboard_stats_lag_seconds > 300
        for: 5m
      - alert: CertificateExpiring
        expr: dashboard_certificates_expiring_total > 0
        for: 1h
      - alert: LoginFailures
        expr: increase(dashboard_auth_failures_total[10m]) > 20
```

注意：

- 指标端点没有认证，务必只绑定回环/内网；需要远程抓取时用代理或 SSH 隧道。
- 计数器是进程内计数，重启归零；告警请用 `rate`/`increase`，不要依赖绝对值。
- Alertmanager、日志聚合与 tracing 导出不在本仓库范围内。

## 12. 生产就绪状态（2026-11-20）

6 个批次（每批含测试、文档、提交与 CI）完成的生产阻断项：

| 领域 | 状态 | 分支 / 提交 | 验证 |
|---|---|---|---|
| 面板 Cookie 会话 / 安全头 / 错误脱敏 | ✅ | feat/dashboard-session-security（1d0ba33/005bfff） | E2E 登录、撤销、CSP/HSTS |
| 面板静态托管 / SPA / SIGTERM 30s drain | ✅ | feat/production-deploy（ac74a83） | `/`、资源缓存、SIGTERM exit 0 |
| 控制面密钥 AES-256-GCM 静态加密 | ✅ | feat/production-deploy（340d3c4/27b92f6） | 明文迁移、gateway 解密证书 |
| Prometheus 指标（dashboard/gateway） | ✅ | feat/observability（a54eb85） | 缓存/日志/健康/统计指标 |
| 每 IP 令牌桶限流 | ✅ | feat/rate-limit（ad4196f） | 200/200/429 + Retry-After |
| 站点级上游健康检查 / 失败摘除 | ✅ | feat/health-checks（9fb72f1） | 死后端自动摘除、指标 |
| HTTP/3 流式响应 / 停机 drain | ✅ | feat/h3-streaming（30ac6b0） | 64 KiB 流式、慢请求 drain |
| 缓存 Vary / HEAD / 304 | ✅ | feat/cache-vary（61d6c0b） | 变体隔离、HEAD/304 |
| 统计 distinct IP / 保留期 / 面板时区 | ✅ | feat/stats-accuracy（4a0450b） | minute/daily distinct、tz offset |
| 仓库主线整理（B-21） | ✅ | master de1da22（原 v2 + 31 个 feature 分支合并）；v1 为旧原型 | 分支已删除，默认分支 master |
| mnt TOTP CLI / Docker 打包 | ✅ | mnt + Dockerfile/docker-compose | socket 0600、mnt code 登录 200、compose YAML |
| 面板 UX 批量改造 | ✅ | 本轮 master（00b1955 之后） | Toast/提示、分组菜单、DNS 页、结构化站点表单、日志详情、自动刷新、自定义 Select |
| 证书申请代理 | ✅ | 本轮 master | 设置页保存（加密）、ACME 客户端经代理；DNS API 直连 |
| 网关默认 80/443 | ✅ | 本轮 master | systemd AmbientCapabilities、Docker 80/443 + 非 root 端口 sysctl |
| 证书多 zone / 仅面板凭据 | ✅ | 本轮 master | provider domains 跨 zone；from_env 拒绝；多通配符 hostnames |
| HTTPS 上游自签名 | ✅ | 本轮 master | 站点级 `upstream_tls.insecure` / `ca_file`；目标机只给 Proxmox 站点配置 insecure，已移除全局 `GATEWAY_UPSTREAM_INSECURE`，8006 返回 200 |
| 访问日志完整性 | ✅ | 本轮 master | path 含 query、流式/chunked 实际响应字节 |
| v1 风格左侧菜单 | ✅ | 本轮 master | 折叠二级菜单：统计/网站管理/节点管理/系统设置 |

**最终验证**（2026-11-20）：

- 测试：gateway 53、dashboard 26、shared 19 + 3 集成；`cargo fmt` / `clippy -D warnings` 通过；
  前端 format/lint/type-check/build 通过。
- 分支整理：远端只保留 master（de1da22，默认分支）与 v1（7ee8c9a）；31 个历史 feature 分支已合并删除。
- 历史分支 head CI 均绿：a5aee76（run 44716905077）、30ac6b0（run 44718152074）、
  88b0191（run 44718646839）、b22c12b（run 44720149107）。
- 叠加功能 smoke：加密私钥证书 HTTPS 200；h3 64 KiB 响应（响应上限 1 KiB）200 + 完整字节；
  缓存 MISS→HIT；死后端被健康检查摘除；面板静态托管 200（面板 CSP）；两端 `/metrics` 正常；
  3s 慢 h3 请求在 SIGTERM 后 200，gateway exit 0；dashboard SIGTERM exit 0；端口全部释放。

**结论**：代码层面已具备生产部署条件。上线前按第 8 节检查表执行，使用单 dashboard 实例、TLS 反向代理，
并为 dashboard 与所有 gateway 配置同一 `SECRET_ENCRYPTION_KEY`。B-21 已完成（master/v1 重整，
feature 分支删除）。剩余为第 9 节列出的增强项与可选外部接入（集中告警、CI DB E2E）。
## 13. Docker / Docker Compose 部署

仓库提供以下 Docker/发布相关文件：

- `Dockerfile`：运行时镜像；不在 Docker 内编译。release 二进制与面板由
  `scripts/package-release.sh` 在宿主/CI 构建并压缩为 `release/webgateway-linux-amd64.tar.gz`，
  Dockerfile 仅 `ADD` 该归档；镜像内含 dashboard、gateway、webgateway-mnt、
  gateway-supervisor 与面板，
  运行时使用非 root UID/GID 10001。
- `scripts/package-release.sh`：构建并压缩发布产物（`--no-build` 复用现有 `target/release` 与 `dist`）。
- `docker-compose.example.yml`：面向 GHCR 发布镜像的生产部署示例，包含健康检查、
  只读根文件系统、mnt socket 卷、指标与 HTTP/3 端口说明。
- `docker.env.example`：`.env` 模板（数据库、密钥、端口、节点身份、指标）。
- `.github/workflows/release.yml`：push/PR 构建校验；`v*` 标签构建 GHCR 镜像并创建 GitHub Release。

### 13.1 发布流程与镜像

版本号、发布检查清单、tag 规则、GitHub Release note 格式与回滚方式见
[release.md](release.md)。这里只列 Docker/镜像相关部分。

- **CI 校验**：任意 push/PR 先在 runner 上构建 Rust/面板产物并压缩，再由运行时 Dockerfile
  打包 amd64 镜像（不推送），并执行 `docker compose config`、hadolint 与运行时布局 smoke test。
- **正式发布**：在通过 CI 的 commit 上打 tag：

  ```bash
  git tag -a v0.1.0 -m "WebGateway v0.1.0"
  git push origin v0.1.0
  ```

  `release.yml` 按 `package` → `image` → `github-release` 顺序执行：
  - 构建并上传 `release/webgateway-linux-amd64.tar.gz` 与 `.sha256`；
  - 推送 `ghcr.io/ttbnetwork/webgateway`：`0.1.0`、`0.1`、`0`、`latest`、`sha-<short>`；
  - 用 `changelogithub-chinese` 生成 release note，并把两个发布产物附加到 GitHub Release。
- 预发布 tag（例如 `v0.1.0-preview.2`）只发布精确版本、`preview` 和 `sha-<short>`，
  不更新 `latest`、`0.1`、`0`；GitHub Release 自动标记为 pre-release。
- **权限**：workflow 使用 `GITHUB_TOKEN`（`contents: write`、`packages: write`）；
  GHCR 包默认可能是私有，部署机需要 `docker login ghcr.io`，或在包设置中改为 public。
- **本地构建**：

  ```bash
  ./scripts/package-release.sh
  docker build -t webgateway:local .

  # 或带发布元数据
  ./scripts/package-release.sh --version 0.1.0
  docker build -t webgateway:0.1.0 \
    --build-arg WEBGATEWAY_VERSION=0.1.0 \
    --build-arg VCS_REF="$(git rev-parse HEAD)" .
  ```

- Dockerfile 不包含 Rust/Node 构建阶段；缺少 `release/webgateway-linux-amd64.tar.gz` 时
  `docker build` 会直接失败。
- 运行时基础镜像为 Debian 13（trixie，glibc 2.41）。release 产物在 Ubuntu 24.04/26.04 构建；
  Debian 12 bookworm（glibc 2.36）会报 `GLIBC_2.38 not found`，CI 会实际执行
  dashboard/gateway 来捕获此类不兼容。

- 当前 workflow 只构建 `linux/amd64`；需要 arm64 时在 `release.yml` 的
  `platforms` 增加 `linux/arm64` 并启用 QEMU（构建时间会明显增加）。

### 13.2 使用 docker-compose.example.yml 部署

```bash
cp docker.env.example .env
$EDITOR .env
# 至少设置 POSTGRES_PASSWORD、DATABASE_URL、SECRET_ENCRYPTION_KEY；
# 生产固定 WEBGATEWAY_IMAGE 版本
docker compose -f docker-compose.example.yml up -d --build
docker compose -f docker-compose.example.yml ps
curl -fsS http://127.0.0.1:3000/health
```

默认行为：

- dashboard 只发布到 `127.0.0.1:3000`，必须由 nginx/Caddy 等 TLS 反代提供面板
  （`/api` 与面板同源，见第 5 节）。
- gateway 直接发布宿主 `80`/`443`，非 root 用户通过
  `net.ipv4.ip_unprivileged_port_start=0` 绑定。
- compose 内置 PostgreSQL 18（由 `postgresql-dockerfile` 构建，含 `uint128`/`btree_gin`），
  数据保存在 `pgdata` 卷；dashboard 等 `postgres` 健康后执行迁移，gateway 再启动
  （`depends_on: service_healthy`）。
- 使用外部数据库：改 `DATABASE_URL`，并移除/停用 `postgres` 服务及 dashboard 的
  `postgres` 依赖；外部库需要建扩展权限。
- dashboard 与 gateway 必须使用同一个 `SECRET_ENCRYPTION_KEY`；示例共用 `.env`。
- `mnt-init` 一次性修正 `/run/webgateway` 卷权限，dashboard 与 mnt 共享
  `webgateway-mnt` socket。
- 需要 HTTP/3 时设置 `GATEWAY_HTTP3_PORTS=443`，并取消 compose 中 UDP 443
  映射的注释、在防火墙放行 UDP 443。
- `GEOIP_DIR` 默认 `./data/geoip`；把 `ip2region_v4.xdb` / `ip2region_v6.xdb` 与
  DB-IP/GeoLite2 的 `.mmdb` 放进去即可。

### 13.3 服务与端口

| 服务 | 作用 | 说明 |
|---|---|---|
| `postgres` | 内置 PostgreSQL 18 | 数据卷 `pgdata`；含 `uint128`/`btree_gin`；健康检查后 dashboard 才启动 |
| `mnt-init` | 修正共享卷权限 | 以 root 运行一次，把 `/run/webgateway` 交给 UID 10001 |
| `dashboard` | 主控 + 面板 | 容器 `3000`；宿主默认 `127.0.0.1:3000`；首次启动迁移 schema |
| `gateway` | 边缘节点 | 容器/宿主 `80`、`443`；依赖 dashboard 健康 |
| `mnt` | 本地运维 CLI | profile `tools`，按需 `run --rm` |

指标默认在容器内回环 `127.0.0.1:9102`/`9103`，示例把宿主端口映射到
`127.0.0.1`；跨机抓取请用 SSH 隧道或内网代理，不要把指标暴露到公网。
同一台宿主跑多个 gateway 时，为每个容器设置不同的 `GATEWAY_NODE_NAME`，并确认
machine id 不冲突（必要时拆到不同宿主）。

### 13.4 升级、回滚与备份

升级前备份数据库：

```bash
docker compose -f docker-compose.example.yml exec -T postgres \
  sh -c 'pg_dump -U "$POSTGRES_USER" -d "$POSTGRES_DB" -Fc --no-owner' \
  > webgateway-$(date -u +%Y%m%dT%H%M%SZ).dump
```

使用外部数据库时改用 `pg_dump -Fc --no-owner --dbname="$DATABASE_URL"`。

```bash
# 修改 .env 中的 WEBGATEWAY_IMAGE 为新版本 tag，然后按 dashboard → gateway 顺序：
docker compose -f docker-compose.example.yml pull dashboard gateway mnt-init mnt
docker compose -f docker-compose.example.yml up -d dashboard
docker compose -f docker-compose.example.yml up -d gateway
docker compose -f docker-compose.example.yml ps
```

回滚把 `WEBGATEWAY_IMAGE` 改回上一个 tag，重复以上步骤；数据库迁移不可回退，
回滚代码前确认 schema 兼容，必要时从备份恢复数据库。旧镜像不会被自动删除，
可用 `docker image prune` 清理。

### 13.5 健康检查、日志与 TOTP

- dashboard：`curl -fsS http://127.0.0.1:3000/health`；compose healthcheck 使用同一 URL。
- gateway：compose 先尝试 `https://127.0.0.1:443/`，失败再试
  `http://127.0.0.1:80/`；未匹配站点时返回 404，curl 仍视为存活。
- 日志：`docker compose -f docker-compose.example.yml logs -f dashboard gateway`；
  json-file 默认轮转到 10 MiB × 3。
- TOTP：

  ```bash
  docker compose -f docker-compose.example.yml --profile tools run --rm mnt admin-totp
  docker compose -f docker-compose.example.yml --profile tools run --rm mnt --secret admin-totp
  ```

### 13.6 本地构建部署

开发/内网可直接用仓库根目录的 `docker-compose.yml`（本地 `webgateway:local` 镜像）：

```bash
cp docker.env.example .env
./scripts/package-release.sh
docker compose up -d --build
```

也可以让生产示例使用本地镜像：

```bash
./scripts/package-release.sh
docker build -t webgateway:local .
WEBGATEWAY_IMAGE=webgateway:local \
  docker compose -f docker-compose.example.yml up -d
```

本地 compose 会把面板 `3000` 发布到宿主所有地址；生产请使用
`docker-compose.example.yml` 的 `127.0.0.1` 绑定和 TLS 反代。

### 13.7 Docker gateway 热更新

gateway 容器现在由 `docker/entrypoint.sh` 启动 `gateway-supervisor` 作为主进程
（compose 的 `init: true` 会让 `docker-init` 成为 PID 1，supervisor 是它的子进程）；
compose 把 `${GATEWAY_BIN_DIR:-./gateway-bin}` 只读挂载到容器的 `/app/update`。
镜像里的 `/app/bin/gateway` 作为初始回退，宿主目录里的
`gateway-bin/gateway` 一旦存在，supervisor 下一次启动就会使用它。

**首次切换到热更新模式**（当前容器还是直接 `exec /app/bin/gateway`）需要冷重启一次：

```bash
mkdir -p gateway-bin
./scripts/package-release.sh
docker build -t webgateway:local .
docker compose -f docker-compose.example.yml up -d gateway
```

必须是包含 `gateway-supervisor` 和 `/app/update` 挂载的新镜像/compose；旧容器没有
supervisor，直接发 `SIGUSR2` 会终止进程，不能用热更新。

之后更新 gateway 二进制只需要：

```bash
./scripts/hot-update-gateway-docker.sh /path/to/new/gateway
```

脚本会：

1. 找到 Compose 的 gateway 容器，确认容器内运行着 `gateway-supervisor`；
2. 从容器的 `/app/update` 挂载反查宿主 `GATEWAY_BIN_DIR`；
3. 把当前二进制保存为 `gateway.previous`，原子替换 `gateway`；
4. 发送 `docker kill --signal=USR2`，等待 `hot update complete` 或新进程
   `is ready; draining old`（新进程已接管，旧进程在后台排空）；
5. 如果新二进制没有 ready，恢复 `gateway.previous` 并保留旧进程继续服务。

也可以手动执行：

```bash
install -m 0755 /path/to/new/gateway /opt/webgateway/gateway-bin/gateway
docker kill --signal=USR2 webgateway-gateway-1
docker logs -f webgateway-gateway-1 | grep -E 'hot update|superseded|ready marker'
```

回滚：

```bash
./scripts/hot-update-gateway-docker.sh --rollback
```

注意：

- 二进制更新不要用 `docker compose up -d gateway`；那会重建容器并中断连接。只有
  镜像/compose 配置（dashboard、端口、环境变量）变化时才重建。
- `GATEWAY_BIN_DIR` 必须是宿主机可写、容器内只读可见的目录；默认是 compose 文件旁的
  `./gateway-bin`。脚本会自动从挂载信息读取实际目录。
- 首次切换、HTTP/3 开启、或容器还没有 supervisor 时仍然需要冷重启；HTTP/3 的 UDP
  socket 不在热更新范围内。
- 镜像 tag 不会因为热更新变化；排查版本请直接校验
  `gateway-bin/gateway` 或容器内 `/app/update/gateway` 的 sha256。
  一旦 `gateway-bin/gateway` 存在，它会优先于镜像内二进制；升级镜像后如果不想继续用
  旧的热更新文件，删除或替换它，下次启动才会使用新镜像。
- gateway 的 `machine_id` 默认读宿主机 `/etc/machine-id`（compose 挂载到
  `/run/host-machine-id`，`GATEWAY_MACHINE_ID_FILE` 指向它），因此容器重建/热更新不会
  换节点 ID。同一台宿主跑多个 gateway 容器时，用不同的 `GATEWAY_MACHINE_ID` 显式区分，
  否则它们会落到同一条 `gateways` 记录。
- compose 的 gateway `stop_grace_period` 已改为 360s，普通 `docker compose stop` 也给旧
  进程留出排空时间。

## 14. mnt 本地运维 CLI

`webgateway-mnt` 通过 Unix socket（默认 `/run/webgateway/mnt.sock`，可用 `MNT_SOCKET` 覆盖；systemd 用
`RuntimeDirectory=webgateway` 创建该目录，避免 `PrivateTmp` 隐藏 socket）
向 dashboard 请求管理员 TOTP。socket 由 dashboard 以 `0600` 创建，
**仅限本机/同容器访问**；不经过网络，也不会出现在 HTTP API 中。

```bash
# 取得当前验证码（登录面板时输入）
webgateway-mnt admin-totp

# 首次绑定：输出 secret 与 otpauth URI（可手动加入验证器）
webgateway-mnt --secret admin-totp

# 指定 socket（容器/自定义部署）
webgateway-mnt --socket /run/webgateway/mnt.sock admin-totp
```

输出示例：

```text
User: admin
TOTP: 123456
```

宿主机 systemd 部署时，把 release 的 `webgateway-mnt` 安装到 `/usr/local/bin/`（可再建 `mnt` 软链），
并以 root 运行；socket 默认路径与 dashboard 一致。Docker 部署直接使用第 13.5 节的 compose 命令。

证书申请代理：面板“设置 → 证书申请代理”保存一个可选的 HTTP(S) 代理 URL（加密存储），
仅用于 ACME CA 请求；Tencent DNSPod API 仍直连。留空即直连。代理 URL 变更后下一次签发生效。

安全说明：TOTP 是管理员登录因子，所以 mnt 故意只提供本地 socket；能读该 socket/secret 的账号等同于管理员。
不要把 socket 放到共享目录或挂载给不可信容器。

## 15. 一键部署脚本（`scripts/deploy-remote.sh`）

仓库内提供面向 systemd 目标机（默认 `root@192.168.2.8`）的部署脚本，把“构建 → 备份 → 切换 →
重启 → 校验 → 失败自动回滚”串成一次命令：

```bash
scripts/deploy-remote.sh                  # 构建并部署面板 + dashboard/gateway
scripts/deploy-remote.sh --panel-only     # 只发面板（默认不重启，零停机）
scripts/deploy-remote.sh --binaries-only  # 只发 dashboard/gateway 二进制
scripts/deploy-remote.sh --no-build       # 复用已有 target/release 与 frontend/dist
scripts/deploy-remote.sh --tests          # 部署前跑 Rust 测试
scripts/deploy-remote.sh --dry-run        # 只打印计划
scripts/deploy-remote.sh --status         # 查看目标机状态与最近备份
scripts/deploy-remote.sh --rollback [TS]  # 回滚到指定/最近备份
```

脚本流程：

1. 检查本地工具、SSH 连通性、目标目录与 systemd 单元、两端 `SECRET_ENCRYPTION_KEY` 一致、
   `DASHBOARD_STATIC_DIR` 与部署目录一致，以及目标磁盘余量（至少 150 MiB）。
2. 在 `$REMOTE_ROOT/backup/<UTC timestamp>/` 备份现有面板 tar、二进制、两个 env（0600）和 SHA256SUMS。
3. 上传到 `/tmp/webgateway-deploy-*`，校验 SHA256 后原子替换：面板先解压到 `panel.new` 再换名，
   二进制先 `install` 为 `.new` 再 `mv`；旧面板保留为 `panel.old-*`。
4. 按 dashboard → gateway 顺序重启（`--panel-only` 默认不重启），等待 `/health`、80/443 监听、
   面板资源名和网关响应全部通过。
5. 任一步失败会恢复本次备份并重启；成功后清理本地/远端临时目录，非 0 退出码表示失败。

可用环境变量覆盖目标与路径：`TARGET_HOST`、`TARGET_USER`、`SSH_KEY`、`SSH_OPTS`、
`REMOTE_ROOT`、`REMOTE_ETC`、`REMOTE_PANEL_DIR`、`REMOTE_BIN_DIR`、
`DASHBOARD_SERVICE`、`GATEWAY_SERVICE`。

注意：脚本不修改 env/数据库，也不执行 schema 迁移；备份目录不会自动清理。
