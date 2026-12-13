# 文档索引

| 文档 | 说明 |
|---|---|
| [deployment.md](deployment.md) | 生产部署：systemd、Docker/Compose、TLS、升级与回滚 |
| [release.md](release.md) | 发布流程：版本/tag、检查清单、GitHub Release、镜像标签 |
| [database.md](database.md) | 数据库 schema、迁移、统计聚合与保留期 |
| [gateway.md](gateway.md) | 网关生命周期、路由、协议、缓存、限流、指标 |
| [geoip.md](geoip.md) | GeoIP 数据源、更新脚本、回退、内存与许可 |
| [waf.md](waf.md) | 站点级 WAF/CC 试点：IP/UA 名单、每 IP 限速、审计与回滚 |
| [smoke-testing.md](smoke-testing.md) | 浏览器 smoke：TOTP 登录、控制台、日志、截图 |
| [certificates.md](certificates.md) | 证书上传、ACME 签发、DNS provider 与 acmex 补丁 |
| [e2e-realtime.md](e2e-realtime.md) | Nezha gRPC / MCSManager WebSocket 联调记录 |
| [features.md](features.md) | 新增 Features 规划：静态托管/Worker、WAF/CC/CVE、媒体转发与现状对照 |
| [issue-summary.md](issue-summary.md) | 当前问题汇总：面板/错误页 15 条、既有技术债、优先级与批次 |
| [issue-tracker.md](issue-tracker.md) | 功能清单、已知限制、Bug 与风险（维护者 backlog） |
| [reference/v1-implementation.md](reference/v1-implementation.md) | v1 实现总结，重写时的参考 |
| [archive/](archive/) | 历史快照，仅作归档，不代表当前状态 |

维护者约定：

- 修改代码后更新根目录 [CHANGELOG.md](../CHANGELOG.md)。
- 发布前按 [release.md](release.md) 的检查清单执行。
- 归档文档不要当作现状；当前状态以 [issue-tracker.md](issue-tracker.md) 和源码为准。
