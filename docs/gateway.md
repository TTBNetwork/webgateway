# WebGateway v2 网关（数据面）

> 网关只读取数据库、不执行任何 DDL；主控初始化完成之前网关会等待。
> IP-UA 拦截尚未实现，见文末。

## 1. 启动与生命周期

1. `wait_for_master_schema`：轮询 `schema_state`，主控未初始化时等待（默认 300s，0 = 无限）。
2. 节点身份：默认 `machine-id` crate；Docker 用 `GATEWAY_MACHINE_ID_FILE` 读取宿主机
   `/etc/machine-id`（compose 已挂载），或用 `GATEWAY_MACHINE_ID` 显式覆盖；
   country、city、name、version 来自配置/环境。
3. 注册 `gateways`：status = online、started_at、last_seen_at；按 machine_id 冲突更新。
4. 首次全量同步 websites + certificates；之后由 **LISTEN/NOTIFY** 驱动：
   - 订阅 `websites_updater` / `certificates_updater`（INSERT/UPDATE/DELETE；DELETE 由迁移 0002 提供）；
   - 收到通知立即全量同步，多次通知自动合并；
   - 监听连接每次（重）连后发送 Connected：主循环比较水位
     `(COUNT(*), MAX(updated_at))`（websites / certificates 各一组），相同则跳过，不同才全量同步；
   - **不再每 10s 全量轮询**。
5. 监听端口 = `[server].ports` ∪ 所有 `websites.ports`；同步后自动增删监听。
6. 心跳每 10s 更新 `last_seen_at`；进程崩溃时心跳停止，`gateways_online` 视图 30s 后判定离线。
7. SIGTERM / Ctrl-C：停止监听、标记 offline + stopped_at、关闭连接池。

## 2. 配置

````toml
[database]
url = "postgres://user:password@host:5432/webgateway_beta_v2"
max_connections = 10
connect_timeout_secs = 10
wait_timeout_secs = 300

[node]
name = "edge-1"
country = "CN"
city = "Shanghai"
# address = "203.0.113.10"

[server]
bind = "0.0.0.0"
ports = [80, 443]
# UDP；为空不启动 HTTP/3
http3_ports = [443]
# 所有监听端口共享的并发连接上限
max_connections = 4096
# HTTP/1 读缓冲 / HTTP/2 header list 上限
max_header_bytes = 32768
# 请求体上限（声明 Content-Length 或流式累计）
max_request_body_bytes = 67108864
# 缓存/HTTP/3 响应缓冲上限
max_response_body_bytes = 67108864
# CONNECT 目标端口白名单；空列表表示全部拒绝
connect_ports = [443, 80]

# 每客户端 IP 限流（令牌桶），默认关闭
[server.rate_limit]
enabled = true
requests_per_second = 20.0
burst = 40
max_tracked_ips = 100000

[upstream_tls]
# 额外的 PEM CA，用于 https 后端；webpki 根证书始终受信
# ca_file = "/etc/webgateway/upstream-ca.pem"
# 同时信任操作系统 native root store（企业 CA / SSL_CERT_FILE）
# native_roots = false
# 实验环境可跳过上游证书校验（不推荐生产）
# insecure = false
````

| 环境变量 | 覆盖项 |
|---|---|
| `DATABASE_URL` | `database.url` |
| `DATABASE_MAX_CONNECTIONS` / `DATABASE_CONNECT_TIMEOUT` / `DATABASE_WAIT_TIMEOUT` | 同名数据库配置 |
| `GATEWAY_NODE_NAME` / `GATEWAY_NODE_COUNTRY` / `GATEWAY_NODE_CITY` / `GATEWAY_NODE_ADDRESS` | 节点信息 |
| `GATEWAY_MACHINE_ID` | 显式节点 ID；为空时回退 |
| `GATEWAY_MACHINE_ID_FILE` | 从文件读取节点 ID（Docker 指向宿主机 machine-id） |
| `GATEWAY_PORTS` | 逗号分隔的 TCP 监听端口 |
| `GATEWAY_HTTP3_PORTS` | 逗号分隔的 UDP 端口（HTTP/3） |
| `GATEWAY_HTTP3_MAX_CONCURRENT_STREAMS` | 每个 HTTP/3 连接的最大并发 bidi stream（默认 100） |
| `GATEWAY_UPSTREAM_CA_FILE` | https 后端的额外 CA PEM |
| `GATEWAY_UPSTREAM_NATIVE_ROOTS` | `true` 时同时信任操作系统 native root store（企业 CA） |
| `GATEWAY_UPSTREAM_INSECURE` | 全局兜底：`true` 时跳过所有上游证书校验；生产优先用站点级 `upstream_tls` |
| `GATEWAY_BIND` | 监听地址 |
| `GATEWAY_MAX_CONNECTIONS` | 并发连接上限 |
| `GATEWAY_MAX_HEADER_BYTES` | header 上限（最小 8192） |
| `GATEWAY_MAX_REQUEST_BODY` | 请求体上限 |
| `GATEWAY_MAX_RESPONSE_BODY` | 响应缓冲上限 |
| `GATEWAY_CACHE_PERSIST` | 缓存快照文件路径；为空禁用持久化 |
| `GATEWAY_CACHE_PERSIST_INTERVAL` | 快照写入间隔秒数（默认 60，最小 5） |
| `GATEWAY_CONNECT_PORTS` | 逗号分隔的 CONNECT 目标端口白名单 |
| `GATEWAY_METRICS_PORT` | Prometheus 指标监听端口（默认关闭） |
| `GATEWAY_METRICS_BIND` | 指标监听地址（默认 `127.0.0.1`） |
| `GATEWAY_ERROR_PAGE_ATTRIBUTION` | HTML 错误页是否显示 Powered by WebGateway / GitHub 链接（默认 true） |
| `GATEWAY_STATIC_DIR` | 站点资源磁盘镜像根目录；为空禁用（默认不启用） |
| `GATEWAY_CACHE_DIR` | 共享磁盘 L2 缓存根目录；为空禁用（默认不启用） |
| `GATEWAY_CACHE_DIR_MAX_BYTES` | L2 容量上限（默认 512 MiB，0 表示不限制） |
| `GATEWAY_RATE_LIMIT_RPS` | 每客户端 IP 每秒请求数；>0 时自动启用限流 |
| `GATEWAY_RATE_LIMIT_BURST` | 令牌桶容量（默认 `ceil(rps)`） |
| `GATEWAY_RATE_LIMIT_MAX_TRACKED` | 跟踪的客户端 IP 上限（默认 100000） |

