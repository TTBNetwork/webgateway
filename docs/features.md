# WebGateway v2 — 新增 Features 与现状对照

> 来源：维护者 2026-12-04 新增想法（原记录见根目录 `features.md`）
> 修订：2026-12-04 维护者确认了 5 项关键决策（见 §0 表格），本文按决策重写。
> 本文职责：拆解新需求 → 盘点现有能力 → 与 `issue-tracker.md` 的未实现项合并排序
> 图例：✅ 已有可复用；⚠️ 部分具备；❌ 缺失；📌 维护者已定决策
> 已实现清单与已知限制以 [issue-tracker.md](issue-tracker.md) 为准，本文不重复 F-/P-/B- 全量表格。

---

## 0. 结论与已定决策

当前 v2 是**纯 L7 反向代理**（转发 + 缓存 + TLS + 日志）。三个新 feature 分别要求数据面新增：
**本地资源服务（静态/Worker）**、**前置拦截（WAF/CC）**、**新协议入口（音频推流）**。

已定决策（📌 以此为准）：

| # | 决策 | 对设计的影响 |
|---|---|---|
| D-1 | Worker 兼容 **Cloudflare Workers API**，同时支持**部分 Node.js** | 运行时必须是 V8 类（`deno_core`），QuickJS/纯子进程 Node 都不合适 |
| D-2 | 静态内容**存数据库**，启动/同步时下发到节点磁盘 | 不需要对象存储与制品服务；16 MiB 上限让「全量下发」可行 |
| D-3 | 静态内容**每站点总量最多 16 MiB**（已确认：站点总量，非单文件） | 可直接用 DB 承载，无需分片/流式上传；也意味着不做大文件/视频托管 |
| D-4 | 媒体需求是**音频推流**，按**站点配置**决定是否转发、转发到哪 | 只需处理 RTMP 音频 publish 一类场景，不做转码/录制/HLS；**本轮暂缓**（维护者：暂不需要关心），设计保留在 §4.5 |
| D-5 | Worker 与静态托管都挂在**网站配置**上（按 path 匹配），**不新增独立「静态站点」概念** | 复用 `websites.config` + NOTIFY + 现有面板；站点可同时有后端、静态、Worker |
| D-6 | 流量计费/配额**暂不实现** | B-19 字节统计降级，不阻塞任何阶段 |

三项的共同前置条件收敛为：**站点级能力模型（path → static/worker）**、**资源同步通道**、**发布审计**。

---

## 1. 新 Features 拆解

### NF-01 站点级静态托管（DB 存储 + 磁盘同步，≤16 MiB）

**定位**：不是独立产品，而是网站配置里的一项能力，与 `cache`/`health_check` 同级。
同一站点可以「`/assets/` 走静态、其余走代理」，也可以整站静态（`path_prefix = "/"` 且无后端）。

**配置形态（`websites.config`）**

```json
{
  "static": {
    "enabled": true,
    "path_prefix": "/",
    "index": "index.html",
    "spa": false,
    "max_total_bytes": 16777216
  },
  "worker": {
    "enabled": true,
    "path_prefix": "/api/",
    "script": "sha256-of-bundle",
    "compatibility": "workers"
  }
}
```

**存储模型（D-2/D-3）**

| 项 | 设计 |
|---|---|
| 表 | `website_assets`（`website_id`, `path`, `content BYTEA`, `content_type`, `etag`, `size`, `created_at`, `updated_at`） |
| 上限 | 站点内所有资源 **≤16 MiB**，DB `CHECK` + API 校验 + 同步二次校验，超限返回 413 |
| 去重（建议） | `sha256` 列 + 内容表分离，重复部署同一文件不重复写 TOAST |
| 通知 | `website_assets` 挂 `wg_notify_change()`，节点收到后重新同步该站点 |
| 上传 | `PUT /api/websites/:id/assets`（zip/tar 或逐文件 JSON），大小受 16 MiB 约束 |

**节点侧同步（启动 + NOTIFY）**

