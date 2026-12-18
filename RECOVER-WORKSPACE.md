# RECOVER-WORKSPACE

> 工作区恢复摘要。最后更新：2026-12-18（UTC），代码基线 `master` 的 `321cc44`（tag `v0.1.0-preview.23`）。
> 生产已部署 `v0.1.0-preview.23`（WAF 覆盖 WS/CONNECT + 标记防伪造 + summary 排除删除站点）；测试环境同版本工作树。
> 目标：让新会话在几分钟内恢复上下文、构建/测试环境、测试环境和剩余工作。

## 1. 工作区 / 仓库

- 路径：`/develop/rust/webgateway_v2`
- 仓库：`git@github.com:TTBNetwork/webgateway.git`
- 当前分支：`master`
- 工作树：2026-12-11 的文件管理/GeoIP/契约改动随本次 release 提交；`CURRENT_SUMMARY.md` 仍未跟踪。
- 最新提交：

```text
10da56f docs: record production preview.17 deployment
ab718e2 docs: document hybrid China/global geolocation
215e215 feat(dashboard): use ip2region for detailed China geolocation
944b30e docs: record production preview.16 deployment
9aeb992 docs: record log geolocation
43121bc feat(dashboard): show client geolocation in access logs
00f31ed docs: record production preview.15 deployment
3c40158 docs: record confirm dialogs and tooltip fixes
29fb90e feat(dashboard): replace native confirms and fix floating tooltips
70ff092 docs: mark OpenAPI and contract test complete
35e050c docs: record production preview.14 deployment
acc47a9 docs: record panel consistency and OpenAPI contract
672bb7b feat(dashboard): unify panel headers and publish protected OpenAPI spec
effc7ca docs: record production preview.13 deployment
67d1dd7 docs: record request header API validation
23260d7 fix(dashboard): validate site request headers at the API boundary
59b3ab9 docs: record request header editor and production preview.11
b2fae5e feat(dashboard): add request header editor to site console
e62116e docs: make recovery baseline HEAD-agnostic
78c1354 docs: refresh baseline after release and security commits
9576c8f docs: record console switch and floating-label input
c10a13f feat(dashboard): add sliding view switch and floating-label input
f39cfdd fix(deps): update serde_json for RUSTSEC-2026-0659
2c1ca5b feat(release): add one-command release and prod deploy script
768f9a5 docs: record PDF preview policy and latest baseline
d0ced06 fix(dashboard): allow same-origin PDF previews and harden HTML assets
008e27f docs: add website console rules and refresh status baselines
12993fe feat(dashboard): add standalone website console and file manager
6f8466c docs: record static MIME support and the SPA + API hosting recipe
946afd5 feat: infer more static asset content types
9e942da feat: match rewrites with FastAPI path converters
cec0295 feat: support regex rewrites with named-group reuse
9c0ce1d feat: route static sites by backend rules and add path rewrites
9d016c0 fix(dashboard): remove advanced JSON and stop truncating values
ae2d05f feat(dashboard): edit backend match rules
aad69f6 feat(dashboard): preview site assets and upload directories
cb64632 chore: ignore the local deployment scratch directory
7a240e2 docs: record preview deployment verification
4f19219 docs: record the merged master baseline
```

- `origin/master` 与本地同步（以 `git log` 为准；仅 `CURRENT_SUMMARY.md` 未跟踪）。
- 生产环境已部署 `v0.1.0-preview.23`（`321cc44`），WAF 覆盖 WS/CONNECT、上游标记剥离、summary 排除已删除站点。
- feature 分支已收敛：仅保留 `master`、`v1` 与 `archive/feat/dashboard-map-qps-site`
  tag；规则见 `docs/branch-strategy.md`（U-33）。

## 2. 测试环境

- 主机：`192.168.2.8`
- 面板：`http://192.168.2.8:3000`
- 网关：80/443
- 网关 metrics：`127.0.0.1:9102`
- 数据库：测试库（生产数据副本），schema **12**
- 服务：
  - `webgateway-dashboard`
  - `webgateway-gateway`
- 管理员 TOTP（不输出 secret）：

```bash
ssh root@192.168.2.8 /opt/webgateway/bin/webgateway-mnt admin-totp
```

