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

use geoip2::{City, Country, Reader};

/// DB-IP/GeoLite2 ship City and Country database types; the same file parses
/// with exactly one reader type. The dashboard only needs country data outside
/// China (city detail comes from ip2region), so a country-only DB is enough.
enum MmdbReader {
    City(Reader<'static, City<'static>>),
    Country(Reader<'static, Country<'static>>),
}

pub struct GeoIp {
    reader: Option<MmdbReader>,
    // Keeps the leaked mmdb bytes conceptually owned by this instance.
    _mmdb: Option<&'static [u8]>,
    xdb_v4: Option<Vec<u8>>,
    xdb_v6: Option<Vec<u8>>,
    mmdb_path: Option<PathBuf>,
    xdb_v4_path: Option<PathBuf>,
    xdb_v6_path: Option<PathBuf>,
}

static INSTANCE: OnceLock<Option<GeoIp>> = OnceLock::new();

/// Candidate MMDB paths, in priority order: the explicit environment
/// variable first, then the conventional development and production paths.
/// Returning every candidate lets an explicitly configured but missing or
/// corrupt file fall through to the defaults instead of silently disabling
/// geolocation.
fn mmdb_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(value) = std::env::var_os("GEOIP_MMDB").filter(|value| !value.is_empty()) {
        paths.push(PathBuf::from(value));
    }
    // Keep v1's database usable without extra setup in this monorepo, while
    // production deployments usually set GEOIP_MMDB explicitly.
    paths.extend(
        [
            // Country-only DB-IP is enough for non-China lookups and keeps the
            // dashboard RSS low; the city DB (or GeoLite2) is the fallback.
            "data/geoip/dbip-country-lite.mmdb",
            "data/geoip/dbip-city-lite.mmdb",
            "data/geoip/GeoLite2-City.mmdb",
            "assets/ipdb/dbip-country-lite.mmdb",
            "assets/ipdb/dbip-city-lite.mmdb",
            "assets/ipdb/GeoLite2-City.mmdb",
            "old_project/webgateway/dashboard/backend/assets/ipdb/GeoLite2-City.mmdb",
            "/opt/webgateway/assets/ipdb/dbip-country-lite.mmdb",
            "/opt/webgateway/assets/ipdb/dbip-city-lite.mmdb",
            "/opt/webgateway/assets/ipdb/GeoLite2-City.mmdb",
        ]
        .into_iter()
        .map(PathBuf::from),
    );
    dedupe(paths)
}

/// Candidate ip2region xdb paths for the requested IP version.
fn xdb_candidates(v6: bool) -> Vec<PathBuf> {
    let env = if v6 {
        "IP2REGION_XDB_V6"
    } else {
        "IP2REGION_XDB"
    };
    let name = if v6 {
        "ip2region_v6.xdb"
    } else {
        "ip2region_v4.xdb"
    };
    let mut paths = Vec::new();
    if let Some(value) = std::env::var_os(env).filter(|value| !value.is_empty()) {
        paths.push(PathBuf::from(value));
    }
    paths.extend(
        [
            format!("data/geoip/{name}"),
            format!("assets/ipdb/{name}"),
            format!("/opt/webgateway/assets/ipdb/{name}"),
        ]
        .into_iter()
        .map(PathBuf::from),
    );
    dedupe(paths)
}

fn dedupe(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut unique: Vec<PathBuf> = Vec::with_capacity(paths.len());
    for path in paths {
        if !unique.iter().any(|existing| existing == &path) {
            unique.push(path);
        }
    }
    unique
}

fn load_mmdb() -> Option<(MmdbReader, &'static [u8], PathBuf)> {
    if let Some(value) = std::env::var_os("GEOIP_MMDB").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(value);
        if !path.is_file() {
            tracing::warn!(
                path = %path.display(),
                "GEOIP_MMDB does not exist; falling back to the default search paths"
            );
        }
    }
    for path in mmdb_candidates() {
        if !path.is_file() {
            continue;
        }
        let data = match std::fs::read(&path) {
            Ok(data) => data,
            Err(error) => {
                tracing::warn!(path = %path.display(), error = ?error, "GEOIP_MMDB could not be read");
                continue;
            }
        };
        let leaked: &'static [u8] = Box::leak(data.into_boxed_slice());
        if let Ok(reader) = Reader::<City>::from_bytes(leaked) {
            tracing::info!(path = %path.display(), "GeoIP city mmdb database loaded");
            return Some((MmdbReader::City(reader), leaked, path));
        }
        match Reader::<Country>::from_bytes(leaked) {
            Ok(reader) => {
                tracing::info!(path = %path.display(), "GeoIP country mmdb database loaded");
                return Some((MmdbReader::Country(reader), leaked, path));
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), error = ?error, "GEOIP_MMDB is not a valid MaxMind/DB-IP database");
            }
        }
    }
    None
}