### 2.1 资源限制

- **连接数**：TCP 监听共享一个 `max_connections` 信号量；超出时新连接被直接关闭并 WARN，
  不进入 TLS/HTTP 处理。HTTP/3 连接使用独立的 `max_connections` 信号量；每个 h3 连接通过
  QUIC transport 限制并发 bidi stream。
- **Header**：HTTP/1 使用 hyper `max_buf_size`，HTTP/2 使用 `max_header_list_size`；
  超限由 hyper 返回 431 或断开；HTTP/3 在解析请求头后按同样的 `max_header_bytes` 返回 431。
- **请求体**：有 `Content-Length` 且超过 `max_request_body_bytes` 时，网关在转发前返回
  **413 Payload Too Large**（HTTP/1.1/2/3 一致）；chunked/无长度请求由流式包装限制，达到上限后
  上游请求失败（客户端看到 502/连接错误），不会无限缓冲。HTTP/3 请求体从 QUIC 接收流直接
  转发给上游，不再整体缓冲。
- **响应体**：缓存只在响应带 `Content-Length` 且不超过
  `min(cache.max_entry_size, max_response_body_bytes)` 时启用；chunked 响应直接流式转发、不缓存。
  HTTP/3 响应同样从上游流式转发；可缓存响应（`Content-Length` 未超限）会先缓冲再写入共享缓存，
  其余响应保持流式。h3 请求体从客户端流式转发，不整体缓冲。
- **缓存**：HTTP/1.1、HTTP/2、HTTP/3 共用同一进程内缓存和 single-flight；h3 的请求与响应
  都按 chunk 流式处理。

### 2.2 监控指标（/metrics）

- 配置 `metrics_port` / `GATEWAY_METRICS_PORT` 后启用独立的 Prometheus 文本端点；
  `metrics_bind` / `GATEWAY_METRICS_BIND` 默认 `127.0.0.1`，只在本机抓取。
- 指标：
  - 请求：`webgateway_requests_total`、`http3_requests_total`、`websocket_requests_total`、`connect_requests_total`；
  - 缓存：`cache_hits_total`、`cache_stale_hits_total`、`cache_misses_total`、`cache_expired_total`、
    `cache_stores_total`、`cache_evictions_total`、`cache_rejected_total`、`cache_clears_total`、
    `cache_entries`、`cache_bytes`、`cache_max_bytes`；
  - 连接/在途：`connections_active`、`requests_in_flight`；
  - 访问日志：`access_log_dropped_total`、`access_log_failed_batches_total`、`access_log_queue_available`；
  - 配置：`config_sync_success_total`、`config_sync_failures_total`、`route_hosts`、`certificate_hosts`；
  - 限流：`rate_limited_total`、`rate_limit_tracked_ips`；
  - 健康检查：`health_check_success_total`、`health_check_failure_total`、`backends_unhealthy`；
  - 构建信息：`webgateway_info{machine_id,node,version}`。
- 计数器为进程内 AtomicU64，重启归零；抓取与告警示例见 `deployment.md` 第 11 节。

### 2.3 每 IP 限流

- `[server.rate_limit]`（`GATEWAY_RATE_LIMIT_RPS` / `_BURST` / `_MAX_TRACKED`）启用后，
  按**客户端 IP**做令牌桶限流：速率 `requests_per_second`，桶容量 `burst`（0 表示 `ceil(rps)`）。
- 客户端 IP 使用站点 `client_ip` 配置解析（raw / proxyProtocol / xForwardedFor / xRealIP），
  与访问日志的 `remote_addr` 一致；限流在站点命中后、缓存/上游之前执行。
- 超限返回 **429 Too Many Requests** 与 `Retry-After: <秒>`，并写访问日志（status=429）；
  HTTP/1.1、HTTP/2、HTTP/3、WebSocket 与 CONNECT 共用同一套桶。
- 状态保存在进程内 16 个分片（`Mutex<HashMap<IpAddr, Bucket>>`），跟踪表中过期条目
  （>60s 未访问）在表满时清理；表满且都是活跃客户端时**放行**（fail-open），避免误伤全部流量。
- 指标：`webgateway_rate_limited_total`、`webgateway_rate_limit_tracked_ips`。
- 限流是**单节点**的：多节点部署时每个节点独立计数；如需全局配额需在边缘之外实现。
  限流配置可通过 SIGHUP 热加载（见 2.4），不需要重启 gateway。

## 3. 路由

- Host 归一化：小写、去端口、去结尾点；支持 IPv6 字面量。
- 精确匹配优先，然后通配符 `*.example.com`（单 label，最长后缀优先）。
- `websites.backends` 是 JSONB 数组，每项可带匹配规则：

  ```json
  {
    "url": "http://api-backend:9000",
    "match_path": "/api",
    "match": {
      "path": "/api/*",
      "user_agent": "*Mobile*",
      "query": { "version": "v2" },
      "method": ["POST"]
    },
    "weight": 3,
    "priority": 0
  }
  ```

  - `match_path`（旧字段）：路径前缀；`match.path`：支持 `*` / `?` 的 glob（区分大小写）；
  - `match.user_agent`：大小写不敏感 glob；
  - `match.query`：所有键都要匹配，空值表示只要求存在，请求值按 URL 解码；
  - `match.method`：忽略大小写，空数组表示不限制；
  - `weight`（默认 1）：同一优先级组内按权重轮询；`priority`（默认 0）：数值越小越优先，
    数值更大的后端是备用组，只有低优先级组没有匹配后端时才参与；
  - 所有配置条件 AND；命中后端按权重轮询；没有任何后端命中时回退到所有后端。
  - 当前**不做失败自动切换**（备用组不是健康检查故障转移）。
