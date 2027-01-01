//! Test the metrics which a client and a server record.
//!
//! Every test runs on a single thread, so that a thread-local recorder sees everything.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::{IntoFuture as _, pending, ready};
use std::pin::pin;
use std::time::Duration;

use chateau::client::PoolConfig;
use chateau::client::conn::transport::duplex::DuplexTransport;
use futures_util::{FutureExt as _, StreamExt as _};
use http::{Method, StatusCode, header};
use hyperdriver::bridge::io::TokioIo;
use hyperdriver::metrics as names;
use hyperdriver::server::{ServerAcceptorExt as _, ServerConnectionInfoExt as _};
use hyperdriver::server::{ServerProtocolExt as _, conn::Acceptor};
use hyperdriver::service::{MetricsLayer, ServiceBuilder, service_fn};
use hyperdriver::{Body, Client, Server};
use metrics_util::debugging::{DebugValue, DebuggingRecorder, Snapshotter};
use tokio::io::AsyncReadExt as _;
use tower::ServiceExt as _;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Collects what was recorded. Taking a snapshot resets the recorder, so this adds them up.
struct Recorded {
    snapshotter: Snapshotter,
    totals: BTreeMap<String, f64>,
}

impl Recorded {
    fn install() -> (Self, metrics::LocalRecorderGuard<'static>) {
        let recorder: &'static DebuggingRecorder = Box::leak(Box::default());
        let recorded = Self {
            snapshotter: recorder.snapshotter(),
            totals: BTreeMap::new(),
        };
        (recorded, metrics::set_default_local_recorder(recorder))
    }

    /// The value of a counter or gauge, or how many values a histogram has.
    fn get(&mut self, name: &str, labels: &str) -> f64 {
        for (key, _, _, value) in self.snapshotter.snapshot().into_vec() {
            let mut labels: Vec<_> = key
                .key()
                .labels()
                .map(|label| format!("{}={}", label.key(), label.value()))
                .collect();
            labels.sort();
            let key = format!("{}{{{}}}", key.key().name(), labels.join(","));
            *self.totals.entry(key).or_default() += match value {
                DebugValue::Counter(value) => value as f64,
                DebugValue::Gauge(value) => value.into_inner(),
                DebugValue::Histogram(values) => values.len() as f64,
            };
        }
        let key = format!("{name}{{{labels}}}");
        self.totals.get(&key).copied().unwrap_or_default()
    }

    #[track_caller]
    fn assert(&mut self, name: &str, labels: &str, expected: f64) {
        let value = self.get(name, labels);
        assert_eq!(value, expected, "{name}{{{labels}}}: {:#?}", self.totals);
    }

    /// Wait for something which happens in a background task.
    async fn wait_for(&mut self, name: &str, labels: &str, expected: f64) {
        for _ in 0..200 {
            if self.get(name, labels) == expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        self.assert(name, labels, expected);
    }
}

fn request(method: Method, uri: impl AsRef<str>) -> http::Request<Body> {
    http::Request::builder()
        .method(method)
        .uri(uri.as_ref())
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn server_layer_labels() {
    let (mut recorded, _guard) = Recorded::install();
    let service = ServiceBuilder::new()
        .layer(MetricsLayer::server("web"))
        .service(service_fn(|req: http::Request<Body>| async move {
            match req.uri().path() {
                "/error" => Err(BoxError::from("failed")),
                _ => Ok(http::Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Body::empty())?),
            }
        }));

    let invented = Method::from_bytes(b"INVENTED").unwrap();
    service
        .clone()
        .oneshot(request(invented, "/"))
        .await
        .unwrap();
    let mut get = request(Method::GET, "/error");
    *get.version_mut() = http::Version::HTTP_2;
    service.oneshot(get).await.unwrap_err();

    recorded.assert(
        names::SERVER_REQUESTS,
        "method=other,server=web,status=404,version=1.1",
        1.0,
    );
    recorded.assert(
        names::SERVER_REQUESTS,
        "method=GET,server=web,status=error,version=2",
        1.0,
    );
    recorded.assert(names::SERVER_REQUEST_SECONDS, "method=GET,server=web", 1.0);
    recorded.assert(names::SERVER_REQUESTS_IN_FLIGHT, "server=web", 0.0);
}

#[tokio::test]
async fn dropped_request_is_cancelled() {
    let (mut recorded, _guard) = Recorded::install();
    let service = ServiceBuilder::new()
        .layer(MetricsLayer::client("api"))
        .service(service_fn(|_: http::Request<Body>| {
            pending::<Result<http::Response<Body>, Infallible>>()
        }));

    let mut call = Box::pin(service.oneshot(request(Method::GET, "/")));
    assert!(call.as_mut().now_or_never().is_none());
    recorded.assert(names::CLIENT_REQUESTS_IN_FLIGHT, "client=api", 1.0);

    drop(call);
    recorded.assert(names::CLIENT_REQUESTS_IN_FLIGHT, "client=api", 0.0);
    recorded.assert(
        names::CLIENT_REQUESTS,
        "client=api,method=GET,status=cancelled,version=unknown",
        1.0,
    );
}

/// A client and server which both have a name, over TCP.
#[tokio::test]
async fn client_and_server() {
    let (mut recorded, _guard) = Recorded::install();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());

