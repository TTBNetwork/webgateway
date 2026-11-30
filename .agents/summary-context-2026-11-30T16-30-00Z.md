# Context Summary — 2026-11-30T16:30Z

## 任务
完善 Docker 发布流程，并提供生产部署用的 `docker-compose.example.yml`。本机没有 Docker，
按用户要求直接让 CI 构建/校验。

## 交付
- `Dockerfile` 重写：
  - 前端（node 24 + pnpm 12.14.0）→ Rust release（1.100 bookworm）→ Debian bookworm-slim。
  - BuildKit cache mounts：pnpm store、cargo registry/git/target；构建产物先复制到 `/out`。
  - OCI labels（title/description/source/documentation/revision/version），`WEBGATEWAY_VERSION`、
    `VCS_REF` build args。
  - 运行时 UID/GID 10001、`/app` 只读（仅 `/run/webgateway` 可写）、`curl` + CA 证书、
    `PATH` 含 `/app/bin`、`STOPSIGNAL SIGTERM`。
- `docker-compose.example.yml`（生产示例）：
  - 使用 `${WEBGATEWAY_IMAGE:-ghcr.io/ttbnetwork/webgateway:latest}`；
  - `mnt-init` 一次性 chown `/run/webgateway` 卷；dashboard/gateway/mnt 共享该卷；
  - dashboard 绑定 `127.0.0.1:3000`，gateway 发布 80/443；健康检查、`depends_on` 条件；
  - `read_only`、`cap_drop: ALL`、`no-new-privileges`、tmpfs `/tmp`、日志轮转；
  - 指标端口默认映射回环；HTTP/3 UDP 映射以注释给出；
  - mnt 使用 `tools` profile，命令示例见注释与文档。
- `docker.env.example` 扩充：镜像 tag、面板/网关端口、节点身份、连接/缓存/请求体限制、指标、GeoIP。
- `.github/workflows/docker.yml`：
  - push/PR：构建 `linux/amd64` 镜像（不推送），执行 `docker compose config`、hadolint、
    镜像运行时布局 smoke test（二进制/面板/UID）。
  - `v*` tag：登录 GHCR，推送 semver（x.y.z / x.y / x）、latest、sha 标签。
  - 手动 workflow_dispatch：分支只构建；tag 上发布。
- `deployment.md` 第 13 节重写：发布/本地构建、Compose 部署、服务/端口、升级回滚备份、
  健康检查/日志/TOTP、本地构建。
- `.dockerignore` 增加 `.work`；changelog 记录。

## 验证
- 本地：YAML 解析通过；`actionlint` 对 `docker.yml` 通过。
- CI Docker run #1（commit `5c3c8a1`）成功：
  - `docker compose config` 通过；
  - hadolint 通过；
  - 镜像构建成功；
  - runtime smoke：`/app/bin/{dashboard,gateway,webgateway-mnt}` 可执行、`/app/panel/index.html` 与
    `theme-init.js` 存在、容器 UID=10001。
- CI（原 workflow）同一 commit 通过。
- 运行页：https://github.com/TTBNetwork/webgateway/actions/runs/46460914464

## 注意
- 镜像尚未发布：分支构建不推送；要发布在通过 CI 的 commit 上打 `v*` tag 后 push。
- GHCR 包默认可能私有，部署机需要 `docker login ghcr.io` 或把包改 public。
- 当前只构建 amd64；arm64 需在 workflow 的 `platforms` 增加并启用 QEMU。
- Compose 示例未在真实 Docker + PostgreSQL 上 `up` 过（本机无 Docker，目标机也是 systemd）；
  CI 已校验 config 和镜像运行时布局，真实部署仍建议先在测试宿主完成首次登录/证书/网关 smoke。
- 目标机 192.168.2.8 仍使用 systemd + `.work/compose.sh` 部署，未切换到 Docker。