- 上游支持 `http://` 与 `https://`；https 使用 webpki 根 + 可选 `[upstream_tls].ca_file`；
  `native_roots = true` / `GATEWAY_UPSTREAM_NATIVE_ROOTS=true` 时还会加载操作系统 root store
  （企业 CA、`SSL_CERT_FILE`/`SSL_CERT_DIR`）。gRPC 与 WebSocket 升级（wss）同样支持 TLS，
  WebSocket 还会拼接后端 base path。
- 站点级 `websites.config.upstream_tls` 可覆盖全局策略：
  `{"ca_file":"/etc/webgateway/proxmox-ca.pem","native_roots":true,"insecure":false}`，或临时
  `{"insecure":true}`。未配置的字段继承 `[upstream_tls]` / 环境变量。
- 自签名上游（如 Proxmox 8006）优先把其 CA 写入站点 `upstream_tls.ca_file`；企业内网 CA 可用
  `native_roots` 或显式 `ca_file`；生产不建议长期使用全局 `GATEWAY_UPSTREAM_INSECURE`。

### 2.4 配置热加载（SIGHUP，U-20）

`kill -HUP <gateway pid>` 会重新读取 `config.toml`、进程环境，以及 `GATEWAY_ENV_FILE`
指向的 env 文件（该文件的值优先于进程环境），并立即应用：

- 监听/网络：`bind`、`ports`、`http3_ports`、`http3_max_concurrent_streams`、
  `metrics_port`、`metrics_bind`；改 bind 时先停止旧 accept loop，再绑定新地址，
  失败会恢复旧 bind/ports；网站配置贡献的端口会保留；
- 请求限制：`max_connections`（TCP 与 HTTP/3 共享，可增可减，不踢已有连接）、
  `max_header_bytes`、`max_request_body_bytes`、`max_response_body_bytes`、`connect_ports`；
- 安全与上游：`rate_limit`、`upstream_tls`（重新构建默认客户端并重读 CA 文件）、
  节点 `name/country/city/address`（同时更新 gateways 行）；
- 节点身份：`machine_id` / `machine_id_file` 变化时先把旧 machine_id 的 gateways 行标记
  offline，再注册新行（不再需要重启）；
- 缓存/错误页：`cache_max_size_bytes`（立即 LRU 收缩）、`cache_persist_path` /
  `cache_persist_interval_secs`（清空/切换快照路径，下一次保存生效）、`error_page_attribution`；
- 访问日志文件：`access_log_file` / `access_log_max_bytes` / `access_log_keep_files`
  立即切换文件 sink。

站点与证书变更仍由 PostgreSQL NOTIFY（`websites_updater` / `certificates_updater`）驱动，不需要 SIGHUP。
监听端口、bind、HTTP/3 或 metrics 变更会短暂停止对应 accept loop；已有 TCP/HTTP 连接继续，
HTTP/3 连接在重启 QUIC endpoint 时断开。

env 文件热加载依赖 `GATEWAY_ENV_FILE=/etc/webgateway/gateway.env`（可写在 unit 的
`Environment=`，也可写在 gateway.env 自身）。`DATABASE_*` 仍只在启动时生效（连接池不会重建），
改数据库连接需要重启；其余 `GATEWAY_*` 变量在 SIGHUP 后生效。

## 4. 请求头（站点级配置）

转发到上游的请求头由 `websites.config.headers` 决定：

````json
{
  "headers": {
    "set": {
      "X-Real-IP": "$remote_addr",
      "X-Forwarded-For": "$remote_addr",
      "X-Forwarded-Proto": "$scheme",
      "X-Forwarded-Host": "$host",
      "X-Custom": "node=$host"
    },
    "remove": ["X-Internal"]
  }
}
````

- 占位符：`$remote_addr`、`$scheme`、`$host`（原始 Host，含端口）。
- **未配置 `headers`**：使用默认四个头（X-Real-IP / X-Forwarded-For / X-Forwarded-Proto / X-Forwarded-Host）。
- **配置了 `headers`**：只使用配置里的 set/remove，不再自动补默认头。
- 逐跳头（Connection、Transfer-Encoding、Upgrade 等）始终剔除；Host 默认保留原值，可在 `set` 中覆盖。
- 非法头名/值会告警或跳过；配置在同步时解析。

### 4.1 客户端 IP 与 PROXY protocol

- 连接进入时先探测/消费 PROXY header（v1 文本 `PROXY TCP4 ...`、v2 二进制签名），再到 TLS/HTTP；
  每站点通过 `websites.config.get_request_ip` 决定是否信任：

  ```json
  { "get_request_ip": { "type": "proxyProtocol" } }
  ```

  支持的模式（与 v1 命名兼容）：

  | type | 说明 |
  |---|---|
  | `raw`（默认） | 使用 TCP 对端地址 |
  | `proxyProtocol` | 使用 PROXY v1/v2 的源地址；没有头则回退对端 |
  | `xForwardedFor` | `data` 为索引（0 = 最左/原始客户端，越界取最后一个） |
  | `xRealIP` | 使用 `X-Real-IP` 头 |

- CDN 场景：CDN 用 PROXY protocol 连接时站点启用 `proxyProtocol`；只加头时用 `xForwardedFor` / `xRealIP`。
- 未启用 `proxyProtocol` 的站点即使连接带了 PROXY header 也会被消费，但仍使用对端地址（不信任）。
- 实测：无头 → 127.0.0.1；v1 头 → 198.51.100.7；v2 头 → 203.0.113.9，并写入上游头。

