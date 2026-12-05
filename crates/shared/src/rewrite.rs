//! Site path rewrite rules shared by the gateway and the dashboard API.
//!
//! Patterns follow Starlette/FastAPI path syntax: {name} matches one segment,
//! {name:path} matches the rest of the path, and {name:int}, {name:float} and
//! {name:uuid} add constraints. A trailing * is kept as shorthand for a rest
//! capture. Patterns containing (?P<name>...) or (?<name>...) are regular
//! expressions, or set regex: true explicitly.

use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::Deserialize;

/// Raw rewrite rule as stored in websites.config.rewrites.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RewriteRuleConfig {
    #[serde(rename = "match")]
    pub pattern: String,
    pub target: Option<String>,
    pub methods: Vec<String>,
    /// Force regular-expression matching even when the pattern has no named
    /// groups. Patterns with (?P<name>...) or (?<name>...) are regex anyway.
    pub regex: bool,
}

/// One compiled rewrite rule. Matched requests are proxied with the rewritten
/// path/query before static lookup.
#[derive(Debug, Clone)]
pub struct RewriteRule {
    regex: regex::Regex,
    target_path: Option<String>,
    target_query: Option<String>,
    methods: Vec<String>,
}

/// Internal named group used by the legacy trailing * shorthand.
const REST_GROUP: &str = "__wg_rest";

impl RewriteRule {
    pub fn parse(config: RewriteRuleConfig) -> Result<Self, String> {
        let pattern = config.pattern.trim();
        if pattern.is_empty() {
            return Err("rewrite match must not be empty".to_string());
        }
        let is_regex = config.regex || pattern.contains("(?P<") || pattern.contains("(?<");
        let (regex, params, has_rest) = if is_regex {
            let regex = regex::Regex::new(&format!(r"\A(?:{pattern})\z"))
                .map_err(|error| format!("invalid rewrite regex: {error}"))?;
            if regex
                .capture_names()
                .flatten()
                .any(|name| name == REST_GROUP)
            {
                return Err(format!("rewrite parameter name {REST_GROUP} is reserved"));
            }
            let params = regex
                .capture_names()
                .flatten()
                .map(str::to_string)
                .collect::<Vec<_>>();
            (regex, params, false)
        } else {
            let (body, params, has_rest) = compile_path(pattern)?;
            let regex = regex::Regex::new(&format!(r"\A(?:{body})\z"))
                .map_err(|error| format!("invalid rewrite match: {error}"))?;
            (regex, params, has_rest)
        };

        let mut methods = Vec::with_capacity(config.methods.len());
        for method in config.methods {
            let method = method.trim().to_ascii_uppercase();
            if method.is_empty()
                || !method
                    .chars()
                    .all(|character| character.is_ascii_alphabetic())
            {
                return Err(format!("invalid rewrite method: {method}"));
            }
            methods.push(method);
        }

        let target = config
            .target
            .as_deref()
            .map(str::trim)
            .filter(|target| !target.is_empty());
        let (target_path, target_query) = match target {
            Some(target) => {
                if !target.starts_with('/') {
                    return Err("rewrite target must start with '/'".to_string());
                }
                match target.split_once('?') {
                    Some((path, query)) => (Some(path.to_string()), Some(query.to_string())),
                    None => (Some(target.to_string()), None),
                }
            }
            None => (None, None),
        };
        for template in target_path.iter().chain(target_query.iter()) {
            validate_template(template, &params, has_rest)?;
        }

        Ok(Self {
            regex,
            target_path,
            target_query,
            methods,
        })
    }

    /// Match one raw request path and return the rewritten path and query.
    pub fn rewrite(
        &self,
        method: &str,
        path: &str,
        query: Option<&str>,
    ) -> Option<(String, Option<String>)> {
        if !self.methods.is_empty()
            && !self
                .methods
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(method))
        {
            return None;
        }
        let captures = self.captures(path)?;
        let path = match &self.target_path {
            Some(target) => substitute(target, &captures, false),
            None => path.to_string(),
        };
        let query = match &self.target_query {
            Some(template) => Some(substitute(template, &captures, true)),
            None => query.map(str::to_string),
        };
        Some((path, query))
    }

    fn captures(&self, path: &str) -> Option<Vec<(String, String)>> {
        let captures = self.regex.captures(path)?;
        let mut values = Vec::new();
        for name in self.regex.capture_names().flatten() {
            let value = captures
                .name(name)
                .map(|value| value.as_str())
                .unwrap_or("");
            if name == REST_GROUP {
                values.push(("*".to_string(), value.to_string()));
            } else {
                values.push((name.to_string(), value.to_string()));
            }
        }
        Some(values)
    }
}

