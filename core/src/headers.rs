//! Fixed headers an HTTP preset adds to every request (`headers`). They are
//! chosen by whoever writes the config, never by the agent, and are not
//! secret. A header that could change where the request goes, how it is
//! framed, what method runs or which credential it carries is refused.

use crate::config::Auth;
use std::collections::{BTreeMap, HashSet};

/// The most fixed headers of one preset.
pub const MAX_HEADERS: usize = 10;
/// The most bytes of one header, name and value together.
pub const MAX_HEADER_BYTES: usize = 1024;

/// Compared in lower case with `_` read as `-`, as CGI-style servers do.
const REFUSED: [&str; 20] = [
    // Where the request goes and how it is framed.
    "host",
    "origin",
    "content-length",
    // `form` decides it.
    "content-type",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "te",
    "trailer",
    "upgrade",
    "expect",
    // A compressed answer could not be searched for the credential.
    "accept-encoding",
    // Credentials.
    "cookie",
    "authorization",
    // The method and path that run, and who seems to ask.
    "x-http-method-override",
    "x-http-method",
    "x-method-override",
    "forwarded",
    "x-original-url",
    "x-rewrite-url",
];

/// Check the fixed headers of a preset that sends its credential as `auth`
/// says. The message names the header, never its value.
pub fn check_static_headers(
    headers: &BTreeMap<String, String>,
    auth: Option<&Auth>,
) -> Result<(), String> {
    let normal = |name: &str| name.to_ascii_lowercase().replace('_', "-");
    if headers.len() > MAX_HEADERS {
        return Err(format!("at most {MAX_HEADERS} fixed headers"));
    }
    let mut seen = HashSet::new();
    for (name, value) in headers {
        // RFC 9110 `token`.
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        {
            return Err(format!("'{}' is not a header name", name.escape_debug()));
        }
        if name.len() + value.len() > MAX_HEADER_BYTES {
            return Err(format!(
                "header '{name}' is longer than {MAX_HEADER_BYTES} bytes"
            ));
        }
        // No CR, LF or NUL: nothing can start another header.
        if value.is_empty()
            || value.trim() != value
            || !value.bytes().all(|b| (b' '..=b'~').contains(&b))
        {
            return Err(format!(
                "header '{name}' needs a value of visible ASCII characters, without spaces \
                 at either end"
            ));
        }
        let wanted = normal(name);
        let sends_secret = match auth {
            Some(Auth::Header { name, .. }) => normal(name) == wanted,
            Some(Auth::AwsSigv4 { .. }) => {
                ["x-amz-date", "x-amz-security-token", "x-amz-content-sha256"]
                    .contains(&wanted.as_str())
            }
            _ => false,
        };
        if sends_secret
            || REFUSED.contains(&wanted.as_str())
            || wanted.starts_with("proxy-")
            || wanted.starts_with("x-forwarded-")
        {
            return Err(format!("header '{name}' cannot be set as a fixed header"));
        }
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(format!("header '{name}' is given twice"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(name: &str, value: &str) -> BTreeMap<String, String> {
        BTreeMap::from([(name.into(), value.into())])
    }

    #[test]
    fn headers_that_route_frame_or_authenticate_are_refused() {
        let auth = Auth::Header {
            name: "X-Api-Key".into(),
            secret: "k".into(),
            prefix: None,
        };
        for name in [
            "Host",
            "origin",
            "Content-Length",
            "content-type",
            "Transfer-Encoding",
            "Connection",
            "Keep-Alive",
            "TE",
            "Trailer",
            "Upgrade",
            "Expect",
            "Accept-Encoding",
            "Cookie",
            "Authorization",
            "Proxy-Authorization",
            "proxy_connection",
            "X-HTTP-Method-Override",
            "X_HTTP_Method_Override",
            "x-http-method",
            "X-Method-Override",
            "Forwarded",
            "X-Forwarded-For",
            "x_forwarded_host",
            "X-Original-URL",
            "X-Rewrite-URL",
            "x-api-key",
            "X_API_KEY",
        ] {
            let error = check_static_headers(&one(name, "v"), Some(&auth)).unwrap_err();
            assert!(error.contains("cannot be set"), "{name}: {error}");
        }
    }

    #[test]
    fn names_values_sizes_and_count_are_checked() {
        let bad = |h: &BTreeMap<String, String>| check_static_headers(h, None).unwrap_err();
        for name in ["", "a b", "a:b", "a\r\nb", "a\0", "é"] {
            assert!(
                bad(&one(name, "v")).contains("not a header name"),
                "{name:?}"
            );
        }
        for value in [
            "",
            " v",
            "v ",
            "a\r\nHost: x",
            "a\nb",
            "a\rb",
            "a\0b",
            "a\tb",
            "é",
        ] {
            assert!(
                bad(&one("x-a", value)).contains("visible ASCII"),
                "{value:?}"
            );
        }
        assert!(bad(&one("x-a", &"v".repeat(MAX_HEADER_BYTES))).contains("longer"));
        let many = |n| (0..n).map(|i| (format!("x-{i}"), "v".into())).collect();
        check_static_headers(&many(MAX_HEADERS), None).unwrap();
        assert!(bad(&many(MAX_HEADERS + 1)).contains("at most"));
        let twice = BTreeMap::from([("X-A".into(), "1".into()), ("x-a".into(), "2".into())]);
        assert!(bad(&twice).contains("twice"));
        check_static_headers(&one("anthropic-version", "2023-06-01"), None).unwrap();
    }
}