### 4.1 静态资源（E-01 / S-1 最小版）

站点配置开启后，命中站点资源的 GET/HEAD 直接由网关返回，不再回源：

```json
{
  "static": {
    "enabled": true,
    "index": "/index.html",
    "spa": true,
    "cache_control": "public, max-age=60"
  },
  "error_pages": { "404": "/.wg/404.html" }
}
```

- 资源来自 `website_assets`，由面板/API 上传，每站点 16 MiB；网关在配置同步时加载到内存。
- 路径按 URL 解码后归一化；`/` 和目录请求使用 `index`。
- `spa=true` 时只有“无扩展名、未命中资源、未命中 rewrite、也未命中显式后端规则”的路径
  才回退首页；命中显式后端规则的路径交给代理，不再被 SPA 吞掉。
- 响应带 `content-type`、`etag`、`content-length`、`cache-control`、`accept-ranges: bytes`；
  支持 `If-None-Match` → 304、HEAD 只发头。
- Range：单区间 `bytes=start-end` / `start-` / `-suffix` → 206 + `Content-Range`；
  `If-Range` 只在强 ETag 匹配时启用；非法/多区间 → 416 + `Content-Range: bytes */total`。
- 预压缩：优先 `/path.br`，其次 `/path.gz`（按 Accept-Encoding/q 值），自动加
  `Content-Encoding` 与 `Vary: Accept-Encoding`；直接请求 `.br`/`.gz` 时不重复加编码。
- 未命中返回 404，并走站点 `error_pages` 覆盖；非 GET/HEAD 在纯静态站点返回 405，
  有后端时继续交给代理/上游。HTTP/1.1、HTTP/2 与 HTTP/3 共用同一静态处理器。
- 指标：`webgateway_static_hits_total`、`static_not_modified_total`、`static_not_found_total`、
  `static_range_total`、`static_precompressed_total`。
- 路径重写（rewrites）在静态查找之前执行，命中后按重写后的路径/查询转发到后端；
  规则形如：
  ```json
  {
    "rewrites": [
      {
        "match": "/api/{name}/*",
        "target": "/api/method?name={name}&params=*",
        "methods": ["GET", "POST"]
      }
    ]
  }
  ```
  - `match` 使用 FastAPI/Starlette 路径参数语法：`{name}` 捕获一段路径（`[^/]+`），
    `{name:path}` 捕获剩余路径（`.*`），`{name:int}` 只匹配数字，`{name:float}` 匹配
    `12.5` 这类浮点，`{name:uuid}` 匹配 UUID；`{name:str}` 等价 `{name}`。
    参数名必须唯一，未知转换器会被拒绝；字面文本会被转义，整段路径锚定。`*` 是
    `{rest:path}` 的旧写法（只能在末尾）。`methods` 为空表示全部方法。
  - 需要更强的约束时可以直接写正则（含命名组时自动识别；纯正则可加 `"regex": true`）：
    ```json
    {
      "rewrites": [
        {
          "match": "/api/(?P<name>[^/]+)/(?P<rest>.*)",
          "target": "/api/method?name={name}&params={rest}",
          "methods": ["GET"]
        }
      ]
    }
    ```
    支持 `(?P<name>...)` 与 `(?<name>...)`；匹配自动锚定整段路径（等价 `\A(?:...)\z`），
    命名组在 `target` 里用 `{name}` 复用；可选组未参与匹配时按空串处理。
    Rust `regex` 不支持 lookaround/反向引用，正则需要这些能力时请改用普通 HTTP 上游。
  - `target` 可省略（只保留原路径）；省略 `?` 时保留原始查询串。查询值中的占位符会做
    percent-encode，路径部分的占位符保留原始编码。
  - 后端选择使用重写后的路径/查询；缓存键仍使用客户端原始 URL。rewrite 至少需要一个后端
    （面板/API 校验）。
  - WebSocket/CONNECT 升级连接不使用 rewrite（仍按原路径选后端）。
- 纯静态站点允许 `backends: []`（面板/API 校验）。
- 可选磁盘镜像：`[server].static_dir` / `GATEWAY_STATIC_DIR`；配置同步时把每个站点的资源写入
  `<root>/<site_id>/<sha256>/`，原子切换 `current` symlink 并 GC 旧版本/已删除站点。
  磁盘目录为 0700、文件 0600。配置了镜像时，GET/Range 优先从 `<root>/<site_id>/current` 读取
  （Range 直接 seek，不整文件读入）；文件缺失或长度与 DB 元数据不一致时回退内存副本。
  内存仍保留资源用于自定义错误页/回退。`static_dir` 在进程启动时读取，修改后需要重启。
  systemd 的 `ProtectSystem=strict` 需要额外 `ReadWritePaths=<static_dir>`。

## 5. 代理与响应

- 上游传输：普通请求 HTTP/1.1（60s 超时）；`content-type: application/grpc*` 的请求走独立的 HTTP/2-only 客户端（h2c），
  保留 `TE: trailers` 并透传 trailers，不套 60s 超时；超时 504、上游错误 502、未匹配站点 404。
- 响应头：`Server: WebGateway`、`X-WebGateway-Node`。
- `X-WebGateway-Node` 格式：`<location>-<16 hex>`，例如 `cn-shanghai-18411588dcb04048`。
  `location` = country-city 的 ASCII 小写形式；hash = FNV-1a64(`location + machine_id`)。

### 5.1 访问日志

- 每个请求写 `access_request_logs` + `access_response_logs`；请求/响应字节数 > 0 时再写
  `access_request_size_logs` / `access_response_size_logs`（按秒，`ON CONFLICT` 累加）。
