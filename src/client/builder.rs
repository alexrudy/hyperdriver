use std::sync::Arc;
use std::time::Duration;

use chateau::client::conn::service::ClientExecutorService;

#[cfg(feature = "tls")]
use crate::client::conn::Stream;
use http::HeaderValue;
use http_body::Body;
#[cfg(feature = "tls")]
use rustls::ClientConfig;
#[cfg(feature = "tls")]
use tokio::io::{AsyncRead, AsyncWrite};
use tower::ServiceBuilder;
use tower::layer::util::{Identity, Stack};
use tower_http::follow_redirect::FollowRedirectLayer;
use tower_http::follow_redirect::policy;
use tower_http::set_header::SetRequestHeaderLayer;

use super::conn::dns::GaiResolver;
use super::conn::protocol::auto;
use crate::BoxError;
use crate::client::conn::transport::HttpTransport;
#[cfg(feature = "tls")]
use crate::client::conn::{AutoTlsTransport, tls::future::TransportBraidFuture};
#[cfg(feature = "tls")]
use crate::client::default_tls_config;
use crate::client::{Client, conn::protocol::auto::AlpnHttpConnectionBuilder};
use crate::service::IncomingResponseLayer;
use crate::service::OptionLayerExt;
use crate::service::TimeoutLayer;
use crate::service::{Http1ChecksLayer, Http2ChecksLayer, HttpConnectionInfo, SetHostHeaderLayer};
#[cfg(not(feature = "tls"))]
use crate::{authority::is_secure_scheme, service::PreprocessLayer};
use chateau::client::ConnectionPoolLayer;
use chateau::client::conn::Connection;
use chateau::client::conn::Protocol;
use chateau::client::conn::Transport;
#[cfg(feature = "tls")]
use chateau::client::conn::transport::TlsConnectionError;
use chateau::client::conn::transport::tcp::{TcpTransport, TcpTransportConfig};
use chateau::client::pool::{PoolableConnection, PoolableStream};
use chateau::info::HasConnectionInfo;
use chateau::services::SharedService;

/// The TLS setting of a [`Builder`].
#[cfg(feature = "tls")]
#[derive(Debug)]
// Not boxed: the builder is short-lived and has one of these.
#[allow(clippy::large_enum_variant)]
enum TlsSetting {
    /// Use the default configuration, which is not built until it is needed.
    Default,

    /// Use this configuration, or no TLS at all.
    Explicit(Option<ClientConfig>),
}

/// A builder for a client.
#[derive(Debug)]
pub struct Builder<T, P, RP = policy::Standard, S = Identity, BIn = crate::Body, BOut = crate::Body>
{
    transport: T,
    protocol: P,
    builder: ServiceBuilder<S>,
    user_agent: Option<String>,
    redirect: Option<RP>,
    timeout: Option<Duration>,
    #[cfg(feature = "tls")]
    tls: TlsSetting,
    pool: Option<chateau::client::PoolConfig>,
    body: std::marker::PhantomData<fn(BIn) -> BOut>,
}

impl Builder<(), (), policy::Standard> {
    /// Create a new, empty builder
    pub fn new() -> Self {
        Self {
            transport: (),
            protocol: (),
            builder: ServiceBuilder::new(),
            user_agent: None,
            redirect: None,
            timeout: None,
            #[cfg(feature = "tls")]
            tls: TlsSetting::Explicit(None),
            pool: None,
            body: std::marker::PhantomData,
        }
    }
}

impl Default
    for Builder<
        TcpTransport<GaiResolver>,
        AlpnHttpConnectionBuilder<crate::Body>,
        policy::Standard,
        Identity,
        crate::Body,
        crate::Body,
    >
{
    fn default() -> Self {
        Self {
            transport: Default::default(),
            protocol: Default::default(),
            builder: ServiceBuilder::new(),
            user_agent: None,
            redirect: Some(policy::Standard::default()),
            timeout: Some(Duration::from_secs(30)),
            #[cfg(feature = "tls")]
            tls: TlsSetting::Default,
            pool: Some(Default::default()),
            body: std::marker::PhantomData,
        }
    }
}

