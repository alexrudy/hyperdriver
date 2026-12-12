//! The part of a pool key which comes from the request URI.

use std::fmt;

use chateau::client::pool::{Key, KeyError};
use http::Uri;
use http::uri::Scheme;

use crate::authority;

/// The scheme, host and port of a request URI.
///
/// This is the pool key for transports which decide where to connect from the
/// URI alone. Transports which also read something else from the request need
/// a key which holds both, see
/// [`HttpTransport::Key`](crate::client::conn::transport::HttpTransport::Key).
///
/// Different spellings of an origin are equal: the scheme and host are not case
/// sensitive, and a missing port is the same as the default port of the scheme.
///
/// ```
/// use hyperdriver::client::Origin;
///
/// let origin = |uri| Origin::from(&http::Uri::from_static(uri));
///
/// assert_eq!(origin("https://Example.com/a"), origin("https://example.com:443/b"));
/// assert_ne!(origin("https://example.com"), origin("http://example.com"));
/// ```
#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct Origin {
    scheme: Scheme,
    host: Option<Box<str>>,
    port: Option<u16>,
}

impl Origin {
    /// The scheme of the URI, or `http` if it has none.
    pub fn scheme(&self) -> &Scheme {
        &self.scheme
    }

    /// The host in lowercase, without the brackets of an IPv6 literal.
    ///
    /// A URI which is only a path, as used with Unix sockets, has no host.
    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    /// The port, from the URI or implied by its scheme.
    pub fn port(&self) -> Option<u16> {
        self.port
    }
}

impl From<&Uri> for Origin {
    fn from(uri: &Uri) -> Self {
        Self {
            // Without a scheme the connection is made in plaintext, so it must
            // not share a key with `https` connections.
            scheme: uri.scheme().cloned().unwrap_or(Scheme::HTTP),
            host: authority::host(uri).map(|host| host.to_ascii_lowercase().into()),
            port: authority::port(uri),
        }
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://", self.scheme)?;
        match self.host() {
            Some(host) if host.contains(':') => write!(f, "[{host}]")?,
            Some(host) => f.write_str(host)?,
            None => {}
        }
        if let Some(port) = self.port {
            write!(f, ":{port}")?;
        }
        Ok(())
    }
}

impl<B> Key<http::Request<B>> for Origin {
    fn build_key(request: &http::Request<B>) -> Result<Self, KeyError> {
        Ok(request.uri().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(uri: &'static str) -> Origin {
        Origin::from(&Uri::from_static(uri))
    }

    #[test]
    fn equivalent_uris() {
        for (a, b) in [
            ("http://example.com", "http://example.com:80"),
            ("https://example.com", "https://example.com:443"),
            ("ws://example.com", "ws://example.com:80"),
            ("wss://example.com", "wss://example.com:443"),
            ("https://example.com", "HTTPS://EXAMPLE.COM"),
            ("wss://example.com", "WSS://example.com"),
            ("http://[::a]", "http://[::A]:80"),
            ("http://example.com/a?b=c", "http://user@example.com/d"),
        ] {
            assert_eq!(origin(a), origin(b), "{a} and {b}");
        }
    }

    #[test]
    fn distinct_uris() {
        for (a, b) in [
            ("http://example.com", "https://example.com"),
            ("https://example.com", "wss://example.com"),
            ("http://example.com", "http://example.org"),
            ("http://example.com", "http://example.com:8080"),
            ("http://example.com:443", "https://example.com:443"),
            // Connected in plaintext.
            ("example.com:443", "https://example.com:443"),
        ] {
            assert_ne!(origin(a), origin(b), "{a} and {b}");
        }
    }

    #[test]
    fn path_only() {
        let origin = origin("/path");
        assert_eq!(origin.scheme(), &Scheme::HTTP);
        assert_eq!(origin.host(), None);
        assert_eq!(origin.port(), None);
    }

    #[test]
    fn display() {
        assert_eq!(
            origin("https://Example.com/path").to_string(),
            "https://example.com:443"
        );
        assert_eq!(origin("http://[::1]:8080").to_string(), "http://[::1]:8080");
        assert_eq!(origin("/path").to_string(), "http://");
    }
}
