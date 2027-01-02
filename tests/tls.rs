//! Test a server/client pair with TLS.
#![cfg(any(feature = "tls-ring", feature = "tls-aws-lc"))]

use std::future::Future;

use chateau::{server::GracefulServerExecutor, services::MakeServiceRef};
use http_body::Body as HttpBody;
use http_body_util::BodyExt as _;
use hyperdriver::Body;
use hyperdriver::bridge::rt::TokioExecutor;
use hyperdriver::server::conn::Accept;
use rustls::ServerConfig;

use hyperdriver::server::{Protocol, Server};
type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

fn tls_config() -> rustls::ServerConfig {
    let (_, cert) = pem_rfc7468::decode_vec(include_bytes!("minica/example.com/cert.pem")).unwrap();
    let (label, key) =
        pem_rfc7468::decode_vec(include_bytes!("minica/example.com/key.pem")).unwrap();

    let cert = rustls::pki_types::CertificateDer::from(cert);
    let key = match label {
        "PRIVATE KEY" => rustls::pki_types::PrivateKeyDer::Pkcs8(key.into()),
        "RSA PRIVATE KEY" => rustls::pki_types::PrivateKeyDer::Pkcs1(key.into()),
        "EC PRIVATE KEY" => rustls::pki_types::PrivateKeyDer::Sec1(key.into()),
        _ => panic!("unknown key type"),
    };

    let mut cfg = ServerConfig::builder_with_provider(
        chateau::crypto::crypto_provider().expect("a TLS backend feature is enabled"),
    )
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![cert], key)
    .unwrap();

    cfg.alpn_protocols.push(b"h2".to_vec());
    cfg.alpn_protocols.push(b"http/1.1".to_vec());
    cfg
}

fn tls_root_store() -> rustls::RootCertStore {
    let mut root_store = rustls::RootCertStore::empty();
    let (_, cert) = pem_rfc7468::decode_vec(include_bytes!("minica/minica.pem")).unwrap();
    root_store
        .add(rustls::pki_types::CertificateDer::from(cert))
        .unwrap();
    root_store
}

fn tls_install_default() {
    let provider = chateau::crypto::crypto_provider().expect("a TLS backend feature is enabled");
    let _ = rustls::crypto::CryptoProvider::clone(&provider).install_default();
}

async fn echo(req: http::Request<Body>) -> Result<http::Response<Body>, BoxError> {
    tracing::trace!("processing request");
    let body = req.into_body();
    let data = body.collect().await?;
    tracing::trace!("collected body, responding");
    Ok(http::Response::new(hyperdriver::body::Body::from(
        data.to_bytes(),
    )))
}

fn serve_gracefully<A, P, S, BIn, E>(
    server: Server<A, P, S, BIn, E>,
) -> impl Future<Output = Result<(), BoxError>>
where
    S: MakeServiceRef<A::Connection, BIn> + Send + 'static,
    S::Future: Send + 'static,
    P: Protocol<S::Service, A::Connection, BIn> + Send + 'static,
    A: Accept + Unpin + Send + 'static,
    A::Connection: Send + 'static,
    BIn: HttpBody + Send + 'static,
    E: GracefulServerExecutor<P, S, A, BIn> + Send + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = tokio::spawn(server.with_graceful_shutdown(async {
        if rx.await.is_err() {
            tracing::trace!("shutdown with err?");
        }
    }));
    tracing::trace!("spawned server");

    async move {
        tracing::trace!("sending shutdown signal");
        let _ = tx.send(());
        handle.await.unwrap().map_err(Into::into)
    }
}

