//! Auto-TLS implementation
//!

#[cfg(feature = "tls")]
use std::sync::Arc;

use chateau::client::conn::Transport;
#[cfg(feature = "tls")]
use chateau::client::conn::transport::TlsConnectionError;
#[cfg(feature = "tls")]
use chateau::client::conn::transport::TlsRequest;
#[cfg(feature = "tls")]
use rustls::client::ClientConfig;
use tokio::io::AsyncRead;
use tokio::io::AsyncWrite;

use crate::authority;
use crate::client::conn::Stream;
use crate::client::conn::transport::HttpTransport;
#[cfg(feature = "tls")]
use chateau::client::conn::transport::tls::TlsTransport;
use chateau::info::HasConnectionInfo;

/// A transport which requires TLS over the connection regardless of the protocol settings.
///
/// This is useful for prior knowledge requests, or when you want to ensure that a valid TLS connection
/// is used.
#[derive(Debug, Clone)]
pub struct HttpTlsTransport<T> {
    transport: TlsTransport<T>,
}

impl<T> HttpTlsTransport<T> {
    /// A transport that applies TLS with HTTP semantics for identifying the target hostname
    pub fn new(transport: T, config: Arc<ClientConfig>) -> Self {
        Self {
            transport: TlsTransport::new(transport, config),
        }
    }
}

impl<T, B> HttpTransport<B> for HttpTlsTransport<T>
where
    T: HttpTransport<B>,
{
    type Key = T::Key;

    fn provides_tls(&self) -> bool {
        true
    }
}

impl<B, T> tower::Service<&http::Request<B>> for HttpTlsTransport<T>
where
    T: Transport<http::Request<B>> + Sync + Send + 'static,
    <T as Transport<http::Request<B>>>::IO: HasConnectionInfo + AsyncRead + AsyncWrite + Unpin,
    <<T as Transport<http::Request<B>>>::IO as HasConnectionInfo>::Addr: Clone + Send + Unpin,
{
    type Response = Stream<T::IO>;

    type Error = TlsConnectionError<T::Error>;

    type Future = self::future::TransportBraidFuture<T, http::Request<B>>;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        tower::Service::poll_ready(&mut self.transport, cx)
    }

    fn call(&mut self, request: &http::Request<B>) -> Self::Future {
        let tls_domain = get_tls_domain(request);

        let future = connect_tls(&mut self.transport, request, tls_domain);
        self::future::TransportBraidFuture::from_tls(future)
    }
}

#[derive(Debug, Clone)]
enum InnerBraid<T> {
    Plain(T),

    #[cfg(feature = "tls")]
    Tls(TlsTransport<T>),
}

/// A transport that can be used to connect to a remote server, with optional TLS support.
///
/// Without a TLS configuration, connecting to an `https` or `wss` URI fails with
/// [`TlsConnectionError::TlsDisabled`], unless the inner transport
/// [provides TLS](HttpTransport::provides_tls) itself.
#[derive(Debug, Clone)]
pub struct AutoTlsTransport<T> {
    braid: InnerBraid<T>,
}

impl<T: Default> Default for AutoTlsTransport<T> {
    fn default() -> Self {
        #[cfg(feature = "tls")]
        return Self::new(T::default()).with_default_tls();

        #[cfg(not(feature = "tls"))]
        Self::new(T::default())
    }
}

impl<T> AutoTlsTransport<T> {
    /// A transport that can be used to connect to a remote server, with optional TLS support.
    pub fn new(transport: T) -> Self {
        Self {
            braid: InnerBraid::Plain(transport),
        }
    }

    #[cfg(feature = "tls")]
    /// Enable TLS on the transport with the given config.
    pub fn with_tls(self, config: Arc<ClientConfig>) -> Self {
        let transport = TlsTransport::new(self.into_inner(), config);
        Self {
            braid: InnerBraid::Tls(transport),
        }
    }

    #[cfg(feature = "tls")]
    /// Optionally enable TLS on the transport with the given config.
    pub fn with_optional_tls(self, config: Option<Arc<ClientConfig>>) -> Self {
        match config {
            Some(config) => self.with_tls(config),
            None => self,
        }
    }

    #[cfg(feature = "tls")]
    /// Enable TLS on the transport with the default configuration.
    ///
    /// The configuration is not built here. It is built on the first HTTPS
    /// connection, then reused.
    pub fn with_default_tls(self) -> Self {
        let transport = TlsTransport::with_default_config(self.into_inner());
        Self {
            braid: InnerBraid::Tls(transport),
        }
    }

    /// Unwrap the inner IO stream.
    pub fn into_inner(self) -> T {
        match self.braid {
            InnerBraid::Plain(inner) => inner,
            #[cfg(feature = "tls")]
            InnerBraid::Tls(transport) => transport.into_transport(),
        }
    }

    #[cfg(feature = "tls")]
    /// Unwrap the inner IO stream and the TLS config.
    ///
    /// # Panics
    ///
    /// Panics if the default TLS configuration is needed and can't be built.
    pub fn into_parts(self) -> (T, Option<Arc<ClientConfig>>) {
        match self.braid {
            InnerBraid::Plain(inner) => (inner, None),
            InnerBraid::Tls(transport) => {
                let (stream, config) = transport.into_parts();
                (stream, Some(config))
            }
        }
    }

