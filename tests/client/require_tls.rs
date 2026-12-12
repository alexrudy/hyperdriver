//! Requests for `https` and `wss` URIs must never be sent in cleartext.

use std::convert::Infallible;
use std::time::Duration;

use chateau::client::conn::transport::duplex::DuplexTransport;
use chateau::stream::duplex::DuplexClient;
use futures_util::StreamExt as _;
use hyperdriver::bridge::io::TokioIo;
use hyperdriver::bridge::rt::TokioExecutor;
use hyperdriver::client::Origin;
use hyperdriver::client::conn::protocol::Http2Builder;
use hyperdriver::client::conn::transport::DeclareTransport;
use hyperdriver::{Body, Client};

type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// A plaintext server which answers every request with `response`,
/// and reports each connection it accepts.
fn plaintext_server(
    response: fn() -> http::Response<Body>,
) -> (DuplexClient, tokio::sync::mpsc::UnboundedReceiver<()>) {
    let (client, mut incoming) = chateau::stream::duplex::pair();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();

    tokio::spawn(async move {
        while let Some(Ok(stream)) = incoming.next().await {
            let _ = tx.send(());
            tokio::spawn(async move {
                let service =
                    hyper::service::service_fn(
                        move |_| async move { Ok::<_, Infallible>(response()) },
                    );
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });

    (client, rx)
}

fn ok() -> http::Response<Body> {
    http::Response::new(Body::empty())
}

async fn get(client: &mut Client, uri: &str) -> Result<http::StatusCode, BoxError> {
    let request = http::Request::get(uri).body(Body::empty())?;
    let response = tokio::time::timeout(Duration::from_secs(5), client.request(request)).await??;
    Ok(response.status())
}

fn assert_tls_error(result: Result<http::StatusCode, BoxError>) {
    let error = result.expect_err("request should be refused");
    assert!(
        error.to_string().contains("TLS is not enabled"),
        "unexpected error: {error}"
    );
}

#[tokio::test]
async fn refuses_secure_schemes_without_tls() {
    let (server, mut connections) = plaintext_server(ok);
    let mut client = Client::builder()
        .with_transport(DuplexTransport::new(1024, server))
        .with_auto_http()
        .without_tls()
        .build();

    assert_tls_error(get(&mut client, "https://example.com/").await);
    assert_tls_error(get(&mut client, "wss://example.com/").await);
    assert!(connections.try_recv().is_err(), "nothing should connect");
}

#[tokio::test]
async fn refuses_secure_schemes_when_tls_is_not_configured() {
    let (server, mut connections) = plaintext_server(ok);
    let mut client = Client::builder()
        .with_transport(DuplexTransport::new(1024, server))
        .with_auto_http()
        .build();

    assert_tls_error(get(&mut client, "https://example.com/").await);
    assert!(connections.try_recv().is_err(), "nothing should connect");
}

#[cfg(not(feature = "tls"))]
#[tokio::test]
async fn default_client_refuses_https_without_the_tls_feature() {
    let mut client = Client::new_tcp_http();
    assert_tls_error(get(&mut client, "https://127.0.0.1:1/").await);
}

#[tokio::test]
async fn allows_plaintext_schemes_without_tls() {
    let (server, _connections) = plaintext_server(ok);
    let mut client = Client::builder()
        .with_transport(DuplexTransport::new(1024, server))
        .with_auto_http()
        .without_tls()
        .build();

    let status = get(&mut client, "http://example.com/").await.unwrap();
    assert_eq!(status, http::StatusCode::OK);
}

/// Schemes are not case sensitive.
#[tokio::test]
async fn refuses_uppercase_secure_schemes_without_tls() {
    let (server, mut connections) = plaintext_server(ok);
    let mut client = Client::builder()
        .with_transport(DuplexTransport::new(1024, server))
        .with_auto_http()
        .without_tls()
        .build();

    assert_tls_error(get(&mut client, "WSS://example.com/").await);
    assert!(connections.try_recv().is_err(), "nothing should connect");
}

#[tokio::test]
async fn refuses_redirect_to_https() {
    let (server, mut connections) = plaintext_server(|| {
        http::Response::builder()
            .status(http::StatusCode::FOUND)
            .header(http::header::LOCATION, "https://example.com/secure")
            .body(Body::empty())
            .unwrap()
    });
    let mut client = Client::builder()
        .with_transport(DuplexTransport::new(1024, server))
        .with_auto_http()
        .with_standard_redirect_policy()
        .without_tls()
        .build();

    assert_tls_error(get(&mut client, "http://example.com/").await);
    assert!(connections.try_recv().is_ok());
    assert!(
        connections.try_recv().is_err(),
        "redirect should not connect"
    );
}

#[tokio::test]
async fn allows_https_when_the_transport_provides_tls() {
    let (server, _connections) = plaintext_server(ok);
    // The duplex stream stands in for a transport which encrypts by itself.
    let mut client = Client::builder()
        .with_transport(DeclareTransport::<_, Origin>::new(
            DuplexTransport::new(1024, server),
            true,
        ))
        .with_auto_http()
        .without_tls()
        .build();

    let status = get(&mut client, "https://example.com/").await.unwrap();
    assert_eq!(status, http::StatusCode::OK);
}

/// A request without a scheme is connected in plaintext, so its connection
/// must not be pooled as an `https` connection.
#[tokio::test]
async fn schemeless_connection_is_not_reused_for_https() {
    let (server, mut incoming) = chateau::stream::duplex::pair();
    tokio::spawn(async move {
        while let Some(Ok(stream)) = incoming.next().await {
            tokio::spawn(async move {
                let service = hyper::service::service_fn(|_| async { Ok::<_, Infallible>(ok()) });
                let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    let mut client = Client::builder()
        .with_transport(DuplexTransport::new(1024, server))
        .with_protocol(Http2Builder::new(TokioExecutor::new()))
        .with_default_pool()
        .without_tls()
        .build();

    let request = http::Request::get("example.com:443")
        .version(http::Version::HTTP_2)
        .body(Body::empty())
        .unwrap();
    // Whether this request succeeds doesn't matter, only what it leaves pooled.
    let _ = tokio::time::timeout(Duration::from_secs(5), client.request(request)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    assert_tls_error(get(&mut client, "https://example.com:443/").await);
}
