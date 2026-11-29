# Context Summary — 2026-11-29T16:25:57Z

## 最终状态
- 分支 `feat/ui-rewrite-v1-safeline`（从 master 新建）；本会话只改前端，未动 Rust 后端/数据库。
- 工作区仍有用户既有改动：`AGENT.md`（已修改）与 `RECOVER-WORKSPACE.md`（未跟踪），不要提交/还原。
- 视觉方向：v1 的布局/配色 + SafeLine 的表面与卡片语言；不使用额外营销/说明文案。

## 本会话完成
- `layouts/AppLayout.vue`：全宽顶栏（品牌、面包屑、主题、语言、退出）+ 左侧 224px v1 分组菜单；
  桌面 sticky、移动端 drawer；二级菜单分组自动展开、v1 填充式一级选中。
- `assets/main.css` 全量重写：v1 深色 #181818/#232323、浅色 #f7f8fa/#fff；深色暖米色 / 浅色青绿色；
  8px 圆角、细边框、表格头、表单、弹窗、Toast、登录、站点卡片、地图/QPS/Traffic、响应式断点。
- 页面：
  - Dashboard：v1 双列指标卡（请求/独立 IP、后端错误/错误率、4xx、5xx、请求/响应字节）+
    地图 + 实时 QPS + 24h 流量；移除重复的“今日明细”。
  - 站点：SafeLine/v1 卡片网格（域名首行、端口、后端 +N、缓存/健康检查标签、更新时间、编辑/删除）；
    新增/编辑结构化弹窗，权重/后端/缓存/健康检查加悬浮问号帮助。
  - 证书：表格 + 添加证书弹窗（ACME/手动切换）；剩余/已过期天数修正；表内错误改为红色小字。
  - DNS、日志、用户、节点、设置：统一 page-head、表格/卡片与弹窗；日志详情保留。
  - 登录页：v1 居中卡片，仅保留用户名/TOTP/进入控制台；保留问号提示与顶部居中错误 Toast。
- `index.html`：theme-color 更新；内联脚本按 `wg.theme` 提前切浅色，避免闪黑。
- i18n：中文证书“域名”、英文分组“Websites”、新增“已过期 N 天”文案；未新增可见说明性文案。

## 验证
- `pnpm run format`、`lint:check`、`type-check`、`build` 全部通过（构建产物 dist）。
- Headless Chromium（生产 `vite preview`）使用 mock API：
  - 深/浅色全部页面 + 登录 + 5 类弹窗；
  - 390 / 768 / 1024 / 1440 / 1920 与英文布局无横向溢出；
  - 页面无运行时 console error（登录 mock 401 的网络记录除外）。
- 截图目录（临时，不提交）：`.tools/tmp/final-ui/`、`.tools/tmp/locale-check/`。
- 复现脚本：`.tools/pw/ui-check.js`、`.tools/pw/final-ui.js`、`.tools/pw/locale-check.js`；
  中文字体通过 `.tools/fonts/fonts.conf` + FONTCONFIG_FILE 提供给 Chromium。

## Gotchas / 下一步
- 站点卡片暂未显示 v1 的“今日请求/今日流量”：`/api/websites` 不返回 per-site 指标，未伪造数据；
  若要补齐，需后端增加 per-site 今日聚合接口。
- 没有连接真实 dashboard/Postgres 进行登录/CRUD smoke；本次为 mock API UI 验证。建议合并前用目标机真实账号点一遍
  （登录 → 站点新增 → 证书弹窗 → 日志详情 → 主题/语言切换）。
- `vite preview` 与 `vite dev` 均为本会话临时后台任务；不需要时停止。
- `pnpm` 在只读 store 下会打印 lock warning，但脚本实际执行成功（exit 0）。