1. 按站点拉取全部资源，写入 `<static_root>/<site_id>/<version>/`，`version` 取内容哈希或时间戳。
2. 写入完成后**原子切换**（目录 rename 或符号链接替换），请求永远看到完整版本。
3. 校验长度与 etag；失败保留旧版本并告警，不进入半更新状态。
4. 旧版本按 N-1 保留后 GC；启动时校验磁盘与 DB 的版本号，不一致即重拉。

**请求处理**

- 站点解析后、缓存/后端选择前插入本地处理器：命中 `path_prefix` → 读磁盘 → 返回。
- `index.html` 目录补全、SPA fallback（`spa: true` 时未命中回退 index）、自定义 404 可复用 `error_page.rs`。
- 预压缩 `.br`/`.gz` 优先命中；`ETag`/`If-None-Match` 复用现有逻辑。
- **允许 `backends = []`**：当前 `Routing::select_backend` 在无后端时返回 `None`（`gateway/src/state.rs`），
  需要改为「本地未命中 → 404」而不是 502。
- 静态命中不写访问日志 body 之外的新表，直接沿用现有四表（status 200/304/404）。

**边界**：16 MiB 上限意味着**不承载大文件/视频**，所以 Range/206 从「P0 阻塞项」降为「可选增强」；
如果后续要托管切片，再单独提升。

### NF-02 站点级 Worker（Cloudflare Workers API + 部分 Node.js）

**定位**：同样挂在站点配置上，按 path 匹配；命中后执行 JS，可改写请求/响应、鉴权、A/B、
或直接返回响应（静态/上游二选一由脚本决定）。

**兼容层次（D-1）**

| 层 | 内容 | 说明 |
|---|---|---|
| L1 CF Workers 核心 | `export default { fetch(req, env, ctx) }`、`Request/Response/Headers/URL`、`fetch`、`caches`、`ctx.waitUntil`、`AbortSignal`、Streams、WebCrypto、`TextEncoder/Decoder` | 先做全，这是主目标 |
| L2 部分 Node.js | `Buffer`、`process.env`、`node:crypto`（常用摘要/HMAC）、`node:url`、`node:util`、`node:path`（只读） | 用 Deno 的 node 兼容层裁剪加载 |
| 明确不做 | `fs`/`net`/`http` 原生 socket、Durable Objects、R2、Queues、Cron、完整 npm 生态 | 避免逃逸与不可控资源占用 |

**运行时选型**：`deno_core`（V8 isolate）。理由：D-1 要求 CF API + Node 兼容，QuickJS 生态不足，
子进程 Node 隔离弱且冷启动差。每站点独立 isolate + 冷启动快照预热；脚本与静态资源走同一同步通道。

**资源限制（必须）**

- CPU 时间 50ms（可配）、墙钟 5s、堆内存 128 MiB、子请求 ≤50、响应体 ≤ 站点上限。
- `fetch` 目标白名单：本站点后端 + 配置中显式列出的域名；禁止访问主控/本机回环。
- 超限/未捕获异常 → 502 + 结构化错误页，同时计数与告警；连续失败熔断（观察期内只告警）。

**请求管道顺序（与 CF 语义对齐）**

```text
站点解析 → WAF/CC → Worker（命中 path） → 静态（命中 path） → 缓存 → 上游
```

- Worker 的 `fetch()` **不走**缓存、不重入 WAF（与 CF 一致，避免递归）；是否缓存由 `caches` API 决定。
- Worker 返回 3xx/401/自定义响应时，静态与上游都不再执行。

### NF-03 WAF / CC / 高危 CVE 识别

（本轮未变更，保留原有设计）

- **CC 防护**：在每 IP 令牌桶（F-57）之上加站点/路径维度、突发窗口，以及
  「JS 挑战 / 5 秒盾 / Cookie 通行证」人机校验，而不是直接 429。
- **WAF 规则**：条件 = IP/CIDR、路径（glob/regex）、方法、UA、请求头、国家/地区；
  动作 = allow / block / log / challenge / 动态限流；按站点启用，命中落日志与指标。
- **CVE 识别**：
  1. **虚拟补丁（拦截）**：URI/Header/Body 签名，覆盖 Log4Shell（`${jndi:`）、Spring4Shell、
     Confluence OGNL、Exchange ProxyShell、Struts2 等；内置签名包 + 签名校验的更新通道（复用 `crypto.rs`）。
  2. **指纹识别（告警）**：依据 `Server`/`X-Powered-By`/Cookie/默认路径判断组件与版本，面板提示，默认只告警。
