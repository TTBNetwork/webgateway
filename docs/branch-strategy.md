# 分支模型与合并策略

> 更新：2026-12-10；对应 issue U-33。目标是让 master 保持可发布，feature 分支短期存在，
> 合并后立即清理，不让分支堆叠重新出现。

## 1. 分支角色

| 分支/引用 | 角色 | 规则 |
|---|---|---|
| `master` | 唯一集成分支、生产发布基线 | 只接受经过验证的 squash merge/发布文档提交 |
| `v1` | 旧原型，冻结 | 不再接收新功能；需要查历史时保留 |
| `feat/...` / `fix/...` | 短期功能分支 | 从当前 master 创建，合并后删除 |
| `archive/<branch>` | 被替代但未形成祖先关系的分支快照 | 只打 tag，不保留活动分支 |
| `v0.1.0-preview.N` | 发布 tag | 指向已部署的 master 文档提交，不改写 |

## 2. 工作流

1. 从最新 master 创建分支：
   `git switch master && git pull --ff-only && git switch -c feat/<scope>-<topic>`
2. 一个分支只做一件事；不要把多个功能串成“分支栈”。有依赖时先合并底层 PR，
   上层分支再 rebase 到新 master。
3. 提交前在分支上执行：
   - `cargo fmt --all -- --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace`（需要数据库的集成测试按现有 CI/本地流程）
   - `cd dashboard/frontend && pnpm format:check && pnpm lint:check && pnpm type-check && pnpm build`
4. 推送后开 PR；PR 描述包含行为变化、测试命令、部署/配置影响。
5. **使用 squash merge 进入 master**，保持 master 线性、一个 PR 一个提交；
   不创建 feature 合并提交，不把中间 WIP 提交带进主线。
6. 合并后删除远端与本地分支：
   `git push origin --delete <branch> && git branch -d <branch>`
7. 分支生命周期目标 ≤ 7 天；超过一周仍未合并的 PR 必须 rebase 或关闭。

## 3. 已替代分支的归档

有些分支的内容已经通过 cherry-pick/squash 进入 master，但 Git 祖先关系不成立
（典型是 PR squash 合并）。此时不要强推 master 或做无意义的 `-s ours` 合并：

1. 确认内容已落地：`git diff --stat <branch> <landed-commit>` 为空，或逐文件核对。
2. 在分支 tip 打归档 tag：
   `git tag -a archive/<branch> <sha> -m "superseded by <landed-commit>"`
3. 推送 tag：`git push origin archive/<branch>`。
4. 删除远端/本地分支。需要恢复时：
   `git switch -c <new-branch> archive/<branch>`。

## 4. 审计命令

提交前/发布前运行：

```bash
scripts/branch-audit.sh
```

输出中 `merged` 且 `ahead=0` 的分支可删除；`unmerged` 需要确认内容是否已落地，
未落地则 rebase 后继续 PR，已落地则按第 3 节打 `archive/` tag 后删除。

当前应只剩 `master` 与 `v1`，没有活动 feature 分支。

## 5. 本轮收敛结果（2026-12-10）

本轮清理前有 9 个本地 feature 分支、6 个远端分支（其中 map 分支远端已提前不存在）。
处理结果：

| 分支 | 处理前状态 | 处理 |
|---|---|---|
| `feat/dashboard-map-qps-site` | 1 commit ahead；内容已由 `1bfe02d` squash 落地 | 打 `archive/feat/dashboard-map-qps-site`（tip `50f3c53`），删除本地；远端已不存在 |
| `feat/dashboard-pagination-ci-db` | 0 ahead（已含于 master） | 删除本地/远端 |
| `feat/gateway-cache-persist` | 0 ahead；仅本地 | 删除本地 |
| `feat/gateway-cross-node-health` | 0 ahead；仅本地 | 删除本地 |
| `feat/gateway-h3-cache` | 0 ahead | 删除本地/远端 |
| `feat/gateway-h3-grpc-trailers` | 0 ahead；仅本地 | 删除本地 |
| `feat/gateway-h3-request-streaming` | 0 ahead | 删除本地/远端 |
| `feat/gateway-upstream-native-roots` | 0 ahead；仅本地 | 删除本地 |
| `feat/panel-issues` | 0 ahead | 删除本地/远端 |
| `feat/ui-rewrite-v1-safeline` | 0 ahead | 删除本地/远端 |

保留：`master`、`v1`、发布 tag、`archive/feat/dashboard-map-qps-site`。
U-33 视为已收敛；后续按本文件执行，不再保留长期 feature 分支。
