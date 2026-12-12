//! What the client needs to know about a transport, beyond how to connect.

use std::fmt;
use std::marker::PhantomData;
use std::task::{Context, Poll};

use chateau::client::conn::transport::duplex::DuplexTransport;
use chateau::client::conn::transport::tcp::{SimpleTcpTransport, TcpTransport};
#[cfg(feature = "tls")]
use chateau::client::conn::transport::tls::StaticHostTlsTransport;
#[cfg(target_family = "unix")]
use chateau::client::conn::transport::unix::StaticAddressUnixTransport;
use chateau::client::pool::Key;

use crate::client::Origin;
use crate::client::conn::dns::GaiResolver;

/// A transport which can be used for HTTP requests with bodies of type `B`.
///
/// Every transport used with [`Builder`](crate::client::Builder) must
/// implement this, to say which requests can share a connection and whether
/// the transport encrypts them.
///
/// Use [`DeclareTransport`] for a transport from another crate.
///
/// ```
/// use hyperdriver::client::Origin;
/// use hyperdriver::client::conn::transport::HttpTransport;
///
/// // Connects to the host and port in the URI, without encryption.
/// struct PlaintextTransport;
///
/// impl<B> HttpTransport<B> for PlaintextTransport {
///     type Key = Origin;
///
///     fn provides_tls(&self) -> bool {
///         false
///     }
/// }
/// ```
pub trait HttpTransport<B> {
    /// The connection pool key, which holds everything in a request that
    /// affects the connection this transport makes for it.
    ///
    /// Requests with equal keys may be sent on the same connection. A transport
    /// which picks where to connect using something outside the URI, such as a
    /// request extension, must include it in the key, or requests will be sent
    /// to the wrong server.
    ///
    /// The key must also cover the [`Origin`], because the client decides
    /// whether to use TLS, and which server name to verify, from the URI.
    /// [`Origin`] alone is the right key for a transport which reads nothing
    /// else from the request.
    type Key: Key<http::Request<B>> + Send + 'static;

    /// Returns `true` if connections made for `https` and `wss` URIs are
    /// encrypted by this transport.
    ///
    /// A client without a TLS configuration refuses to send these requests
    /// unless this returns `true`. Returning `true` from a transport which
    /// doesn't encrypt these connections sends them in cleartext.
    fn provides_tls(&self) -> bool;
}

/// Wraps a transport to declare its pool key and whether it provides TLS.
///
/// This is useful for transports from other crates, which can't implement
/// [`HttpTransport`] directly. `K` is the pool key, see
/// [`HttpTransport::Key`] for what it must contain.
///
/// ```
/// use hyperdriver::client::Origin;
/// use hyperdriver::client::conn::transport::DeclareTransport;
/// use hyperdriver::client::conn::transport::duplex::DuplexTransport;
///
/// let (client, _server) = hyperdriver::stream::duplex::pair();
/// let transport = DuplexTransport::new(1024, client);
///
/// // This transport doesn't encrypt connections.
/// let transport = DeclareTransport::<_, Origin>::new(transport, false);
/// ```
pub struct DeclareTransport<T, K> {
    transport: T,
    provides_tls: bool,
    key: PhantomData<fn() -> K>,
}

impl<T, K> DeclareTransport<T, K> {
    /// Wrap `transport`, declaring whether it encrypts connections for
    /// `https` and `wss` URIs.
    pub fn new(transport: T, provides_tls: bool) -> Self {
        Self {
            transport,
            provides_tls,
            key: PhantomData,
        }
    }

    /// Unwrap the inner transport.
    pub fn into_inner(self) -> T {
        self.transport
    }
}

impl<T: fmt::Debug, K> fmt::Debug for DeclareTransport<T, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeclareTransport")
            .field("transport", &self.transport)
            .field("provides_tls", &self.provides_tls)
            .finish()
    }
}

impl<T: Clone, K> Clone for DeclareTransport<T, K> {
    fn clone(&self) -> Self {
        Self {
            transport: self.transport.clone(),
            provides_tls: self.provides_tls,
            key: PhantomData,
        }
    }
}

impl<T, K, B> HttpTransport<B> for DeclareTransport<T, K>
where
    K: Key<http::Request<B>> + Send + 'static,
{
    type Key = K;

    fn provides_tls(&self) -> bool {
        self.provides_tls
    }
}

impl<T, K, R> tower::Service<R> for DeclareTransport<T, K>
where
    T: tower::Service<R>,
{
    type Response = T::Response;
    type Error = T::Error;
    type Future = T::Future;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.transport.poll_ready(cx)
    }

    fn call(&mut self, req: R) -> Self::Future {
        self.transport.call(req)
    }
}

// Only for `GaiResolver`: another resolver is handed the whole request, and may
// pick an address using more than the origin.
impl<B> HttpTransport<B> for TcpTransport<GaiResolver> {
    type Key = Origin;

    fn provides_tls(&self) -> bool {
        false
    }
}

impl<B> HttpTransport<B> for SimpleTcpTransport<GaiResolver> {
    type Key = Origin;

    fn provides_tls(&self) -> bool {
        false
    }
}

impl<B> HttpTransport<B> for DuplexTransport {
    type Key = Origin;

    fn provides_tls(&self) -> bool {
        false
    }
}

#[cfg(target_family = "unix")]
impl<IO, B> HttpTransport<B> for StaticAddressUnixTransport<IO> {
    type Key = Origin;

    fn provides_tls(&self) -> bool {
        false
    }
}

#[cfg(feature = "tls")]
impl<T, B> HttpTransport<B> for StaticHostTlsTransport<T>
where
    T: HttpTransport<B>,
{
    type Key = T::Key;

    fn provides_tls(&self) -> bool {
        true
    }
}