- SSH 常用（本机 key）：

```bash
ssh -i ~/.ssh/id_personal -o BatchMode=yes -o StrictHostKeyChecking=no \
  -o UserKnownHostsFile=/dev/null root@192.168.2.8
```

- 部署备份：`/opt/webgateway/backup/<UTC timestamp>/`
- 面板目录：`/opt/webgateway/panel`，二进制：`/opt/webgateway/bin/{gateway,dashboard}`
- 环境文件：`/etc/webgateway/gateway.env`（包含数据库连接等敏感信息，**不要把内容写进文档/日志**）
- 测试环境已启用：
  - `GATEWAY_STATIC_DIR=/var/lib/webgateway/static`
  - `GATEWAY_CACHE_DIR=/var/lib/webgateway/cache-l2`
  - `GATEWAY_ENV_FILE=/etc/webgateway/gateway.env`（env 文件改为 0640 root:webgateway，
    gateway 用户需可读；SIGHUP 重新解析）
  - `GATEWAY_ACCESS_LOG_FILE=/var/log/webgateway/access.log`（`MAX_BYTES=67108864`、`KEEP=5`）
  - systemd drop-in `static-dir.conf`：`ReadWritePaths=/var/lib/webgateway/static /var/lib/webgateway/cache-l2`
  - systemd drop-in `access-log.conf`：`ReadWritePaths=/var/log/webgateway`
- 最后检查：dashboard/gateway active；health `{"database":"up","schema_version":12,"status":"ok"}`；
  admin 的 `users_client_secrets=0`、`users_totp_pending=0`（TOTP 测试已清理）。
- hmos 站点为稳定示例（维护者已确认）：静态托管 + SPA + rewrites（`/api/changelog`、
  `/api/v0/*` 恒等、`/api/*`→`/api/v0/*`、`/docs`、`/openapi.json`），33 个资源 1.33 MiB，
  backends 指向 `https://shenjack.top:10003`；SPA 路由、assets、`/api/market_info`、
  `/api/changelog`、SSE `/api/sync_status/stream` 均正常。**不要自动还原或改写该配置**
  （备份 `/root/hmos-{config,backends}.json`、`/root/hmos-restore.sql` 仅作应急，不要主动使用）。
- **2026-12-18 部署**（工作树 `321cc44` + WAF 升级覆盖/防伪造，备份
  `/opt/webgateway/backup/20261218T140016Z/`）：面板 asset `index-Ck3sdd92.js`；
  WS/CONNECT 403 `ua` 与 summary 排除删除站点已实测。
- 2026-12-14 部署（工作树 `c9b60aa` + 日志可见性/前端单测，备份
  `/opt/webgateway/backup/20261214T174000Z/`）：面板 asset `index-Ck3sdd92.js`；
  新增 `/api/waf/summary`、`/api/logs` WAF 过滤；浏览器 smoke 通过。
- 2026-12-13 部署（工作树 `fa13b32` + 网站防护页，备份
  `/opt/webgateway/backup/20261213T184636Z/`）：面板 asset `index-EY9a53cg.js`；
  dashboard/gateway 新二进制；浏览器 smoke 覆盖 `/protection` 列表与编辑页。
- 先前 WAF 部署（工作树 `b64dea0` + WAF，备份 `20261213T183118Z`）：
  面板 `index-DTwLo0p2.js`；WAF UA/IP/CC/关闭/审计 smoke 通过。
- 先前 2026-12-11 部署（备份 `/opt/webgateway/backup/20261211T134443Z/`）：
  面板 asset `index-WL0VyecK.js`；
  dashboard/gateway 二进制、`webgateway-mnt` 同步更新；health 200/schema 12。
- 部署前测试机根分区进入 `emergency_ro`（ext4 错误导致只读，日志无法写入）。已在 Proxmox
  停止 LXC 110、备份 raw 镜像到 `vm-110-disk-0.raw.bak-20261211`、`fsck.ext4 -f -y` 修复并重启；
  根分区恢复 `rw`。**剩余空间约 400 MiB，后续部署注意清理旧备份/面板。**
