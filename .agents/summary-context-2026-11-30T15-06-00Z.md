# Context Summary — 2026-11-30T15:06Z

## 任务
把“构建 → 备份 → 部署 → 重启 → 校验 → 回滚”固化成 `.work/compose.sh`，方便后续一键发布到
192.168.2.8 的 systemd 目标机。

## 脚本设计
- 本地：`.work/compose.sh`（约 770 行 bash）；默认构建 `dashboard`、`gateway`、`webgateway-mnt`
  与前端面板，也可 `--no-build` 复用产物；`--tests` 先跑 Rust 测试。
- 模式：默认全量；`--panel-only`（默认不重启，零停机）；`--binaries-only`；`--no-restart`；
  `--dry-run`；`--status`；`--rollback [TS]`；`--keep` 保留临时目录。
- 目标机配置可用环境变量覆盖：`TARGET_HOST`、`TARGET_USER`、`SSH_KEY`、`SSH_OPTS`、
  `REMOTE_ROOT`、`REMOTE_ETC`、`REMOTE_PANEL_DIR`、`REMOTE_BIN_DIR`、
  `DASHBOARD_SERVICE`、`GATEWAY_SERVICE`。
- 内嵌远端 installer（通过 ssh stdin 执行）：
  1. 校验目录、systemd 单元、python3/wget/tar、两端 `SECRET_ENCRYPTION_KEY` 一致、
     `DASHBOARD_STATIC_DIR` 与 `PANEL_DIR` 一致；
  2. 备份到 `$REMOTE_ROOT/backup/<UTC TS>/`（面板 tar、二进制、两个 env 0600、SHA256SUMS）；
  3. 面板解压到 `panel.new` 后换名，二进制 `install` 为 `.new` 后原子 `mv`；
  4. dashboard → gateway 重启，等待 `/health`、80/443 监听、面板资源、网关响应；
  5. 任一步失败（ERR trap 或显式 die）自动恢复备份并重启；成功后清理 staging。
- 本地 `trap cleanup EXIT` 清理 `.work/tmp/deploy.*`、远端脚本与 `/tmp/webgateway-deploy-*`。

## 实测（对 192.168.2.8）
- 全量部署：build + 备份 + 切换 + 重启 + 校验通过；backup `20261130T150242Z`。
- `--panel-only --no-build`：仅换面板、不重启，面板资源校验通过。
- `--binaries-only --no-build`：换 dashboard/gateway/mnt 并重启，80/443 返回 404（未知 Host）通过。
- `--tests --no-build --panel-only`：Rust 测试全绿后部署通过。
- `--rollback`（最新备份）与 `--status` 均通过；服务 active、health ok、schema 6。
- 清理验证：本地 `.work/tmp` 为空、目标 `/tmp/webgateway-deploy-*` 已删除。

## Gotchas
- 第一版脚本漏了 `trap cleanup EXIT`，导致 staging 残留；已补上并在后续运行中确认清理干净。
- 本机沙箱的 `/tmp` 每次工具调用都是新目录，脚本的临时文件必须放在 workspace（`.work/tmp`）。
- SSH 默认 `StrictHostKeyChecking=accept-new`；本沙箱无法写 `known_hosts`，会打印
  `Failed to add the host ...` 但连接正常。可用 `SSH_OPTS` 覆盖。
- `pnpm run build` 在只读 pnpm store 下会打印 `ERR_PNPM_STORE_DIR_OPEN_OPERATION_LOCK` 警告，
  但实际构建成功；用户环境通常无此警告。
- 目标 `/opt/webgateway/backup` 已累积多个备份（每个约 20 MiB），脚本不自动清理；
  `panel.old-*` 同样保留。
- 目标机 3000 仍是明文 HTTP；`SECRET_ENCRYPTION_KEY` 必须两端一致，脚本会在切换前校验。

## 当前状态
- 目标：dashboard/gateway active，health ok，schema 6；最后二进制部署 15:03:15Z，
  面板为 `index-DrKfRflI.js`。
- 代码：`.work/compose.sh`、`.gitignore`、`deployment.md` 第 15 节、`changelog.md` 2026-11-30 小节。
- 待办：提交并推送 `feat/ui-rewrite-v1-safeline`，确认 CI；分支仍未合并 master。
