//! Middleware to validate that SNI matches the HOST header using Braid's connection info

use std::future::ready;

use futures_util::{
    TryFutureExt,
    future::{Either, MapErr},
};
use hyper::{Request, Response, header};
use thiserror::Error;
use tower::{Layer, Service};

use chateau::info::TlsConnectionInfo;

use crate::authority::{parse_host_header, unbracket};

/// Error returned by the SNI Middleware.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SNIMiddlewareError<E>
where
    E: std::error::Error,
{
    /// An error occurred in the inner service.
    #[error(transparent)]
    Inner(E),

    /// An error occurred while validating the SNI.
    #[error(transparent)]
    SNI(#[from] ValidateSNIError),
}

impl<E> SNIMiddlewareError<E>
where
    E: std::error::Error,
{
    fn inner(error: E) -> Self {
        Self::Inner(error)
    }
}

/// Error returned when validating the SNI from TLS connection information.
#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValidateSNIError {
    /// The SNI did not match the host header.
    #[error("TLS SNI \"{sni}\" does not match HOST header \"{host}\"")]
    InvalidSNI {
        /// The value of the HOST header
        host: String,

        /// The value of the SNI extension
        sni: String,
    },

    /// The SNI was not provided.
    #[error("TLS SNI was not provided when requesting \"{host}\"")]
    MissingSNI {
        /// The value of the Host header
        host: String,
    },
}

/// Middleware layer to validate that SNI matches the HOST header
///
/// This helps to prevent a client from connecting to the wrong host by
/// validating a certificate against the SNI extension of a different host.
#[derive(Debug, Clone, Default)]
pub struct ValidateSNI;

impl<S> Layer<S> for ValidateSNI {
    type Service = ValidateSNIService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ValidateSNIService::new(inner)
    }
}

/// Middleware service to validate that SNI matches the HOST header
///
/// This helps to prevent a client from connecting to the wrong host by
/// validating a certificate against the SNI extension of a different host.
#[derive(Debug)]
pub struct ValidateSNIService<S> {
    inner: S,
}

impl<S> ValidateSNIService<S> {
    /// Create a new `ValidateSNIService` wrapping `inner` service.
    pub fn new(inner: S) -> Self {
        Self { inner }
    }
}

impl<S> Clone for ValidateSNIService<S>
where
    S: Clone,
{
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<S, BIn, BOut> Service<Request<BIn>> for ValidateSNIService<S>
where
    S: Service<Request<BIn>, Response = Response<BOut>>,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    type Response = Response<BOut>;
    type Error = SNIMiddlewareError<S::Error>;
    type Future = Either<
        std::future::Ready<Result<Self::Response, Self::Error>>,
        MapErr<S::Future, fn(S::Error) -> Self::Error>,
    >;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx).map_err(SNIMiddlewareError::inner)
    }

    fn call(&mut self, mut req: Request<BIn>) -> Self::Future {
        match handle(&mut req) {
            Some(error) => Either::Left(ready(Err(SNIMiddlewareError::SNI(error)))),
            None => Either::Right(self.inner.call(req).map_err(SNIMiddlewareError::inner)),
        }
    }
}

