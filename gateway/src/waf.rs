//! Minimal site-level WAF/CC pilot.
//!
//! Rules live in `websites.config.waf` and are intentionally small:
//!
//! * `ip`: CIDR allow/deny list applied to the resolved client IP;
//! * `ua`: case-insensitive substring allow/deny list for User-Agent;
//! * `cc`: per-site, per-client-IP fixed-window request limit (403/429).
//!
//! There is no full rule engine, JS challenge, CAPTCHA or global quota. Every
//! rejection is logged as a normal access-log response (with
//! `X-WebGateway-WAF`), so operators can audit and roll back by editing the
//! site configuration.

use std::{collections::HashMap, net::IpAddr, sync::Mutex, time::Instant};

use serde::Deserialize;

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RuleMode {
    #[default]
    Deny,
    Allow,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RuleSet {
    #[serde(default)]
    pub mode: RuleMode,
    #[serde(default)]
    pub rules: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CcConfig {
    pub limit: u32,
    #[serde(default = "default_window")]
    pub window_secs: u64,
    #[serde(default = "default_status")]
    pub status: u16,
}

fn default_window() -> u64 {
    60
}

fn default_status() -> u16 {
    429
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct WafConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub ip: RuleSet,
    #[serde(default)]
    pub ua: RuleSet,
    #[serde(default)]
    pub cc: Option<CcConfig>,
}

#[derive(Debug, Clone, Copy)]
pub struct WafDecision {
    pub status: u16,
    pub reason: &'static str,
    pub retry_after: Option<u64>,
}

#[derive(Debug)]
pub struct Waf {
    ip: Option<IpRules>,
    ua: Option<UaRules>,
    cc: Option<CcConfig>,
    cc_state: CcState,
}

impl Waf {
    /// Build the runtime rules. An enabled section with no usable rules is
    /// ignored, so an empty config does not add per-request overhead.
    pub fn parse(config: WafConfig) -> Option<Self> {
        if !config.enabled {
            return None;
        }
        let ip_rules: Vec<Cidr> = config
            .ip
            .rules
            .iter()
            .filter_map(|raw| match Cidr::parse(raw) {
                Some(rule) => Some(rule),
                None => {
                    tracing::warn!(rule = %raw, "ignoring invalid WAF IP/CIDR rule");
                    None
                }
            })
            .collect();
        let ip = (!ip_rules.is_empty()).then_some(IpRules {
            mode: config.ip.mode,
            rules: ip_rules,
        });

        let ua_rules: Vec<String> = config
            .ua
            .rules
            .iter()
            .map(|rule| rule.trim().to_ascii_lowercase())
            .filter(|rule| !rule.is_empty())
            .collect();
        let ua = (!ua_rules.is_empty()).then_some(UaRules {
            mode: config.ua.mode,
            patterns: ua_rules,
        });

        let cc = config
            .cc
            .filter(|cc| cc.limit > 0 && cc.window_secs > 0)
            .map(|mut cc| {
                if cc.status != 403 {
                    cc.status = 429;
                }
                cc
            });

        if ip.is_none() && ua.is_none() && cc.is_none() {
            return None;
        }
        Some(Self {
            ip,
            ua,
            cc,
            cc_state: CcState::default(),
        })
    }

    pub fn check(&self, client_ip: IpAddr, user_agent: Option<&str>) -> Option<WafDecision> {
        if let Some(rules) = &self.ip
            && rules.blocks(client_ip)
        {
            return Some(WafDecision {
                status: 403,
                reason: "ip",
                retry_after: None,
            });
        }
        if let Some(rules) = &self.ua
            && rules.blocks(user_agent)
        {
            return Some(WafDecision {
                status: 403,
                reason: "ua",
                retry_after: None,
            });
        }
        if let Some(config) = &self.cc
            && !self.cc_state.allow(client_ip, config)
        {
            return Some(WafDecision {
                status: config.status,
                reason: "cc",
                retry_after: Some(config.window_secs),
            });
        }
        None
    }
}

#[derive(Debug)]
struct IpRules {
    mode: RuleMode,
    rules: Vec<Cidr>,
}

impl IpRules {
    fn blocks(&self, ip: IpAddr) -> bool {
        let matched = self.rules.iter().any(|rule| rule.contains(ip));
        match self.mode {
            RuleMode::Deny => matched,
            RuleMode::Allow => !matched,
        }
    }
}

#[derive(Debug)]
struct UaRules {
    mode: RuleMode,
    patterns: Vec<String>,
}

impl UaRules {
    fn blocks(&self, user_agent: Option<&str>) -> bool {
        let value = user_agent.unwrap_or("").to_ascii_lowercase();
        let matched = self.patterns.iter().any(|pattern| value.contains(pattern));
        match self.mode {
            RuleMode::Deny => matched,
            // An allowlist with a missing UA cannot match; block it rather than
            // silently letting header-less clients through.
            RuleMode::Allow => !matched,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Cidr {
    network: IpAddr,
    prefix: u8,
}

impl Cidr {
    fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let (address, prefix) = match raw.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (raw, None),
        };
        let network: IpAddr = address.trim().parse().ok()?;
        let max = if network.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            Some(value) => {
                let value = value.trim().parse::<u8>().ok()?;
                if value > max {
                    return None;
                }
                value
            }
            None => max,
        };
        Some(Self { network, prefix })
    }

    fn contains(&self, ip: IpAddr) -> bool {
        match (self.network, ip) {
            (IpAddr::V4(network), IpAddr::V4(ip)) => {
                v4_prefix(u32::from(network), u32::from(ip), self.prefix)
            }
            (IpAddr::V6(network), IpAddr::V6(ip)) => {
                v6_prefix(u128::from(network), u128::from(ip), self.prefix)
            }
            _ => false,
        }
    }
}

fn v4_prefix(network: u32, ip: u32, prefix: u8) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(prefix))
    };
    (network & mask) == (ip & mask)
}