fn load_xdb(v6: bool) -> Option<(Vec<u8>, PathBuf)> {
    let env = if v6 {
        "IP2REGION_XDB_V6"
    } else {
        "IP2REGION_XDB"
    };
    if let Some(value) = std::env::var_os(env).filter(|value| !value.is_empty()) {
        let path = PathBuf::from(value);
        if !path.is_file() {
            tracing::warn!(
                path = %path.display(),
                "configured ip2region xdb does not exist; falling back to the default search paths"
            );
        }
    }
    let expected = if v6 {
        xdb_parse::IpVersion::V6
    } else {
        xdb_parse::IpVersion::V4
    };
    for path in xdb_candidates(v6) {
        if !path.is_file() {
            continue;
        }
        let data = match xdb_parse::load_file(path.clone()) {
            Ok(data) => data,
            Err(error) => {
                tracing::warn!(path = %path.display(), error = ?error, "ip2region xdb could not be read");
                continue;
            }
        };
        match xdb_parse::detect_version(&data) {
            Ok(version) if version == expected => {
                tracing::info!(path = %path.display(), "ip2region xdb loaded");
                return Some((data, path));
            }
            Ok(_) => {
                tracing::warn!(path = %path.display(), "ip2region xdb has an unexpected IP version");
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), error = ?error, "ip2region xdb is invalid");
            }
        }
    }
    None
}

fn load() -> Option<GeoIp> {
    let mmdb = load_mmdb();
    let xdb_v4 = load_xdb(false);
    let xdb_v6 = load_xdb(true);
    if mmdb.is_none() && xdb_v4.is_none() && xdb_v6.is_none() {
        tracing::warn!("no GeoIP database configured");
        return None;
    }
    let (reader, _mmdb, mmdb_path) = match mmdb {
        Some((reader, data, path)) => (Some(reader), Some(data), Some(path)),
        None => (None, None, None),
    };
    let (xdb_v4, xdb_v4_path) = match xdb_v4 {
        Some((data, path)) => (Some(data), Some(path)),
        None => (None, None),
    };
    let (xdb_v6, xdb_v6_path) = match xdb_v6 {
        Some((data, path)) => (Some(data), Some(path)),
        None => (None, None),
    };
    Some(GeoIp {
        reader,
        _mmdb,
        xdb_v4,
        xdb_v6,
        mmdb_path,
        xdb_v4_path,
        xdb_v6_path,
    })
}

fn instance() -> Option<&'static GeoIp> {
    INSTANCE.get_or_init(load).as_ref()
}

/// Public description of the loaded geolocation data. The API surfaces it so
/// operators can tell which provider is in use and how old the data is without
/// reading server logs.
#[derive(Debug, Clone, serde::Serialize)]
pub struct GeoStatus {
    pub configured: bool,
    pub source: Option<String>,
    pub database_date: Option<String>,
    pub mmdb: Option<String>,
    pub xdb_v4: Option<String>,
    pub xdb_v6: Option<String>,
}