    let service = ServiceBuilder::new()
        .layer(MetricsLayer::server("web"))
        .service(service_fn(|req: http::Request<Body>| {
            let response = http::Response::builder();
            ready(match req.uri().path() {
                "/old" => response
                    .status(StatusCode::FOUND)
                    .header(header::LOCATION, "/new")
                    .body(Body::empty()),
                _ => response.body(Body::empty()),
            })
        }));
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(
        Server::builder()
            .with_incoming(listener)
            .with_auto_http()
            .with_shared_service(service)
            .with_connection_info()
            .with_tokio()
            .with_metrics("web")
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .into_future(),
    );

    let mut client = Client::build_tcp_http()
        .without_tls()
        .with_standard_redirect_policy()
        .with_metrics("api")
        .build();

    for path in ["/old", "/new"] {
        let response = client
            .request(request(Method::GET, format!("{url}{path}")))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    // The redirect is part of one call, but the server handled another request for it.
    let ok = "client=api,method=GET,status=200,version=1.1";
    recorded.assert(names::CLIENT_REQUESTS, ok, 2.0);
    recorded.assert(names::CLIENT_REQUEST_SECONDS, "client=api,method=GET", 2.0);
    recorded.assert(names::CLIENT_REQUESTS_IN_FLIGHT, "client=api", 0.0);
    let ok = "method=GET,server=web,status=200,version=1.1";
    recorded.assert(names::SERVER_REQUESTS, ok, 2.0);
    let found = "method=GET,server=web,status=302,version=1.1";
    recorded.assert(names::SERVER_REQUESTS, found, 1.0);

    // Which used one connection.
    let open = "client=api,version=1.1";
    recorded.assert(names::CLIENT_OPEN_CONNECTIONS, open, 1.0);
    recorded.assert(chateau::metrics::SERVER_OPEN_CONNECTIONS, "server=web", 1.0);
    recorded.assert(
        chateau::metrics::POOL_CONNECTS,
        "outcome=connected,pool=api",
        1.0,
    );

    drop(client);
    recorded
        .wait_for(names::CLIENT_OPEN_CONNECTIONS, open, 0.0)
        .await;

    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    recorded.assert(chateau::metrics::SERVER_OPEN_CONNECTIONS, "server=web", 0.0);
}

#[tokio::test]
async fn timeout_is_an_error() {
    let (mut recorded, _guard) = Recorded::install();

    // Connections are never accepted, so there is never a response.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());

    let mut client = Client::build_tcp_http()
        .without_tls()
        .with_timeout(Duration::from_millis(50))
        .with_metrics("api")
        .build();
    client.request(request(Method::GET, url)).await.unwrap_err();

    recorded.assert(
        names::CLIENT_REQUESTS,
        "client=api,method=GET,status=error,version=unknown",
        1.0,
    );
}

/// An upgraded connection is no longer an HTTP connection, even while it is in use.
#[tokio::test]
async fn upgraded_connection_is_not_open() {
    let (mut recorded, _guard) = Recorded::install();

    let (tx, incoming) = hyperdriver::stream::duplex::pair();
    tokio::spawn(async move {
        let mut acceptor = pin!(Acceptor::from(incoming));
        let stream = acceptor.next().await.unwrap().unwrap();
        let service = hyper::service::service_fn(|mut req: http::Request<_>| {
            tokio::spawn(async move {
                let upgraded = hyper::upgrade::on(&mut req).await.unwrap();
                // Hold the connection open until the client closes it.
                let _ = TokioIo::new(upgraded).read_u8().await;
            });
            ready(
                http::Response::builder()
                    .status(StatusCode::SWITCHING_PROTOCOLS)
                    .body(Body::empty()),
            )
        });
        hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(stream), service)
            .with_upgrades()
            .await
            .unwrap();
    });

    let mut client = Client::builder()
        .with_auto_http()
        .with_default_pool()
        .with_transport(DuplexTransport::new(1024, tx))
        .with_metrics("api")
        .build();
    let mut upgrade = request(Method::GET, "http://example.org/");
    upgrade
        .headers_mut()
        .insert(header::UPGRADE, "test-hyperdriver".parse().unwrap());
    let mut response = client.request(upgrade).await.unwrap();
    let _upgraded = hyper::upgrade::on(&mut response).await.unwrap();

    recorded.assert(
        names::CLIENT_REQUESTS,
        "client=api,method=GET,status=101,version=1.1",
        1.0,
    );
    recorded
        .wait_for(
            names::CLIENT_OPEN_CONNECTIONS,
            "client=api,version=1.1",
            0.0,
        )
        .await;
}

#[tokio::test]
async fn nothing_is_recorded_without_a_name() {
    let (mut recorded, _guard) = Recorded::install();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);

    let mut client = Client::build_tcp_http()
        .without_tls()
        .with_pool(PoolConfig::default())
        .build();
    client.request(request(Method::GET, url)).await.unwrap_err();

    recorded.get("", "");
    assert!(recorded.totals.is_empty(), "{:#?}", recorded.totals);
}
