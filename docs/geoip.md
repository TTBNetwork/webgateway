# GeoIP 数据与运维

> 最后更新：2026-12-11

访问日志地理分布由 dashboard 在查询时解析，不写入访问日志表。两种数据可以组合：

| 文件 | 用途 | 许可 |
|---|---|---|
| `ip2region_v4.xdb` / `ip2region_v6.xdb` | 中国（含港澳台）省/市/ISP | [ip2region](https://github.com/lionsoul2014/ip2region)（Apache-2.0 / MIT） |
| `dbip-country-lite.mmdb`（默认）/ `dbip-city-lite.mmdb` / `GeoLite2-City.mmdb` | 非中国国家兜底、xdb 缺失时的国家 | DB-IP Lite：[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)，需保留 [db-ip.com](https://db-ip.com) 回链；GeoLite2 见 MaxMind EULA |

数据文件体积较大，**不提交仓库**。开发目录为 `data/geoip/`；生产把
`/opt/webgateway/data/geoip` 挂载到 `/opt/webgateway/assets/ipdb`。

## 1. 更新数据

```bash
# 仓库根目录；默认写入 data/geoip
scripts/update-geoip.sh                 # DB-IP country lite + ip2region v4/v6
scripts/update-geoip.sh --mmdb-only
scripts/update-geoip.sh --xdb-only
scripts/update-geoip.sh --check         # 只校验现有文件，不下载
MMDB_VARIANT=city scripts/update-geoip.sh --mmdb-only   # 需要中国城市兜底时用 city（约 125 MB）
```

脚本行为：

1. 下载到临时目录（DB-IP 自动尝试当前月及前两个月）；默认 `MMDB_VARIANT=country`
   （约 8 MB，足够非中国国家），`city` 约 125 MB；慢网络可用
   `MMDB_ARCHIVE=/path/dbip-country-lite-2026-12.mmdb.gz MMDB_MONTH=2026-12` 安装已下载文件；
2. 校验 gzip 完整性、MMDB 元数据标记与 ip2region xdb 版本头；
3. 同目录 `mv` 原子替换，保留旧文件直到替换成功；
4. 写入 `data/geoip/geoip-manifest.json`：文件、大小、SHA-256、来源 URL、版本、安装时间。

生产更新：

```bash
scripts/update-geoip.sh --mmdb-only
scp data/geoip/dbip-country-lite.mmdb root@10.240.0.1:/opt/webgateway/data/geoip/
ssh root@10.240.0.1 'cd /opt/webgateway && docker compose restart dashboard'
```

重启后 `/api/logs` 与 `/api/geo` 会返回 `geo_source`、`geo_database_date`
（以及每个数据库的实际路径）；面板地图底部和访问日志页会显示来源与日期。

## 2. 路径与环境变量

| 变量 | 说明 |
|---|---|
| `GEOIP_MMDB` | MMDB 路径；文件不存在/损坏时记录 WARN 并继续尝试默认路径 |
| `IP2REGION_XDB` | v4 xdb 路径；同样支持失败回退 |
| `IP2REGION_XDB_V6` | v6 xdb 路径 |

默认搜索顺序：`data/geoip/` → `assets/ipdb/` → `/opt/webgateway/assets/ipdb/`。
显式变量优先，但不再因为一个错误的冒号路径而静默关闭整个 GeoIP。

## 3. 内存与性能

v4 + v6 xdb 常驻约 47 MB；`country` MMDB 约 8 MB（新二进制实测 RSS 约 60–70 MB）。
**生产当前仍是 preview.17 旧二进制**：只有 `City` 类型的 reader，读 `country` 库会回退到
xdb/旧 GeoLite2，因此生产暂时使用 `dbip-city-lite.mmdb`（RSS 约 170 MB）；下次发布
2026-12-11 工作树后，把 `GEOIP_MMDB` 指向 `dbip-country-lite.mmdb` 即可降到约 60 MB。
内存紧张时可只部署 v4 xdb。
观察方式：`systemctl show webgateway-dashboard -p MemoryCurrent` 或 `docker stats`。
查询按行聚合后逐 IP 解析，不引入额外表写入。

## 4. 许可与署名

- 面板地理卡片底部在启用对应数据源时展示 ip2region / DB-IP 链接；
- 若改用 DB-IP，必须保留 `DB-IP (CC BY 4.0)` 回链（本仓库已在 GeoMap 中展示）；
- 不要把 `geolite2` 或 DB-IP 数据文件提交到 Git。
