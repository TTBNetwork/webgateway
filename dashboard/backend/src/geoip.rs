//! Optional GeoIP lookup for the dashboard access map and access logs.
//!
//! Two providers are supported and can be combined:
//!
//! * `ip2region` v3 `xdb` (preferred): detailed Chinese province/city/ISP,
//!   coarse country for the rest of the world. The data files are Apache/MIT
//!   licensed and are not bundled with the repository.
//! * MaxMind/GeoLite2 or DB-IP `mmdb`: used as the country-level fallback for
//!   non-China addresses and as the only provider when no xdb file exists.
//!
//! Set `IP2REGION_XDB` / `IP2REGION_XDB_V6` and `GEOIP_MMDB`, or put the
//! files under `data/geoip` (development) / `/opt/webgateway/assets/ipdb`
//! (production). When no database is present the API reports
//! `geo_configured: false` and the UI explains how to enable it.

use std::{net::IpAddr, path::PathBuf, sync::OnceLock};

use geoip2::{City, Reader};

pub struct GeoIp {
    reader: Option<Reader<'static, City<'static>>>,
    // Keeps the leaked mmdb bytes conceptually owned by this instance.
    _mmdb: Option<&'static [u8]>,
    xdb_v4: Option<Vec<u8>>,
    xdb_v6: Option<Vec<u8>>,
}

static INSTANCE: OnceLock<Option<GeoIp>> = OnceLock::new();

fn database_path() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("GEOIP_MMDB").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(value));
    }
    // Keep v1's database usable without extra setup in this monorepo, while
    // production deployments should still set GEOIP_MMDB explicitly.
    [
        "data/geoip/GeoLite2-City.mmdb",
        "data/geoip/dbip-city-lite.mmdb",
        "assets/ipdb/GeoLite2-City.mmdb",
        "assets/ipdb/dbip-city-lite.mmdb",
        "old_project/webgateway/dashboard/backend/assets/ipdb/GeoLite2-City.mmdb",
        "/opt/webgateway/assets/ipdb/GeoLite2-City.mmdb",
        "/opt/webgateway/assets/ipdb/dbip-city-lite.mmdb",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|candidate| candidate.is_file())
}

fn xdb_path(v6: bool) -> Option<PathBuf> {
    let env = if v6 {
        "IP2REGION_XDB_V6"
    } else {
        "IP2REGION_XDB"
    };
    if let Some(value) = std::env::var_os(env).filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(value));
    }
    let name = if v6 {
        "ip2region_v6.xdb"
    } else {
        "ip2region_v4.xdb"
    };
    [
        format!("data/geoip/{name}"),
        format!("assets/ipdb/{name}"),
        format!("/opt/webgateway/assets/ipdb/{name}"),
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|candidate| candidate.is_file())
}

fn load_mmdb() -> Option<(Reader<'static, City<'static>>, &'static [u8])> {
    let path = database_path()?;
    let data = match std::fs::read(&path) {
        Ok(data) => data,
        Err(error) => {
            tracing::warn!(path = %path.display(), error = ?error, "GEOIP_MMDB could not be read");
            return None;
        }
    };
    let leaked: &'static [u8] = Box::leak(data.into_boxed_slice());
    let reader = match Reader::<City>::from_bytes(leaked) {
        Ok(reader) => reader,
        Err(error) => {
            tracing::warn!(path = %path.display(), error = ?error, "GEOIP_MMDB is not a valid MaxMind/DB-IP database");
            return None;
        }
    };
    tracing::info!(path = %path.display(), "GeoIP mmdb database loaded");
    Some((reader, leaked))
}

fn load_xdb(v6: bool) -> Option<Vec<u8>> {
    let path = xdb_path(v6)?;
    let data = match xdb_parse::load_file(path.clone()) {
        Ok(data) => data,
        Err(error) => {
            tracing::warn!(path = %path.display(), error = ?error, "ip2region xdb could not be read");
            return None;
        }
    };
    let expected = if v6 {
        xdb_parse::IpVersion::V6
    } else {
        xdb_parse::IpVersion::V4
    };
    match xdb_parse::detect_version(&data) {
        Ok(version) if version == expected => {
            tracing::info!(path = %path.display(), "ip2region xdb loaded");
            Some(data)
        }
        Ok(_) => {
            tracing::warn!(path = %path.display(), "ip2region xdb has an unexpected IP version");
            None
        }
        Err(error) => {
            tracing::warn!(path = %path.display(), error = ?error, "ip2region xdb is invalid");
            None
        }
    }
}

