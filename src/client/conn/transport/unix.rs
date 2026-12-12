//! Unix Domain Socket transport implementation for client connections.
//!
//! This module contains the [`UnixExtensionTransport`] type, which is a [`tower::Service`] that connects to
//! Unix domain sockets. Unlike TCP transports, Unix sockets use filesystem paths as addresses.
//!
//! The transport takes the socket address from a [`UnixAddr`]
//! request extension. Pooled connections are only reused for requests with the same
//! address, see [`UnixKey`].

use std::future::Future;

use chateau::client::pool::{Key, KeyError};

pub use chateau::client::conn::transport::unix::{
    StaticAddressUnixTransport, UnixConnectionError, UnixRequest, UnixTransport,
    UnixTransportConfig,
};
use chateau::stream::unix::{UnixAddr, UnixStream};

use super::HttpTransport;
use crate::BoxFuture;
use crate::client::Origin;

/// Transport which looks up the target unix address in the request extensions.
#[derive(Debug, Clone)]
pub struct UnixExtensionTransport<T> {
    transport: T,
}

impl<T> From<T> for UnixExtensionTransport<T> {
    fn from(transport: T) -> Self {
        Self { transport }
    }
}

impl<T> UnixExtensionTransport<T> {
    /// Create a new UnixExtension transport from a unix transport.
    pub fn new(transport: T) -> Self {
        Self { transport }
    }
}

impl<T, B> HttpTransport<B> for UnixExtensionTransport<T> {
    type Key = UnixKey;

    fn provides_tls(&self) -> bool {
        // The connection is always a bare `UnixStream`.
        false
    }
}

/// Pool key for [`UnixExtensionTransport`]: the origin of the request, and the
/// socket it is sent to.
#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct UnixKey {
    origin: Origin,
    // A request without an address gets its own key, so it is never given a
    // pooled connection and the transport reports the missing address.
    address: Option<UnixAddr>,
}

impl UnixKey {
    /// The origin of the request URI.
    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    /// The socket named by the [`UnixAddr`] request extension, if there is one.
    pub fn address(&self) -> Option<&UnixAddr> {
        self.address.as_ref()
    }
}

impl<B> Key<http::Request<B>> for UnixKey {
    fn build_key(request: &http::Request<B>) -> Result<Self, KeyError> {
        Ok(Self {
            origin: request.uri().into(),
            address: request.extensions().get::<UnixAddr>().cloned(),
        })
    }
}

impl<T, B, F> tower::Service<&http::Request<B>> for UnixExtensionTransport<T>
where
    T: for<'a> tower::Service<
            UnixRequest<&'a http::Request<B>>,
            Error = UnixConnectionError,
            Response = UnixStream,
            Future = F,
        > + Clone
        + Send
        + 'static,
    F: Future<Output = Result<UnixStream, UnixConnectionError>> + Send + 'static,
    B: Send + 'static,
{
    type Response = UnixStream;

    type Error = UnixConnectionError;

    type Future = BoxFuture<'static, Result<Self::Response, Self::Error>>;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.transport.poll_ready(cx)
    }

    fn call(&mut self, req: &http::Request<B>) -> Self::Future {
        let transport = self.transport.clone();
        let mut transport = std::mem::replace(&mut self.transport, transport);
        let address = req
            .extensions()
            .get::<UnixAddr>()
            .cloned()
            .ok_or(UnixConnectionError::NoAddress);
        let connector = address.map(|addr| transport.call(UnixRequest::new(req, addr)));

        Box::pin(async move {
            let stream = connector?.await?;
            Ok(stream)
        })
    }
}