- **回归测试（BlazeHTTP）**：用长亭开源的 [BlazeHTTP](https://github.com/chaitin/blazehttp) 做规则版本回归——
  33,669 条黑白样本，输出检出率 / 误报率 / 准确率 / 检测耗时。用法：容器 `chaitin/blazehttp`，
  `-t <网关测试站点地址>`；测试站点需把样本里的 `Host` 映射到网关（否则 404 会被算成拦截）。
  建议接入 CI nightly（纯 HTTP，可在 CI 跑），报告归档，并对阈值设门禁。
- **缺口**：网关进程没有 GeoIP（`geoip2` 只在 dashboard），地域规则需要把 MMDB 下发到节点并注意许可。
- **历史**：U-06/U-07 此前「按用户要求暂缓」，本轮解除暂缓、重新排期。

### NF-04 音频推流转发（站点配置驱动）

**场景（D-4）**：音频推流客户端把流推到网关，网关按**站点配置**决定是否转发、转发到哪个源站，
目的是减少源站的连接数与带宽压力。不做转码、录制、切片、播放器。

**配置形态（`websites.config`，示意）**

```json
{
  "media": {
    "audio_push": {
      "enabled": true,
      "protocol": "rtmp",
      "listen_port": 1935,
      "app": "live",
      "origin": "rtmp://origin.internal/live",
      "stream_key_from": "path",
      "connect_timeout_secs": 5
    }
  }
}
```

**实现要点**

| 项 | 设计 |
|---|---|
| 协议 | 先做 RTMP：握手（C0/C1/C2/S0/S1/S2）→ connect → publish；只透传音频 chunk，不解析帧内容 |
| 站点匹配 | RTMP 无 Host 头，用 `app` 名 + 首个 connect 参数（或 stream key 前缀）匹配站点；未命中直接断开并记录 |
| 转发 | 建到 origin 的 TCP/RTMP 连接，把 publish 之后的 chunk 原样转发；origin 断开即结束，不重连（或按配置重试） |
| 端口 | 新增顶层监听端口（默认关闭），与现有 `ports` 动态监听分开管理；不占用 80/443 的站点端口集合 |
| 日志/指标 | 复用 access 表增加一种记录类型（连接时长、上下行字节）；**计费延后（D-6）**，只做可观测不做账单 |
| 停机 | 纳入现有 Inflight/drain：SIGTERM 时等待在途推流最多 10s 再关闭 |
| 不做 | RTMPS 客户端证书、转推多路、HLS 切片、SRT/WHIP、WebRTC |

**状态**：本轮暂缓（维护者明确暂不需要关心），下列设计仅作留存；实际协议（RTMP 还是 Icecast/HTTP PUT）待启动时确认。若为 Icecast，
实现量会降到「HTTP PUT/分块接收 + 转发」，可提前到 P2。

---

## 2. 现状盘点：哪些地基可以直接用

| 能力 | 现状 | 位置 | 对新 feature 的作用 |
|---|---|---|---|
| 站点配置下发 | ✅ `websites.config` JSONB + NOTIFY + 10s 全量同步 + 水位比对 | `gateway/src/sync.rs` | static/worker/media 配置都从这里下发 |
| 缓存 | ✅ LRU、`Vary`、ETag/304、single-flight、SWR、快照持久化 | `gateway/src/cache.rs`、`proxy.rs` | 静态/媒体回源的兜底（静态直出可绕过） |
| 客户端 IP 解析 | ✅ raw / PROXY protocol / XFF / X-Real-IP，站点级 | `state.rs` `ClientIpMode` | WAF/CC 前提 |
| 每 IP 限流 | ⚠️ 令牌桶，但**全局配置**，非站点级 | `gateway/src/ratelimit.rs` | CC 防护可扩展 |
| 访问日志 | ✅ 四张表、headers JSONB、批量写/重试/丢弃计数 | `access.rs` + migrations | 静态/WAF/推流命中可落库 |
| 节点身份/心跳 | ✅ machine_id + `X-WebGateway-Node` + gateways 表 | `gateway/src/node.rs` | 资源按节点分发 |
| 错误页 | ✅ 统一错误呈现 | `gateway/src/error_page.rs` | 静态 404 / Worker 异常页复用 |
| 面板 CRUD | ✅ 站点/证书/用户/网关，结构化表单 | `dashboard/frontend/src/views/` | 新功能配置页落点 |
| 密钥加密 | ✅ AES-256-GCM + `enc:v1:` | `crates/shared/src/crypto.rs` | 规则包签名、Worker secret |
| Prometheus | ✅ 两端 `/metrics` | `metrics.rs` ×2 | 沿用同一风格 |
| 优雅停机 | ✅ Inflight + drain 10s | `gateway/src/listeners.rs` | 推流与长连接可接入 |

---

## 3. 明确缺口（按阻塞程度排序）

| # | 缺口 | 证据 | 阻塞的 feature |
|---|---|---|---|
| 1 | 无站点级能力模型：`backends` 为空时 `select_backend` 返回 `None`，无法「本地直出」 | `state.rs` `Routing::select_backend` | NF-01 / NF-02 |
| 2 | 无静态资源表与同步通道（DB → 磁盘、原子切换、版本 GC） | 无 | NF-01 |
| 3 | 网关无本地文件服务（无静态根/路径归一化/MIME） | `gateway/src/` 无相关模块 | NF-01 |
| 4 | 无 JS 运行时、无脚本存储/版本/灰度 | 仓库无相关 crate/表 | NF-02 |
| 5 | 无限流以外的规则引擎；无挑战页/人机校验 | `ratelimit.rs` 仅令牌桶 | NF-03 |
| 6 | 网关无 GeoIP 数据（dashboard 独占 `geoip2`） | `dashboard/backend/src/geoip.rs` | NF-03 地域规则 |
| 7 | 无 CVE 签名库与更新通道 | 无 | NF-03 虚拟补丁 |
| 8 | 无 RTMP 栈与推流监听 | 无 | NF-04 |
| 9 | NOTIFY 会清空全部内存缓存 | B-09 | 静态/规则变更后的精确失效 |
| 10 | 无审计日志/发布记录 | U-05 | Worker/静态/规则发布的安全底线 |
| 11 | 热加载不完整（部分需重启） | U-20 | 资源与规则下发 |
| 12 | 无 `cargo audit` | U-32 | 引入 V8/RTMP 栈后依赖风险上升 |
| — | ~~Range/206~~、~~大对象缓存~~、~~B-19 字节统计~~ | 缓存仅 `status == 200`；`upgrade.rs` 字节=0 | **降级**：16 MiB 上限 + 音频推流后不再是阻塞项，保留为可选增强 |

---

## 4. 合并后的 Backlog

### 4.1 P0 地基

| 条目 | 内容 | 估时 |
|---|---|---|
| PR-1 | 站点能力模型：`config.static`/`config.worker`/`config.media` 解析 + 空 `backends` 走 404 + 面板字段 | 3–4 天 |
| PR-2 | `website_assets` 表 + 16 MiB 约束 + 上传 API + NOTIFY | 3–4 天 |
| PR-3 | 节点同步：拉取 → 临时目录 → 原子切换 → 校验 → 旧版本 GC | 1 周 |
| PR-4 | 发布审计最小版（谁、何时、发布了哪个版本，U-05 子集） | 0.5–1 周 |
| PR-5 | 精确失效：站点配置/资源变更只失效对应站点缓存（替换「清空全部」） | 3–5 天 |

### 4.2 静态托管（NF-01）

| 条目 | 内容 | 估时 |
|---|---|---|
| S-1 | 本地静态处理器：路径归一化、MIME、index/SPA/404、预压缩、ETag/304 | 1–1.5 周 |
| S-2 | 面板：静态资源上传/列表/删除/占用显示（16 MiB 进度） | 1 周 |
| S-3 | 指标与日志：命中、304、404、字节数、同步失败 | 2–3 天 |

合计 ≈ 2.5–4 周，风险低，收益直接。

### 4.3 Worker（NF-02）

| 条目 | 内容 | 估时 |
|---|---|---|
| K-1 | `deno_core` 嵌入、isolate 池、超时/内存上限、错误隔离 | 2–3 周 |
| K-2 | CF Workers API：Request/Response/fetch/caches/ctx.waitUntil/Streams/WebCrypto | 2–3 周 |
| K-3 | 部分 Node.js 兼容（Buffer/process.env/node:crypto/node:url/node:util/node:path） | 1–1.5 周 |
| K-4 | 脚本存储与版本：`worker_scripts` 表 + 同步 + 灰度 + 回滚 | 1–1.5 周 |
| K-5 | 面板：脚本编辑/部署/日志/错误面板；secret 注入（复用 `crypto.rs`） | 1.5–2 周 |
| K-6 | 观测：CPU/内存/子请求/错误率指标 + 熔断 | 1 周 |

合计 ≈ 9–12 周。**建议先做 K-1+K-2 的最小闭环**（一个能 fetch 的 hello worker），验证可行性后再铺 K-3。

### 4.4 安全（NF-03）

| 条目 | 内容 | 估时 |
|---|---|---|
| W-1 | 规则模型与存储：`waf_rules` 表 + NOTIFY + 网关加载 | 1 周 |
| W-2 | 匹配引擎：IP/CIDR、path glob/regex、method、UA、header，动作 allow/block/log/challenge | 1.5–2 周 |
| W-3 | CC 增强：站点级令牌桶 + 突发窗口 + 频率统计 | 1 周 |
| W-4 | 挑战页：JS 计算 + Cookie 通行证 + TTL，失败回退 429 | 1–1.5 周 |
| W-5 | 内置 CVE 虚拟补丁签名（首批 20–30 条） | 1.5–2 周 |
| W-6 | 规则包更新通道（签名校验 + 灰度 + 回滚） | 1 周 |
| W-7 | 指纹识别与面板告警（只告警） | 1 周 |
| W-8 | 命中日志 + 指标 + 误报白名单 | 0.5–1 周 |
| W-9 | BlazeHTTP 回归：测试站点 + 样本 Host 映射 + 阈值门禁（检出率/误报率/准确率/耗时）+ CI job + 报告归档 | 1–1.5 周 |

合计 ≈ 10–12 周，默认「观察模式」，按站点灰度开启；每版规则用 BlazeHTTP 回归，达不到阈值不许放量。

### 4.5 音频推流（NF-04，**暂缓**）

| 条目 | 内容 | 估时 |
|---|---|---|
| A-1 | RTMP 监听与握手（C0/C1/C2/S0/S1/S2）+ connect 命令解析 | 1–1.5 周 |
| A-2 | publish 识别 + 站点匹配（app/stream key）+ 音频 chunk 透传 | 1.5–2 周 |
| A-3 | origin 连接管理、超时、异常断开、停机 drain | 0.5–1 周 |
| A-4 | 连接级日志与指标（时长/字节，不做计费） | 0.5 周 |

合计 ≈ 3.5–5 周（若实际是 Icecast/HTTP PUT，可降到 1.5–2 周）。

### 4.6 既有未实现项处理

| 原条目 | 处理 |
|---|---|
| U-06/U-07 | **解除暂缓**，并入 NF-03 |
| U-05 审计 | **提前**为 PR-4（发布审计） |
| U-20 热加载 | **提前**为 PR-5 的一部分 |
| U-23 多级缓存 | 保留原优先级；静态直出后需求下降 |
| B-19 字节统计 | **降级**（D-6 计费不着急），仅随 A-4 顺带记录 |
| B-09 清空缓存 | 并入 PR-5 |
| U-32 cargo audit | 随 V8/RTMP 依赖引入一起做 |
| U-31 CI 协议 E2E | BlazeHTTP 是纯 HTTP，可先接入 CI（见 W-9），协议 E2E 仍留本地 |
| 其余（U-02、U-09、U-11～U-16、U-19、U-21、U-22、U-24、U-26～U-30、U-34） | 保持原优先级，不阻塞本轮 |

---

## 5. 建议路线图

| 阶段 | 目标 | 交付物 | 退出标准 | 估时 |
|---|---|---|---|---|
| **P0** | 地基 | PR-1～PR-5 | 站点可配 static/worker/media；资源可上传并同步到节点；发布有审计；变更只失效对应站点 | 2–3 周 |
| **P1** | 静态托管 | S-1～S-3 | 真实站点跑静态首页 + 资源，无后端也能 200；16 MiB 超限被拒 | 2.5–4 周 |
| **P2** | Worker | K-1～K-6 | 一个真实 Worker（鉴权或改写）稳定运行，CPU/内存/子请求上限生效，可回滚 | 9–12 周 |
| **P3** | WAF/CC | W-1～W-9 | 观察模式一周无误杀；CC 攻击下源站 QPS 下降 ≥90%；BlazeHTTP 检出率 ≥70%、误报率 ≤1%、平均耗时 <50ms | 10–12 周 |
| **P4（暂缓）** | 音频推流 | 无（本轮不实施） | 维护者：暂不需要关心；需要时按 §4.5 启动 | — |

单人全职总量约 **6–7 个月**（P0–P3，不含暂缓的 P4）。顺序可按业务调整；但 P0 必须最先，
且 **P1 与 P2 共用同一套「DB → 磁盘 → 原子切换」通道**，建议连续做，避免中间重写。

---

## 6. 技术选型与风险

1. **静态直出绕过缓存**：静态请求直接读磁盘并带 `ETag`/`304`，不要先进 LRU 再返回，
   否则 16 MiB 的站点会把 1 MiB/条的内存缓存打爆（`cache.rs` 默认单条 1 MiB）。
2. **DB 承载静态的代价**：16 MiB × 站点数会进 PostgreSQL 备份与 WAL；用内容去重（sha256）+
   只在变更时写，避免每次部署全量重写 TOAST。
3. **原子切换**：目录 rename 优于逐文件覆盖；失败必须保留旧版本，否则会把线上站点打成 404。
4. **Worker 隔离**：isolate 不是安全边界之外的保险，仍需 CPU/内存/超时/子请求四道限制 +
   目标白名单；默认拒绝访问回环地址与主控端口。
5. **Node 兼容是持续成本**：Node 内置模块语义差异多，只承诺「常用子集」，并在面板明确标注，
   避免用户按完整 Node 预期写代码。
6. **RTMP 是独立协议栈**：与 hyper/QUIC 零复用，需单独监听、日志类型、指标、停机逻辑；
   先只支持「音频 publish 透传」，把 RTMPS/多路转推/HLS 明确排除。
7. **误杀与熔断**：WAF 默认观察模式，Worker 异常默认降级为 502 并熔断，不允许拖垮整站。
8. **WAF 效果必须可量化**：以 BlazeHTTP 为回归基准，先定阈值（检出率 / 误报率 / 耗时）再放量；
   样本的 `Host` 是写死的，测试前必须映射到网关上的测试站点，否则 404 会被误算成「拦截」。

---

## 7. 与安全边界相关的约定（建议写入实现）

- `website_assets` 只允许通过面板/API 写入，网关只读；磁盘目录 0700，文件 0600。
- Worker 无文件系统、无原生 socket；`env` 只能来自站点配置与加密 secret。
- 静态路径归一化必须拒绝 `..`、绝对路径、反斜杠、URL 编码绕过；符号链接不跟随。
- 所有发布动作（资源、脚本、规则）写审计行，失败也记录。

---

## 8. 待确认问题

1. ~~音频推流的实际协议~~：已搁置（NF-04 暂缓），启动时再确认 RTMP 还是 Icecast/HTTP PUT。
2. **推流鉴权**：是否需要 stream key 校验（与站点配置绑定）？还是先只做「能连上就转发」？
3. **16 MiB 口径**：是「每站点资源总量」还是「单文件上限」？（本文按总量设计，单文件同时受此约束）
4. **Worker 的 Node.js 子集**：除了 Buffer/crypto/url/util/path，是否还要求 `node:fs` 只读访问静态资源？
5. **脚本存储**：Worker 脚本也放 DB（与静态一致）还是允许从 URL 拉取？前者更可控，建议 DB。
6. **静态与 Worker 的优先级**：同一 path 同时命中时，谁先执行？（本文按 Worker 优先，静态兜底）
