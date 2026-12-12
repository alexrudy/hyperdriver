//! Requests for the same origin share pooled connections.

use std::convert::Infallible;
use std::time::Duration;

use chateau::client::conn::transport::duplex::DuplexTransport;
use futures_util::StreamExt as _;
use http_body_util::BodyExt as _;
use hyperdriver::bridge::io::TokioIo;
use hyperdriver::client::Origin;
use hyperdriver::client::conn::transport::DeclareTransport;
use hyperdriver::{Body, Client};

type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Send a request for each URI in turn, returning the number of connections
/// the server accepted.
async fn connections_used(uris: &[&str]) -> Result<usize, BoxError> {
    let (server, mut incoming) = chateau::stream::duplex::pair();
    let (tx, mut connections) = tokio::sync::mpsc::unbounded_channel();

    tokio::spawn(async move {
        while let Some(Ok(stream)) = incoming.next().await {
            let _ = tx.send(());
            tokio::spawn(async move {
                let service = hyper::service::service_fn(|_| async {
                    Ok::<_, Infallible>(http::Response::new(Body::empty()))
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });

    // Claims to provide TLS so that `https` requests can be sent to this server.
    let transport = DeclareTransport::<_, Origin>::new(DuplexTransport::new(1024, server), true);
    let mut client = Client::builder()
        .with_transport(transport)
        .with_auto_http()
        .with_default_pool()
        .without_tls()
        .build();

    for &uri in uris {
        let request = http::Request::get(uri).body(Body::empty())?;
        let response =
            tokio::time::timeout(Duration::from_secs(5), client.request(request)).await??;
        // Reading the whole body lets the connection return to the pool.
        response.into_body().collect().await?;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    Ok(std::iter::from_fn(|| connections.try_recv().ok()).count())
}

#[tokio::test]
async fn host_is_not_case_sensitive() -> Result<(), BoxError> {
    let uris = ["http://example.com/", "http://Example.COM/"];
    assert_eq!(connections_used(&uris).await?, 1);
    Ok(())
}

#[tokio::test]
async fn default_port_may_be_explicit() -> Result<(), BoxError> {
    let uris = ["http://example.com/", "http://example.com:80/"];
    assert_eq!(connections_used(&uris).await?, 1);

    let uris = ["https://Example.com/", "https://example.com:443/"];
    assert_eq!(connections_used(&uris).await?, 1);
    Ok(())
}

#[tokio::test]
async fn different_origins_do_not_share() -> Result<(), BoxError> {
    let uris = [
        "http://example.com/",
        "https://example.com/",
        "http://example.com:8080/",
        "http://example.org/",
    ];
    assert_eq!(connections_used(&uris).await?, uris.len());
    Ok(())
}
