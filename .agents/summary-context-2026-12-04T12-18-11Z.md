# Context Summary — 2026-12-04T12-18-11Z

## 任务
- 维护者：查看 `docs/`，实现面板问题（A-01～A-14）。E-01/E-02 不在本轮范围。

## 完成
- 概览（A-01/A-02）：QPS 移入指标区右侧固定列，字节卡两列紧凑；`.dashboard-map-grid` 子项 min-width:0，
  1320px 堆叠；`.card-header` 统一高度；指标卡自动拉伸。
- 地理分布（A-03/A-14）：min/max 请求量区间过滤（不改地图缩放，重置恢复全量），过滤空/(0,0) 坐标；
  `aspect-ratio: 16/9`（窄屏 4/3）；footer/注释移除第三方品牌。
- 证书阶段（A-05）：迁移 0008 + vendor acmex `with_progress`；阶段单调写入；面板步骤条。
- 日志筛选（A-06）：`/api/logs` 服务端 status/host/remote_addr/path/website_id/invalid_host/header/from/to；
  `count(*) OVER ()` 保持单次查询；前端筛选表单；迁移 0008 索引。
- 节点（A-07/A-08/A-09）：`active_days` 默认 7/0 全量 + 开关；节点 ID 可复制；心跳绝对 + 每秒相对时间。
- 设置/TOTP（A-10/A-11）：左锚点 + 右行式分区；`/api/auth/totp/status` 与 `POST/DELETE /api/auth/totp/bind`，
  独立 `users_client_secrets`，可解绑；管理员重置 TOTP 时一并清除。
- 导航/外壳（A-04/A-13）：`/logs` 独立「访问情况」；header 分隔线与侧栏对齐；桌面折叠 + `wg.sidebar`。
- 图表（A-12）：`--chart-1..6`/`--chart-grid` palette，移除内联颜色。

## 关键决策 / 实现细节
- 证书阶段来源：vendor acmex 增加可选进度回调（account/order/challenge/dns/validation/issue/download/done），
  dashboard 在回调里 spawn 异步 UPDATE；SQL 用 `array_position` 保证阶段只前进，`done` 只在成功存储后写入。
- TOTP “已绑定”定义为 `users_client_secrets` 存在记录，创建账号时 `users.totp_secret` 不计入；绑定会轮换旧的自助 secret。
- 日志筛选单查询：`count(*) OVER ()`（窗口在 LIMIT 前计算）返回过滤后总数。
- 迁移：`0008_panel_followups.sql`（schema v8），下一次 dashboard 启动自动应用。

## 验证
- `cargo fmt --all`、`cargo clippy --workspace --all-targets`（无 warning）、
  `cargo test -p dashboard -p shared`（dashboard 32、shared 21 + 集成 3）通过。
- 前端 `vue-tsc --build`、oxlint、eslint、prettier、`vite build` 通过。

## 测试环境部署与验证（192.168.2.8）
- 数据来源：生产 10.240.0.1 只读 `pg_dump -Fc` → 测试库 `webgateway_local`（schema 6 → 8）。
  恢复前备份原测试库：`/opt/webgateway/backup/webgateway_local-pre-prod-*.dump`；
  旧 bin/panel/env：`/opt/webgateway/backup/20261204T123905Z/`。生产库未做任何写操作。
- 部署：新 release dashboard/gateway/webgateway-mnt + panel 到 `/opt/webgateway`；
  测试 `dashboard.env`/`gateway.env` 的 `SECRET_ENCRYPTION_KEY` 改为生产值（解密导入数据）。
- 数据规模：6 站点 / 2 证书 / 6 节点 / 47,669 条请求日志 / 47,682 条响应日志。
- Playwright（1600×900、1280×800）通过：无横向滚动；地图 ratio 1.778；QPS 在 metrics 右列；
  1280 下字节卡单列不截断；无 SafeLine 文案；节点历史 6 → 7（`active_days=0`）；
  日志 `status=502` → 1 行 / total 1；TOTP bind → bound → unbind → unbound 四态；
  临时 pending 证书显示 7 步进度条（已删除）。