impl<T, P, RP, S, BIn, BOut> Builder<T, P, RP, S, BIn, BOut> {
    /// Use the provided TCP configuration.
    pub fn with_tcp(
        self,
        config: TcpTransportConfig,
    ) -> Builder<TcpTransport<GaiResolver>, P, RP, S, BIn, BOut> {
        Builder {
            transport: TcpTransport::new(GaiResolver::new(), Arc::new(config)),
            protocol: self.protocol,
            builder: self.builder,
            user_agent: self.user_agent,
            redirect: self.redirect,
            timeout: self.timeout,
            #[cfg(feature = "tls")]
            tls: self.tls,
            pool: self.pool,
            body: self.body,
        }
    }

    /// Provide a custom transport
    pub fn with_transport<T2>(self, transport: T2) -> Builder<T2, P, RP, S, BIn, BOut> {
        Builder {
            transport,
            protocol: self.protocol,
            builder: self.builder,
            user_agent: self.user_agent,
            redirect: self.redirect,
            timeout: self.timeout,
            #[cfg(feature = "tls")]
            tls: self.tls,
            pool: self.pool,
            body: self.body,
        }
    }

    /// Get a mutable reference to the transport configuration
    pub fn transport(&mut self) -> &mut T {
        &mut self.transport
    }
}

#[cfg(feature = "tls")]
impl<T, P, RP, S, BIn, BOut> Builder<T, P, RP, S, BIn, BOut> {
    /// Disable TLS
    ///
    /// Requests for `https` and `wss` URIs will fail, unless the transport
    /// [provides TLS](HttpTransport::provides_tls) itself.
    pub fn without_tls(mut self) -> Self {
        self.tls = TlsSetting::Explicit(None);
        self
    }

    /// Use the provided TLS configuration.
    pub fn with_tls(mut self, config: ClientConfig) -> Self {
        self.tls = TlsSetting::Explicit(Some(config));
        self
    }

    /// Use the default TLS configuration with native root certificates.
    ///
    /// The configuration is not built here. It is built on the first HTTPS
    /// connection, and a failure to build it is returned as an error from
    /// that request.
    pub fn with_default_tls(mut self) -> Self {
        self.tls = TlsSetting::Default;
        self
    }

    /// TLS configuration.
    ///
    /// If the builder is using the default configuration, this builds it now so
    /// that it can be modified.
    ///
    /// # Panics
    ///
    /// Panics if the default configuration is needed and can't be built.
    pub fn tls(&mut self) -> &mut Option<ClientConfig> {
        if matches!(self.tls, TlsSetting::Default) {
            self.tls = TlsSetting::Explicit(Some(default_tls_config()));
        }

        match &mut self.tls {
            TlsSetting::Explicit(config) => config,
            TlsSetting::Default => unreachable!("default TLS config was just built"),
        }
    }
}

#[cfg(not(feature = "tls"))]
impl<T, P, RP, S, BIn, BOut> Builder<T, P, RP, S, BIn, BOut> {
    /// Disable TLS
    pub fn without_tls(self) -> Self {
        self
    }
}

impl<T, P, RP, S, BIn, BOut> Builder<T, P, RP, S, BIn, BOut> {
    /// Connection pool configuration.
    pub fn pool(&mut self) -> Option<&mut chateau::client::PoolConfig> {
        self.pool.as_mut()
    }

    /// Use the provided connection pool configuration.
    pub fn with_pool(mut self, pool: chateau::client::PoolConfig) -> Self {
        self.pool = Some(pool);
        self
    }

    /// Configure the default pool settings
    pub fn with_default_pool(mut self) -> Self {
        self.pool = Some(Default::default());
        self
    }

    /// Disable connection pooling.
    pub fn without_pool(mut self) -> Self {
        self.pool = None;
        self
    }
}

