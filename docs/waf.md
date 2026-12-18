# WAF / CC 最小试点

> 最后更新：2026-12-11；范围：站点级 IP/CIDR、User-Agent 名单与每 IP 限速。

这是可回滚的最小闭环，不是完整 WAF 平台。目标：配置能生效、误杀可控、可从访问日志审计。

## 1. 配置

配置保存在 `websites.config.waf`（JSONB），随站点保存/回滚；无新表、无迁移。

管理入口是左侧一级菜单 **「网站防护」**：

- `/protection`：所有站点列表，显示启用状态、IP/UA 规则数与 CC 摘要；
- `/protection/{id}`：单站点防护编辑页，保存时复用站点 `PUT /api/websites/{id}`，
  只改 `config.waf`，其余配置原样保留；站点控制台头部也提供入口。

权限沿用站点配置保存：admin/service 可写，view 只读。

```json
{
  "waf": {
    "enabled": true,
    "ip": {
      "mode": "deny",
      "rules": ["192.0.2.0/24", "2001:db8::/32", "203.0.113.7"]
    },
    "ua": {
      "mode": "deny",
      "rules": ["BadBot", "curl"]
    },
    "cc": {
      "limit": 60,
      "window_secs": 60,
      "status": 429
    }
  }
}
```

| 字段 | 说明 |
|---|---|
| `enabled` | 必须为 `true` 才启用；否则整段忽略 |
| `ip.mode` | `deny`（默认，命中即拒绝）或 `allow`（仅允许命中） |
| `ip.rules` | IPv4/IPv6 或 CIDR；单条 ≤64 字符，最多 100 条 |
| `ua.mode` | 同上；`allow` 时缺少 UA 也会被拒绝 |
| `ua.rules` | 不区分大小写的子串；单条 ≤256 字符，最多 100 条 |
| `cc.limit` | 每站点 + 每客户端 IP 在窗口内的请求上限；0 关闭 |
| `cc.window_secs` | 固定窗口，1–3600 秒，默认 60 |
| `cc.status` | 超限响应，403 或 429，默认 429 |

空规则段不会生效；显式 `enabled=false` 等价于关闭。

## 2. 执行顺序与响应

请求解析出站点与客户端 IP 后，在限流、静态、缓存和上游之前依次检查：

1. **IP** 名单 → 403；
2. **UA** 名单 → 403；
3. **CC** 固定窗口 → 配置的 403/429。

拒绝响应：

- 普通文本/HTML 错误页（与网关其它错误一致，不套用站点自定义错误页）；
- 响应头 `X-WebGateway-WAF: ip|ua|cc`；
- CC 额外带 `Retry-After: <window_secs>`；
- 访问日志正常落库（状态码 + 响应头），可按 `X-WebGateway-WAF` 过滤审计。

当前覆盖 HTTP/1.1、HTTP/2、HTTP/3 以及 WebSocket/CONNECT 升级；升级请求在站点解析后、
限流与上游之前执行 WAF。上游自带响应头里的 `X-WebGateway-WAF` 会被剥离，只有网关本地拒绝
才能写入该标记，避免后端伪造拦截记录。

生产由宿主机 nftables 把 80/443 DNAT 到 gateway 容器（`172.18.0.4`）。DNAT 只改目标地址，
保留源地址；实测外部请求的 `remote_addr` 是真实来源（例如 `10.240.0.3`），因此 IP 规则可直接
使用 `raw`。只有从生产宿主机自身访问 `127.0.0.1:80` 这类回环/hairpin 流量会被 Docker
伪装为 `172.18.0.1`，不能代表外部客户端。若前面还有 CDN/反代，则按
`get_request_ip`（`xForwardedFor`/`xRealIP`）或 PROXY protocol 取真实 IP。

## 3. 查看拦截情况

- **网站防护列表**：每站点显示近 24 小时 IP / UA / CC 拦截数与总计（来自
  `GET /api/waf/summary?days=1`）。
- **网站防护编辑页**：显示 24 小时汇总与最近 20 条拒绝记录（时间、状态码、原因、
  客户端 IP、请求、User-Agent）。
- **访问日志页**：新增 WAF 下拉筛选（全部 / 仅 WAF 拦截 / IP 名单 / UA 名单 / CC 限流）；
  状态列显示原因徽标；日志详情显示 WAF 原因与 User-Agent。
- **接口**：`/api/logs` 新增 `blocked=true` 与 `waf=ip|ua|cc` 过滤，每条记录返回
  `waf_reason`；`/api/waf/summary` 返回顶层 `totals` 与按 `website_id` 的计数。
- **原因含义**：`ip` = IP/CIDR 名单拒绝，`ua` = User-Agent 名单拒绝，`cc` = 每 IP 频率限速。
  当前**不包含 SQLi/XSS 等漏洞特征检测**，只区分这三类规则。

## 4. 指标

`/metrics`（默认回环）新增：

```text
webgateway_waf_blocked_ip_total
webgateway_waf_blocked_ua_total
webgateway_waf_blocked_cc_total
```

## 5. 审计与回滚

- 配置保存/回滚本身进入 `audit_logs`（已有 POST/PUT 审计），并保留站点历史版本；
- 误杀时把 `enabled` 设为 false、删除对应规则或回滚站点历史即可；网关 10 秒内同步；
- CC 计数在网关进程内，按站点保存；重启或配置变更会清零。

## 6. 验证建议

1. 在测试站点配置 `ua.deny=["BadBot"]`，用该 UA 请求应 403，响应头含 `X-WebGateway-WAF: ua`；
2. 配置 `ip.deny=["<测试出口 IP>/32"]`，请求应 403；
3. 配置 `cc.limit=2, window_secs=60`，连续第 3 个请求应 429（或 403）；
4. 查看访问日志响应头/状态码与上述 metrics；
5. 关闭 `enabled` 后请求恢复；
6. 开启 `ua.deny` 后，带 `Upgrade: websocket` 的握手与 `CONNECT` 请求同样应 403。

## 7. 非目标

完整规则引擎、JS challenge/CAPTCHA、全局配额、复杂 CC 画像、按路径/方法匹配、
规则热重载（依赖站点配置同步）。