- 后台 writer 每 500ms（或满 256 条）批量写一个事务；所有时间取 PostgreSQL `now()`，与主控时钟一致。
- 字段：Host、method、**path（含 query）**、headers（JSON 对象）、HTTP 版本、客户端 IP
  （`get_request_ip` 解析后的）、`website_id`、status、响应字节。
- 响应字节现在按**实际流式传输**计数：chunked/未知长度响应在 body 结束（或客户端断开）时写日志，
  不再是 NULL；请求字节对 chunked/未知长度请求也在 body 被上游消费完后按实际字节写入。
- HTTP/3 请求体按上游实际消费的字节计数；声明 `Content-Length` 超限的 413 与 header 超限的 431
  也会写访问日志。
- WebSocket / CONNECT 在握手行之外，隧道关闭时再写一行带 `x-webgateway-tunnel-close: 1` 的访问记录，
  headers 中包含总字节、上行/下行字节和 `x-webgateway-tunnel-duration-ms`；该行 body_length 为空，
  不污染 HTTP body 流量统计。
- gRPC 响应的 `grpc-status` / `grpc-message` trailer 会合并进响应的访问日志 headers。
- 重复请求头不再被覆盖：同一 header 名多次出现时，JSON 值保存为数组。
- 网关自己生成的 404/502/504 也会记录（body_length 为固定错误文本长度）。
- 后台 writer 关闭时先 drain 队列再 flush；统计聚合由主控 stats 任务负责（见 database.md 5.4）；
  原始日志保留 7 天。
- 可选 JSON-lines 文件 sink：`[server].access_log_file` / `GATEWAY_ACCESS_LOG_FILE` 指定路径，
  每个事件一行（时间戳、请求/响应字段与 headers JSON），文件权限 0600；按
  `access_log_max_bytes`（默认 64 MiB，0 不限）轮转、保留 `access_log_keep_files`（默认 5，范围 1..100）
  个 `access.log.N`。文件写入与数据库重试互相独立：数据库故障不会丢文件，文件写失败也不影响入库。
  SIGHUP 可切换路径/轮转参数。

### 5.2 WebSocket 与 CONNECT

- **WebSocket**：请求头 `Upgrade: websocket` 时走升级通路：
  - 服务端使用 `serve_connection_with_upgrades`；
  - 到上游做原始 HTTP/1.1 握手，客户端连接启用 `.with_upgrades()`；
  - 上游返回 101 后双向桥接；非 101 按普通响应回传；
  - 访问日志记录 101（升级时的请求/响应头），隧道关闭时追加一行关闭记录，
    headers 中包含 `x-webgateway-tunnel-close`、总/上行/下行字节和持续时间。
- **CONNECT**：
  - authority 的 host 必须命中已配置站点，否则 403；
  - 可选的站点级 `websites.config.connect` 可进一步收紧：
    `{"enabled":false}` 完全禁用，或 `{"enabled":true,"ports":[443]}` 只允许指定端口；
    未配置该块时沿用全局 `connect_ports`；
  - authority 的端口必须在 `[server].connect_ports`（默认 `[443, 80]`）中，否则 403；
    空列表表示拒绝全部 CONNECT；
  - 通过后连接 `host:port` 并返回 200，桥接原始 TCP；不是 TLS MITM，只做透传；
  - 访问日志覆盖全部结果：400（authority 缺失/非法）、403（端口/站点不允许）、
    502/504（上游失败/超时）、200（隧道建立），CONNECT 行记录 authority、状态与 website_id；
    隧道关闭时同样追加一行带字节/时长 headers 的关闭记录。
- 上游支持 `http://` 与 `https://`：https 后端先用同一 TLS 配置（webpki 根 + 可选 ca_file）握手，
  ALPN 固定 `http/1.1`；后端 URL 的 base path 会拼到客户端 path 前（`/mc` + `/socket.io/...`）。
- 限制：HTTP/2 extended CONNECT / WebSocket over h2 未实现；升级连接本身不记录 body_length，
  关闭行的字节数在 headers 中；无 mTLS / SNI 覆盖。
- 已用 MCSManager v10.22.1（daemon 4.19.3）实测：明文 ws、wss（测试 CA）、带 base path 的 wss `/mc`
  三种场景均通过；升级 101、Socket.IO 握手、daemon key 鉴权、`info/overview` 与 engine.io ping/pong 正常。
  详见 `e2e-realtime.md`。

### 5.3 HTTP/3（QUIC）

- 需要显式开启：`[server].http3_ports` 或 `GATEWAY_HTTP3_PORTS`（UDP）；为空不启动。
- 连接数由独立 `max_connections` 信号量控制；每连接的并发 bidi stream 由
  `http3_max_concurrent_streams`（默认 100）通过 QUIC transport 限制。
- QUIC 使用 TLS 1.3 + ALPN `h3`，证书复用 TLS 的 SNI 存储（含默认自签证书）。
- 请求体从 QUIC 接收流（split 后的 recv half）直接作为上游请求体流式转发（普通请求 HTTP/1.1，
  gRPC 走 h2c/h2 client）；**响应体从上游流式转发**，大文件上传/下载的内存占用都是一个 chunk。
- 请求体超过 `max_request_body_bytes`：声明 `Content-Length` 超限时在转发前返回 **413**；
  无长度/chunked 请求在流式累计超限时中断上游请求并返回 **502**（与 h1/h2 的 chunked 行为一致）。
  两种结果都会写访问日志。
- 停机：SIGTERM 时先停止接受新 QUIC 连接，在途 h3 请求与 TCP 请求共享 Inflight 计数，
  最多等待 10s 后关闭 endpoint 并退出。
- 启用 h3 时，TLS 的 HTTP/1.1 与 HTTP/2 响应自动带
  `Alt-Svc: h3=":<udp_port>"; ma=86400`；明文 HTTP 与 h3 自身不返回该头。
