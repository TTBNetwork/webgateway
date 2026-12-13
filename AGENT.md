# WebGateway v2 项目结构以及实现逻辑

## 1 主控端（含面板管理）
1. 主控负责下发配置，包括但不限于：网站（路由）配置，证书更新，等操作
2. 主控支持多用户使用（类似于 CDN 的效果）
3. 主控需要收集每个 `网关` 节点的访问日志情况（主要是时间需要同步操作）

## 2 网关节点
1. 每个网关节点使用 `machine_id` 这个 crate 来生成唯一（也最好加上一个 country-city 什么的，可以在 response header 展示请求服务器节点）
2. 每个网关访问的日志都需要想主控同步，颗粒度精确到每秒多少请求流量，逻辑参考 v1 版本
3. 网关支持缓存（技术栈扩展）：按主控下发的配置决定缓存策略，例如缓存大小上限、文件类型、ETag、TTL 等；具体细节后续再定
4. 识别用户 IP / User-Agent，命中拦截规则时直接拒绝，不再请求源站（优先级低）
5. 网关上线/下线时在 PostgreSQL 的 `gateways` 表标记 online/offline，并定期更新心跳，供主控判断节点是否在线（优先级中等）
6. 网关后端协议支持：WebSocket / gRPC / HTTP/3 / 一些特殊 RFC（分阶段实现）
7. 支持 PROXY protocol v1/v2（站点级启用）与 CDN 来源的客户端 IP（X-Forwarded-For / X-Real-IP）；
   按 path / User-Agent / query params 做路由分配；上游支持 HTTP/1.1 与 gRPC 传输

## 3. 技术要点
1. 尽量参考 v1 ui 设计和代码风格（可以不尽量偏向我的代码风格）
2. 使用 `postgresql` （每张表都需要一个 `created_at` 如果数据能被更新的话，请加上一个 `updated_at`，如果是配置表请配置一下 notify 通道）
3. 主控申请证书有时网络不可达则需要代理 http 的操作
4. 具体逻辑都在 v1 已实现，现在需要重写并且补充一些残缺的技术栈
5. 每完成一个文件/代码需要使用 `git` 提交，若针对此功能做出修改的话，请新建分支；自动提交到 `github` 跑 `ci` 构建流程
6. 测试环境等我稍后再说吧
7. `TimeZone` 默认统一为 `UTC+0`：数据库/服务端存储与统计都按 UTC，面板根据用户时区展示

## 4. v1 总结文档
在工作目录下的 `docs/reference/v1-implementation.md`

## 5. 额外支援
1. 若网络不通/下载缓慢可使用 http://192.168.2.253:7890 尝试代理访问
2. 支持测试域名为 `atxa.top` 然后测试的前缀最好是 `{service}-test.atxa.top` 来，不要影响到别的域名
3. 当前 `atxa.top` 服务器为 `Tencent DNSPOD` 以及 `Tencent` 密钥在 `.secrets/dnsprovider` 下
4. 当前我的 `Github` 密钥的权限是全开的，你可以自由提 `Pull Request` 和 `Issue` 在我的仓库下管理，密钥在 `.secrets/github_token`

## 6. 补充
1. 日志输出尽量不要出现中文（因为可能要面向国际的东西）


## 7. 收尾
1. 修改更新之后的东西写入到 `CHANGELOG.md`
2. 总结上下文写入到 `.agents/summary-context-{datetime}.md`

## 8. 当前实现约束（2026-12-07）

1. **站点管理入口**：站点列表只负责列表、搜索、新建入口与删除；站点配置、后端/重写、
   静态托管、文件管理和历史统一放在独立控制台页 `/websites/{id}`（新建为 `/websites/new`）。
   **例外**：WAF/CC 独立为一级「网站防护」页 `/protection`（列表）与 `/protection/{id}`
   （站点防护编辑）；站点控制台头部只提供入口，不再内嵌 WAF 表单。其余一级菜单保持不变。
