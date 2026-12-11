//! Declaring whether a transport encrypts its connections.

use std::task::{Context, Poll};

use chateau::client::conn::transport::duplex::DuplexTransport;
use chateau::client::conn::transport::tcp::{SimpleTcpTransport, TcpTransport};
#[cfg(feature = "tls")]
use chateau::client::conn::transport::tls::StaticHostTlsTransport;
#[cfg(target_family = "unix")]
use chateau::client::conn::transport::unix::{StaticAddressUnixTransport, UnixTransport};

/// Whether a transport provides TLS on its own.
///
/// A client without a TLS configuration refuses to send `https` and `wss`
/// requests, unless its transport reports that it encrypts them itself. Every
/// transport used with [`Builder`](crate::client::Builder) must implement this.
///
/// Use [`DeclareTls`] for a transport from another crate.
///
/// ```
/// use hyperdriver::client::conn::transport::TransportTls;
///
/// struct PlaintextTransport;
///
/// impl TransportTls for PlaintextTransport {
///     fn provides_tls(&self) -> bool {
///         false
///     }
/// }
/// ```
pub trait TransportTls {
    /// Returns `true` if connections made for `https` and `wss` URIs are
    /// encrypted by this transport.
    ///
    /// Returning `true` from a transport which doesn't encrypt these
    /// connections sends them in cleartext.
    fn provides_tls(&self) -> bool;
}

/// Wraps a transport to declare whether it provides TLS.
///
/// This is useful for transports from other crates, which can't implement
/// [`TransportTls`] directly.
#[derive(Debug, Clone)]
pub struct DeclareTls<T> {
    transport: T,
    provides_tls: bool,
}

impl<T> DeclareTls<T> {
    /// Wrap `transport`, declaring whether it encrypts connections for
    /// `https` and `wss` URIs.
    pub fn new(transport: T, provides_tls: bool) -> Self {
        Self {
            transport,
            provides_tls,
        }
    }

    /// Unwrap the inner transport.
    pub fn into_inner(self) -> T {
        self.transport
    }
}

impl<T> TransportTls for DeclareTls<T> {
    fn provides_tls(&self) -> bool {
        self.provides_tls
    }
}

impl<T, R> tower::Service<R> for DeclareTls<T>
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

impl<R> TransportTls for TcpTransport<R> {
    fn provides_tls(&self) -> bool {
        false
    }
}

impl<R> TransportTls for SimpleTcpTransport<R> {
    fn provides_tls(&self) -> bool {
        false
    }
}

impl TransportTls for DuplexTransport {
    fn provides_tls(&self) -> bool {
        false
    }
}

#[cfg(target_family = "unix")]
impl<IO> TransportTls for UnixTransport<IO> {
    fn provides_tls(&self) -> bool {
        false
    }
}

#[cfg(target_family = "unix")]
impl<IO> TransportTls for StaticAddressUnixTransport<IO> {
    fn provides_tls(&self) -> bool {
        false
    }
}

#[cfg(feature = "tls")]
impl<T> TransportTls for StaticHostTlsTransport<T> {
    fn provides_tls(&self) -> bool {
        true
    }
}
