//! Requests through the proxy in use: a fake HTTP proxy and a fake SOCKS5
//! one that answer the request themselves. One test, as the proxy is
//! process-wide.

use denkeeper_http::{ProxyKind, ProxySettings, proxy, set_proxy};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const ANSWER: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok";

/// Reads up to the end of the request head.
async fn read_head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).await.expect("fake proxy") == 0 {
            break;
        }
        head.push(byte[0]);
    }
    String::from_utf8_lossy(&head).into_owned()
}

/// An HTTP proxy answering one request; gives back the request head.
async fn http_proxy() -> (u16, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("fake proxy");
    let port = listener.local_addr().expect("fake proxy").port();
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("fake proxy");
        let head = read_head(&mut stream).await;
        stream.write_all(ANSWER).await.expect("fake proxy");
        head
    });
    (port, task)
}

/// A SOCKS5 proxy (username and password) answering one request; gives
/// back the credentials, the target and the request head.
async fn socks5_proxy() -> (u16, tokio::task::JoinHandle<(String, String, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("fake proxy");
    let port = listener.local_addr().expect("fake proxy").port();
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("fake proxy");
        let mut greeting = [0u8; 2];
        stream.read_exact(&mut greeting).await.expect("fake proxy");
        let mut methods = vec![0u8; usize::from(greeting[1])];
        stream.read_exact(&mut methods).await.expect("fake proxy");
        assert!(methods.contains(&2), "username and password offered");
        stream.write_all(&[5, 2]).await.expect("fake proxy");
        let mut version = [0u8; 2];
        stream.read_exact(&mut version).await.expect("fake proxy");
        let mut user = vec![0u8; usize::from(version[1])];
        stream.read_exact(&mut user).await.expect("fake proxy");
        let mut length = [0u8; 1];
        stream.read_exact(&mut length).await.expect("fake proxy");
        let mut password = vec![0u8; usize::from(length[0])];
        stream.read_exact(&mut password).await.expect("fake proxy");
        stream.write_all(&[1, 0]).await.expect("fake proxy");
        let mut request = [0u8; 4];
        stream.read_exact(&mut request).await.expect("fake proxy");
        assert_eq!(request[3], 3, "a host name, resolved by the proxy");
        stream.read_exact(&mut length).await.expect("fake proxy");
        let mut host = vec![0u8; usize::from(length[0])];
        stream.read_exact(&mut host).await.expect("fake proxy");
        let mut target_port = [0u8; 2];
        stream
            .read_exact(&mut target_port)
            .await
            .expect("fake proxy");
        stream
            .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 80])
            .await
            .expect("fake proxy");
        let head = read_head(&mut stream).await;
        stream.write_all(ANSWER).await.expect("fake proxy");
        (
            format!(
                "{}:{}",
                String::from_utf8_lossy(&user),
                String::from_utf8_lossy(&password)
            ),
            format!(
                "{}:{}",
                String::from_utf8_lossy(&host),
                u16::from_be_bytes(target_port)
            ),
            head,
        )
    });
    (port, task)
}

fn settings(kind: ProxyKind, port: u16) -> ProxySettings {
    ProxySettings {
        kind,
        host: "127.0.0.1".to_owned(),
        port,
        username: "me".to_owned(),
        password: "secret".to_owned(),
        bypass_filter: "skip.invalid".to_owned(),
        bypass_local_addresses: true,
    }
}

/// As the clients' (gotcha G3).
#[allow(
    deprecated,
    reason = "ring has no post-quantum key exchange; accepted, see G3"
)]
fn install_ring_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[tokio::test]
async fn requests_go_through_the_proxy_in_use() {
    install_ring_provider();
    let client = reqwest::Client::builder().proxy(proxy()).build().unwrap();

    let (port, seen) = http_proxy().await;
    set_proxy(Some(settings(ProxyKind::Http, port)));
    let answer = client
        .get("http://tv.invalid/feed?x=1")
        .send()
        .await
        .unwrap();
    assert_eq!(answer.text().await.unwrap(), "ok");
    let head = seen.await.unwrap();
    assert!(
        head.starts_with("GET http://tv.invalid/feed?x=1 HTTP/1.1\r\n"),
        "{head}"
    );
    // "me:secret"
    assert!(
        head.to_lowercase()
            .contains("proxy-authorization: basic bwu6c2vjcmv0"),
        "{head}"
    );

    // Bypassed hosts go direct (and here don't resolve).
    assert!(client.get("http://skip.invalid/").send().await.is_err());

    let (port, seen) = socks5_proxy().await;
    set_proxy(Some(settings(ProxyKind::Socks5, port)));
    let answer = client.get("http://tv.invalid/feed").send().await.unwrap();
    assert_eq!(answer.text().await.unwrap(), "ok");
    let (credentials, target, head) = seen.await.unwrap();
    assert_eq!(credentials, "me:secret");
    assert_eq!(target, "tv.invalid:80");
    assert!(head.starts_with("GET /feed HTTP/1.1\r\n"), "{head}");

    set_proxy(None);
    assert!(client.get("http://tv.invalid/").send().await.is_err());
}