- **2026-12-11 浏览器 smoke 通过**：TOTP 登录、概览、站点列表、控制台三视图（配置/文件/历史）、
  文件管理面包屑、访问日志筛选、设置页；无页面/控制台错误。
- 先前部署（2026-12-05，commit `946afd5`，备份 `/opt/webgateway/backup/20261205T180903Z/`）：
  面板 asset `index-8RhsDtIW.js`。
- 先前部署（commit `9e942da`，备份 `/opt/webgateway/backup/20261205T174345Z/`）：
  面板 asset `index-CSAlgM3P.js`；FastAPI 转换器实测（storage 站点临时配置）：
  `{file_path:path}` 捕获多段、`{id:int}` 只匹配数字、`{id:uuid}` 校验 UUID，
  `/items/abc` 与非法 UUID 均 404；测试后站点配置/后端已还原。
- 先前部署（commit `cec0295`，备份 `/opt/webgateway/backup/20261205T172147Z/`）：
  面板 asset `index-08z18B64.js`；正则 rewrite 实测（storage 站点临时配置）：
  `/rx/(?P<name>[^/]+)/(?P<rest>.*)` → `/manifest.json?name={name}&rest={rest}` 返回 manifest JSON、
  `regex:true` 的 `/plain/.*` → `/robots.txt` 返回文本、可选组 `/opt/a` 生效；`/rx/a` 与
  `/missing` 静态 404。测试后站点配置/后端已还原。
- 先前部署（commit `9c0ce1d`，备份 `/opt/webgateway/backup/20261205T170818Z/`）：
  面板 asset `index-zYg5AeOP.js`；在 storage 站点临时启用 static+spa、后端 rule `/robots.txt`
  与 rewrite `/wgtest/{name}/*` → `/manifest.json?name={name}&rest=*`：`/robots.txt` 走后端 200、
  `/wgtest/a/b` 返回 manifest JSON、`/wgtest/a` 与 `/manifest.json` 静态未命中 404、访问日志
  记录原始路径；测试后站点配置/后端已还原。
- 先前部署（commit `4f19219`，备份 `/opt/webgateway/backup/20261205T072527Z/`）：
  面板 asset `index-C1fAxAZZ.js`；access.log 正常写入 JSON 行（0600）；
  SIGHUP 改 `GATEWAY_ACCESS_LOG_FILE` 后日志切到新文件、恢复后切回；L2 `.objects/<sha256>`
  与 ETag 一致，临时启用某站点缓存验证 HIT → 删除配置项后条目/无引用 body 被回收
  （站点配置已还原）。

### 2.1 生产环境（Docker）

- 主机：`root@10.240.0.1`；目录 `/opt/webgateway`；`docker compose`（postgres/dashboard/gateway）。
- 发布脚本：`scripts/release-prod.sh <version>`（打 tag + 等 Release + 下载归档 + 生产镜像 +
  dashboard 重建 + gateway 热更新）；已有 release 时用 `--deploy-only`；
  资源下载不可达时用 `--asset release/webgateway-linux-amd64.tar.gz` 复用本地归档。
- **2026-12-18 已部署 `v0.1.0-preview.23`（tag `321cc44`）**：
  - image `webgateway:0.1.0-preview.23-release`；备份
    `/opt/webgateway/backup/release-0.1.0-preview.23-20261218T141559Z`
  - dashboard/gateway healthy、`/health` 200、schema 12；面板 `assets/index-Ck3sdd92.js`；
    WS/CONNECT 纳入 WAF，上游 `X-WebGateway-WAF` 剥离，summary 排除已删除站点；
  - 生产浏览器 smoke 与 WS/CONNECT 403 实测通过。
- 2026-12-14 已部署 `v0.1.0-preview.22`（tag `1cc7c8b`）：
  - image `webgateway:0.1.0-preview.22-release`；备份
    `/opt/webgateway/backup/release-0.1.0-preview.22-20261214T175334Z`
  - dashboard/gateway healthy、`/health` 200、schema 12；面板 `assets/index-Ck3sdd92.js`；
    网站防护列表显示 24h IP/UA/CC 拦截数，编辑页显示最近拒绝记录；访问日志支持 WAF 过滤/原因徽标。
  - `ecdsa` 升级 0.17.1（RUSTSEC-2026-0675），CI `dependency-audit` 通过；新增 `frontend-test` job。
  - 生产浏览器 smoke 通过；`/api/waf/summary` 与 `/api/logs?blocked=true` 返回明细。
