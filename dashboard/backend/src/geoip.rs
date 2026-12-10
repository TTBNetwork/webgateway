//! Optional MaxMind GeoLite2 lookup for the dashboard access map.
//!
//! The database is intentionally not bundled with the repository (MaxMind
//! licence). Set `GEOIP_MMDB` to a GeoLite2-City.mmdb file on the host. For
//! development it also auto-discovers `data/geoip`, `assets/ipdb`, the v1
//! checkout under `old_project`, and the production `/opt/webgateway` path.
//! When the file is absent the API reports `configured: false` and the UI
//! explains how to enable it instead of failing requests.

use std::{net::IpAddr, path::PathBuf, sync::OnceLock};

use geoip2::{City, Reader};

pub struct GeoIp {
    reader: Reader<'static, City<'static>>,
    // Keeps the leaked database bytes conceptually owned by this instance.
    _data: &'static [u8],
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
        "assets/ipdb/GeoLite2-City.mmdb",
        "old_project/webgateway/dashboard/backend/assets/ipdb/GeoLite2-City.mmdb",
        "/opt/webgateway/assets/ipdb/GeoLite2-City.mmdb",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|candidate| candidate.is_file())
}

fn load() -> Option<GeoIp> {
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
            tracing::warn!(path = %path.display(), error = ?error, "GEOIP_MMDB is not a valid MaxMind database");
            return None;
        }
    };
    tracing::info!(path = %path.display(), "GeoIP database loaded");
    Some(GeoIp {
        reader,
        _data: leaked,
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
/// Log rows also use the localized country/city fields.
#[derive(Debug, Clone)]
pub struct Region {
    pub country: String,
    pub country_name: Option<String>,
    pub province: Option<String>,
    pub city: Option<String>,
}

pub fn lookup_region(ip: IpAddr) -> Option<Region> {
    let geo = instance()?;
    let result = geo.reader.lookup(ip).ok()?;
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
    })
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
    use super::china_province;

    #[test]
    fn maps_china_subdivision_codes_to_echarts_names() {
        assert_eq!(china_province("GD"), Some("广东"));
        assert_eq!(china_province("BJ"), Some("北京"));
        assert_eq!(china_province("XJ"), Some("新疆"));
        assert_eq!(china_province("ZZ"), None);
    }
}