2. **文件管理范围**：支持目录树/面包屑/当前目录搜索与类型筛选、单文件/整目录/拖拽上传、
   预览、下载、删除、批量删除/下载、重命名、移动、复制、新建文件夹，以及 1 MiB 以内的
   文本在线编辑（保存前确认 diff，基于 ETag 的冲突提示）。空目录用隐藏标记 `.wg-folder`
   表示，列表必须把它当作目录而不是文件。预览至少覆盖文本、图片、PDF、音频、视频；
   HTML/JS/SVG 等内容只按文本或静态图片展示，不得当作可执行页面加载。
3. **文件数据**：继续使用 `website_assets` 与每站点 16 MiB 配额；上传直接生效，不要求先保存
   站点配置；删除资源可能影响自定义错误页引用，需在确认框中说明。
4. **文档一致性**：`RECOVER-WORKSPACE.md` 的代码基线/工作树、`docs/issue-tracker.md` 的
   “当前状态”与 U-17 等已完成项必须随实现更新；不要保留互相矛盾的旧结论。
5. **hmos 预览站点**：维护者已确认当前配置可用，视为稳定示例；不要自动还原、清理或改写其
   `static`/`rewrites`/backends，除非任务明确要求。
6. **协议优先级**：HTTP/3 0-RTT/连接迁移、WebSocket over h3、gRPC-Web 等协议增强暂不列为近期优先；
   先完成面板体验、可观测性与工程化。
7. **权限**：站点配置保存需 admin/service；站点文件写入需 admin/service/user；view 只读。
   前端提示不能替代后端授权，新增接口必须在路由层复用既有中间件。
8. **控制台交互**：站点编辑必须是整页，不使用 modal 承载配置；页面头部的「配置/文件/历史」
   使用 `SwitchBar` 滑动分段控件（与看板中国/世界切换同类），基础文本字段与请求头行使用
   `InputEdit` 浮动标签输入；站点请求头用 `headers.set`/`headers.remove`，编辑时用
   `SwitchBar` 切换“设置/移除”；不要回退到大弹窗或散落的普通 label 输入。
9. **OpenAPI**：`dashboard/backend/openapi.json` 是接口契约的事实来源，新增/修改路由时必须同步；
   `GET /api/openapi.json` 必须经过登录/服务令牌授权，不能暴露为公开端点。
10. **交互组件**：确认操作必须使用 `confirmAction()` + `ConfirmHost`（AppModal），禁止
    `window.confirm`/`window.alert`；悬浮说明使用 `InfoTip`，其气泡必须 Teleport 到 body 并
    按视口定位，不能退回父级 absolute，避免被 overflow/stacking context 裁剪。
11. **日志地理**：访问日志地理位置在查询时解析，不写回日志表。中国地址用 ip2region
    xdb 返回省/市/ISP；非中国地址只返回国家（MMDB 兜底），避免不准确的城市；数据库
    缺失时返回 `geo_configured=false` 并显示未知位置。
12. **分支策略**：`master` 是唯一集成分支，`v1` 冻结；feature 分支从最新 master 创建、
    squash merge、合并后立即删除；已落地但非祖先的分支先打 `archive/<branch>` tag。
    发布前运行 `scripts/branch-audit.sh`，详见 `docs/branch-strategy.md`。
13. **WAF/CC 试点**：配置放 `websites.config.waf`（`enabled`/`ip`/`ua`/`cc`），不新增表；
    管理入口是独立一级「网站防护」页，列表展示启用状态/规则数，详情页编辑并复用站点 PUT；
    IP/UA 命中返回 403，CC 超限返回 403/429；拒绝写入访问日志并带 `X-WebGateway-WAF`。
    暂不做 JS challenge/CAPTCHA/全局配额，WebSocket/CONNECT 暂不覆盖；详见 `docs/waf.md`。