    #[cfg(feature = "tls")]
    /// Get the TLS config, building the default configuration if it has not
    /// been built yet.
    ///
    /// # Panics
    ///
    /// Panics if the default TLS configuration is needed and can't be built.
    pub fn tls_config(&self) -> Option<&Arc<ClientConfig>> {
        match &self.braid {
            InnerBraid::Plain(_) => None,
            InnerBraid::Tls(transport) => Some(transport.config()),
        }
    }

    /// Get a reference to the inner IO stream.
    pub fn inner(&self) -> &T {
        match &self.braid {
            InnerBraid::Plain(inner) => inner,
            #[cfg(feature = "tls")]
            InnerBraid::Tls(transport) => transport.transport(),
        }
    }

    /// Get a mutable reference to the inner IO stream.
    pub fn inner_mut(&mut self) -> &mut T {
        match &mut self.braid {
            InnerBraid::Plain(inner) => inner,
            #[cfg(feature = "tls")]
            InnerBraid::Tls(transport) => transport.transport_mut(),
        }
    }
}

impl<T, B> HttpTransport<B> for AutoTlsTransport<T>
where
    T: HttpTransport<B>,
{
    type Key = T::Key;

    fn provides_tls(&self) -> bool {
        match &self.braid {
            InnerBraid::Plain(inner) => inner.provides_tls(),
            #[cfg(feature = "tls")]
            InnerBraid::Tls(_) => true,
        }
    }
}

impl<B, T> tower::Service<&http::Request<B>> for AutoTlsTransport<T>
where
    T: Transport<http::Request<B>> + HttpTransport<B> + Sync + Send + 'static,
    <T as Transport<http::Request<B>>>::IO: HasConnectionInfo + AsyncRead + AsyncWrite + Unpin,
    <<T as Transport<http::Request<B>>>::IO as HasConnectionInfo>::Addr: Clone + Send + Unpin,
{
    type Response = Stream<T::IO>;

    #[cfg(feature = "tls")]
    type Error = TlsConnectionError<T::Error>;

    #[cfg(not(feature = "tls"))]
    type Error = T::Error;

    type Future = self::future::TransportBraidFuture<T, http::Request<B>>;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        #[cfg(feature = "tls")]
        match &mut self.braid {
            InnerBraid::Plain(inner) => {
                inner.poll_ready(cx).map_err(TlsConnectionError::Connection)
            }
            InnerBraid::Tls(inner) => tower::Service::poll_ready(inner, cx),
        }

        #[cfg(not(feature = "tls"))]
        match &mut self.braid {
            InnerBraid::Plain(inner) => inner.poll_ready(cx),
        }
    }

    fn call(&mut self, request: &http::Request<B>) -> Self::Future {
        let tls_domain = get_tls_domain(request);

        match (&mut self.braid, tls_domain) {
            #[cfg(feature = "tls")]
            (InnerBraid::Plain(inner), _)
                if authority::is_secure_scheme(request.uri()) && !inner.provides_tls() =>
            {
                self::future::TransportBraidFuture::from_tls(
                    chateau::client::conn::transport::tls::future::TlsConnectionFuture::error(
                        TlsConnectionError::TlsDisabled,
                    ),
                )
            }
            (InnerBraid::Plain(inner), _) => {
                tracing::trace!("connecting without TLS");
                self::future::TransportBraidFuture::from_plain(inner.connect(request))
            }
            #[cfg(feature = "tls")]
            (InnerBraid::Tls(inner), Some(domain)) => {
                tracing::trace!("connecting with TLS");
                self::future::TransportBraidFuture::from_tls(connect_tls(
                    inner,
                    request,
                    Some(domain),
                ))
            }
            #[cfg(feature = "tls")]
            (InnerBraid::Tls(inner), None) => {
                tracing::trace!("connecting without TLS");
                self::future::TransportBraidFuture::from_plain(
                    inner.transport_mut().connect(request),
                )
            }
        }
    }
}

/// The name to verify the server's certificate against, if the request needs TLS.
///
/// This comes from the URI alone, which is also what identifies a pooled
/// connection. A `Host` header does not change it.
pub(in crate::client) fn get_tls_domain<B>(request: &http::Request<B>) -> Option<String> {
    //TODO: Allow overriding configuration here via request extensions

    if authority::is_secure_scheme(request.uri()) {
        authority::host(request.uri()).map(str::to_owned)
    } else {
        None
    }
}