#[tokio::test]
async fn tls_echo_h1() {
    use chateau::client::conn::transport::duplex::DuplexTransport;
    use hyperdriver::Client;
    use hyperdriver::client::conn::protocol::Http1Builder;
    use hyperdriver::server::ServerProtocolExt as _;

    tls_install_default();
    let _ = tracing_subscriber::fmt::try_init();

    let (duplex_client, incoming) = hyperdriver::stream::duplex::pair();

    let acceptor =
        hyperdriver::server::conn::Acceptor::from(incoming).with_tls(tls_config().into());

    let server = hyperdriver::server::Server::builder()
        .with_acceptor(acceptor)
        .with_shared_service(tower::service_fn(echo))
        .with_http1()
        .with_tokio();

    let handle = serve_gracefully(server);

    let mut client_tls = rustls::ClientConfig::builder_with_provider(
        chateau::crypto::crypto_provider().expect("a TLS backend feature is enabled"),
    )
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(tls_root_store())
    .with_no_client_auth();
    client_tls.alpn_protocols.push(b"http/1.1".to_vec());

    let mut client = Client::builder()
        .with_protocol(Http1Builder::new())
        .with_default_pool()
        .with_transport(DuplexTransport::new(1024, duplex_client))
        .with_tls(client_tls)
        .build();

    let response: http::Response<hyperdriver::Body> = client
        .request(
            http::Request::builder()
                .uri("https://example.com/")
                .version(http::Version::HTTP_11)
                .body(hyperdriver::body::Body::from("hello world"))
                .unwrap(),
        )
        .await
        .unwrap()
        .map(Into::into);
    tracing::trace!("sent request");
    let (_, body) = response.into_parts();

    let data = body.collect().await.unwrap().to_bytes();
    assert_eq!(&*data, b"hello world");

    handle.await.unwrap();
}