fn load() -> Option<GeoIp> {
    let mmdb = load_mmdb();
    let xdb_v4 = load_xdb(false);
    let xdb_v6 = load_xdb(true);
    if mmdb.is_none() && xdb_v4.is_none() && xdb_v6.is_none() {
        tracing::warn!("no GeoIP database configured");
        return None;
    }
    let (reader, _mmdb) = match mmdb {
        Some((reader, data)) => (Some(reader), Some(data)),
        None => (None, None),
    };
    Some(GeoIp {
        reader,
        _mmdb,
        xdb_v4,
        xdb_v6,
    })
}

fn instance() -> Option<&'static GeoIp> {
    INSTANCE.get_or_init(load).as_ref()
}

pub fn configured() -> bool {
    instance().is_some()
}

/// Country plus (for China) the first-level province name used by the
/// ECharts China map. Hong Kong, Macao and Taiwan are surfaced as their own
/// map regions even though MaxMind stores them as separate country codes.
/// Log rows also use the localized country/city/ISP fields.
#[derive(Debug, Clone)]
pub struct Region {
    pub country: String,
    pub country_name: Option<String>,
    pub province: Option<String>,
    pub city: Option<String>,
    pub isp: Option<String>,
}

pub fn lookup_region(ip: IpAddr) -> Option<Region> {
    let geo = instance()?;
    if let Some(region) = geo.lookup_xdb(ip) {
        // China (including HK/MO/TW) gets city-level detail from ip2region.
        // For the rest of the world only the country is returned: the city
        // fields in the free data sets are intentionally treated as coarse.
        if matches!(region.country.as_str(), "CN" | "HK" | "MO" | "TW") {
            return Some(region);
        }
        if let Some(mut mmdb) = geo.lookup_mmdb(ip) {
            mmdb.country_name = mmdb.country_name.or(region.country_name);
            return Some(Region {
                province: None,
                city: None,
                isp: None,
                ..mmdb
            });
        }
        return Some(Region {
            province: None,
            city: None,
            isp: None,
            ..region
        });
    }
    geo.lookup_mmdb(ip)
}

impl GeoIp {
    fn lookup_xdb(&self, ip: IpAddr) -> Option<Region> {
        let data = if ip.is_ipv4() {
            self.xdb_v4.as_deref()
        } else {
            self.xdb_v6.as_deref()
        }?;
        let raw = xdb_parse::search_ip(ip, data).ok()?;
        parse_xdb_region(raw)
    }

    fn lookup_mmdb(&self, ip: IpAddr) -> Option<Region> {
        let reader = self.reader.as_ref()?;
        let result = reader.lookup(ip).ok()?;
        let country_record = result.country.as_ref();
        let country = country_record
            .and_then(|country| country.iso_code)?
            .to_string();
        let country_name = country_record
            .and_then(|country| country.names.as_ref())
            .and_then(|names| names.get("zh-CN").or_else(|| names.get("en")))
            .map(str::to_string);
        let province = match country.as_str() {
            "CN" => result
                .subdivisions
                .as_ref()?
                .iter()
                .find_map(|subdivision| subdivision.iso_code.and_then(china_province))
                .map(str::to_string),
            "HK" => Some("香港".to_string()),
            "MO" => Some("澳门".to_string()),
            "TW" => Some("台湾".to_string()),
            _ => None,
        };
        let city = result
            .city
            .as_ref()
            .and_then(|city| city.names.as_ref())
            .and_then(|names| names.get("zh-CN").or_else(|| names.get("en")))
            .map(str::to_string);
        Some(Region {
            country,
            country_name,
            province,
            city,
            isp: None,
        })
    }
}