impl<T, P, RP, S, BIn, BOut> Builder<T, P, RP, S, BIn, BOut> {
    /// Use the auto-HTTP Protocol
    pub fn with_auto_http(
        self,
    ) -> Builder<T, auto::AlpnHttpConnectionBuilder<BIn>, RP, S, BIn, BOut> {
        Builder {
            transport: self.transport,
            protocol: auto::AlpnHttpConnectionBuilder::default(),
            builder: self.builder,
            user_agent: self.user_agent,
            redirect: self.redirect,
            timeout: self.timeout,
            #[cfg(feature = "tls")]
            tls: self.tls,
            pool: self.pool,
            body: self.body,
        }
    }

    /// Use the provided HTTP connection configuration.
    pub fn with_protocol<P2>(self, protocol: P2) -> Builder<T, P2, RP, S, BIn, BOut> {
        Builder {
            transport: self.transport,
            protocol,
            builder: self.builder,
            user_agent: self.user_agent,
            redirect: self.redirect,
            timeout: self.timeout,
            #[cfg(feature = "tls")]
            tls: self.tls,
            pool: self.pool,
            body: self.body,
        }
    }

    /// HTTP connection configuration.
    pub fn protocol(&mut self) -> &mut P {
        &mut self.protocol
    }
}

impl<T, P, RP, S, BIn, BOut> Builder<T, P, RP, S, BIn, BOut> {
    /// Set the User-Agent header.
    pub fn with_user_agent(mut self, user_agent: String) -> Self {
        self.user_agent = Some(user_agent);
        self
    }

    /// Get the user agent currently configured
    pub fn user_agent(&self) -> Option<&str> {
        self.user_agent.as_deref()
    }
}

impl<T, P, RP, S, BIn, BOut> Builder<T, P, RP, S, BIn, BOut> {
    /// Set the redirect policy. See [`policy`] for more information.
    pub fn with_redirect_policy<RP2>(self, policy: RP2) -> Builder<T, P, RP2, S, BIn, BOut> {
        Builder {
            transport: self.transport,
            protocol: self.protocol,
            builder: self.builder,
            user_agent: self.user_agent,
            redirect: Some(policy),
            timeout: self.timeout,
            #[cfg(feature = "tls")]
            tls: self.tls,
            pool: self.pool,
            body: self.body,
        }
    }

    /// Disable redirects.
    pub fn without_redirects(self) -> Builder<T, P, policy::Standard, S, BIn, BOut> {
        Builder {
            transport: self.transport,
            protocol: self.protocol,
            user_agent: self.user_agent,
            builder: self.builder,
            redirect: None,
            timeout: self.timeout,
            #[cfg(feature = "tls")]
            tls: self.tls,
            pool: self.pool,
            body: self.body,
        }
    }

    /// Set the standard redirect policy. See [`policy::Standard`] for more information.
    pub fn with_standard_redirect_policy(self) -> Builder<T, P, policy::Standard, S, BIn, BOut> {
        Builder {
            transport: self.transport,
            protocol: self.protocol,
            builder: self.builder,
            user_agent: self.user_agent,
            redirect: Some(policy::Standard::default()),
            timeout: self.timeout,
            #[cfg(feature = "tls")]
            tls: self.tls,
            pool: self.pool,
            body: self.body,
        }
    }

    /// Configured redirect policy.
    pub fn redirect_policy(&mut self) -> Option<&mut RP> {
        self.redirect.as_mut()
    }
}

impl<T, P, RP, S, BIn, BOut> Builder<T, P, RP, S, BIn, BOut> {
    /// Set the timeout for requests.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Get the timeout for requests.
    pub fn timeout(&self) -> Option<Duration> {
        self.timeout
    }

    /// Disable request timeouts.
    pub fn without_timeout(mut self) -> Self {
        self.timeout = None;
        self
    }

    /// Set the timeout for requests with an Option.
    pub fn with_optional_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.timeout = timeout;
        self
    }
}

