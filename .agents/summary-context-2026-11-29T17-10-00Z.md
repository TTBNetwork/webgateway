# Context Summary — 2026-11-29T17:10Z

## 任务
把 `feat/ui-rewrite-v1-safeline` 的新控制台（HEAD `c6cadba`）部署到 192.168.2.8 的 systemd 目标机。

## 环境与入口
- 本机 192.168.2.9（Develop，Ubuntu 26.04 / glibc 2.43）；目标机 `webgateway` = 192.168.2.8（Ubuntu 26.04）。
- 访问：`ssh -i ~/.ssh/id_personal root@192.168.2.8`（不要写 known_hosts：文件沙箱禁止；用
  `-o UserKnownHostsFile=/dev/null -o StrictHostKeyChecking=no`）。
- 目标部署：`webgateway-dashboard.service` :3000，`webgateway-gateway.service` 80/443，
  外部 PostgreSQL `192.168.2.254:7777/webgateway_local`，当前 schema 6。
- 目录：`/opt/webgateway/{bin,panel}`、`/etc/webgateway/{dashboard,gateway}.env`、
  `/opt/webgateway/assets/ipdb/GeoLite2-City.mmdb`、备份 `/opt/webgateway/backup/`。
- 工具限制：本机工具调用的 `/tmp` 每次都是空的新目录，暂存产物要放 workspace；
  目标机没有 curl/psql/pg_dump/docker/readelf，但有 wget/python3/rsync/tar。

## 本轮完成
- 构建：`cargo build --release -p dashboard -p gateway`，`cargo test --release -p shared -p dashboard -p gateway` 全绿；
  前端 `pnpm type-check / lint:check / build` 通过。
- 新发现并修复：面板 CSP 是 `script-src 'self'`，`index.html` 的内联主题脚本被拦截（控制台 CSP 报错、
  浅色用户仍闪黑）。新增 `dashboard/frontend/public/theme-init.js`，`index.html` 改为
  `<script src="/theme-init.js"></script>`；Playwright 阻断 bundle 后仍能得到 `data-theme=light`。
- 备份：`/opt/webgateway/backup/20261129T170327Z/`（dashboard、gateway、webgateway-mnt、panel.tar.gz、
  dashboard.env、gateway.env、SHA256SUMS）。切换前旧面板保留 `panel.old-*`。
- 部署：release dashboard/gateway + 面板 dist；先 dashboard（`/health` 2s 内 ok、schema 6 迁移幂等），
  再 gateway（1s 内 online、6 hosts / 1 cert 配置同步）。最终面板资产 `index-DrKfRflI.js` /
  `index-DiuQGAbp.css`，dashboard `62597d51…`、gateway `5fbfded…`。
- 验证：Playwright 真实 TOTP 登录，遍历总览/站点/证书/DNS/日志/节点/用户/设置、站点新增弹窗、深浅色；
  无 JS 运行时错误（仅登录前预期的 `/api/auth/me` 401），各页无横向溢出。
  gateway `alist.local.atxa.top` HTTP 200、HTTP/2 200、证书 `*.local.atxa.top`（加密私钥可解密）；
  未知 Host 404；访问日志丢弃 / 配置同步失败 / 后端不健康指标均为 0；两端 `NRestarts=0`。
- 文档：`changelog.md` 增加部署小节；本文件。

## Gotchas
- 目标 `gateway.env` 没有 `GATEWAY_UPSTREAM_INSECURE`；启动时该 WARN 来自 Proxmox 站点级
  `upstream_tls.insecure`，不是全局设置。
- 目标 3000 是明文 HTTP；Cookie 的 `Secure` 取决于反代是否发送 `X-Forwarded-Proto: https`。
- `panel.old-20261129T170352Z` 是部署前原面板；`panel.old-20261129T170603Z` 是含 CSP bug 的中间版本。
- 重启顺序：升级 dashboard → gateway；回滚时停 gateway → 恢复 bin/panel → dashboard → gateway。

## 后续（未做）
- `feat/ui-rewrite-v1-safeline` 尚未合并到 `master`，也尚未推送部署提交；按用户意愿决定。
- 3000 仍未套 TLS 反代；HTTP/3 未启用（`GATEWAY_HTTP3_PORTS` 为空）。