/// Verifies that `ServerConnectionInfoExt::with_tls_connection_info` makes
/// `chateau::info::TlsConnectionInfo` available in the request extensions
/// for a request that came in over a TLS connection.
#[tokio::test]
async fn tls_connection_info_h1() {
    use chateau::client::conn::transport::duplex::DuplexTransport;
    use chateau::info::TlsConnectionInfo;
    use hyperdriver::Client;
    use hyperdriver::client::conn::protocol::Http1Builder;
    use hyperdriver::server::ServerConnectionInfoExt as _;
    use hyperdriver::server::ServerProtocolExt as _;

    tls_install_default();
    let _ = tracing_subscriber::fmt::try_init();

    let (duplex_client, incoming) = hyperdriver::stream::duplex::pair();

    let acceptor =
        hyperdriver::server::conn::Acceptor::from(incoming).with_tls(tls_config().into());

    let service = tower::service_fn(|req: http::Request<Body>| async move {
        let info = req
            .extensions()
            .get::<TlsConnectionInfo>()
            .expect("TLS connection info should be present in request extensions");

        let alpn = info.alpn.clone().unwrap_or_default();
        Ok::<_, BoxError>(http::Response::new(hyperdriver::body::Body::from(alpn)))
    });

    let server = hyperdriver::server::Server::builder()
        .with_acceptor(acceptor)
        .with_shared_service(service)
        .with_tls_connection_info()
        .with_http1()
        .with_tokio();

    let handle = serve_gracefully(server);

    let mut client_tls = rustls::ClientConfig::builder_with_provider(
        chateau::crypto::crypto_provider().expect("a TLS backend feature is enabled"),
    )
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(tls_root_store())
    .with_no_client_auth();
    client_tls.alpn_protocols.push(b"http/1.1".to_vec());

    let mut client = Client::builder()
        .with_protocol(Http1Builder::new())
        .with_default_pool()
        .with_transport(DuplexTransport::new(1024, duplex_client))
        .with_tls(client_tls)
        .build();

    let response: http::Response<hyperdriver::Body> = client
        .request(
            http::Request::builder()
                .uri("https://example.com/")
                .version(http::Version::HTTP_11)
                .body(hyperdriver::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
        .map(Into::into);
    tracing::trace!("sent request");
    let (_, body) = response.into_parts();

    let data = body.collect().await.unwrap().to_bytes();
    assert_eq!(&*data, b"http/1.1");

    handle.await.unwrap();
}

#[tokio::test]
async fn tls_echo_h2() {
    use chateau::client::conn::transport::duplex::DuplexTransport;
    use hyperdriver::Client;
    use hyperdriver::client::conn::HttpTlsTransport;
    use hyperdriver::client::conn::protocol::Http2Builder;
    use hyperdriver::server::ServerProtocolExt as _;

    tls_install_default();
    let _ = tracing_subscriber::fmt::try_init();

    let (duplex_client, incoming) = hyperdriver::stream::duplex::pair();

    let acceptor =
        hyperdriver::server::conn::Acceptor::from(incoming).with_tls(tls_config().into());
    let server = hyperdriver::server::Server::builder()
        .with_acceptor(acceptor)
        .with_shared_service(tower::service_fn(echo))
        .with_http2()
        .with_tokio();

    let guard = serve_gracefully(server);

    let mut client_tls = rustls::ClientConfig::builder_with_provider(
        chateau::crypto::crypto_provider().expect("a TLS backend feature is enabled"),
    )
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(tls_root_store())
    .with_no_client_auth();
    client_tls.alpn_protocols.push(b"h2".to_vec());

    let mut client = Client::builder()
        .with_protocol(Http2Builder::new(TokioExecutor::new()))
        .with_transport(HttpTlsTransport::new(
            DuplexTransport::new(1024, duplex_client),
            client_tls.into(),
        ))
        .build();

    let response: http::Response<hyperdriver::Body> = client
        .request(
            http::Request::builder()
                .uri("https://example.com/")
                .version(http::Version::HTTP_2)
                .body("Hello H2".into())
                .unwrap(),
        )
        .await
        .unwrap()
        .map(Into::into);
    let (_, body) = response.into_parts();

    let data = body.collect().await.unwrap().to_bytes();
    assert_eq!(&*data, b"Hello H2");

    guard.await.unwrap();
}

/// The automatic protocol switches to HTTP/2 during the TLS handshake, so an open
/// connection has to be counted with the version which was negotiated.
#[cfg(feature = "metrics")]
#[tokio::test]
async fn tls_h2_connection_metrics() {
    use chateau::client::conn::transport::duplex::DuplexTransport;
    use hyperdriver::Client;
    use hyperdriver::metrics::CLIENT_OPEN_CONNECTIONS;
    use hyperdriver::server::ServerProtocolExt as _;
    use metrics_util::debugging::{DebugValue, DebuggingRecorder};

    tls_install_default();
    let recorder = DebuggingRecorder::new();
    let _guard = metrics::set_default_local_recorder(&recorder);

    let (duplex_client, incoming) = hyperdriver::stream::duplex::pair();
    let acceptor =
        hyperdriver::server::conn::Acceptor::from(incoming).with_tls(tls_config().into());
    let server = hyperdriver::server::Server::builder()
        .with_acceptor(acceptor)
        .with_shared_service(tower::service_fn(echo))
        .with_auto_http()
        .with_tokio();
    let handle = serve_gracefully(server);

    let mut client_tls = rustls::ClientConfig::builder_with_provider(
        chateau::crypto::crypto_provider().expect("a TLS backend feature is enabled"),
    )
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(tls_root_store())
    .with_no_client_auth();
    client_tls.alpn_protocols.push(b"h2".to_vec());

    let mut client = Client::builder()
        .with_auto_http()
        .with_default_pool()
        .with_transport(DuplexTransport::new(1024, duplex_client))
        .with_tls(client_tls)
        .with_metrics("api")
        .build();
    let request = http::Request::get("https://example.com/")
        .body(Body::empty())
        .unwrap();
    let response = client.request(request).await.unwrap();
    assert_eq!(response.version(), http::Version::HTTP_2);

    let open: Vec<_> = recorder
        .snapshotter()
        .snapshot()
        .into_vec()
        .into_iter()
        .filter(|(key, ..)| key.key().name() == CLIENT_OPEN_CONNECTIONS)
        .map(|(key, _, _, value)| {
            let labels: Vec<_> = key
                .key()
                .labels()
                .map(|label| (label.key().to_owned(), label.value().to_owned()))
                .collect();
            (labels, value)
        })
        .collect();
    let labels = [("client", "api"), ("version", "2")].map(|(k, v)| (k.into(), v.into()));
    assert_eq!(open, [(labels.to_vec(), DebugValue::Gauge(1.0.into()))]);

    drop(client);
    handle.await.unwrap();
}