impl<T, P, RP, S, BIn, BOut> Builder<T, P, RP, S, BIn, BOut> {
    /// Add a layer to the service under construction
    pub fn with_body<B2In, B2Out>(self) -> Builder<T, P, RP, S, B2In, B2Out>
    where
        B2In: Default + Body + Unpin + Send + 'static,
        <B2In as Body>::Data: Send,
        <B2In as Body>::Error: Into<BoxError>,
        B2Out: From<hyper::body::Incoming> + Body + Unpin + Send + 'static,
    {
        Builder {
            transport: self.transport,
            protocol: self.protocol,
            builder: self.builder,
            user_agent: self.user_agent,
            redirect: self.redirect,
            timeout: self.timeout,
            #[cfg(feature = "tls")]
            tls: self.tls,
            pool: self.pool,
            body: std::marker::PhantomData,
        }
    }
}

impl<T, P, RP, S, BIn, BOut> Builder<T, P, RP, S, BIn, BOut> {
    /// Add a layer to the service under construction
    pub fn layer<L>(self, layer: L) -> Builder<T, P, RP, Stack<L, S>, BIn, BOut> {
        Builder {
            transport: self.transport,
            protocol: self.protocol,
            builder: self.builder.layer(layer),
            user_agent: self.user_agent,
            redirect: self.redirect,
            timeout: self.timeout,
            #[cfg(feature = "tls")]
            tls: self.tls,
            pool: self.pool,
            body: self.body,
        }
    }
}

#[cfg(feature = "metrics")]
impl<T, RP, S, BIn, BOut> Builder<T, AlpnHttpConnectionBuilder<BIn>, RP, S, BIn, BOut> {
    /// Record metrics for this client's requests, connections and connection pool.
    ///
    /// `name` is the `client` label, and the `pool` label unless the pool already has a
    /// name. Use a fixed name, because metrics are kept for every name ever used. The
    /// metrics are listed in [`crate::metrics`] and [`chateau::metrics`].
    ///
    /// Call this after configuring the protocol and the pool, as replacing either of them
    /// loses its name. Requests are measured with a [`MetricsLayer`], in the same place
    /// as a layer added with [`layer`](Self::layer): timeouts and redirects are included,
    /// along with any layers added after this.
    ///
    /// This is only available for the automatic HTTP protocol. With another protocol, add
    /// a [`MetricsLayer`] and set the pool's name. Open connections are not counted.
    ///
    /// [`MetricsLayer`]: crate::service::MetricsLayer
    pub fn with_metrics(
        mut self,
        name: impl Into<Arc<str>>,
    ) -> Builder<
        T,
        AlpnHttpConnectionBuilder<BIn>,
        RP,
        Stack<crate::service::MetricsLayer, S>,
        BIn,
        BOut,
    > {
        let name = name.into();
        self.protocol = self.protocol.with_metrics(name.clone());
        if let Some(pool) = &mut self.pool {
            pool.name.get_or_insert_with(|| String::from(&*name).into());
        }
        self.layer(crate::service::MetricsLayer::client(name))
    }
}

