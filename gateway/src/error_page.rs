//! Branded HTML error pages for browser requests.
//!
//! The gateway still answers API clients and proxies with the old plain-text
//! body. Only requests that explicitly accept `text/html` get the page, so
//! gRPC, WebSocket upgrades and scripts are not affected.

use http::{HeaderMap, StatusCode, header};

/// Content negotiation for an error response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Presentation {
    pub html: bool,
    pub chinese: bool,
}

impl Presentation {
    pub fn from_headers(headers: &HeaderMap) -> Self {
        let html = headers
            .get(header::ACCEPT)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value.split(',').any(|part| {
                    part.split(';')
                        .next()
                        .is_some_and(|media| media.trim().eq_ignore_ascii_case("text/html"))
                })
            });
        let chinese = headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value
                    .split(',')
                    .next()
                    .is_some_and(|tag| tag.trim().to_ascii_lowercase().starts_with("zh"))
            });
        Self { html, chinese }
    }
}

fn copy(status: u16, chinese: bool) -> (&'static str, &'static str) {
    match (status, chinese) {
        (400, true) => ("请求无效", "请求格式不正确，请检查后重试。"),
        (400, false) => ("Bad request", "The request could not be understood."),
        (403, true) => ("访问被拒绝", "当前请求没有访问该资源的权限。"),
        (403, false) => (
            "Access denied",
            "You do not have permission to access this resource.",
        ),
        (404, true) => ("页面不存在", "请求的页面或资源不存在，可能已被移动或删除。"),
        (404, false) => (
            "Page not found",
            "The requested page or resource could not be found.",
        ),
        (413, true) => ("请求体过大", "请求数据超过了网关允许的大小。"),
        (413, false) => (
            "Payload too large",
            "The request body exceeds the gateway limit.",
        ),
        (429, true) => ("请求过于频繁", "请稍后再试。"),
        (429, false) => (
            "Too many requests",
            "Please slow down and try again shortly.",
        ),
        (502, true) => ("上游服务不可用", "网关暂时无法连接到上游服务，请稍后重试。"),
        (502, false) => (
            "Bad gateway",
            "The gateway could not reach the upstream service.",
        ),
        (504, true) => ("上游响应超时", "上游服务响应时间过长，请稍后重试。"),
        (504, false) => (
            "Gateway timeout",
            "The upstream service took too long to respond.",
        ),
        (_, true) => ("请求失败", "网关无法完成该请求，请稍后重试。"),
        (_, false) => (
            "Request failed",
            "The gateway could not complete this request.",
        ),
    }
}

fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