/// Check every host named by the request against the SNI.
///
/// A request can name a host in both the URI and the `Host` header, and a later
/// service may route on either, so all of them must match. A request which
/// names no host is allowed.
fn handle<BIn>(req: &mut Request<BIn>) -> Option<ValidateSNIError> {
    let span = tracing::Span::current();

    // Grab the TLS connection info
    let Some(tls) = req.extensions().get::<TlsConnectionInfo>() else {
        tracing::warn!("Request had no TLS connection info, inferring not a TLS request");
        return None;
    };

    // Each host as written, with its parsed form if it is valid.
    let mut hosts = req
        .uri()
        .authority()
        .map(|a| (a.to_string(), Some(a.clone())))
        .into_iter()
        .chain(req.headers().get_all(header::HOST).iter().map(|value| {
            (
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
                parse_host_header(value),
            )
        }))
        .peekable();

    let Some(sni) = tls.server_name.as_deref() else {
        let host = hosts.next().map(|(host, _)| host);
        tracing::warn!(header=?host, "Rejecting request with missing SNI");
        return Some(ValidateSNIError::MissingSNI {
            host: host.unwrap_or_else(|| "-".into()),
        });
    };

    // Nothing to validate.
    hosts.peek()?;

    for (host, authority) in hosts {
        span.record("host", host.as_str());
        let matches = authority.is_some_and(|a| unbracket(a.host()).eq_ignore_ascii_case(sni));
        if !matches {
            tracing::warn!(header=%host, expected=%sni, "Rejecting request with mismatched SNI and Host");
            return Some(ValidateSNIError::InvalidSNI {
                host,
                sni: sni.to_owned(),
            });
        }
    }

    if let Some(tls) = req.extensions_mut().get_mut::<TlsConnectionInfo>() {
        tls.validated();
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::tls_connection_info;

    #[test]
    fn test_handle_no_sni() {
        let mut req = Request::new(());
        req.headers_mut()
            .insert(header::HOST, "example.com".parse().unwrap());
        req.extensions_mut().insert(TlsConnectionInfo {
            server_name: None,
            ..tls_connection_info()
        });

        let error = handle(&mut req).unwrap();

        assert_eq!(
            error,
            ValidateSNIError::MissingSNI {
                host: "example.com".into()
            }
        );
    }

    #[test]
    fn test_handle_no_host() {
        let mut req = Request::new(());
        req.extensions_mut().insert(TlsConnectionInfo {
            server_name: Some("example.com".into()),
            ..tls_connection_info()
        });

        assert!(handle(&mut req).is_none(), "Missing HOST should not error");
    }

    #[test]
    fn test_handle_mismatched_sni() {
        let mut req = Request::new(());
        req.headers_mut()
            .insert(header::HOST, "example.com".parse().unwrap());
        req.extensions_mut().insert(TlsConnectionInfo {
            server_name: Some("example.org".into()),
            ..tls_connection_info()
        });

        let error = handle(&mut req).unwrap();

        assert_eq!(
            error,
            ValidateSNIError::InvalidSNI {
                host: "example.com".into(),
                sni: "example.org".into()
            }
        );
    }

    #[test]
    fn test_handle_matching_sni() {
        let mut req = Request::new(());
        req.headers_mut()
            .insert(header::HOST, "example.com".parse().unwrap());
        req.extensions_mut().insert(TlsConnectionInfo {
            server_name: Some("example.com".into()),
            ..tls_connection_info()
        });

        assert!(handle(&mut req).is_none());
    }

    #[test]
    fn test_handle_http2_matches_authority() {
        let mut req = Request::builder()
            .uri("https://example.com")
            .body(())
            .unwrap();
        req.extensions_mut().insert(TlsConnectionInfo {
            server_name: Some("example.com".into()),
            ..tls_connection_info()
        });

        assert!(handle(&mut req).is_none());
    }

    #[test]
    fn test_handle_missing_tls_info() {
        let mut req = Request::new(());
        req.headers_mut()
            .insert(header::HOST, "example.com".parse().unwrap());

        assert!(handle(&mut req).is_none());
    }

    fn request(uri: &str, version: http::Version, hosts: &[&str]) -> Request<()> {
        let mut builder = Request::builder().uri(uri).version(version);
        for host in hosts {
            builder = builder.header(header::HOST, *host);
        }
        let mut req = builder.body(()).unwrap();
        req.extensions_mut().insert(TlsConnectionInfo {
            server_name: Some("example.com".into()),
            ..tls_connection_info()
        });
        req
    }

    #[test]
    fn test_handle_rejects_any_mismatched_host() {
        use http::Version;

        for (uri, version, hosts) in [
            ("/", Version::HTTP_2, &["other.com"][..]),
            ("https://other.com/", Version::HTTP_11, &["example.com"]),
            ("https://example.com/", Version::HTTP_11, &["other.com"]),
            ("/", Version::HTTP_11, &["example.com", "other.com"]),
            ("/", Version::HTTP_11, &["other.com/x"]),
            ("/", Version::HTTP_11, &["other.com@example.com"]),
        ] {
            let error = handle(&mut request(uri, version, hosts));
            assert!(
                matches!(error, Some(ValidateSNIError::InvalidSNI { .. })),
                "{version:?} {uri} {hosts:?} should be rejected, got {error:?}"
            );
        }
    }

    #[test]
    fn test_handle_ignores_case_and_port() {
        let mut req = request("/", http::Version::HTTP_11, &["Example.COM:8443"]);

        assert_eq!(handle(&mut req), None);
        let tls = req.extensions().get::<TlsConnectionInfo>().unwrap();
        assert!(tls.validated_server_name);
    }
}
