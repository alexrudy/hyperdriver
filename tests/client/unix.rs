//! Test hyperdriver client using unix stream transports.
use std::convert::Infallible;
use std::path::PathBuf;
use std::pin::pin;
use std::time::Duration;

use camino::Utf8PathBuf;
use chateau::client::conn::transport::unix::{StaticAddressUnixTransport, UnixTransport};
use chateau::stream::unix::UnixStream;
use chateau::stream::unix::{UnixAddr, UnixListener};
use futures_util::StreamExt as _;
use http::StatusCode;
use http_body_util::BodyExt as _;
use hyperdriver::bridge::io::TokioIo;
use hyperdriver::client::conn::transport::unix::UnixExtensionTransport;
use hyperdriver::server::conn::Acceptor;
use hyperdriver::{Body, Client};

type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

const SOCKET: &str = "test-transport.sock";

#[tokio::test]
async fn transport() -> Result<(), BoxError> {
    let _ = tracing_subscriber::fmt::try_init();

    let dir = tempfile::tempdir().unwrap();

    let listener = UnixListener::bind(dir.path().join(SOCKET)).unwrap();
    let acceptor: Acceptor<UnixListener> = Acceptor::new(listener);
    let server = tokio::spawn(serve_one_h1(acceptor));

    let transport = UnixExtensionTransport::from(UnixTransport::new(Default::default()));
    let mut client = Client::builder()
        .without_pool()
        .with_transport(transport)
        .with_auto_http()
        .without_redirects()
        .without_tls()
        .build();

    let addr = UnixAddr::from_pathbuf(dir.path().join(SOCKET));
    let req = http::Request::get("http://test/")
        .extension(addr)
        .body(Body::empty())?;
    let resp: http::Response<Body> = client.request(req).await?.map(Into::into);

    assert_eq!(resp.status(), StatusCode::OK);
    server.abort();
    let _ = server.await;

    Ok(())
}

#[tokio::test]
async fn static_address_transport() -> Result<(), BoxError> {
    let _ = tracing_subscriber::fmt::try_init();

    let dir = tempfile::tempdir().unwrap();

    let listener = UnixListener::bind(dir.path().join(SOCKET)).unwrap();
    let acceptor: Acceptor<UnixListener> = Acceptor::new(listener);
    let server = tokio::spawn(serve_one_h1(acceptor));

    let path: Utf8PathBuf = dir.path().join(SOCKET).try_into().unwrap();
    let transport: StaticAddressUnixTransport<UnixStream> = StaticAddressUnixTransport::new(path);
    let mut client = Client::builder()
        .without_pool()
        .with_transport(transport)
        .with_auto_http()
        .without_redirects()
        .without_tls()
        .build();

    let req = http::Request::get("http://test/").body(Body::empty())?;
    let resp: http::Response<Body> = client.request(req).await?.map(Into::into);

    assert_eq!(resp.status(), StatusCode::OK);
    server.abort();
    let _ = server.await;

    Ok(())
}

/// Regression test for #502: requests for the same URI which name different
/// sockets must not share a pooled connection.
#[tokio::test]
async fn pooled_connections_are_not_shared_between_sockets() -> Result<(), BoxError> {
    let _ = tracing_subscriber::fmt::try_init();

    let dir = tempfile::tempdir().unwrap();
    let a = named_server(dir.path().join("a.sock"), "a");
    let b = named_server(dir.path().join("b.sock"), "b");
    let mut client = pooled_client();

    for (addr, name) in [(&a, "a"), (&b, "b"), (&a, "a"), (&b, "b")] {
        assert_eq!(get_name(&mut client, Some(addr.clone())).await?, name);
    }

    Ok(())
}

/// A request which doesn't name a socket must fail, even when the pool holds a
/// connection for the same URI.
#[tokio::test]
async fn request_without_address_does_not_use_pooled_connection() -> Result<(), BoxError> {
    let _ = tracing_subscriber::fmt::try_init();

    let dir = tempfile::tempdir().unwrap();
    let a = named_server(dir.path().join("a.sock"), "a");
    let mut client = pooled_client();

    assert_eq!(get_name(&mut client, Some(a)).await?, "a");

    let error = get_name(&mut client, None)
        .await
        .expect_err("request has no address");
    assert!(
        error.to_string().contains("No unix address"),
        "unexpected error: {error}"
    );

    Ok(())
}

/// Serve every connection to `path`, answering each request with `name`.
fn named_server(path: PathBuf, name: &'static str) -> UnixAddr {
    let listener = UnixListener::bind(&path).unwrap();
    let acceptor: Acceptor<UnixListener> = Acceptor::new(listener);

    tokio::spawn(async move {
        let mut acceptor = pin!(acceptor);
        while let Some(Ok(stream)) = acceptor.next().await {
            tokio::spawn(async move {
                let service = hyper::service::service_fn(move |_| async move {
                    Ok::<_, Infallible>(http::Response::new(Body::from(name)))
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });

    UnixAddr::from_pathbuf(path)
}

fn pooled_client() -> Client {
    Client::builder()
        .with_transport(UnixExtensionTransport::new(UnixTransport::new(
            Default::default(),
        )))
        .with_auto_http()
        .with_default_pool()
        .without_tls()
        .build()
}

/// Send a request to `http://localhost/`, returning the response body.
async fn get_name(client: &mut Client, addr: Option<UnixAddr>) -> Result<String, BoxError> {
    let mut request = http::Request::get("http://localhost/").body(Body::empty())?;
    if let Some(addr) = addr {
        request.extensions_mut().insert(addr);
    }

    let response = tokio::time::timeout(Duration::from_secs(5), client.request(request)).await??;
    // Reading the whole body lets the connection return to the pool.
    let body = response.into_body().collect().await?.to_bytes();
    tokio::time::sleep(Duration::from_millis(50)).await;

    Ok(String::from_utf8(body.to_vec())?)
}

async fn service_ok(
    req: http::Request<hyper::body::Incoming>,
) -> Result<http::Response<hyperdriver::Body>, BoxError> {
    Ok(http::response::Builder::new()
        .status(200)
        .header(
            "O-Host",
            req.headers()
                .get("Host")
                .and_then(|h| h.to_str().ok())
                .unwrap_or("missing"),
        )
        .body(hyperdriver::body::Body::empty())?)
}

async fn serve_one_h1(acceptor: Acceptor<UnixListener>) -> Result<(), BoxError> {
    let mut acceptor = pin!(acceptor);
    let stream = acceptor.next().await.ok_or("no connection")??;

    let service = hyper::service::service_fn(service_ok);

    let conn =
        hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), service);

    conn.await?;

    Ok(())
}