- 2026-12-13 已部署 `v0.1.0-preview.20`（tag `fa13b32`）：
  - image `webgateway:0.1.0-preview.20-release`；备份
    `/opt/webgateway/backup/release-0.1.0-preview.20-20261213T185156Z`
  - dashboard/gateway healthy、`/health` 200、schema 12；面板 `assets/index-EY9a53cg.js`；
    新增一级「网站防护」页（列表 + 单站点编辑），站点控制台头部提供入口。
  - 生产浏览器 smoke 通过（登录/概览/站点/防护列表+编辑/控制台/日志/设置）；
    GeoIP country + xdb，RSS 约 57 MB。
- 先前部署 `v0.1.0-preview.19`（tag `637a888`）：
  - image `webgateway:0.1.0-preview.19-release`；备份
    `/opt/webgateway/backup/release-0.1.0-preview.19-20261213T183600Z`
  - dashboard/gateway healthy、`/health` 200、schema 12；面板 `assets/index-DTwLo0p2.js`；
    新增 WAF/CC 控制台分区。
  - 发布使用 `release-prod.sh --asset release/webgateway-linux-amd64.tar.gz`（GitHub Release
    资源下载在本机/生产仍不可靠）；镜像 `/app/VERSION` 校验通过。
  - 生产 WAF smoke：UA 403、IP 403、CC 404/404/429、关闭恢复、访问日志含
    `X-WebGateway-WAF`；生产 nftables DNAT 保留源 IP，外部请求实测 `remote_addr=10.240.0.3`，
    IP 规则可直接用 raw；仅宿主机回环请求显示 `172.18.0.1`。GeoIP 仍为 country + xdb，RSS 约 59 MB。
- 先前部署 `v0.1.0-preview.18`（tag `12476ef`）：
  - image `webgateway:0.1.0-preview.18-release`；备份
    `/opt/webgateway/backup/release-0.1.0-preview.18-20261211T141314Z`
  - dashboard healthy、gateway healthy、`/health` 200、schema 12；面板资源
    `assets/index-WL0VyecK.js`；新文件管理/导航守卫/日志 geo 已生效。
  - GeoIP：`/opt/webgateway/assets/ipdb/` 同时有 `dbip-country-lite.mmdb`（使用中）、
    `dbip-city-lite.mmdb`、`ip2region_v4/v6.xdb`；`.env` 的 `GEOIP_MMDB` 指向 country，
    `/api/logs` 返回 `geo_source=ip2region+mmdb`、`geo_database_date=2026-12-11`；
    dashboard RSS 约 57 MB。
  - 发布时 GitHub Release 资源下载在本机/生产都超时（SSL EOF/极慢），因此用本地
    `scripts/package-release.sh --version 0.1.0-preview.18` 生成等价归档，手动上传到
    `/opt/webgateway/build-prod/` 并执行 release 脚本中的远端部署段；image/VERSION 校验通过。
  - 历史 orphan 容器 `webgateway-dashboard-frontend/backend` 已于 2026-12-11 备份 inspect 后删除；
    `webgateway_v1` 项目的 `webgateway-gateway`/`webgateway-pg` 保留。
- 生产 `.env` 含数据库/密钥，权限 0600；不要打印或覆盖。备份目录含 `db.dump` 与 `.env`。
- 先前部署过 `preview.17`（`ab718e2`）、`preview.16`、`preview.15`、`preview.14`、`preview.13`、
  `preview.12`、`preview.11`。

## 3. 构建 / 测试命令

Rust 工具链不在默认 PATH 时：