- EXPLAIN：status 过滤改为 `r.id = ANY(ARRAY(SELECT id FROM access_response_logs WHERE status = ...))`，
  4.7 万行下 478ms → 3.9ms；host 用 `lower(host)` 索引；`website_id IS NULL` 用部分索引。
- 修复测试发现：日志/节点轮询与筛选竞态（序列号丢弃旧响应）、`invalid_host=1` 参数解析、
  窄屏字节卡截断、geo/IP 卡片标题基线。
- 清理：临时证书/节点已删除；本地与测试机原始 dump/临时脚本已删除；测试库保留生产数据副本。

## 追加微调（同日）
- 概览布局：顶部 4 列栅格 = 两张指标卡 + 请求/响应流量两张独立卡 + QPS（2 行高）；
  地图行 = 地图 3 列 + 独立 IP 1 列。顶部/底部共用 `1.25fr / 1fr / 0.8fr / 1.2fr` 轨道，
  请求卡 > 错误卡 > 流量卡，QPS/IP 同列同宽（1600: 363px，1280: 272px，1920: 415px）；
  QPS 高 = 两行指标卡（225px@1600），IP 高 = 地图高（494px@1600）。窄屏 1100/760 时 QPS/IP 仍同列/同宽。
- 地理分布：区间控件改为 ECharts continuous visualMap（`calculable`，图内滑杆），
  `datarangeselected` 事件同步排行/页脚；移除来源与节点光点；地图/独立 IP/QPS 统一主题色。
- QPS：后端 5 秒桶（/5.0），前端 5 秒轮询、60 柱；`axisPointer` 改虚线，修复 hover 阴影压黑柱子。
- 测试：`/api/qps` 60 点、间隔 5s；visualMap 拖拽后国家 35→2、请求 5,736→4,632；
  1600/1280 无横向滚动；QPS hover SVG 仅 60 个 `#f4d1b4` 柱，无深色遮罩 rect。

## E-02 错误页项目出处
- `gateway/src/error_page.rs` footer 增加 Powered by WebGateway + GitHub 链接，节点为空时只显示署名。
- 配置 `[server].error_page_attribution` / `GATEWAY_ERROR_PAGE_ATTRIBUTION`（默认 true），
  config.example.toml、docker.env.example、docs/gateway.md 已同步。
- 测试：gateway 70 单测；测试环境重启 gateway 后 HTML 未知 Host 返回署名页，`Accept: */*` 仍为纯文本。
- E-01（站点级自定义错误页）仍待办，依赖 features P0 `website_assets`。

## 技术债批次 U-05 / U-20 / U-32
- U-05：迁移 0009 audit_logs；受保护路由写操作 + 登录成功/失败/限流异步记录；GET /api/audit-logs
  （admin）；面板「审计日志」页（筛选/分页/30s 刷新）。测试环境登录 + TOTP bind/unbind 生成 5 条记录。
- U-20：gateway SIGHUP 热应用 bind/ports、HTTP/3 端口/并发、metrics、max_connections/header/body/
  connect_ports、rate limit、upstream TLS、节点身份、cache 上限/快照配置、error_page_attribution；
  TCP 与 HTTP/3 共享可伸缩连接上限，bind 失败恢复旧监听，网站贡献端口保留。仅 machine_id/env 文件需重启。
  临时 gateway 实测 bind 失败恢复、HTTP3 18443→18444、metrics 19102→19103、节点 US/Test2、限流 429。
- U-32：CI dependency-audit（cargo audit + pnpm audit）；hickory 0.26.4、url 2.5.9、curve25519 5.1.0、
  pin-project-lite 0.2.19；PEM 改用 rustls-pki-types；.cargo/audit.toml 忽略两条未编译可选 SQLx 驱动告警。
  cargo audit 退出 0 且无警告，pnpm audit 无已知漏洞。