/// Render a self-contained page. It has no external assets and can be served
/// from the read-only gateway binary with a strict CSP.
pub fn render(
    status: StatusCode,
    message: &str,
    node: &str,
    presentation: Presentation,
    attribution: bool,
) -> String {
    let (title, description) = copy(status.as_u16(), presentation.chinese);
    let code = status.as_u16();
    let reason = escape_html(status.canonical_reason().unwrap_or(message));
    let message = escape_html(message);
    let title = escape_html(title);
    let description = escape_html(description);
    let node = escape_html(node);
    let chinese = presentation.chinese;
    let language = if chinese { "zh-CN" } else { "en" };
    let home = if chinese { "返回首页" } else { "Go home" };
    let node_label = if chinese { "节点" } else { "Node" };
    let powered_by = if attribution {
        r#"<span class="powered">Powered by <a href="https://github.com/TTBNetwork/webgateway" rel="noopener noreferrer">WebGateway</a></span>"#
    } else {
        ""
    };
    let footer = match (node.is_empty(), attribution) {
        (true, true) => format!(r#"<footer class="attribution-only">{powered_by}</footer>"#),
        (true, false) => String::new(),
        (false, true) => {
            format!(r#"<footer><span>{node_label}</span><code>{node}</code>{powered_by}</footer>"#)
        }
        (false, false) => {
            format!(r#"<footer><span>{node_label}</span><code>{node}</code></footer>"#)
        }
    };

    format!(
        r#"<!doctype html>
<html lang="{language}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<title>{code} · {title} · WebGateway</title>
<style>
:root {{
  color-scheme: light dark;
  --bg: #f4f6f8;
  --panel: #ffffff;
  --text: #1b1f24;
  --muted: #667085;
  --line: #e3e7ec;
  --accent: #0f766e;
  --accent-soft: #e6f4f1;
}}
@media (prefers-color-scheme: dark) {{
  :root {{
    --bg: #111417;
    --panel: #181c20;
    --text: #e8edf2;
    --muted: #98a2b3;
    --line: #2c333b;
    --accent: #5eead4;
    --accent-soft: #123b38;
  }}
}}
* {{ box-sizing: border-box; }}
html, body {{ min-height: 100%; }}
body {{
  margin: 0;
  background:
    radial-gradient(circle at 15% 0%, var(--accent-soft), transparent 34rem),
    var(--bg);
  color: var(--text);
  font: 15px/1.6 ui-sans-serif, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
}}
.page {{
  width: min(92vw, 34rem);
  margin: 0 auto;
  padding: clamp(2rem, 8vh, 6rem) 0 2rem;
}}
.brand {{
  display: inline-flex;
  align-items: center;
  gap: .65rem;
  color: var(--text);
  font-weight: 700;
  letter-spacing: .01em;
  text-decoration: none;
}}
.mark {{
  display: grid;
  width: 2rem;
  height: 2rem;
  place-items: center;
  border: 1px solid var(--line);
  border-radius: .65rem;
  background: var(--panel);
  color: var(--accent);
  font-size: .78rem;
}}
.card {{
  margin-top: 2.25rem;
  padding: clamp(1.4rem, 5vw, 2.6rem);
  border: 1px solid var(--line);
  border-radius: 1.15rem;
  background: var(--panel);
  box-shadow: 0 18px 60px rgba(0, 0, 0, .08);
}}
.eyebrow {{
  margin: 0 0 .6rem;
  color: var(--accent);
  font-size: .72rem;
  font-weight: 700;
  letter-spacing: .14em;
  text-transform: uppercase;
}}
.code {{
  margin: 0;
  color: var(--text);
  font-size: clamp(4rem, 18vw, 7rem);
  font-weight: 750;
  letter-spacing: -.07em;
  line-height: .9;
}}
h1 {{
  margin: 1.1rem 0 .55rem;
  font-size: clamp(1.35rem, 5vw, 1.8rem);
  line-height: 1.2;
}}
.desc {{
  margin: 0;
  color: var(--muted);
  font-size: 1rem;
}}
.detail {{
  margin: 1.15rem 0 0;
  padding-top: 1rem;
  border-top: 1px solid var(--line);
  color: var(--muted);
  font: .82rem/1.5 ui-monospace, SFMono-Regular, Menlo, monospace;
}}
.button {{
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-height: 2.6rem;
  margin-top: 1.6rem;
  padding: .55rem 1rem;
  border-radius: .7rem;
  background: var(--accent);
  color: var(--bg);
  font-weight: 700;
  text-decoration: none;
}}
footer {{
  display: flex;
  justify-content: space-between;
  gap: 1rem;
  margin-top: 1.25rem;
  color: var(--muted);
  font-size: .78rem;
}}
footer code {{
  color: var(--text);
  font: inherit;
}}
footer .powered {{
  margin-left: auto;
}}
footer .powered a {{
  color: var(--accent);
  text-decoration: none;
}}
footer .powered a:hover {{
  text-decoration: underline;
}}
footer.attribution-only {{
  justify-content: flex-end;
}}
@media (max-width: 30rem) {{
  footer {{ flex-direction: column; gap: .25rem; }}
}}
</style>
</head>
<body>
<main class="page">
  <a class="brand" href="/"><span class="mark">WG</span><span>WebGateway</span></a>
  <section class="card">
    <p class="eyebrow">{reason}</p>
    <p class="code">{code}</p>
    <h1>{title}</h1>
    <p class="desc">{description}</p>
    <p class="detail">{message}</p>
    <a class="button" href="/">{home}</a>
  </section>
  {footer}
</main>
</body>
</html>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    #[test]
    fn only_explicit_html_accept_gets_a_page() {
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
        assert!(!Presentation::from_headers(&headers).html);

        headers.insert(
            header::ACCEPT,
            HeaderValue::from_static("text/html,application/xhtml+xml"),
        );
        assert!(Presentation::from_headers(&headers).html);
    }

    #[test]
    fn detects_chinese() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("zh-CN,zh;q=0.9,en;q=0.8"),
        );
        assert!(Presentation::from_headers(&headers).chinese);

        headers.insert(
            header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("en-US,en"),
        );
        assert!(!Presentation::from_headers(&headers).chinese);
    }

    #[test]
    fn escapes_dynamic_values() {
        let html = render(
            StatusCode::BAD_GATEWAY,
            "<script>alert(1)</script>",
            "node&1",
            Presentation {
                html: true,
                chinese: false,
            },
            true,
        );
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("node&amp;1"));
        assert!(html.contains("502"));
    }

    #[test]
    fn attribution_can_be_disabled() {
        let page = |attribution| {
            render(
                StatusCode::NOT_FOUND,
                "Not Found",
                "node-1",
                Presentation {
                    html: true,
                    chinese: false,
                },
                attribution,
            )
        };
        let with = page(true);
        assert!(with.contains("Powered by"));
        assert!(with.contains("github.com/TTBNetwork/webgateway"));
        assert!(with.contains("node-1"));
        assert!(!page(false).contains("Powered by"));
        assert!(page(false).contains("node-1"));
    }

    #[test]
    fn attribution_is_shown_without_a_node() {
        let html = render(
            StatusCode::NOT_FOUND,
            "Not Found",
            "",
            Presentation {
                html: true,
                chinese: false,
            },
            true,
        );
        assert!(html.contains("attribution-only"));
        assert!(html.contains("Powered by"));
        assert!(!html.contains(">Node<"));
    }

    #[test]
    fn renders_chinese_copy() {
        let html = render(
            StatusCode::NOT_FOUND,
            "Not Found",
            "cn-shanghai-1234",
            Presentation {
                html: true,
                chinese: true,
            },
            true,
        );
        assert!(html.contains("页面不存在"));
        assert!(html.contains("lang=\"zh-CN\""));
        assert!(html.contains("cn-shanghai-1234"));
    }
}