fn valid_parameter_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// Compile the Starlette/FastAPI style path into a regex body.
fn compile_path(pattern: &str) -> Result<(String, Vec<String>, bool), String> {
    if !pattern.starts_with('/') {
        return Err("rewrite match must start with '/'".to_string());
    }
    if pattern.contains('?') || pattern.contains('#') {
        return Err("rewrite match must not contain '?' or '#'".to_string());
    }

    let mut body = String::new();
    let mut params: Vec<String> = Vec::new();
    let mut has_rest = false;
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                let mut inner = String::new();
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == '}' {
                        closed = true;
                        break;
                    }
                    inner.push(next);
                }
                if !closed {
                    return Err("unterminated rewrite placeholder".to_string());
                }
                let (name, converter) = match inner.split_once(':') {
                    Some((name, converter)) => (name, converter),
                    None => (inner.as_str(), "str"),
                };
                if !valid_parameter_name(name) {
                    return Err(format!("invalid rewrite parameter name: {name}"));
                }
                if name == REST_GROUP {
                    return Err(format!("rewrite parameter name {name} is reserved"));
                }
                if params.iter().any(|param| param == name) {
                    return Err(format!("duplicated rewrite parameter {name}"));
                }
                let capture = match converter {
                    "str" => "[^/]+",
                    "path" => ".*",
                    "int" => "[0-9]+",
                    "float" => r"[0-9]+(?:\.[0-9]+)?",
                    "uuid" => {
                        "[0-9a-fA-F]{8}-?[0-9a-fA-F]{4}-?[0-9a-fA-F]{4}-?[0-9a-fA-F]{4}-?[0-9a-fA-F]{12}"
                    }
                    other => return Err(format!("unknown rewrite converter: {other}")),
                };
                params.push(name.to_string());
                body.push_str(&format!("(?P<{name}>{capture})"));
            }
            '*' => {
                if has_rest || chars.peek().is_some() {
                    return Err("rewrite '*' must be the final character".to_string());
                }
                has_rest = true;
                body.push_str(&format!("(?P<{REST_GROUP}>.*)"));
            }
            '}' => return Err("unmatched '}' in rewrite match".to_string()),
            other => body.push_str(&regex::escape(&other.to_string())),
        }
    }
    Ok((body, params, has_rest))
}

fn validate_template(template: &str, params: &[String], has_rest: bool) -> Result<(), String> {
    let mut chars = template.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                let mut name = String::new();
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == '}' {
                        closed = true;
                        break;
                    }
                    name.push(next);
                }
                if !closed {
                    return Err("unterminated placeholder in rewrite target".to_string());
                }
                if !params.iter().any(|param| param == &name) {
                    return Err(format!("rewrite target uses unknown placeholder {name}"));
                }
            }
            '*' if !has_rest => {
                return Err("rewrite target uses '*' but the match has no rest capture".to_string());
            }
            _ => {}
        }
    }
    Ok(())
}