```bash
cd /develop/rust/webgateway_v2
export RUSTUP_HOME=$PWD/.tools/rustup
export CARGO_HOME=$PWD/.tools/cargo

cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

当前 master（`8731fe3` + 2026-12-11 未提交工作树）：

- gateway **130** tests
- dashboard **56** tests（含 DB-gated 集成测试）
- shared **34** unit + **2** database_init + **1** stats
- 前端：prettier / vue-tsc / oxlint / eslint / vite build 全通过

前端：

```bash
cd dashboard/frontend
./node_modules/.bin/prettier --check --experimental-cli src/
./node_modules/.bin/vue-tsc --build
./node_modules/.bin/oxlint . --ignore-pattern 'public/echarts/**'
./node_modules/.bin/vite build
```

发布构建：

```bash
cargo build --release -p gateway -p dashboard
cd dashboard/frontend && ./node_modules/.bin/vite build
```

> 本机 `cargo` 偶发需要 `CARGO_NET_OFFLINE=true`；测试环境部署用 `scp` + systemd stop/install/start + 备份目录。
> 不要覆盖 `/etc/webgateway/gateway.env` 中的 `SECRET_ENCRYPTION_KEY`；不要把 secret 打印出来。

## 4. 已完成的主要工作

### 4.1 面板与安全

- 面板问题批次 A-01～A-14。
- E-01：站点自定义错误页 + `website_assets` 资源通道（上传/列表/删除/配额）。
- 两步 TOTP 绑定：
  - `POST /api/auth/totp/bind` 只生成 pending secret + QR SVG，返回 `bound:false`；
  - `POST /api/auth/totp/confirm` 输入 6 位码后才写入 `users_client_secrets`；
  - 10 分钟过期、5 次错误上限、确认消费 TOTP step 防重放；
  - 面板二维码 + secret/otpauth + 验证码输入；确认前不显示“已绑定”，关闭不再误报成功。
- U-05：站点配置历史/回滚（`website_versions` + 控制台历史标签）。
- U-20 SIGHUP 热加载大部分配置；U-32 依赖审计 CI。
- 2026-12-07：站点列表与编辑解耦，新增独立控制台（配置/文件管理/历史）。
- 2026-12-11：文件管理补齐面包屑/目录卡片/类型筛选、重命名/移动/复制/批量删除/下载、
  拖拽上传、覆盖确认、≤1 MiB 文本在线编辑（ETag 冲突提示）。

### 4.2 静态托管

- S-1/S-2/S-3：
  - `config.static`（enabled/index/spa/cache_control）；
  - SPA 回退顺序：无扩展名 → 未命中资源 → 未命中 rewrite → 未命中显式后端规则，才返回首页；
  - 站点 `config.rewrites`：FastAPI/Starlette 语法 `{name}`、`{name:path}`、`{name:int}`、
    `{name:float}`、`{name:uuid}`，尾部 `*` = `{rest:path}`；也可用正则命名组
    `(?P<name>...)`/`(?<name>...)`（自动识别，`regex: true` 强制），整段锚定，target 用
    `{name}` 复用；解析/校验在 `shared::rewrite`（gateway 与 dashboard 共用）；
  - ETag/304、HEAD、index/SPA、自定义错误页；
  - Range/206 + If-Range + 416；
  - `.br`/`.gz` 预压缩；
  - 静态指标（hit/304/404/range/precompressed）；
  - HTTP/3 共用静态处理器。
- 纯静态站点允许 `backends: []`；非 GET/HEAD 返回 405。
- 磁盘 serving：
  - 优先级：`static_dir/<site>/current/<path>`；
  - Range 直接 seek；
  - 缺失/长度不一致回退内存副本；内存副本仍保留用于错误页/回退。
- 磁盘镜像：SHA-256 版本目录、原子 `current` symlink、旧版本/删除站点 GC、0700/0600。

### 4.3 缓存

- PR-5 精确失效：
  - `Site.updated_at` 来自 `websites.updated_at`；
  - 只失效 revision 变化/删除/Host 改绑的站点；
  - 证书-only 同步不清缓存；
  - 通配符/端口/大小写/尾点归一化。
- U-23 多级缓存：
  - L1 内存 + 可选共享磁盘 L2（`GATEWAY_CACHE_DIR`）；
  - L2 布局：索引 `<sha256(key)>/<Vary 摘要>.json`（只存元数据）+ 内容寻址 body
    `.objects/<sha256(body)>`（原始字节），一个 Vary 变体一个索引，原子 0600 写；
  - 相同响应体跨 key/Vary/Host 只存一份；删除 Host 后扫描索引回收无引用 body；
  - L1 未命中回填；
  - 跨实例 Host tombstone 每 5s 失效 L1/L2；
  - L2 容量 `cache_dir_max_bytes`（默认 512 MiB，0 不限），按 mtime GC；
  - 命中 `Age` = 上游 `Age`/`Date` 校正值 + 缓存驻留时间；弱 ETag 用 SHA-256 前 128 位；
  - 指标 `cache_l2_hits_total`、`cache_l2_stores_total`、`cache_l2_evictions_total`、
    `cache_l2_remote_invalidations_total`。

### 4.4 日志与热加载

- U-22 访问日志文件：可选 JSON-lines sink（`access_log_file` / `GATEWAY_ACCESS_LOG_FILE`），
  0600、按 `access_log_max_bytes` 轮转、保留 `access_log_keep_files` 个；与 DB 重试独立。
- U-20 收尾：`GATEWAY_ENV_FILE` 在启动/SIGHUP 重新解析（文件值覆盖进程环境）；
  `machine_id`/`machine_id_file` 变化时重新注册 gateways 行；`DATABASE_*` 仍需重启。
- 热加载入口：`config.rs`（env 合并）、`main.rs::reload_config`、`node.rs::reload`、
  `access.rs::configure_file`。

### 4.5 数据库

- 当前 schema **12**：
  - 0008 面板跟进
  - 0009 审计日志
  - 0010 站点资源
  - 0011 TOTP pending
  - 0012 站点版本/回滚

核心表：

- `users_client_secrets`：已确认的额外 TOTP secret。
- `users_totp_pending`：两步绑定待确认 secret（10 分钟 TTL）。
- `website_assets`：站点资源/自定义错误页；每站点 16 MiB 配额。
- `website_versions`：站点完整快照（create/update/delete/rollback），每站点保留 50 条，无 FK。
- `audit_logs`：控制面审计。

### 4.6 站点控制台与文件管理（2026-12-07）

- 站点列表只保留列表/搜索/新建/删除；点击站点进入 `/websites/{id}`，新建走 `/websites/new`。
- 控制台三个视图由页面头部 `SwitchBar` 滑动分段控件切换：
  - **配置**：基础信息（`InputEdit` 浮动标签输入）、后端匹配规则、路由重写、请求头
    （`headers.set/remove`，`SwitchBar` 切换设置/移除）、缓存、健康检查、静态托管、错误页；
    左侧表单 + 右侧概览（ID/时间/后端数/资源占用），配置保存沿用 admin/service。
  - **文件管理**：面包屑 + 子目录卡片 + 当前目录搜索/类型筛选；单文件/整目录/拖拽上传；
    文本、图片、PDF、音频、视频预览；下载/删除/批量删除/批量下载；重命名、移动、复制
    （含递归目录）；空目录用隐藏标记 `.wg-folder`；≤1 MiB 文本在线编辑（保存前 diff，
    `If-Match` ETag 冲突 409）。16 MiB 配额复用 `website_assets`。
  - **历史**：站点快照列表与回滚（原弹窗迁移到页面）。
- 新增 `GET /api/websites/{id}`；只返回持久化配置与时间戳，列表接口继续提供今日统计。
- 左侧一级菜单保持不变，仅站点菜单高亮与面包屑变化。

### 4.7 面板视觉统一与 OpenAPI（2026-12-10）

- 所有列表/设置页头部统一为「标题 + 副标题 + page-actions」；站点卡片“打开”使用标准文本按钮；
  站点三点菜单只保留删除，不出现重复的“编辑”入口。
- 设置页新增「API 文档」分区，链接受保护的 `/api/openapi.json`。
- `dashboard/backend/openapi.json`（OpenAPI 3.1，32 条路径）为接口契约；路由
  `GET /api/openapi.json` 编译期内嵌并经过登录/服务令牌授权。
- 文档解析测试防止规范与路由脱节。

### 4.8 确认弹窗与悬浮提示（2026-12-10）

- 新增 `confirmAction()`（`src/confirm.ts`）+ `ConfirmHost`（全局 AppModal）：
  所有 `window.confirm` 已替换，支持标题/危险色/确认取消文案/异步 Promise。
- 覆盖站点、证书、DNS、用户、TOTP 解绑、资源删除、历史回滚、未保存离开。
- `InfoTip` 改为 Teleport 到 body 的 fixed 气泡：视口内上下翻转、左右夹取、箭头跟随；
  不再被 card/overflow/stacking context 裁剪，滚动/缩放/Escape 关闭。

### 4.9 日志客户端地理位置（2026-12-10）

- 采用「ip2region xdb + MMDB」：中国（含港澳台）返回省/市/ISP；非中国只返回国家，
  避免免费库城市字段误报；无 xdb 时回退到 MMDB 原有行为。
- `/api/logs` 每条记录增加 `geo: {country,country_name,province,city,isp}` 与顶层
  `geo_configured`；查询时解析，不写回日志表。
- 日志表格 IP 下显示「国家 · 省 · 市」，详情额外显示运营商；缺失/私网显示未知。
- 新增 `IP2REGION_XDB` / `IP2REGION_XDB_V6`；`GEOIP_MMDB` 作为国家兜底。
  生产容器默认挂载 `./data/geoip:/opt/webgateway/assets/ipdb`。
- 测试：dashboard **59**（新增 xdb 行解析/行政区名归一化测试）。

## 5. 关键文件

网关：

- `gateway/src/proxy.rs`：静态/Range/预压缩/错误页/SPA/rewrite/代理主路径。
- `gateway/src/cache.rs`：L1/L2（索引 + 内容寻址 body）、tombstone、容量 GC、持久化。
- `gateway/src/state.rs`：站点/路由/缓存/运行限制、rewrite 规则解析与匹配。
- `gateway/src/sync.rs`：DB -> 站点/资源/证书同步、磁盘镜像、精确失效数据。
- `gateway/src/access.rs`：访问日志 writer、JSON-lines 文件 sink 与轮转。
- `gateway/src/node.rs`：节点身份、注册/心跳、machine_id 热更新。
- `gateway/src/config.rs`：env/TOML 覆盖、GATEWAY_ENV_FILE 合并。
- `gateway/src/metrics.rs`：Prometheus 指标。
- `gateway/src/main.rs`：启动、SIGHUP、cache invalidation poller。
- `gateway/src/listeners.rs` / `http3.rs`：TCP/H2/H3 入口。

面板后端：

- `dashboard/backend/src/websites.rs`：站点 CRUD、单站点读取、静态/请求头校验、版本/回滚。
- `dashboard/backend/openapi.json`：受保护的 OpenAPI 3.1 契约（32 条路径）。
- `dashboard/backend/src/geoip.rs`：ip2region xdb（中国省/市/ISP）+ MMDB 国家兜底，
  日志与地理图共用。
- `dashboard/backend/src/auth.rs`：登录、TOTP、JWT、RBAC。
- `dashboard/backend/src/router.rs`：API 路由、审计中间件。
- `dashboard/backend/src/assets.rs`：站点资源。
- `dashboard/backend/src/audit.rs`：审计。

前端：

- `dashboard/frontend/src/views/SettingsView.vue`：TOTP 两步绑定/二维码。
- `dashboard/frontend/src/views/WebsitesView.vue`：站点列表（入口/删除）。
- `dashboard/frontend/src/views/WebsiteConsoleView.vue`：独立控制台（配置/文件管理/历史）。
- `dashboard/frontend/src/components/SwitchBar.vue`：滑动分段切换（控制台头部/同类视图）。
- `dashboard/frontend/src/components/InputEdit.vue`：浮动标签输入（基础信息字段）。
- `dashboard/frontend/src/confirm.ts` + `components/ConfirmHost.vue`：全局确认弹窗（AppModal）。
- `dashboard/frontend/src/components/InfoTip.vue`：Teleport/fixed 悬浮说明，视口内翻转与夹取。
- `dashboard/frontend/src/api.ts`、`i18n.ts`。

迁移：

- `crates/shared/migrations/0011_totp_pending.sql`
- `crates/shared/migrations/0012_website_versions.sql`

文档：

- `docs/issue-tracker.md`：技术债/已完成事项。
- `docs/gateway.md`：静态、缓存、SIGHUP、指标。
- `docs/database.md`：schema 12 表结构。
- `docs/deployment.md`：systemd/Docker/静态目录/缓存目录。
- `CHANGELOG.md`：按批次记录。

## 6. 仍剩余

### 6.1 较大功能

- **U-02**：refresh token、每用户 API Key、服务令牌过期。
- **U-09**：上游 mTLS、客户端证书。
- **U-11～U-16**：HTTP/3 0-RTT/连接迁移、WS over h3/h2、gRPC-Web、CONNECT-UDP。
  **近期不优先**，先做面板体验/工程化。
- **U-19**：tracing 导出/集中告警（Prometheus 指标已有）。
- **U-28**：图表时间范围/导出。
- **U-29**：前端单测/组件测试/浏览器 E2E。
- **U-31**：CI 协议 E2E（HTTP/2/3、WS、gRPC）。
- **U-34**：PostgreSQL 18 beta + uint128 生产兼容/升级方案。

### 6.2 小债 / Bug

- **U-10**：外置 nginx 托管面板时需自行配安全头。
- **U-33**：已收敛（2026-12-10）；仅保留 master/v1，map 分支归档为
  `archive/feat/dashboard-map-qps-site`。

### 6.3 已实现项的边界

- U-05：删除的站点不能回滚重建；快照不含 `website_assets`/旧 `certificates` 字段。
- U-23：tombstone 不自动清理；跨实例时钟偏差/失效后旧请求回填仍有小窗口；L2 GC 是写入后全目录扫描；
  body 内容寻址只存一份，索引引用缺失 body 时按 miss 处理并删除索引；L2 格式 v2，旧 v1 条目不再读取。
- 缓存 `Age` 校正只影响响应头，不影响站点 TTL/过期判定；上游 `Date` 时钟偏差按 RFC 9111 取
  `max(Age, Date 偏差)`。
- 访问日志文件：轮转只按大小（不按天，也不压缩）；同一路径只应由一个进程写。
- 热加载：env 文件只影响 `GATEWAY_*`（`DATABASE_*` 需重启）；文件值优先于进程环境；
  machine_id 变化会重写 gateways 行，旧行标记 offline。
- 静态/SPA：SPA 仍只对“无扩展名且无显式路由”的未命中生效；catch-all 后端不抑制 SPA。
  rewrite 只作用于普通 HTTP 代理请求，WebSocket/CONNECT 升级连接仍按原路径选后端。
- rewrite 正则使用 Rust `regex`：整段锚定，支持命名组，不支持 lookaround/反向引用；
  可选组未参与匹配时按空串替换。
- 磁盘 serving：内存仍保留资源副本用于错误页/回退；不是“完全零内存”。
- 站点文件管理：支持上传/预览/下载/删除/重命名/移动/复制/批量操作与 ≤1 MiB 文本在线编辑；
  文本预览上限 1 MiB，
  超过或二进制类型引导下载；HTML/JS 按文本渲染，PDF 用同源 iframe。
- 控制台配置保存与文件写入权限分离：admin/service 可保存配置，admin/service/user 可写文件，
  view 只读。
- PDF 预览：仅站点资源的 `application/pdf` 放宽为 `frame-ancestors 'self'` + `X-Frame-Options: SAMEORIGIN`；
  上传的 HTML 资源仍走 deny-all CSP，不得内嵌执行。
- TOTP：服务令牌不能绑定/解绑/确认；管理员 reset 会清理 pending。

## 7. 恢复后建议的第一步

1. 确认工作树/分支：

```bash
cd /develop/rust/webgateway_v2
git status --short
git log --oneline -5
```

2. 跑基线：

```bash
export RUSTUP_HOME=$PWD/.tools/rustup CARGO_HOME=$PWD/.tools/cargo
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

3. 检查测试环境：

```bash
curl -sS http://192.168.2.8:3000/health
```

4. 测试环境已部署 2026-12-18 工作树（`index-Ck3sdd92.js`，备份
   `20261218T140016Z`）；部署时同时更新 dashboard 二进制与面板，并保留 `gateway.env` 密钥。
5. WAF/CC 试点已上线；下一步优先 **U-29 前端单测/Playwright CI**，再按发布节奏做
   U-28/U-02/U-08/U-09/U-34 与协议 E2E；协议增强不着急。
