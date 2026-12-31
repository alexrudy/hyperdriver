//! Test accepting connections from a listener for a bind address

use chateau::server::conn::AcceptExt as _;
use chateau::stream::tcp::TcpStream;
use chateau::stream::unix::UnixStream;
use hyperdriver::client::conn::Stream as ClientStream;
use hyperdriver::server::conn::Acceptor;
use hyperdriver::stream::bind::{BindAddr, BindStreamAddr};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// Accept one connection, and check that data gets through it.
async fn exchange(acceptor: Acceptor, mut client: ClientStream) {
    let mut server = acceptor.accept().await.unwrap();

    client.write_all(b"hello").await.unwrap();
    let mut buf = [0; 5];
    server.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"hello");
}

#[tokio::test]
async fn bind_tcp() {
    let addr: BindAddr = "ip/127.0.0.1:0".parse().unwrap();
    let listener = addr.bind().await.unwrap();
    let BindStreamAddr::Tcp(local) = listener.local_addr().unwrap() else {
        panic!("expected a TCP listener");
    };

    let client = TcpStream::connect(local).await.unwrap();
    exchange(listener.into(), client.into()).await;
}

#[tokio::test]
async fn bind_unix() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bind.sock");
    let addr: BindAddr = format!("unix/{}", path.display()).parse().unwrap();

    let acceptor = Acceptor::from(addr.bind().await.unwrap());
    assert!(path.exists(), "converting the listener keeps the socket");

    let client = UnixStream::connect(&path).await.unwrap();
    exchange(acceptor, client.into()).await;
    assert!(!path.exists(), "dropping the acceptor removes the socket");
}
