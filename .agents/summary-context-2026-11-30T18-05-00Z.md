# Context Summary — 2026-11-30T18:05Z

## 任务
用户指出 `docker-compose.example.yml` 没有数据库，并要求 Dockerfile 不要在容器内构建（按 v1 的
“runner 构建 + 压缩产物 + ADD”模式）。本轮同时完成内置 PostgreSQL 与预览发布。

## 交付
### Docker 构建方式（已改）
- `Dockerfile` 是**运行时镜像**：不再有 cargo/pnpm/node 构建阶段；`ADD release/webgateway-linux-amd64.tar.gz /app/`
  解压 `VERSION`、`entrypoint.sh`、`bin/{dashboard,gateway,webgateway-mnt}`、`panel/`。
- `scripts/package-docker.sh`：在宿主/CI 构建 release 二进制与面板，生成确定性
  `release/webgateway-linux-amd64.tar.gz` + `.sha256`；支持 `--no-build` / `--version`。
- `.github/workflows/docker.yml`：
  - `package` job：setup Rust/frontend，构建并压缩，上传 artifact；
  - `image` job：下载 artifact，`docker compose config`、hadolint、构建 PostgreSQL 镜像并检查
    `uint128`/`btree_gin`、构建运行时应用镜像、smoke、tag 推送；
  - 预发布 tag 只生成精确版本、`preview`、`sha`，不更新 `latest`/`0.1`/`0`。
- 本地：先 `./scripts/package-docker.sh` 再 `docker compose up -d --build`。

### 数据库
- `docker-compose.example.yml` 与本地 `docker-compose.yml` 增加 `postgres` 服务：
  `postgres:18-bookworm` 通过 `postgresql-dockerfile` 安装 Pigsty 扩展包（uint128/btree_gin），
  命名卷 `pgdata`，healthcheck，dashboard `depends_on: postgres: service_healthy`。
- `docker.env.example` 增加 `POSTGRES_IMAGE/USER/PASSWORD/DB`，默认
  `DATABASE_URL=postgresql://webgateway:change-me@postgres:5432/webgateway`；外部库可改 URL 并移除服务。
- 部署：`docker compose -f docker-compose.example.yml up -d --build`（首次会构建 PostgreSQL）。
- 备份：`docker compose ... exec -T postgres sh -c 'pg_dump -U "$POSTGRES_USER" -d "$POSTGRES_DB" -Fc --no-owner'`。

## CI
- 分支 `10f800b`：Docker run（package、运行时镜像、PostgreSQL 扩展 smoke）成功；CI 成功。
- Tag `v0.1.0-preview.2`：发布成功；GHCR tags：
  `0.1.0-preview.2`、`preview`、`sha-10f800b`；
  digest `sha256:e9102f86902ba288ea540bcb6e8060a7d0ba6091e56661a1ef9f7a1e619e5526`；
  `latest`/`0.1`/`0` 未生成。
- Docker tag run: https://github.com/TTBNetwork/webgateway/actions/runs/46476796726
- CI tag run: https://github.com/TTBNetwork/webgateway/actions/runs/46476796694
- `0.1.0-preview.1`（旧的在 Docker 内构建的测试镜像）保留；`preview` 已移动到 preview.2。

## 面板访问（用户当前问题）
- 示例默认 dashboard 绑定 `127.0.0.1:3000`；同机浏览器访问 `http://127.0.0.1:3000`。
- 远程浏览器：`ssh -N -L 3000:127.0.0.1:3000 root@192.168.2.8`，或 `.env` 设
  `DASHBOARD_BIND=0.0.0.0` 后 `up -d dashboard`（明文 HTTP，仅内网）。
- TOTP：`docker compose -f docker-compose.example.yml --profile tools run --rm mnt admin-totp`。

## Gotchas
- 本机无 Docker，Docker 构建/Compose 配置/Postgres 扩展均由 CI 验证。
- PostgreSQL 镜像在 compose 中是本地 build（不是 GHCR 发布镜像）；首次 `up` 需要网络访问 Pigsty 源。
- `release/` 是生成物，已加入 `.gitignore`；Dockerfile 缺少归档会直接失败。
- 预览图仍为 amd64；arm64 需另建产物。
- 用户运行 `docker compose start` 会报 `dashboard is missing dependency mnt-init`；应使用 `up -d`。