- gRPC over h3：`content-type: application/grpc*` 使用 HTTP/2-only 上游 client（h2c/TLS），
  不套 60s 超时；请求 trailers 由 `H3RequestBody` 在 DATA 结束后读取并作为 trailing HEADERS 转发，
  响应 trailers（`grpc-status`/`grpc-message`）通过 h3 `send_trailers` 返回，并合并进访问日志 headers。
- 访问日志记录 `HTTP/3.0`；`get_request_ip` 的 raw/XFF 模式可用，PROXY protocol 不适用。
- 缓存：h3 GET/HEAD 与 h1/h2 共用缓存（MISS→HIT、`If-None-Match`、`If-Modified-Since`、
  `Vary`、single-flight），304 与 HEAD 命中行为一致；可缓存响应会先收集到
  `max_entry_size` / `max_response_body_bytes` 上限内再写入缓存。
- 限制：WebSocket over h3 未实现（h3 0.0.8 的扩展 CONNECT 仅识别 webtransport/connect-udp，
  不支持任意 `:protocol=websocket`）；未启用 0-RTT/连接迁移（需要额外的重放保护设计）。

### 5.4 缓存

站点通过 `websites.config.cache` 开启：

```json
{
  "cache": {
    "enabled": true,
    "ttl": 60,
    "stale_while_revalidate": 30,
    "content_types": ["text/css", "image/"],
    "max_entry_size": 1048576
  }
}
```

- 仅缓存 GET + 200 + 无 `Set-Cookie` / `Cache-Control: no-store|private|no-cache` 的响应；
  请求带 `Authorization` 或 `Cookie` 时跳过缓存。
- `Vary` 已支持：按响应 `Vary` 列出的请求头的值保存多个变体（如 gzip/br），
  查找时逐项比较；`Vary: *` 不缓存。
- `content_types` 为空表示所有类型；匹配忽略大小写，`image/` 这类以 `/` 结尾的按前缀匹配。
- TTL 取站点 `ttl` 与上游 `s-maxage` / `max-age` 的较小值。
- 全局内存上限默认 **16 MiB**（`[server].cache_max_size_bytes` / `GATEWAY_CACHE_MAX_SIZE`），LRU 淘汰；
  单条上限 `max_entry_size`；未配置持久化时重启后缓存清空。
- `stale_while_revalidate`（秒）开启 stale-while-revalidate：条目超过 TTL 后仍可在该窗口内返回，
  同时后台用单一 cache key 的 single-flight 回源刷新；刷新失败保留旧条目，下一次请求继续尝试。
  stale 命中带 `Age` 与 `X-WebGateway-Cache: HIT`，并计入 `cache_stale_hits_total`。
- 命中：`X-WebGateway-Cache: HIT` + `Age`；未命中：`MISS`；`If-None-Match` 命中返回 304；
  上游无 ETag 时生成弱 ETag（SHA-256 前 128 位）。`Age` 会叠加上游 `Age` 与 `Date`
  校正后的初始年龄（RFC 9111），持久化与 L2 条目也会保留该值。
- HEAD 不写入缓存，但会从缓存的 GET 响应返回：保留（GET 的）`Content-Length` 等响应头、无 body；
  HEAD + `If-None-Match` 同样可返回 304。
- 配置同步（NOTIFY）按 `websites.updated_at` 精确失效：只删除 revision 变化站点、被删除站点
  以及 Host 改绑/移除涉及的缓存；证书-only 同步不清缓存。通配符站点会失效其子域缓存，
  Host 大小写/尾点/端口会归一化；持久化快照只在进程启动的首次配置同步之后加载，
  之后的 NOTIFY 同步不会重新加载旧快照。
- 可选共享磁盘 L2：`[server].cache_dir` / `GATEWAY_CACHE_DIR`；L1 未命中时按 cache key 的
  SHA-256 目录读取其他实例写入的索引并回填 L1，写入使用临时文件 + rename、0600。
  响应体按 SHA-256 内容寻址存放在 `.objects/<sha256(body)>`（原始字节，不是 base64），
  同一 body 被多个 key/Vary/Host 共用时只落盘一份。
  L2 失效会在本实例执行；其他实例的 L1 仍可能保留到 TTL/stale 窗口，跨实例部署需接受这一点。
  L2 目录在进程启动时读取，修改后需要重启；容量上限可通过 SIGHUP 更新。
- L2 失效会写 `.invalidations/<sha256(host)>` tombstone（0600）；各实例每 5s 轮询并只失效对应
  Host 的 L1/L2，避免跨实例继续命中旧配置。删除 Host 条目后会扫描剩余索引并回收无引用的 body；
  tombstone 不自动清理，每 Host 仍保留一个小文件。
- L2 容量按 `cache_dir_max_bytes` 在每次写入后按 mtime 回收最旧的索引/body 文件；body 被回收后
  对应索引在下一次读取时按 miss 处理并删除；`.invalidations` 不参与回收。
- L2 格式版本 v2；升级前写入的 v1 条目不再读取（同 key 重写或容量回收时被淘汰）。
- 持久化（可选）：`[server].cache_persist_path` / `GATEWAY_CACHE_PERSIST` 指向 JSON 快照，
  默认每 60s（`cache_persist_interval_secs` / `GATEWAY_CACHE_PERSIST_INTERVAL`，最小 5）原子写入，
  优雅停机时再写一次；文件权限 0600。启动时丢弃已超过 stale 窗口的条目。
  快照包含响应 body，需把该文件当作敏感数据保护。
- 同一 cache key 的并发 miss 会合并：一个请求负责回源填充，其余等待后重查缓存（最多 5s）。
- HTTP/3 与 HTTP/1.1/HTTP/2 共用同一缓存（同一 cache key / Vary 变体）；
  h3 的 GET/HEAD 同样支持 HIT/MISS、304 与 single-flight。
- 限制：不缓存 POST、无多级缓存；持久化是单文件快照（不支持多实例共享/并发写）；
  `If-Modified-Since` 已支持（无 `If-None-Match` 时按缓存响应的 `Last-Modified` 返回 304）。