/// Report the loaded provider mix plus the newest database modification date
/// (UTC, YYYY-MM-DD). Always serializable, including when nothing is loaded.
pub fn status() -> GeoStatus {
    let Some(geo) = instance() else {
        return GeoStatus {
            configured: false,
            source: None,
            database_date: None,
            mmdb: None,
            xdb_v4: None,
            xdb_v6: None,
        };
    };
    let has_ip2region = geo.xdb_v4.is_some() || geo.xdb_v6.is_some();
    let has_mmdb = geo.reader.is_some();
    let source = match (has_ip2region, has_mmdb) {
        (true, true) => Some("ip2region+mmdb".to_string()),
        (true, false) => Some("ip2region".to_string()),
        (false, true) => Some("mmdb".to_string()),
        (false, false) => None,
    };
    let database_date = [
        geo.mmdb_path.as_ref(),
        geo.xdb_v4_path.as_ref(),
        geo.xdb_v6_path.as_ref(),
    ]
    .into_iter()
    .flatten()
    .filter_map(|path| std::fs::metadata(path).ok()?.modified().ok())
    .max()
    .and_then(|modified| {
        let timestamp = jiff::Timestamp::try_from(modified).ok()?;
        Some(timestamp.strftime("%Y-%m-%d").to_string())
    });
    GeoStatus {
        configured: true,
        source,
        database_date,
        mmdb: geo
            .mmdb_path
            .as_ref()
            .map(|path| path.display().to_string()),
        xdb_v4: geo
            .xdb_v4_path
            .as_ref()
            .map(|path| path.display().to_string()),
        xdb_v6: geo
            .xdb_v6_path
            .as_ref()
            .map(|path| path.display().to_string()),
    }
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
        match self.reader.as_ref()? {
            MmdbReader::City(reader) => {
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
            MmdbReader::Country(reader) => {
                let result = reader.lookup(ip).ok()?;
                let country_record = result.country.as_ref();
                let country = country_record
                    .and_then(|country| country.iso_code)?
                    .to_string();
                let country_name = country_record
                    .and_then(|country| country.names.as_ref())
                    .and_then(|names| names.get("zh-CN").or_else(|| names.get("en")))
                    .map(str::to_string);
                Some(Region {
                    country,
                    country_name,
                    province: None,
                    city: None,
                    isp: None,
                })
            }
        }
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
    use geoip2::{City, Country, Reader};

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

    // Optional integration coverage: the data files are deliberately not
    // committed, so these tests skip when the operator has not installed them.
    // CI installs nothing and remains green; a release host that mounts the
    // databases still verifies the real parser output.
    fn data_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/geoip")
    }

    #[test]
    fn real_xdb_resolves_china_and_foreign_addresses() {
        let path = data_dir().join("ip2region_v4.xdb");
        if !path.is_file() {
            eprintln!("skipping: {} is not installed", path.display());
            return;
        }
        let data = xdb_parse::load_file(path).expect("read ip2region v4 xdb");
        let raw = xdb_parse::search_ip(
            "114.114.114.114".parse::<std::net::IpAddr>().unwrap(),
            &data,
        )
        .expect("look up a Chinese public address");
        let region = parse_xdb_region(raw).expect("parse Chinese xdb row");
        assert_eq!(region.country, "CN", "raw row: {raw}");
        assert!(
            region.province.is_some() || region.city.is_some(),
            "China should include province/city detail: {raw}"
        );

        let raw = xdb_parse::search_ip("8.8.8.8".parse::<std::net::IpAddr>().unwrap(), &data)
            .expect("look up a public foreign address");
        let region = parse_xdb_region(raw).expect("parse foreign xdb row");
        assert_eq!(region.country.len(), 2, "raw row: {raw}");
    }

    #[test]
    fn real_mmdb_resolves_a_country() {
        let dir = data_dir();
        let path = [
            "dbip-country-lite.mmdb",
            "dbip-city-lite.mmdb",
            "GeoLite2-City.mmdb",
        ]
        .into_iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file());
        let Some(path) = path else {
            eprintln!("skipping: no MMDB installed under {}", dir.display());
            return;
        };
        let data: &'static [u8] =
            Box::leak(std::fs::read(&path).expect("read mmdb").into_boxed_slice());
        // The same file parses as either a City or a Country database.
        let city = Reader::<City>::from_bytes(data).ok();
        let country = Reader::<Country>::from_bytes(data).ok();
        // Some free editions omit individual anycast ranges; accept any of the
        // well-known public resolvers as proof that country lookup works.
        let resolved = ["8.8.8.8", "1.1.1.1", "114.114.114.114"]
            .into_iter()
            .any(|ip| {
                let ip = ip.parse::<std::net::IpAddr>().unwrap();
                let city_hit = city
                    .as_ref()
                    .and_then(|reader| reader.lookup(ip).ok())
                    .is_some_and(|result| {
                        result
                            .country
                            .as_ref()
                            .and_then(|country| country.iso_code)
                            .is_some()
                    });
                let country_hit = country
                    .as_ref()
                    .and_then(|reader| reader.lookup(ip).ok())
                    .is_some_and(|result| {
                        result
                            .country
                            .as_ref()
                            .and_then(|country| country.iso_code)
                            .is_some()
                    });
                city_hit || country_hit
            });
        assert!(
            resolved,
            "MMDB should resolve a country for a public address"
        );
    }
}