- 验证：workspace clippy/tests（dashboard 32、gateway 74、shared 22 + 3 集成）、前端 type-check/lint/build；
  测试环境 schema 9、审计页 1600×900 无横向滚动。

## E-01 站点级自定义错误页 / 站点资源
- 迁移 0010 website_assets：每站点 16 MiB 配额，资源 API（列表/下载/PUT/DELETE），写接口进审计。
- 网关 sync 加载资源与 config.error_pages（400–599 → 路径），TCP/H3 响应后覆盖错误页，
  保留状态码、content-type/etag，HEAD 只发头；未配置/资源缺失保持原响应。
- 面板站点编辑弹窗新增错误页映射与资源上传/列表/删除/占用进度。
- 测试环境 schema 10，临时站点自定义 404 + HEAD + 面板显示验证通过。

## 静态托管完整版（S-1/S-2/S-3 + PR-1/PR-3）
- 站点 config.static；TCP/H2/H3 静态处理器：索引/SPA、ETag/304、HEAD、cache-control。
- Range/206 + If-Range + 416；.br/.gz 预压缩；静态 hit/304/404/206/precompressed 指标。
- 纯静态站点空 backends；非 GET/HEAD 405；面板静态开关/index/SPA/Cache-Control。
- 可选 static_dir 磁盘镜像：SHA-256 版本目录、原子 current、旧版本/已删除站点 GC、0700/0600。
- 验证：Range 206/416、gzip 变体、405、磁盘 current/权限/GC；测试 dashboard 41/gateway 103。
- 服务仍从内存读取；磁盘镜像用于运维/后续磁盘 serving。

## 站点版本回滚 + 跨实例缓存失效
- U-05：迁移 0012 website_versions；create/update/delete/rollback 快照，每站点 50 条；
  API 列表/回滚、面板历史弹窗；回滚重新校验并 bump updated_at。
- U-23：Host tombstone 每 5s 跨实例失效 L1/L2；cache_dir_max_bytes 默认 512MiB，按 mtime GC；
  cache_l2_evictions/remote_invalidations 指标。
- 测试：dashboard 48、gateway 108、shared 25 + 3 集成；schema 12。

## 磁盘 serving + 共享 L2
- 静态 GET/Range 优先从 static_dir/current 读取（Range seek），缺失/长度不符回退内存。
- cache_dir/GATEWAY_CACHE_DIR 共享磁盘 L2：key SHA-256 目录、Vary 分文件、原子写 0600；
  L1 未命中回填；L2 失效本实例执行，跨实例 L1 到 TTL/stale。
- 指标 cache_l2_hits/stores；验证磁盘 Range 与 L2 重启后 HIT；测试 gateway 103。

## 两步 TOTP 绑定 + 精确缓存失效
- TOTP：迁移 0011 users_totp_pending；bind 只返回 bound:false + QR/secret，confirm 输入 6 位码后才替换
  users_client_secrets；10 分钟过期、5 次错误、确认消费 step；面板二维码 + 验证码，确认前不显示已绑定。
- PR-5：Site.updated_at；apply_config 只失效变化/删除/改绑站点；Cache::remove_hosts 归一化 + 通配符 +
  Vary；证书-only 同步保留缓存。测试 A/B：更新 A 后 A MISS、B HIT。
- 测试：dashboard 48、gateway 108、shared 25 + 3 集成；测试环境 schema 12。

## 状态 / 下一步
- 代码已提交本地分支 feat/panel-issues（未 push）；测试环境已部署同一构建并验证。
- 待维护者确认后可 push 触发 CI；CI 的 DB E2E 会再次应用迁移 0007/0008/0009。
- 仍待办：U-24 OpenAPI、U-28 图表导出、U-29 前端测试、U-31 协议 E2E、U-33 分支合并、U-34 PG18 等；
  L2 tombstone 当前不自动清理，跨实例时钟偏差/刷新竞态仍有小窗口。
  U-20 仅剩 machine_id/env 文件需重启。