### 5.5 上游健康检查

站点通过 `websites.config.health_check` 配置，默认启用；显式 `enabled:false` 可关闭：

```json
{
  "health_check": {
    "enabled": true,
    "path": "/",
    "interval_secs": 10,
    "timeout_secs": 2,
    "unhealthy_threshold": 2,
    "healthy_threshold": 2,
    "breaker_cooldown_secs": 30
  }
}
```

- 主动探测：调度器每秒扫描启用健康检查的站点，按 `interval_secs` 对每个 `backend.url`
  发 GET `<backend><path>`；状态码 < 500 视为健康，连接失败/超时/5xx 计失败。
- 连续 `unhealthy_threshold` 次失败标记 unhealthy，连续 `healthy_threshold` 次成功恢复；
  尚未探测过的后端默认 healthy，避免启动即黑洞。`timeout_secs` 会被夹到 `interval_secs` 内。
- 熔断冷却：标记 unhealthy 后 `breaker_cooldown_secs`（默认 30，0 关闭）内忽略恢复信号，
  冷却结束后的成功探测仍需达到 `healthy_threshold` 才恢复；避免抖动。
- 被动标记：请求路径上的连接失败/超时也计入失败（仅对开启健康检查的站点），
  恢复由主动探测完成。
- 跨节点共享：每次主动探测 upsert `backend_health`（website/backend/gateway）；
  每个节点每 5s 读取其他节点最近 30s 内标记 unhealthy 的 key，合并到选择逻辑。
  节点崩溃后行会在新鲜度窗口后失效，不会永久压住后端。
- 选择逻辑：先在健康后端中按原有 path/rules/weight/priority 规则选择；若全部 unhealthy，
  回退到完整候选集（避免全站 502）；`priority` 备用组在首选组不健康时自动生效。
- 本地状态保存在进程内（site id + backend URL），配置同步/删除站点后会清理；探测任务随停机 abort。
- 指标：`webgateway_health_check_success_total`、`webgateway_health_check_failure_total`、
  `webgateway_backends_unhealthy`、`webgateway_backends_unhealthy_remote`。
- 限制：没有主动半开探测/请求级熔断计数；探测为 HTTP GET，可能在上游留下访问记录；
  4xx 视为健康（避免认证型 health endpoint 被误判）。

### 5.6 错误页

网关自己的错误响应（不是上游返回的错误）会做内容协商：

- 浏览器请求 `Accept: text/html`：返回自带样式的 HTML 错误页，支持深/浅色、移动端，
  按 `Accept-Language` 选择中文或英文。
- API、gRPC、WebSocket/CONNECT 升级、`curl` 默认的 `*/*`：仍返回原来的纯文本，
  避免改变机器客户端的行为。
- 覆盖 `400`、`403`、`404`、`413`、`429`、`502`、`504`；页面只含内联 CSS，
  没有外部图片/脚本，可直接从只读的 gateway 二进制返回。
- 响应头包含 `Cache-Control: no-store`、`X-Content-Type-Options: nosniff`；
  HTML 额外带严格 CSP、`Referrer-Policy: no-referrer` 和 `X-Frame-Options: DENY`。
  页面底部显示 `x-webgateway-node` 的节点标识。
- 验证：

  ```bash
  # HTML 页面
  curl -H 'Accept: text/html' -H 'Accept-Language: zh-CN' http://127.0.0.1:18080/

  # 机器客户端仍是纯文本
  curl http://127.0.0.1:18080/
  ```

## 6. TLS

- 证书来自 `certificates`（`fullchain` + `private_key` PEM），过期证书不加载。
- SNI 精确 → 通配符 → 默认自签证书（rcgen，CN localhost）。
- ALPN：`h2`、`http/1.1`；E2E 实测 HTTPS 协商到 HTTP/2。
- HTTP/3 使用同一证书存储，ALPN `h3`、TLS 1.3（QUIC）。

## 7. 已验证（beta 库）

- NOTIFY：SQL UPDATE 增加 Host 后 1s 内生效；DELETE 后 1s 内返回 404；迁移 0002 已由主控应用（当前 schema version 3）。
- 站点 headers：回显上游确认 `x-custom: from-gateway.test`、`x-forwarded-for: 127.0.0.1`；
  未配置的 X-Real-IP / X-Forwarded-Proto 不再出现。
- 节点 header：`cn-shanghai-18411588dcb04048`。
- PROXY protocol：无头 / v1 / v2 三种连接分别解析出 127.0.0.1 / 198.51.100.7 / 203.0.113.9，并写入上游头。
- 路由：POST `/api/x?version=v2` + curl UA → upstream-one；version/method/UA 任一不匹配 → upstream-two；`/web` → upstream-two。
- 访问日志：GET/POST/404 分别产生 request/response 行；POST 5 字节、响应 12/9 字节，size 表按秒记录。
- WebSocket：Python WS echo 经网关回显 `hello-websocket`（101）。
- CONNECT：白名单内端口返回 200 并桥接；端口/站点不允许返回 403，且 200/403 都写入访问日志。
- HTTP/3：aioquic 客户端 GET `/h3` → 200，body `http3-upstream-ok`；访问日志 `HTTP/3.0`。
- 统计：3 条合成日志 → 秒级 30/150 字节；旧秒归并分钟 70/700；旧分归并日 90/900。
- 缓存：MISS count=1 → HIT count=1 → 304 → 配置更新后 MISS count=2。
- 缓存 stale / 持久化（2026-12-03）：TTL=1s、stale=30s 时，过期请求立即返回旧条目（Age=2）
  并在后台回源；下一次请求得到新 body。配置快照文件权限 0600，重启后日志
  `loaded the persistent cache snapshot restored=1`，GET 直接 HIT（Age=17）。