/// Start a TLS connection to `domain`.
///
/// A name which TLS can't use is returned as an error here, because
/// `TlsTransport` panics on one.
#[cfg(feature = "tls")]
fn connect_tls<B, T>(
    transport: &mut TlsTransport<T>,
    request: &http::Request<B>,
    domain: Option<String>,
) -> chateau::client::conn::transport::tls::future::TlsConnectionFuture<T, http::Request<B>>
where
    T: Transport<http::Request<B>> + Sync + Send + 'static,
    <T as Transport<http::Request<B>>>::IO: HasConnectionInfo + AsyncRead + AsyncWrite + Unpin,
    <<T as Transport<http::Request<B>>>::IO as HasConnectionInfo>::Addr: Clone + Send + Unpin,
{
    use chateau::client::conn::transport::tls::future::TlsConnectionFuture;

    let invalid = domain.as_deref().and_then(|name| {
        let error = rustls::pki_types::ServerName::try_from(name).err()?;
        Some(format!("invalid TLS server name {name:?}: {error}"))
    });

    if let Some(message) = invalid {
        let error = std::io::Error::new(std::io::ErrorKind::InvalidInput, message);
        return TlsConnectionFuture::error(TlsConnectionError::Handshake(error));
    }

    tower::Service::call(transport, TlsRequest::new(request, domain))
}

pub(in crate::client) mod future {
    use std::{fmt, future::Future};

    use pin_project::pin_project;
    use tokio::io::{AsyncRead, AsyncWrite};

    use chateau::info::HasConnectionInfo;

    #[cfg(feature = "tls")]
    use super::TlsConnectionError;
    use chateau::client::conn::Transport;

    #[pin_project(project=InnerBraidFutureProj)]
    pub(super) enum InnerBraidFuture<T, R>
    where
        T: Transport<R>,
    {
        Plain(#[pin] T::Future),

        #[cfg(feature = "tls")]
        Tls(#[pin] chateau::client::conn::transport::tls::future::TlsConnectionFuture<T, R>),
    }

    impl<R, T: Transport<R>> fmt::Debug for InnerBraidFuture<T, R> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                InnerBraidFuture::Plain(_) => f.debug_struct("Braid::Plain").finish(),

                #[cfg(feature = "tls")]
                InnerBraidFuture::Tls(_) => f.debug_struct("Braid::Tls").finish(),
            }
        }
    }

    #[pin_project]
    #[derive(Debug)]
    pub struct TransportBraidFuture<T, R>
    where
        T: Transport<R>,
    {
        #[pin]
        inner: InnerBraidFuture<T, R>,
    }

    impl<T, R> TransportBraidFuture<T, R>
    where
        T: Transport<R>,
    {
        pub(super) fn from_plain(fut: T::Future) -> Self {
            Self {
                inner: InnerBraidFuture::Plain(fut),
            }
        }

        #[cfg(feature = "tls")]
        pub(super) fn from_tls(
            fut: chateau::client::conn::transport::tls::future::TlsConnectionFuture<T, R>,
        ) -> Self {
            Self {
                inner: InnerBraidFuture::Tls(fut),
            }
        }
    }

    impl<T, R> Future for TransportBraidFuture<T, R>
    where
        T: Transport<R>,
        <T as Transport<R>>::IO: HasConnectionInfo + AsyncRead + AsyncWrite + Unpin,
        <<T as Transport<R>>::IO as HasConnectionInfo>::Addr: Clone + Send + Unpin,
    {
        #[cfg(feature = "tls")]
        type Output = Result<super::Stream<T::IO>, super::TlsConnectionError<T::Error>>;

        #[cfg(not(feature = "tls"))]
        type Output = Result<super::Stream<T::IO>, T::Error>;

        fn poll(
            self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Self::Output> {
            #[cfg(feature = "tls")]
            match self.project().inner.project() {
                InnerBraidFutureProj::Plain(fut) => fut
                    .poll(cx)
                    .map_ok(super::Stream::new)
                    .map_err(TlsConnectionError::Connection),
                InnerBraidFutureProj::Tls(fut) => fut.poll(cx).map_ok(|tls_stream| {
                    use chateau::stream::tls::OptTlsStream;

                    use crate::client::conn::Stream;

                    Stream::from(OptTlsStream::Tls(tls_stream))
                }),
            }

            #[cfg(not(feature = "tls"))]
            match self.project().inner.project() {
                InnerBraidFutureProj::Plain(fut) => fut.poll(cx).map_ok(super::Stream::new),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn domain(uri: &str, host: Option<&str>) -> Option<String> {
        let mut request = http::Request::get(uri);
        if let Some(host) = host {
            request = request.header(http::header::HOST, host);
        }
        get_tls_domain(&request.body(()).unwrap())
    }

    #[test]
    fn tls_domain_ignores_host_header() {
        for host in ["example.com", "example.com:8443"] {
            assert_eq!(
                domain("https://127.0.0.1:8443/", Some(host)).as_deref(),
                Some("127.0.0.1")
            );
        }
    }

    #[test]
    fn tls_domain_for_ipv6_literal() {
        assert_eq!(domain("https://[::1]:8443/", None).as_deref(), Some("::1"));
    }

    #[test]
    fn tls_domain_requires_secure_scheme() {
        assert_eq!(
            domain("wss://example.com/", None).as_deref(),
            Some("example.com")
        );
        assert_eq!(domain("http://example.com/", None), None);
        assert_eq!(domain("/path", None), None);
    }
}