#[cfg(not(feature = "tls"))]
impl<T, P, RP, S, BIn, BOut> Builder<T, P, RP, S, BIn, BOut>
where
    T: Transport<http::Request<BIn>> + HttpTransport<BIn> + Clone + Send + Sync + 'static,
    T::Error: Into<BoxError>,
    <T as Transport<http::Request<BIn>>>::IO:
        PoolableStream + tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    <<T as Transport<http::Request<BIn>>>::IO as HasConnectionInfo>::Addr: Unpin + Clone + Send,
    P: Protocol<<T as Transport<http::Request<BIn>>>::IO, http::Request<BIn>>
        + Clone
        + Send
        + Sync
        + 'static,
    <P as Protocol<<T as Transport<http::Request<BIn>>>::IO, http::Request<BIn>>>::Error:
        Into<BoxError>,
    <P as Protocol<<T as Transport<http::Request<BIn>>>::IO, http::Request<BIn>>>::Connection:
        Connection<http::Request<BIn>, Response = http::Response<hyper::body::Incoming>>
            + HttpConnectionInfo<BIn>
            + PoolableConnection<http::Request<BIn>>,
    <<P as chateau::client::conn::Protocol<
        <T as Transport<http::Request<BIn>>>::IO,
        http::Request<BIn>,
    >>::Connection as Connection<http::Request<BIn>>>::Error: Into<BoxError>,
    RP: policy::Policy<BIn, super::Error> + Clone + Send + Sync + 'static,
    S: tower::Layer<SharedService<http::Request<BIn>, http::Response<BOut>, super::Error>>,
    S::Service: tower::Service<http::Request<BIn>, Response = http::Response<BOut>, Error = super::Error>
        + Clone
        + Send
        + Sync
        + 'static,
    <S::Service as tower::Service<http::Request<BIn>>>::Future: Send + 'static,
    BIn: Default + Body + Unpin + Send + 'static,
    <BIn as Body>::Data: Send,
    <BIn as Body>::Error: Into<BoxError>,
    BOut: From<hyper::body::Incoming> + Body + Unpin + Send + 'static,
{
    /// Build a client service with the configured layers
    pub fn build_service(
        self,
    ) -> SharedService<http::Request<BIn>, http::Response<BOut>, super::Error> {
        let user_agent = if let Some(ua) = self.user_agent {
            HeaderValue::from_str(&ua).expect("user-agent should be a valid http header")
        } else {
            HeaderValue::from_static(concat!(
                env!("CARGO_PKG_NAME"),
                "/",
                env!("CARGO_PKG_VERSION")
            ))
        };

        let executor = ServiceBuilder::new()
            .layer(SetHostHeaderLayer::new())
            .layer(Http2ChecksLayer::new())
            .layer(Http1ChecksLayer::new())
            .service(ClientExecutorService::new());

        // Applied below the redirect layer, so that redirects are checked too.
        let provides_tls = self.transport.provides_tls();
        let require_tls = PreprocessLayer::new(move |request: http::Request<BIn>| {
            if !provides_tls && is_secure_scheme(request.uri()) {
                return Err(super::Error::Transport(
                    "TLS is not enabled, can't connect to https: enable the `tls` feature".into(),
                ));
            }
            Ok(request)
        });

        let middleware = self
            .builder
            .layer(SharedService::layer())
            .check_service::<_, _, _, super::Error>()
            .optional(
                self.timeout
                    .map(|d| TimeoutLayer::new(|| super::Error::RequestTimeout, d)),
            )
            .optional(self.redirect.map(FollowRedirectLayer::with_policy))
            .layer(SetRequestHeaderLayer::if_not_present(
                http::header::USER_AGENT,
                user_agent,
            ))
            .layer(IncomingResponseLayer::new());

        SharedService::new(
            middleware
                .layer(require_tls)
                .map_err(super::Error::from)
                .layer(
                    ConnectionPoolLayer::<_, _, http::Request<BIn>, <T as HttpTransport<BIn>>::Key>::new(
                        self.transport,
                        self.protocol,
                    )
                    .with_optional_pool(self.pool.clone()),
                )
                .service(executor),
        )
    }
}