/// Parse the ip2region line format
/// `Country|Province|City|ISP|ISO-3166-1-alpha2`.
fn parse_xdb_region(raw: &str) -> Option<Region> {
    let mut parts = raw.split('|');
    let country_name = parts.next()?.trim();
    let province = parts.next()?.trim();
    let city = parts.next()?.trim();
    let isp = parts.next()?.trim();
    let country = parts.next()?.trim().to_ascii_uppercase();
    if country.len() != 2 || !country.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return None;
    }
    let detail = matches!(country.as_str(), "CN" | "HK" | "MO" | "TW");
    let country_name = if country == "CN" {
        Some("中国".to_string())
    } else if country_name.is_empty() {
        None
    } else {
        Some(country_name.to_string())
    };
    let province = if detail && !province.is_empty() && province != "0" {
        Some(short_china_province(province))
    } else {
        None
    };
    let city = if detail && !city.is_empty() && city != "0" {
        Some(short_china_city(city))
    } else {
        None
    };
    let isp = if detail && !isp.is_empty() && isp != "0" {
        Some(isp.to_string())
    } else {
        None
    };
    Some(Region {
        country,
        country_name,
        province,
        city,
        isp,
    })
}

fn short_china_province(name: &str) -> String {
    for suffix in [
        "壮族自治区",
        "回族自治区",
        "维吾尔自治区",
        "特别行政区",
        "自治区",
        "省",
        "市",
    ] {
        if let Some(value) = name.strip_suffix(suffix) {
            return value.to_string();
        }
    }
    name.to_string()
}

fn short_china_city(name: &str) -> String {
    name.strip_suffix('市').unwrap_or(name).to_string()
}

/// GeoLite2 returns ISO 3166-2:CN codes (for example GD); ECharts' China
/// map uses the short Chinese province names.
fn china_province(code: &str) -> Option<&'static str> {
    Some(match code {
        "BJ" => "北京",
        "SH" => "上海",
        "TJ" => "天津",
        "CQ" => "重庆",
        "HE" => "河北",
        "SX" => "山西",
        "NM" => "内蒙古",
        "LN" => "辽宁",
        "JL" => "吉林",
        "HL" => "黑龙江",
        "JS" => "江苏",
        "ZJ" => "浙江",
        "AH" => "安徽",
        "FJ" => "福建",
        "JX" => "江西",
        "SD" => "山东",
        "HA" => "河南",
        "HB" => "湖北",
        "HN" => "湖南",
        "GD" => "广东",
        "GX" => "广西",
        "HI" => "海南",
        "SC" => "四川",
        "GZ" => "贵州",
        "YN" => "云南",
        "XZ" => "西藏",
        "SN" => "陕西",
        "GS" => "甘肃",
        "QH" => "青海",
        "NX" => "宁夏",
        "XJ" => "新疆",
        "TW" => "台湾",
        "HK" => "香港",
        "MO" => "澳门",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{china_province, parse_xdb_region, short_china_city, short_china_province};

    #[test]
    fn maps_china_subdivision_codes_to_echarts_names() {
        assert_eq!(china_province("GD"), Some("广东"));
        assert_eq!(china_province("BJ"), Some("北京"));
        assert_eq!(china_province("XJ"), Some("新疆"));
        assert_eq!(china_province("ZZ"), None);
    }

    #[test]
    fn parses_city_level_china_xdb_rows() {
        let region = parse_xdb_region("中国|广东省|深圳市|电信|CN").unwrap();
        assert_eq!(region.country, "CN");
        assert_eq!(region.country_name.as_deref(), Some("中国"));
        assert_eq!(region.province.as_deref(), Some("广东"));
        assert_eq!(region.city.as_deref(), Some("深圳"));
        assert_eq!(region.isp.as_deref(), Some("电信"));
    }

    #[test]
    fn keeps_foreign_xdb_rows_country_only() {
        let region = parse_xdb_region("Japan|Aichi|Nagoya|KDDI CORPORATION|JP").unwrap();
        assert_eq!(region.country, "JP");
        assert_eq!(region.country_name.as_deref(), Some("Japan"));
        assert_eq!(region.province, None);
        assert_eq!(region.city, None);
        assert_eq!(region.isp, None);
        assert!(parse_xdb_region("0|0|Reserved|Reserved|Reserved").is_none());
    }

    #[test]
    fn shortens_china_admin_names_for_the_map() {
        assert_eq!(short_china_province("广东省"), "广东");
        assert_eq!(short_china_province("广西壮族自治区"), "广西");
        assert_eq!(short_china_province("新疆维吾尔自治区"), "新疆");
        assert_eq!(short_china_province("香港特别行政区"), "香港");
        assert_eq!(short_china_city("深圳市"), "深圳");
        assert_eq!(short_china_city("北京市"), "北京");
    }
}
