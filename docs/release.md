# 发布流程

面向维护者的 WebGateway v2 发布说明。镜像/Compose 部署细节见
[deployment.md](deployment.md)，数据库变更见 [database.md](database.md)。

发布由 `.github/workflows/release.yml` 完成：`v*` tag 是唯一发布入口，
GitHub Release、GHCR 镜像和二进制归档都由同一个 workflow 生成。

## 1. 版本与 tag

- 使用 [SemVer](https://semver.org/)：`vMAJOR.MINOR.PATCH`，例如 `v0.1.0`。
- 预发布版本在 patch 后加后缀：`v0.1.0-preview.1`、`v0.1.0-rc.1`。
- tag 是发布的事实来源。**不要移动或覆盖已发布的 tag**；出错时发布新的 patch。
- tag 必须是 annotated tag，tag message 写版本号；`VERSION` 会写入发布归档，
  OCI label 使用同一个版本号。
- 建议从已经通过 CI 的 commit 打 tag；当前默认发布分支以仓库实际状态为准，
  不要把未合并的临时分支内容当作稳定版。

## 2. 发布物

一次 tag 发布会产生三类产物：

| 产物 | 位置 | 说明 |
|---|---|---|
| 二进制归档 | GitHub Release assets | `webgateway-linux-amd64.tar.gz`，附 `.sha256` |
| 容器镜像 | GHCR | `ghcr.io/ttbnetwork/webgateway`，版本/预发布标签见下 |
| Release note | GitHub Release | 由 Conventional Commits 自动生成 |

归档结构：

```text
webgateway-linux-amd64.tar.gz
├── VERSION
├── entrypoint.sh
├── bin/dashboard
├── bin/gateway
├── bin/webgateway-mnt
├── bin/gateway-supervisor
└── panel/...
```

镜像标签规则：

- 稳定版 `v0.1.0`：`0.1.0`、`0.1`、`0`、`latest`、`sha-<short>`。
- 预发布版 `v0.1.0-preview.5`：`0.1.0-preview.5`、`preview`、`sha-<short>`；
  不移动 `latest`、`0.1`、`0`。
- 镜像在 tag 发布时由 `release.yml` 推送；普通分支和 PR 只构建/冒烟，不推送。

## 3. Commit 约定

Release note 由 [changelogithub-chinese](https://github.com/SilianZ/changelogithub-chinese)
解析 Conventional Commits 生成，默认只收录以下类型：

| 前缀 | Release note 分类 |
|---|---|
| `feat:` / `feat(scope):` | ✨ 新增功能 |
| `fix:` / `fix(scope):` | 🐛 漏洞修复 |
| `perf:` | 🏎 性能 |
| `refactor:` | ♻️ 代码重构 |
| `chore:` | 🧹 杂项 |
| `feat!:` / `fix!:` / 任意 `!:` | 🚨 重大修改 |

注意：

- `docs:`、`test:`、`ci:`、`build:`、`style:` 默认不会出现在 release note 里；
  如果变更对使用者可见，用 `feat`/`fix`/`chore` 描述。
- scope 写模块名，例如 `feat(gateway): ...`、`fix(dashboard): ...`；
  生成的 note 会把 scope 加粗显示。
- commit 标题用英文、祈使句；面向用户的细节可以写在正文，但 note 只取标题。
- 合并多个提交时优先 squash，保持标题可读。

## 4. 发布前检查

在准备打 tag 的分支上执行：

```bash
git status --short          # 工作树应为空
git fetch --tags origin
git log --oneline -10
```

本地检查（与 CI 一致）：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked

cd dashboard/frontend
pnpm install --frozen-lockfile
pnpm lint:check
pnpm format:check
pnpm build
cd ../..
```

发布前还要确认：

- GitHub Actions 的 `CI` 与 `Release`（分支构建）都是绿色。
- `CHANGELOG.md` 已按日期补充本次变更摘要；它面向人阅读，不替代自动 release note。
- 有数据库迁移时，确认迁移在测试库实际执行过，并在发布说明中标注兼容性。
- 本地能打出同样的归档：

  ```bash
  ./scripts/package-release.sh --version 0.1.0
  sha256sum -c release/webgateway-linux-amd64.tar.gz.sha256
  tar -tzf release/webgateway-linux-amd64.tar.gz | head
  ```

## 5. 打 tag 并发布

```bash
# 稳定版
git tag -a v0.1.0 -m "WebGateway v0.1.0"
git push origin v0.1.0

# 预发布版（示例：下一个 preview）
git tag -a v0.1.0-preview.6 -m "WebGateway v0.1.0-preview.6"
git push origin v0.1.0-preview.6
```

`release.yml` 依次执行：

1. `package`：在 runner 上构建 dashboard/gateway/webgateway-mnt 与面板，
   压缩为 `release/webgateway-linux-amd64.tar.gz` 并生成 sha256。
2. `image`：用运行时 Dockerfile 打包并推送 GHCR；同时构建 PostgreSQL 镜像、
   检查 `uint128`/`btree_gin` 扩展并做运行时冒烟。
3. `github-release`：用 `changelogithub-chinese` 创建/更新 GitHub Release，
   再上传归档与 sha256。预发布 tag 会自动标记为 pre-release。

查看进度：

```bash
gh run list --workflow release.yml --limit 5
gh run watch <run-id>
gh release view v0.1.0
```

发布后验证：

```bash
gh release download v0.1.0 \
  --pattern 'webgateway-linux-amd64.tar.gz*' --dir /tmp/wg-release
cd /tmp/wg-release && sha256sum -c webgateway-linux-amd64.tar.gz.sha256

docker pull ghcr.io/ttbnetwork/webgateway:0.1.0
docker image inspect ghcr.io/ttbnetwork/webgateway:0.1.0 \
  --format '{{ index .Config.Labels "org.opencontainers.image.version" }}'
```

### 5.1 一键发布并更新 Docker prod

`scripts/release-prod.sh` 把「打 tag → 等 Release workflow → 下载归档 → 备份 prod →
构建运行时镜像 → 更新 dashboard → 热更新 gateway」串起来：

```bash
# 交互确认
scripts/release-prod.sh 0.1.0-preview.11

# 非交互
scripts/release-prod.sh v0.1.0-preview.11 --yes

# 只发布，不碰 prod
scripts/release-prod.sh 0.1.0-preview.11 --release-only

# 重试部署已有 release
scripts/release-prod.sh 0.1.0-preview.11 --deploy-only
```

默认目标：

```text
PROD_HOST=root@10.240.0.1
PROD_DIR=/opt/webgateway
SSH_KEY=$HOME/.ssh/id_personal
```

脚本行为：

1. 要求当前在 `master`、工作区干净、`HEAD == origin/master`，且 tag 不存在；
2. 创建 annotated tag 并 push，轮询 `Release` workflow 直到成功；
3. 下载 GitHub Release 归档并校验 sha256/VERSION；
4. 在 prod 备份 `docker-compose.yml`、`.env`、数据库 dump；
5. 用 prod 上已有的 Debian 13 基础镜像和 CA 镜像构建
   `webgateway:<version>-release`（不依赖 GHCR pull）；
6. 更新 `.env` 的 `WEBGATEWAY_IMAGE`，重建 dashboard/mnt-init；
7. 从镜像提取 gateway 二进制，调用
   `/opt/webgateway/hot-update-gateway-docker.sh` 热更新，不重建 gateway 容器。

可覆盖：

```bash
PROD_HOST=root@10.240.0.1 \
PROD_DIR=/opt/webgateway \
SSH_KEY=~/.ssh/id_personal \
BASE_IMAGE=ghcr.milu.moe/ttbnetwork/webgateway/dashboard-backend:latest \
CA_IMAGE=ghcr.1ms.run/ttbnetwork/webgateway:sha-ee1d81e \
scripts/release-prod.sh 0.1.0-preview.11 --yes
```

注意：

- prod 必须已有 `BASE_IMAGE` 和 `CA_IMAGE`；脚本不会联网拉取。
- Release 资产从 GitHub CDN 下载；网络需要代理时设置
  `HTTPS_PROXY=http://host:port`（curl 会自动使用）。
- gateway 容器不重建，所以 `docker compose ps` 里的镜像标签可能仍是旧值，
  实际二进制已经是新版本；下次重启会使用新镜像。
- 数据库迁移前的备份路径会在输出中打印；schema 迁移不可自动回退。
- `--dry-run` 只校验参数并打印计划，不创建 tag、不下载、不改 prod。

## 6. Release note 格式

格式与 `TTB-Network/python-openbmclapi` 的 release 保持一致，由
`changelogithub-chinese` 自动生成，例如：

```markdown
### &nbsp;&nbsp;&nbsp;✨ 新增功能

- 支持按 30 天范围查看地理分布 - 由 @tianxiu2b2t 提交 [<samp>(abcde)</samp>](https://github.com/TTBNetwork/webgateway/commit/abcde...)

### &nbsp;&nbsp;&nbsp;🐛 漏洞修复

- 修复浅色主题刷新闪黑 - 由 @tianxiu2b2t 提交 [<samp>(fghij)</samp>](https://github.com/TTBNetwork/webgateway/commit/fghij...)

##### &nbsp;&nbsp;&nbsp;&nbsp;[在 GitHub 上查看改动](https://github.com/TTBNetwork/webgateway/compare/v0.1.0-preview.4...v0.1.0-preview.5)
```

本地预览生成结果（不会创建 release）：

```bash
npx --yes changelogithub-chinese@1.0.9 \
  --github TTBNetwork/webgateway \
  --from v0.1.0-preview.4 \
  --to v0.1.0-preview.5 \
  --dry
```

需要保存正文时使用 `--output`：

```bash
npx --yes changelogithub-chinese@1.0.9 \
  --github TTBNetwork/webgateway \
  --from v0.1.0-preview.4 --to v0.1.0-preview.5 \
  --output /tmp/release-note.md
```

GitHub Release 创建后可以在网页上二次编辑正文；但重跑 workflow 会用自动生成的
正文覆盖它。需要长期保留的人工说明请写进 `CHANGELOG.md`。

## 7. 补发或重跑

已有 tag 但没有 Release，或 Release note/产物需要重建时，用 `workflow_dispatch`：

```bash
gh workflow run release.yml \
  --ref <branch> \
  -f tag=v0.1.0-preview.5
```

也可以在 Actions 页面选择 `Release` → `Run workflow`，填入已有 tag。
该模式只执行 `package` 与 `github-release`，不会重复推送镜像。
workflow 会 checkout 该 tag 并按 tag 内容打包；重命名 `package-release.sh` 之前的旧 tag
没有新脚本时，会自动回退到 `package-docker.sh`。

如果 workflow 不可用，手工补发：

```bash
TAG=v0.1.0-preview.5
npx --yes changelogithub-chinese@1.0.9 \
  --github TTBNetwork/webgateway --to "$TAG" --output /tmp/release-note.md

if [[ "$TAG" == *-* ]]; then
  gh release create "$TAG" --title "$TAG" --notes-file /tmp/release-note.md --prerelease
else
  gh release create "$TAG" --title "$TAG" --notes-file /tmp/release-note.md
fi

./scripts/package-release.sh --version "${TAG#v}"
gh release upload "$TAG" \
  release/webgateway-linux-amd64.tar.gz \
  release/webgateway-linux-amd64.tar.gz.sha256 \
  --clobber
```

## 8. 回滚与撤回

- **不要删除或移动已发布的 tag**，否则已下载的归档和镜像标签会对不上。
- 代码/镜像有问题：从上一个稳定 commit 发布新的 patch（例如 `v0.1.0` → `v0.1.1`）。
- 只是 Release note 有问题：直接编辑 Release 正文；下次重跑会重新生成。
- 需要撤下 Release：`gh release delete <tag>`（保留 tag），修复后重新补发。
- 数据库迁移不可回退；回滚二进制前先确认 schema 兼容，必要时从备份恢复，
  见 [deployment.md](deployment.md) 第 13.4 节。

## 9. 权限与密钥

- `release.yml` 使用仓库自带的 `GITHUB_TOKEN`：
  `contents: write`（创建 Release/上传 assets）与 `packages: write`（推送 GHCR）。
- 不需要额外的 Docker Hub 凭据；当前只发布 GHCR。
- GHCR 包默认可能是私有；部署机需要 `docker login ghcr.io`，或在包设置中改为 public。
- `changelogithub-chinese` 通过 npx 从 npm 下载并固定为 `1.0.9`；
  runner 需要能访问 npm registry 与 GitHub API。

## 10. 当前发布记录

| Tag | 类型 | GitHub Release | 说明 |
|---|---|---|---|
| `v0.1.0-preview.1` | 预览 | [Release](https://github.com/TTBNetwork/webgateway/releases/tag/v0.1.0-preview.1) | 2026-12-02 补发；首轮功能 |
| `v0.1.0-preview.2` | 预览 | [Release](https://github.com/TTBNetwork/webgateway/releases/tag/v0.1.0-preview.2) | 2026-12-02 补发；runner 构建 + 运行时 Dockerfile |
| `v0.1.0-preview.3` | 预览 | [Release](https://github.com/TTBNetwork/webgateway/releases/tag/v0.1.0-preview.3) | 2026-12-02 补发；UV、geo 范围、QPS |
| `v0.1.0-preview.4` | 预览 | [Release](https://github.com/TTBNetwork/webgateway/releases/tag/v0.1.0-preview.4) | 2026-12-02 补发；Debian 13 运行时 + 归档/sha256 |
| `v0.1.0-preview.5` | 预览 | [Release](https://github.com/TTBNetwork/webgateway/releases/tag/v0.1.0-preview.5) | 2026-12-04；面板 A-01～A-14、E-02、U-05/U-20/U-32 |

`v0.1.0-preview.4` 起 GitHub Release 附带
`webgateway-linux-amd64.tar.gz` 与 `.sha256`；更早的 preview release 只在
2026-12-02 补发了自动生成的 note，没有回填历史二进制（历史 tag 的镜像 digest 与
Actions run 仍以 GitHub Actions / GHCR 页面为准）。