#[cfg(feature = "tls")]
impl<T, P, RP, S, BIn, BOut> Builder<T, P, RP, S, BIn, BOut>
where
    T: Transport<http::Request<BIn>> + HttpTransport<BIn> + Clone + Send + Sync + 'static,
    T::Error: Into<BoxError>,
    <T as Transport<http::Request<BIn>>>::IO: PoolableStream + HasConnectionInfo + AsyncRead + AsyncWrite + Unpin,
    <<T as Transport<http::Request<BIn>>>::IO as HasConnectionInfo>::Addr: Clone + Send + Unpin,
    P: Protocol<Stream<<T as Transport<http::Request<BIn>>>::IO>, http::Request<BIn>> + Clone + Send + Sync + 'static,
    <P as Protocol<Stream<<T as Transport<http::Request<BIn>>>::IO>, http::Request<BIn>>>::Error: Into<BoxError>,
    <P as Protocol<Stream<<T as Transport<http::Request<BIn>>>::IO>, http::Request<BIn>>>::Connection: Connection<http::Request<BIn>, Response = http::Response<hyper::body::Incoming>>
        + HttpConnectionInfo<BIn>
        + PoolableConnection<http::Request<BIn>>,
    <<P as chateau::client::conn::Protocol<Stream<<T as Transport<http::Request<BIn>>>::IO>, http::Request<BIn>>>::Connection as Connection<http::Request<BIn>>>::Error: Into<BoxError>,
    RP: policy::Policy<BIn, super::Error> + Clone + Send + Sync + 'static,
    S: tower::Layer<SharedService<http::Request<BIn>, http::Response<BOut>, super::Error>>,
    S::Service: tower::Service<http::Request<BIn>, Response = http::Response<BOut>, Error = super::Error>
        + Clone
        + Send
        + Sync
        + 'static,
    <S::Service as tower::Service<http::Request<BIn>>>::Future: Send + 'static,
    BIn: Default + Body + Unpin + Send + 'static,
    <BIn as Body>::Data: Send,
    // <BIn as Body>::Error: Into<BoxError>,
    BOut: From<hyper::body::Incoming> + Body + Unpin + Send + 'static,
{
    /// Build a client service with the configured layers
    pub fn build_service(
        self,
    ) -> SharedService<http::Request<BIn>, http::Response<BOut>, super::Error> {
        let user_agent = if let Some(ua) = self.user_agent {
            HeaderValue::from_str(&ua).expect("user-agent should be a valid http header")
        } else {
            HeaderValue::from_static(concat!(
                env!("CARGO_PKG_NAME"),
                "/",
                env!("CARGO_PKG_VERSION")
            ))
        };

        let middleware = self
            .builder
            .layer(SharedService::layer())
            .optional(
                self.timeout
                    .map(|d| TimeoutLayer::new(|| super::Error::RequestTimeout, d)),
            )
            .optional(self.redirect.map(FollowRedirectLayer::with_policy))
            .layer(SetRequestHeaderLayer::if_not_present(
                http::header::USER_AGENT,
                user_agent,
            ))
            .layer(IncomingResponseLayer::new());

        let executor = ServiceBuilder::new()
            .layer(SetHostHeaderLayer::new())
            .layer(Http2ChecksLayer::new())
            .layer(Http1ChecksLayer::new())
            .service(ClientExecutorService::new());

        let transport = AutoTlsTransport::new(self.transport);
        let transport = match self.tls {
            TlsSetting::Default => transport.with_default_tls(),
            TlsSetting::Explicit(config) => transport.with_optional_tls(config.map(Arc::new)),
        };

        SharedService::new(
                middleware
                    .check_service::<_, http::Request<BIn>, http::Response<BOut>, super::Error>()
                    .map_err(super::Error::from)
                    .layer(
                        ConnectionPoolLayer::<_, _, http::Request<BIn>, <T as HttpTransport<BIn>>::Key>::new(
                            transport,
                            self.protocol,
                        )
                        .with_optional_pool(self.pool.clone()),
                    )
                    .service(executor),
            )

    }
}

