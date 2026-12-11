//! A single interpretation of the hosts and ports found in URIs and `Host` headers.
//!
//! [`http::Uri`] returns these as they are written. Anything which resolves,
//! verifies or compares a host should go through this module.

#[cfg(all(feature = "server", feature = "tls", feature = "sni"))]
use http::HeaderValue;
#[cfg(all(feature = "server", feature = "tls", feature = "sni"))]
use http::uri::Authority;

/// Removes the square brackets around an IPv6 literal.
///
/// Brackets are part of the URI syntax, not of the address, and neither the
/// resolver nor TLS accepts them.
#[cfg(any(
    feature = "client",
    all(feature = "server", feature = "tls", feature = "sni")
))]
pub(crate) fn unbracket(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host)
}

/// The host of a URI, in the form used to resolve it or to verify it.
#[cfg(feature = "client")]
pub(crate) fn host(uri: &http::Uri) -> Option<&str> {
    uri.host().map(unbracket)
}

/// Returns true if the URI scheme is presumed secure.
#[cfg(feature = "client")]
pub(crate) fn is_secure_scheme(uri: &http::Uri) -> bool {
    matches!(uri.scheme_str(), Some("https" | "wss"))
}

/// The port implied by the URI scheme, if the scheme is a known one.
#[cfg(feature = "client")]
pub(crate) fn default_port(uri: &http::Uri) -> Option<u16> {
    match uri.scheme_str() {
        Some("http" | "ws") => Some(80),
        Some("https" | "wss") => Some(443),
        _ => None,
    }
}

/// Parses the value of a `Host` header, which is a host with an optional port.
///
/// Returns `None` for anything else, including a value with user information.
#[cfg(all(feature = "server", feature = "tls", feature = "sni"))]
pub(crate) fn parse_host_header(value: &HeaderValue) -> Option<Authority> {
    let authority: Authority = value.to_str().ok()?.parse().ok()?;

    // `Authority` also accepts user information and non-numeric ports.
    let port = authority.as_str().strip_prefix(authority.host())?;
    let valid_port = match port.strip_prefix(':') {
        Some(digits) => digits.is_empty() || digits.parse::<u16>().is_ok(),
        None => port.is_empty(),
    };

    (valid_port && !authority.host().is_empty()).then_some(authority)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "client")]
    #[test]
    fn host_of_uri() {
        let host_of = |uri: &'static str| host(&http::Uri::from_static(uri)).map(str::to_owned);

        assert_eq!(
            host_of("https://example.com:8443/").as_deref(),
            Some("example.com")
        );
        assert_eq!(host_of("https://127.0.0.1/").as_deref(), Some("127.0.0.1"));
        assert_eq!(host_of("https://[::1]:8443/").as_deref(), Some("::1"));
        assert_eq!(host_of("/path"), None);
    }

    #[cfg(feature = "client")]
    #[test]
    fn secure_schemes() {
        let secure = |uri: &'static str| is_secure_scheme(&http::Uri::from_static(uri));

        assert!(!secure("http://example.com"));
        assert!(secure("https://example.com"));
        assert!(!secure("ws://example.com"));
        assert!(secure("wss://example.com"));
    }

    #[cfg(feature = "client")]
    #[test]
    fn default_ports() {
        let port = |uri: &'static str| default_port(&http::Uri::from_static(uri));

        assert_eq!(port("http://example.com"), Some(80));
        assert_eq!(port("ws://example.com"), Some(80));
        assert_eq!(port("https://example.com"), Some(443));
        assert_eq!(port("wss://example.com"), Some(443));
        assert_eq!(port("ftp://example.com"), None);
        assert_eq!(port("/path"), None);
    }

    #[cfg(all(feature = "server", feature = "tls", feature = "sni"))]
    #[test]
    fn host_header_values() {
        let parse = |value: &'static str| parse_host_header(&HeaderValue::from_static(value));

        for valid in ["example.com", "example.com:8443", "[::1]", "[::1]:8443"] {
            assert!(parse(valid).is_some(), "{valid} should parse");
        }

        for invalid in [
            "",
            "example.com/x",
            "user@example.com",
            "example.com:http",
            ":80",
        ] {
            assert!(parse(invalid).is_none(), "{invalid} should not parse");
        }
    }
}