fn v6_prefix(network: u128, ip: u128, prefix: u8) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u128::MAX << (128 - u32::from(prefix))
    };
    (network & mask) == (ip & mask)
}

#[derive(Debug, Default)]
struct CcState {
    windows: Mutex<HashMap<IpAddr, CcWindow>>,
}

#[derive(Debug)]
struct CcWindow {
    start: Instant,
    count: u32,
}

impl CcState {
    fn allow(&self, ip: IpAddr, config: &CcConfig) -> bool {
        let mut windows = self
            .windows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        // Bound memory under a wide scan/IPv6 flood; expired windows are cheap
        // to drop and are recreated on the next request.
        if windows.len() > 16_384 {
            windows.retain(|_, window| {
                now.duration_since(window.start).as_secs() < config.window_secs
            });
        }
        let window = windows.entry(ip).or_insert(CcWindow {
            start: now,
            count: 0,
        });
        if now.duration_since(window.start).as_secs() >= config.window_secs {
            window.start = now;
            window.count = 0;
        }
        window.count = window.count.saturating_add(1);
        window.count <= config.limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(ip_mode: RuleMode, ip_rules: &[&str], ua_mode: RuleMode, ua_rules: &[&str]) -> Waf {
        Waf::parse(WafConfig {
            enabled: true,
            ip: RuleSet {
                mode: ip_mode,
                rules: ip_rules.iter().map(|rule| rule.to_string()).collect(),
            },
            ua: RuleSet {
                mode: ua_mode,
                rules: ua_rules.iter().map(|rule| rule.to_string()).collect(),
            },
            cc: None,
        })
        .expect("config should produce rules")
    }

    #[test]
    fn parses_and_matches_ipv4_and_ipv6_cidrs() {
        assert!(
            Cidr::parse("192.0.2.0/24")
                .unwrap()
                .contains("192.0.2.55".parse().unwrap())
        );
        assert!(
            !Cidr::parse("192.0.2.0/24")
                .unwrap()
                .contains("192.0.3.1".parse().unwrap())
        );
        assert!(
            Cidr::parse("2001:db8::/32")
                .unwrap()
                .contains("2001:db8::1".parse().unwrap())
        );
        assert!(
            !Cidr::parse("2001:db8::/32")
                .unwrap()
                .contains("2001:db9::1".parse().unwrap())
        );
        assert!(
            Cidr::parse("203.0.113.7")
                .unwrap()
                .contains("203.0.113.7".parse().unwrap())
        );
        assert!(Cidr::parse("203.0.113.0/33").is_none());
    }

    #[test]
    fn deny_and_allow_lists_apply_to_ip_and_ua() {
        let deny = config(RuleMode::Deny, &["192.0.2.0/24"], RuleMode::Deny, &["curl"]);
        assert_eq!(
            deny.check("192.0.2.1".parse().unwrap(), Some("Mozilla"))
                .unwrap()
                .reason,
            "ip"
        );
        assert_eq!(
            deny.check("198.51.100.1".parse().unwrap(), Some("curl/8"))
                .unwrap()
                .reason,
            "ua"
        );
        assert!(
            deny.check("198.51.100.1".parse().unwrap(), Some("Mozilla"))
                .is_none()
        );

        let allow = config(
            RuleMode::Allow,
            &["10.0.0.0/8"],
            RuleMode::Allow,
            &["mozilla"],
        );
        assert!(
            allow
                .check("10.1.2.3".parse().unwrap(), Some("Mozilla/5"))
                .is_none()
        );
        assert_eq!(
            allow
                .check("192.0.2.1".parse().unwrap(), Some("Mozilla"))
                .unwrap()
                .reason,
            "ip"
        );
        assert_eq!(
            allow
                .check("10.1.2.3".parse().unwrap(), Some("curl"))
                .unwrap()
                .reason,
            "ua"
        );
    }

    #[test]
    fn user_agent_matching_is_case_insensitive() {
        let waf = config(RuleMode::Deny, &[], RuleMode::Deny, &["BADBOT"]);
        assert_eq!(
            waf.check("127.0.0.1".parse().unwrap(), Some("badbot/1.0"))
                .unwrap()
                .reason,
            "ua"
        );
    }

    #[test]
    fn cc_blocks_after_the_window_limit() {
        let waf = Waf::parse(WafConfig {
            enabled: true,
            ip: RuleSet::default(),
            ua: RuleSet::default(),
            cc: Some(CcConfig {
                limit: 2,
                window_secs: 60,
                status: 429,
            }),
        })
        .expect("cc config should be active");
        let ip = "198.51.100.9".parse().unwrap();
        assert!(waf.check(ip, None).is_none());
        assert!(waf.check(ip, None).is_none());
        let decision = waf.check(ip, None).expect("third request must be blocked");
        assert_eq!(decision.reason, "cc");
        assert_eq!(decision.status, 429);
        assert_eq!(decision.retry_after, Some(60));
    }

    #[test]
    fn disabled_or_empty_config_is_inactive() {
        assert!(Waf::parse(WafConfig::default()).is_none());
        assert!(
            Waf::parse(WafConfig {
                enabled: true,
                ip: RuleSet {
                    mode: RuleMode::Deny,
                    rules: vec!["not-a-cidr".to_string()],
                },
                ..WafConfig::default()
            })
            .is_none()
        );
    }
}