#[cfg(not(feature = "tls"))]
impl< T, P, RP, S> Builder<T, P, RP, S, crate::Body, crate::Body>
where
    T: Transport<http::Request<crate::Body>> + HttpTransport<crate::Body> + Clone + Send + Sync + 'static,
    T::Error: Into<BoxError>,
    <T as Transport<http::Request<crate::Body>>>::IO: PoolableStream + tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    <<T as Transport<http::Request<crate::Body>>>::IO as HasConnectionInfo>::Addr: Unpin + Clone + Send,
    P: Protocol<<T as Transport<http::Request<crate::Body>>>::IO, http::Request<crate::Body>> + Clone + Send + Sync + 'static,
    <P as Protocol<<T as Transport<http::Request<crate::Body>>>::IO, http::Request<crate::Body>>>::Error: Into<BoxError>,
    <P as Protocol<<T as Transport<http::Request<crate::Body>>>::IO, http::Request<crate::Body>>>::Connection: Connection<http::Request<crate::Body>, Response = http::Response<hyper::body::Incoming>>
        + HttpConnectionInfo<crate::Body>
        + PoolableConnection<http::Request<crate::Body>>,
    <<P as chateau::client::conn::Protocol<<T as Transport<http::Request<crate::Body>>>::IO, http::Request<crate::Body>>>::Connection as Connection<http::Request<crate::Body>>>::Error: Into<BoxError>,
    RP: policy::Policy<crate::Body, super::Error> + Clone + Send + Sync + 'static,
    S: tower::Layer<SharedService<http::Request<crate::Body>, http::Response<crate::Body>, super::Error>>,
    S::Service: tower::Service<http::Request<crate::Body>, Response = http::Response<crate::Body>, Error=super::Error>
        + Clone
        + Send
        + Sync
        + 'static,
    <S::Service as tower::Service<http::Request<crate::Body>>>::Future: Send + 'static,
{
    /// Build the client.
    pub fn build(self) -> Client {
        Client::new_from_service(self.build_service())
    }
}

#[cfg(feature = "tls")]
impl<T, P, RP, S> Builder<T, P, RP, S, crate::Body, crate::Body>
where
    T: Transport<http::Request<crate::Body>>
        + HttpTransport<crate::Body>
        + Clone
        + Send
        + Sync
        + 'static,
    T::Error: Into<BoxError>,
    AutoTlsTransport<T>: Transport<
            http::Request<crate::Body>,
            Error = TlsConnectionError<<T as Transport<http::Request<crate::Body>>>::Error>,
            Future = TransportBraidFuture<T, http::Request<crate::Body>>,
            IO = Stream<<T as Transport<http::Request<crate::Body>>>::IO>,
        >,
    <T as Transport<http::Request<crate::Body>>>::IO:
        PoolableStream + HasConnectionInfo + AsyncRead + AsyncWrite + Unpin,
    <<T as Transport<http::Request<crate::Body>>>::IO as HasConnectionInfo>::Addr:
        Clone + Send + Unpin,
    P: Protocol<
            Stream<<T as Transport<http::Request<crate::Body>>>::IO>,
            http::Request<crate::Body>,
        > + Clone
        + Send
        + Sync
        + 'static,
    <P as Protocol<
        Stream<<T as Transport<http::Request<crate::Body>>>::IO>,
        http::Request<crate::Body>,
    >>::Error: Into<BoxError>,
    <P as Protocol<
        Stream<<T as Transport<http::Request<crate::Body>>>::IO>,
        http::Request<crate::Body>,
    >>::Connection: Connection<http::Request<crate::Body>, Response = http::Response<hyper::body::Incoming>>
        + HttpConnectionInfo<crate::Body>
        + PoolableConnection<http::Request<crate::Body>>,
    <<P as chateau::client::conn::Protocol<
        Stream<<T as Transport<http::Request<crate::Body>>>::IO>,
        http::Request<crate::Body>,
    >>::Connection as Connection<http::Request<crate::Body>>>::Error: Into<BoxError>,
    RP: policy::Policy<crate::Body, super::Error> + Clone + Send + Sync + 'static,
    S: tower::Layer<
            SharedService<http::Request<crate::Body>, http::Response<crate::Body>, super::Error>,
        >,
    S::Service: tower::Service<
            http::Request<crate::Body>,
            Response = http::Response<crate::Body>,
            Error = super::Error,
        > + Clone
        + Send
        + Sync
        + 'static,
    <S::Service as tower::Service<http::Request<crate::Body>>>::Future: Send + 'static,
{
    /// Build the client.
    pub fn build(self) -> Client {
        Client::new_from_service(self.build_service())
    }
}

#[cfg(test)]
mod tests {
    use super::Builder;

    #[test]
    fn build_default_compiles() {
        let _ = Builder::default().build();
    }
}
