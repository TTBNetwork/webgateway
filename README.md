# WebGateway v2

WebGateway 是一个“主控 + 边缘节点”的 Web 网关：主控（dashboard）负责站点、证书、用户和
统计，边缘网关（gateway）负责 TLS、路由、缓存、访问日志与协议转发。项目使用 Rust
（axum/hyper）、PostgreSQL 和 Vue 3 面板。

> 当前为 **preview**（`v0.1.0-preview.*`），尚未发布稳定版。生产使用前请阅读
> [部署指南](docs/deployment.md) 与 [已知限制](docs/issue-tracker.md)。

## 主要能力

- 主控：站点/证书/用户/DNS/节点管理，多用户与 RBAC，TOTP 登录，访问日志与统计。
- 网关：Host + path/UA/query/method 路由、多后端轮询、健康检查、缓存（ETag/TTL/单飞）。
- 协议：HTTP/1.1、HTTP/2、HTTP/3、WebSocket、CONNECT、gRPC（h2c/TLS）、PROXY protocol v1/v2。
- TLS：ACME 自动签发（Let's Encrypt / ZeroSSL）与手动上传，SNI 热加载。
- 可观测性：Prometheus 指标、秒/分/日统计、GeoIP 世界地图。
- 部署：systemd 二进制、Docker Compose、GHCR 镜像；发布归档同时附在 GitHub Release。

## 快速开始

### Docker Compose（推荐）

```bash
cp docker.env.example .env
$EDITOR .env
# 至少设置 POSTGRES_PASSWORD、DATABASE_URL、SECRET_ENCRYPTION_KEY

docker compose -f docker-compose.example.yml up -d --build
curl -fsS http://127.0.0.1:3000/health
```

面板默认只监听 `127.0.0.1:3000`，请通过 nginx/Caddy 等 TLS 反代暴露。
完整参数、升级/回滚与备份见 [docs/deployment.md](docs/deployment.md)。

### 从源码构建

```bash
cargo build --release --locked -p dashboard -p gateway -p webgateway-mnt

cd dashboard/frontend
pnpm install --frozen-lockfile
pnpm build
cd ../..
```

运行配置参考 `dashboard/backend/config.example.toml` 与 `gateway/config.example.toml`。

## 下载与发布

- [GitHub Releases](https://github.com/TTBNetwork/webgateway/releases)：`webgateway-linux-amd64.tar.gz`
  与 `.sha256`，包含 `bin/dashboard`、`bin/gateway`、`bin/webgateway-mnt`、
  `bin/gateway-supervisor` 和面板。
- GHCR：`ghcr.io/ttbnetwork/webgateway`。稳定版使用 `latest`，预览版使用 `preview` 或精确版本。
- 发布流程、tag 规则和 release note 格式见 [docs/release.md](docs/release.md)。

```bash
VERSION=v0.1.0-preview.5
gh release download "$VERSION" --pattern 'webgateway-linux-amd64.tar.gz*'
sha256sum -c webgateway-linux-amd64.tar.gz.sha256
tar -xzf webgateway-linux-amd64.tar.gz
```

## 文档

| 文档 | 内容 |
|---|---|
| [docs/README.md](docs/README.md) | 文档索引 |
| [docs/deployment.md](docs/deployment.md) | 生产部署、Docker/Compose、升级与回滚 |
| [docs/release.md](docs/release.md) | 发布流程、GitHub Release、镜像标签 |
| [docs/database.md](docs/database.md) | 数据库 schema、迁移、统计与保留期 |
| [docs/gateway.md](docs/gateway.md) | 网关路由、协议、缓存、限流与指标 |
| [docs/certificates.md](docs/certificates.md) | ACME、证书上传与 DNS provider |
| [docs/issue-tracker.md](docs/issue-tracker.md) | 已实现/未实现功能、Bug 与风险 |
| [docs/e2e-realtime.md](docs/e2e-realtime.md) | gRPC/WebSocket 真实软件联调记录 |

## 仓库结构

```text
.
├── crates/shared/        # 数据库、迁移、配置、共享类型
├── dashboard/backend/    # 主控 API
├── dashboard/frontend/   # Vue 3 面板
├── gateway/              # 边缘网关
├── mnt/                  # 本地运维 CLI（TOTP）
├── docker/               # 运行时 entrypoint
├── scripts/              # 发布打包、远程部署、辅助脚本
├── docs/                 # 部署/发布/数据库/网关文档
└── .github/workflows/    # CI 与 Release
```

## 开发检查

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked

cd dashboard/frontend
pnpm lint:check
pnpm format:check
pnpm build
```

## 说明

- 服务端与数据库统一使用 UTC；面板按浏览器时区展示。
- 日志面向国际用户，默认输出英文。
- 测试域名与部署目标等环境信息见 [AGENT.md](AGENT.md)（仅维护者）。
