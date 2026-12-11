# 浏览器 smoke 测试

> 最后更新：2026-12-11

仓库提供 `scripts/smoke-browser.mjs`，用真实 Chrome 登录面板并走一遍主要页面：

1. TOTP 登录（`#username` + `#code`）；
2. 概览页卡片；
3. 站点列表（`/api/websites` 至少返回一个站点）；
4. 第一个站点的控制台三视图（配置/文件/历史）；
5. 文件管理面包屑（新版面板；旧面板用 `SMOKE_EXPECT_NEW_PANEL=0` 跳过）；
6. 访问日志筛选区；
7. 设置页。

每一步截图写入 `.work/smoke/<UTC>/<step>.png`；出现未捕获页面错误、console error
或缺失选择器时退出码为 1。

## 1. 依赖

脚本不把 `puppeteer-core` 提交为前端依赖（避免 CI 为浏览器 smoke 下载 Chrome）：

- `puppeteer-core`：本机任意 `node_modules`，用 `PUPPETEER_DIR` 指过去；
- Chrome/Chromium：用 `CHROME_PATH` 指向可执行文件。

```bash
export PUPPETEER_DIR=/path/to/node_modules
export CHROME_PATH=/path/to/chrome
node --check scripts/smoke-browser.mjs
```

## 2. 环境变量

| 变量 | 说明 |
|---|---|
| `SMOKE_BASE_URL` | 面板地址，例如 `http://192.168.2.8:3000` |
| `SMOKE_TOTP_SECRET` | 登录用户的 base32 TOTP secret（必填） |
| `SMOKE_USERNAME` | 用户名，默认 `admin` |
| `SMOKE_TIMEOUT_MS` | 单步等待，默认 20000 |
| `SMOKE_EXPECT_NEW_PANEL` | `0` 时跳过 2026-12-11 新增的文件管理断言 |
| `PUPPETEER_DIR` / `CHROME_PATH` | 依赖与浏览器路径 |

不要打印/提交 TOTP secret。测试环境可用
`ssh root@192.168.2.8 /opt/webgateway/bin/webgateway-mnt admin-totp` 或
`/etc/webgateway/dashboard.env` 中的 `DASHBOARD_ADMIN_TOTP_SECRET`（仅当数据库里的
用户 secret 与之匹配时）。

## 3. 运行

只读（生产/测试均可）：

```bash
SMOKE_BASE_URL=http://10.240.0.1:3000 \
SMOKE_EXPECT_NEW_PANEL=0 \
SMOKE_TOTP_SECRET="$(cat /secure/path/prod-totp)" \
node scripts/smoke-browser.mjs
```

新版面板（测试环境）：

```bash
SMOKE_BASE_URL=http://192.168.2.8:3000 \
SMOKE_TOTP_SECRET="$(cat /secure/path/test-totp)" \
node scripts/smoke-browser.mjs
```

## 4. 与 CI 的关系

当前 smoke 是本地/发布前手动步骤（P1-10 仍未完成 CI 固化）。若要放进 CI，需要：

- 在 job 中安装 `puppeteer-core` 与 Chrome；
- 提供一次性测试库与管理员 TOTP secret；
- 只对测试环境执行写操作，生产只做只读 smoke。

## 5. 已执行的基线（2026-12-11）

- 生产 `10.240.0.1:3000`：只读 smoke 通过（旧面板，`SMOKE_EXPECT_NEW_PANEL=0`）。
- 测试 `192.168.2.8:3000`：新版面板 smoke 通过（含文件管理面包屑）。