fn substitute(template: &str, captures: &[(String, String)], query_value: bool) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                let mut name = String::new();
                for next in chars.by_ref() {
                    if next == '}' {
                        break;
                    }
                    name.push(next);
                }
                if let Some((_, value)) = captures.iter().find(|(key, _)| key == &name) {
                    push_value(&mut out, value, query_value);
                }
            }
            '*' => {
                if let Some((_, value)) = captures.iter().find(|(key, _)| key == "*") {
                    push_value(&mut out, value, query_value);
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn push_value(out: &mut String, value: &str, query_value: bool) {
    if query_value {
        let decoded = percent_decode_str(value).decode_utf8_lossy();
        out.push_str(&utf8_percent_encode(decoded.as_ref(), NON_ALPHANUMERIC).to_string());
    } else {
        out.push_str(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(pattern: &str, target: Option<&str>) -> RewriteRule {
        RewriteRule::parse(RewriteRuleConfig {
            pattern: pattern.to_string(),
            target: target.map(str::to_string),
            methods: Vec::new(),
            regex: false,
        })
        .unwrap()
    }

    #[test]
    fn legacy_segments_and_rest_are_reused() {
        let rule = rule("/api/{name}/*", Some("/api/method?name={name}&params=*"));
        let (path, query) = rule
            .rewrite("GET", "/api/users/42/profile", None)
            .expect("legacy rule matches");
        assert_eq!(path, "/api/method");
        assert_eq!(query.as_deref(), Some("name=users&params=42%2Fprofile"));
        assert!(rule.rewrite("GET", "/api/users", None).is_none());
    }

    #[test]
    fn keeps_the_original_query_without_a_target_query() {
        let rule = rule("/old/{name}", Some("/new/{name}"));
        let (path, query) = rule
            .rewrite("GET", "/old/item", Some("keep=1"))
            .expect("rule matches");
        assert_eq!(path, "/new/item");
        assert_eq!(query.as_deref(), Some("keep=1"));
    }

    #[test]
    fn honors_method_filters() {
        let rule = RewriteRule::parse(RewriteRuleConfig {
            pattern: "/api/*".to_string(),
            target: Some("/backend/*".to_string()),
            methods: vec!["post".to_string()],
            regex: false,
        })
        .unwrap();
        assert!(rule.rewrite("GET", "/api/x", None).is_none());
        assert_eq!(
            rule.rewrite("POST", "/api/x", None),
            Some(("/backend/x".to_string(), None))
        );
    }

    #[test]
    fn supports_fastapi_converters() {
        let path_rule = rule("/files/{path:path}", Some("/download?path={path}"));
        let (target, query) = path_rule
            .rewrite("GET", "/files/a/b/c", None)
            .expect("path converter matches");
        assert_eq!(target, "/download");
        assert_eq!(query.as_deref(), Some("path=a%2Fb%2Fc"));

        let int_rule = rule("/items/{id:int}", None);
        assert!(int_rule.rewrite("GET", "/items/42", None).is_some());
        assert!(int_rule.rewrite("GET", "/items/abc", None).is_none());

        let float_rule = rule("/price/{value:float}", None);
        assert!(float_rule.rewrite("GET", "/price/12.5", None).is_some());
        assert!(float_rule.rewrite("GET", "/price/12.5.6", None).is_none());

        let uuid_rule = rule("/u/{id:uuid}", None);
        assert!(
            uuid_rule
                .rewrite("GET", "/u/123e4567-e89b-12d3-a456-426614174000", None)
                .is_some()
        );
        assert!(uuid_rule.rewrite("GET", "/u/not-a-uuid", None).is_none());
    }

    #[test]
    fn escapes_literal_text() {
        let rule = rule("/a.b/{name}", Some("/x/{name}"));
        assert!(rule.rewrite("GET", "/axb/value", None).is_none());
        assert!(rule.rewrite("GET", "/a.b/value", None).is_some());
    }

    #[test]
    fn supports_named_regex_groups() {
        let rule = RewriteRule::parse(RewriteRuleConfig {
            pattern: "/api/(?P<name>[^/]+)/(?P<rest>.*)".to_string(),
            target: Some("/api/method?name={name}&params={rest}".to_string()),
            methods: Vec::new(),
            regex: false,
        })
        .unwrap();
        let (path, query) = rule
            .rewrite("GET", "/api/users/a/b", None)
            .expect("regex rule matches");
        assert_eq!(path, "/api/method");
        assert_eq!(query.as_deref(), Some("name=users&params=a%2Fb"));
        assert!(rule.rewrite("GET", "/api/users", None).is_none());
    }

    #[test]
    fn regex_flag_enables_plain_regex() {
        let rule = RewriteRule::parse(RewriteRuleConfig {
            pattern: "/api/.*".to_string(),
            target: Some("/backend".to_string()),
            methods: Vec::new(),
            regex: true,
        })
        .unwrap();
        assert_eq!(
            rule.rewrite("GET", "/api/v1/x", None),
            Some(("/backend".to_string(), None))
        );
    }

    #[test]
    fn regex_optional_groups_become_empty() {
        let rule = RewriteRule::parse(RewriteRuleConfig {
            pattern: "/api/(?P<name>[^/]+)(?:/(?P<rest>.*))?".to_string(),
            target: Some("/m?name={name}&rest={rest}".to_string()),
            methods: Vec::new(),
            regex: true,
        })
        .unwrap();
        let (_, query) = rule
            .rewrite("GET", "/api/users", None)
            .expect("optional group matches");
        assert_eq!(query.as_deref(), Some("name=users&rest="));
    }

    #[test]
    fn rejects_invalid_rules() {
        let invalid = [
            RewriteRuleConfig {
                pattern: "api/*".to_string(),
                ..RewriteRuleConfig::default()
            },
            RewriteRuleConfig {
                pattern: "/api/*/x".to_string(),
                ..RewriteRuleConfig::default()
            },
            RewriteRuleConfig {
                pattern: "/api/{name".to_string(),
                ..RewriteRuleConfig::default()
            },
            RewriteRuleConfig {
                pattern: "/api/{name:unknown}".to_string(),
                ..RewriteRuleConfig::default()
            },
            RewriteRuleConfig {
                pattern: "/api/{name}/{name}".to_string(),
                ..RewriteRuleConfig::default()
            },
            RewriteRuleConfig {
                pattern: "/api/{name}".to_string(),
                target: Some("no-leading-slash".to_string()),
                ..RewriteRuleConfig::default()
            },
            RewriteRuleConfig {
                pattern: "/api/{name}".to_string(),
                target: Some("/x/{other}".to_string()),
                ..RewriteRuleConfig::default()
            },
            RewriteRuleConfig {
                pattern: "/api/{name}".to_string(),
                target: Some("/x/*".to_string()),
                ..RewriteRuleConfig::default()
            },
            RewriteRuleConfig {
                pattern: "/api/(?P<name>".to_string(),
                regex: true,
                ..RewriteRuleConfig::default()
            },
            RewriteRuleConfig {
                pattern: String::new(),
                regex: true,
                ..RewriteRuleConfig::default()
            },
        ];
        for config in invalid {
            assert!(
                RewriteRule::parse(config).is_err(),
                "expected the rule to be rejected"
            );
        }
    }
}
