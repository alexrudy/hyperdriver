//! Middleware which records metrics for requests.

use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Instant;

use http::Method;

use self::future::MetricsFuture;
use crate::metrics::{
    CLIENT_REQUEST_SECONDS, CLIENT_REQUESTS, CLIENT_REQUESTS_IN_FLIGHT, GaugeGuard,
    SERVER_REQUEST_SECONDS, SERVER_REQUESTS, SERVER_REQUESTS_IN_FLIGHT, version_label,
};

/// Which side of the connection is being measured.
#[derive(Debug, Clone, Copy)]
enum Side {
    Client,
    Server,
}

/// A name for what is being measured, and which metrics to use for it.
#[derive(Debug, Clone)]
struct Target {
    side: Side,
    name: Arc<str>,
}

/// Layer which records metrics for HTTP requests.
///
/// See [`crate::metrics`] for the metrics. Requests are measured until the response's
/// headers are ready, without the time to send or read its body.
///
/// Use a fixed name, because metrics are kept for every name ever used.
///
/// For a server, apply this to the service which handles requests:
///
/// ```
/// use hyperdriver::Body;
/// use hyperdriver::service::{MetricsLayer, ServiceBuilder, service_fn};
///
/// let service = ServiceBuilder::new()
///     .layer(MetricsLayer::server("web"))
///     .service(service_fn(|_: http::Request<Body>| async {
///         Ok::<_, std::convert::Infallible>(http::Response::new(Body::empty()))
///     }));
/// # let _ = service;
/// ```
///
/// A client's [`Builder`] adds this layer in `with_metrics`.
///
#[cfg_attr(feature = "client", doc = "[`Builder`]: crate::client::Builder")]
#[cfg_attr(
    not(feature = "client"),
    doc = "[`Builder`]: https://docs.rs/hyperdriver/latest/hyperdriver/client/struct.Builder.html"
)]
#[derive(Debug, Clone)]
pub struct MetricsLayer {
    target: Target,
}

impl MetricsLayer {
    /// Measure requests sent by a client, with `name` as the `client` label.
    pub fn client(name: impl Into<Arc<str>>) -> Self {
        Self::new(Side::Client, name.into())
    }

    /// Measure requests handled by a server, with `name` as the `server` label.
    pub fn server(name: impl Into<Arc<str>>) -> Self {
        Self::new(Side::Server, name.into())
    }

    fn new(side: Side, name: Arc<str>) -> Self {
        Self {
            target: Target { side, name },
        }
    }
}

impl<S> tower::Layer<S> for MetricsLayer {
    type Service = MetricsService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        MetricsService {
            inner,
            target: self.target.clone(),
        }
    }
}

/// Service which records metrics for HTTP requests. See [`MetricsLayer`].
#[derive(Debug, Clone)]
pub struct MetricsService<S> {
    inner: S,
    target: Target,
}

impl<S, BIn, BOut> tower::Service<http::Request<BIn>> for MetricsService<S>
where
    S: tower::Service<http::Request<BIn>, Response = http::Response<BOut>>,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = MetricsFuture<S::Future>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: http::Request<BIn>) -> Self::Future {
        let in_flight = InFlight::new(self.target.clone(), request.method(), request.version());
        MetricsFuture::new(self.inner.call(request), in_flight)
    }
}

/// The `method` label. Anyone can send a request with a method they made up.
fn method_label(method: &Method) -> &'static str {
    match *method {
        Method::GET => "GET",
        Method::HEAD => "HEAD",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::DELETE => "DELETE",
        Method::CONNECT => "CONNECT",
        Method::OPTIONS => "OPTIONS",
        Method::TRACE => "TRACE",
        Method::PATCH => "PATCH",
        _ => "other",
    }
}

/// A request which has not finished. Dropping this records it.
#[derive(Debug)]
struct InFlight {
    target: Target,
    method: &'static str,
    version: &'static str,
    /// `None` if the request had no response.
    status: Option<http::StatusCode>,
    failed: bool,
    started: Instant,
    _guard: GaugeGuard,
}

impl InFlight {
    fn new(target: Target, method: &Method, version: http::Version) -> Self {
        let name = target.name.clone();
        let (gauge, version) = match target.side {
            // The client may not send the version which the request asks for.
            Side::Client => (
                ::metrics::gauge!(CLIENT_REQUESTS_IN_FLIGHT, "client" => name),
                "unknown",
            ),
            Side::Server => (
                ::metrics::gauge!(SERVER_REQUESTS_IN_FLIGHT, "server" => name),
                version_label(version),
            ),
        };

        Self {
            target,
            method: method_label(method),
            version,
            status: None,
            failed: false,
            started: Instant::now(),
            _guard: GaugeGuard::new(gauge),
        }
    }

    fn finish<B, E>(mut self, result: &Result<http::Response<B>, E>) {
        match result {
            Ok(response) => {
                self.status = Some(response.status());
                if let Side::Client = self.target.side {
                    self.version = version_label(response.version());
                }
            }
            Err(_) => self.failed = true,
        }
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let (requests, seconds, side) = match self.target.side {
            Side::Client => (CLIENT_REQUESTS, CLIENT_REQUEST_SECONDS, "client"),
            Side::Server => (SERVER_REQUESTS, SERVER_REQUEST_SECONDS, "server"),
        };
        let status = match self.status {
            Some(status) => status.as_str().to_owned().into(),
            None if self.failed => ::metrics::SharedString::const_str("error"),
            None => ::metrics::SharedString::const_str("cancelled"),
        };
        let name = &self.target.name;

        ::metrics::counter!(
            requests,
            side => name.clone(),
            "method" => self.method,
            "status" => status,
            "version" => self.version
        )
        .increment(1);
        ::metrics::histogram!(seconds, side => name.clone(), "method" => self.method)
            .record(self.started.elapsed().as_secs_f64());
    }
}

mod future {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll, ready};

    use pin_project::pin_project;

    use super::InFlight;

    /// Future for [`MetricsService`](super::MetricsService).
    #[derive(Debug)]
    #[pin_project]
    pub struct MetricsFuture<F> {
        #[pin]
        inner: F,
        /// `None` once the request has finished.
        in_flight: Option<InFlight>,
    }

    impl<F> MetricsFuture<F> {
        pub(super) fn new(inner: F, in_flight: InFlight) -> Self {
            Self {
                inner,
                in_flight: Some(in_flight),
            }
        }
    }

    impl<F, B, E> Future for MetricsFuture<F>
    where
        F: Future<Output = Result<http::Response<B>, E>>,
    {
        type Output = F::Output;

        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            let this = self.project();
            let result = ready!(this.inner.poll(cx));
            if let Some(in_flight) = this.in_flight.take() {
                in_flight.finish(&result);
            }
            Poll::Ready(result)
        }
    }
}