- HTTP/3 缓存（2026-12-03）：同一 QUIC 连接 GET MISS → HIT（上游仅回源一次）、
  `If-None-Match: *` 与精确 ETag 均返回 304；HTTP/1.1/HTTP/2 HEAD 从缓存 GET 返回
  `Content-Length` 且无 body。
- HTTP/3 gRPC + trailers（2026-12-03）：h3 `application/grpc` POST 经 h2c 上游返回 200、
  body 与 `grpc-status: 0`/`grpc-message: ok` trailers；请求 trailer `x-request-trailer` 到达上游。
- HTTP/3 请求体（2026-12-03）：512 KiB `Content-Length` 上传与 512 KiB chunked 上传均完整到达上游，
  访问日志请求字节为 524288；声明 2 MiB（limit 1 MiB）返回 413 并写日志，
  chunked 2 MiB 在流式累计超限后返回 502。
- 上游 TLS：本地 CA + `https://localhost:9443` 后端返回 `upstream-https-ok`。
- 上游 TLS native roots（2026-12-03）：`SSL_CERT_FILE` 指向测试 CA、`native_roots=true` 时
  `https://localhost:19443` 返回 200 `native-root-ok`；同一 CA、`native_roots=false` 返回 502。
- 权重/优先级：40 次请求按 3:1 分到 30/10，备用组 0 次。
- 跨节点健康（2026-12-03）：两个健康后端 10 次请求 5/5 分流；插入 peer 的 backend2 unhealthy 行后，
  7s 内 `webgateway_backends_unhealthy_remote=1`，后续 10 次请求全部命中 backend1。
- HTTP/3 并发：同一 QUIC 连接 5 个请求全部 200，按权重 4/1 分流。
- gRPC（Nezha Dashboard v2.6.2 + agent v2.4.0）：h2c 与 TLS/ALPN h2 两种入口均注册成功；
  `ReportSystemInfo2`、`ReportSystemState`、`ReportGeoIP` 返回 200，`RequestTask` 双向流保持打开，
  Dashboard `online_sessions.ongoing = 1` 直到 Agent 停止。Go gRPC 客户端未报 trailer 错误。
- WebSocket（MCSManager daemon 4.19.3）：升级 101、Socket.IO 鉴权、`info/overview`、长连接 ping/pong 通过。
- wss 上游（MCS daemon 开 SSL + 测试 CA）：经网关导入 `info/overview` 成功；后端 base path `/mc` 生效。
- HTTP 200、HTTPS HTTP/2 200、未知 Host 404、心跳更新、SIGTERM offline。
- 网关单测 33 个；shared 迁移/单测、fmt、clippy 全通过。

## 8. 尚未实现（下一步）

- 缓存增强：持久化/多级缓存、stale-while-revalidate、命中率指标。
- IP / User-Agent 拦截（优先级低）。
- 上游传输扩展：
  - HTTP/3 0-RTT / 连接迁移调优；
  - HTTP/2 extended CONNECT / WebSocket over h2；
  - 其余特殊 RFC 按需补充。
- 更复杂的路由（header / 正则）、跨节点健康状态/熔断、上游客户端证书（mTLS）。

## 9. 运行

````bash
# 配置：复制 config.example.toml 为 config.toml，或用环境变量
DATABASE_URL='postgres://...' GATEWAY_PORTS=80,443 GATEWAY_HTTP3_PORTS=443 cargo run -p gateway
# 本地非 root 开发时可用 GATEWAY_PORTS=8080,8443（需要额外权限或高位端口）
```

### 9.1 二进制热更新（systemd）

发布包的 `bin/gateway-supervisor` 负责管理 gateway 子进程。systemd 单元用 supervisor 作为
主进程：

```ini
ExecStart=/opt/webgateway/bin/gateway-supervisor /opt/webgateway/bin/gateway
ExecReload=/bin/kill -USR2 $MAINPID
KillMode=mixed
TimeoutStopSec=360
```

更新二进制后执行：

```bash
systemctl reload webgateway-gateway
```

supervisor 的流程：

1. 用新二进制启动一个子进程，设置 `GATEWAY_HOT_UPDATE=1` 和 `GATEWAY_READY_FILE`；
2. 新进程用 `SO_REUSEPORT` 绑定 TCP 监听端口，等待首次配置同步完成并写 ready 文件；
3. 新进程 ready 后给旧进程发 SIGTERM；旧进程停止 accept，按
   `GATEWAY_DRAIN_TIMEOUT_SECS`（supervisor 默认设置为 300 秒）排空在途连接；
4. 旧进程的 `started_at` 已被新进程覆盖，所以它不会把 `gateways` 行改成 offline；
5. 新进程继续服务。

注意：

- 首次从还没有 `SO_REUSEPORT` 的旧版 gateway 切换到 supervisor 时，需要一次冷重启；
  之后的二进制更新都可以热切换。
- 只交接 TCP 监听端口。`GATEWAY_HTTP3_PORTS` 非空时 supervisor 会拒绝热更新，避免
  QUIC 连接被拆到没有连接状态的进程；HTTP/3 部署请使用冷重启。
- 超过 drain 上限的长连接会在旧进程退出时关闭；普通 HTTP 请求、短连接和正在排空的
  请求不受影响。
- 实测：一次热更新期间持续 300 次请求全部返回预期的 404，没有连接失败；旧进程日志
  `gateway superseded by a newer instance; leaving it online`，新进程继续监听同一组端口。

Docker 部署使用同样机制：entrypoint 运行 `gateway-supervisor`，compose 把
`GATEWAY_BIN_DIR` 挂到 `/app/update`；更新宿主机二进制后执行
[`scripts/hot-update-gateway-docker.sh`](../scripts/hot-update-gateway-docker.sh)，
用 `docker kill --signal=USR2` 触发切换，不重建容器。首次切换和 HTTP/3 仍需冷重启，
详见 [deployment.md](deployment.md) 13.7。`
