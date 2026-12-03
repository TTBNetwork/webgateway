# Context Summary — 2026-12-03T17:39:09Z

## 任务
- 用户要求继续完成剩余 5 项，并在每项完成后汇报；不要发 Release（不能打 tag/发版）。
- 本文件对应第 1 项：缓存持久化 + stale-while-revalidate。

## 完成（分支 feat/gateway-cache-persist，基于 a81b124）
- `cache.rs`：
  - `CacheLookup { response, stale }`；`get/get_at` 返回 stale 标记，stale 窗口过后才删除。
  - `CacheConfig.stale_while_revalidate_secs`（JSON 名 `stale_while_revalidate`）。
  - `insert` 增加 stale duration；Entry 增加 `stale_expires`。
  - JSON 快照：base64 body/header/vary；`save_to_path` 原子写、0600；`load_from_path` 丢弃过期条目；
    快照版本 1。
  - 新增 `cache_stale_hits_total` 指标。
- `proxy.rs`：stale 命中立即返回旧响应，并 `spawn_cache_refresh` 后台回源；按 cache key single-flight，
  失败保留 stale；h1/h2/h3 共用；refresh 请求剥离条件头、重新应用站点 headers，重新 insert。
- `state.rs`/`main.rs`/`config.rs`：`cache_persist_path` / `cache_persist_interval_secs`，
  周期保存 + 优雅停机保存；**在首次配置同步之后加载快照**（apply_config 会清空 cache）。
- `config.example.toml`、`docs/gateway.md`、`docs/issue-tracker.md`、`docs/deployment.md`、`CHANGELOG.md` 已更新。

## 验证
- `cargo fmt --check`、clippy `-D warnings`、gateway 65 tests、workspace check 通过。
- beta 库 + 本地 upstream（缓存 TTL=1s、stale=30s）：
  - 首次 MISS cache-2；立即 HIT cache-2 age=0；2.5s 后 HIT cache-2 age=2（stale），后台回源 cache-3；
  - 1.5s 后 HIT cache-3 age=1，并再次触发后台刷新 cache-4。
- 持久化：快照 `.work/tmp/wg-cache-e2e.json` 权限 600、473/474 bytes；重启日志
  `loaded the persistent cache snapshot restored=1`；GET 返回 HIT cache-14 age=17。
- 注意：bwrap 每个 bash 调用有独立 /tmp，快照路径必须放工作区，不能用 /tmp 做跨命令验证。
- 测试站点/访问日志/统计/gateway 行/快照已清理。

## 下一项
- 上游 TLS native roots（第 2 项）。