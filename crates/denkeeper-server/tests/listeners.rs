//! End to end: the real listeners, a real Unix socket and TCP port, raw HTTP/1.1.
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use denkeeper_db::Secret;
use denkeeper_db::commands::Registry;
use denkeeper_db::sqlx::postgres::PgPoolOptions;
use denkeeper_server::api::ApiState;
use denkeeper_server::app_state::AppState;
use denkeeper_server::config::Config;
use denkeeper_server::ping::FixedHealth;
use denkeeper_server::server::Server;
use denkeeper_server::ui::ui_state::UiState;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpStream, UnixStream};
use tokio::sync::oneshot;

fn config(socket: Option<&Path>, tcp: Option<&str>, url_base: &str) -> Config {
    let mut env = vec![("DENKEEPER_URL_BASE", url_base.to_owned())];
    if let Some(socket) = socket {
        env.push(("DENKEEPER_SOCKET_PATH", socket.display().to_string()));
    }
    if let Some(tcp) = tcp {
        env.push(("DENKEEPER_TCP_BIND", tcp.to_owned()));
    }
    Config::from_sources(None, |name| {
        env.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone())
    })
    .unwrap()
}

/// State without a database: these tests only touch `/ping`.
fn state() -> AppState {
    let pool = PgPoolOptions::new()
        .connect_lazy("postgres://127.0.0.1:1/unused")
        .unwrap();
    AppState {
        health: Arc::new(FixedHealth::Healthy),
        ui: UiState::new(pool.clone()),
        api: ApiState {
            api_key: Arc::new(Secret::new("test-api-key".to_owned())),
            limited_key: Default::default(),
            pool,
            registry: Arc::new(Registry::new()),
            url_base: "".into(),
            tmdb: None,
            musicbrainz: None,
            releases: Arc::default(),
            log_files: None,
            lifecycle: Default::default(),
        },
    }
}

struct RawResponse {
    status: u16,
    /// Status line and headers, unparsed.
    head: String,
    body: String,
}

/// Sends one request with `Connection: close` and reads the whole response.
async fn request<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    method: &str,
    path: &str,
) -> RawResponse {
    let request = format!("{method} {path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut raw))
        .await
        .expect("response timed out")
        .unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").expect("no header end");
    let status = head.split(' ').nth(1).unwrap().parse::<u16>().unwrap();
    RawResponse {
        status,
        head: head.to_owned(),
        body: body.to_owned(),
    }
}

#[tokio::test]
async fn ping_over_socket_and_tcp_then_clean_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("denkeeper.sock");
    let config = config(Some(&socket), Some("127.0.0.1:0"), "");

    let server = Server::bind(&config.server, state()).await.unwrap();
    let tcp = server.tcp_address().unwrap();
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = tokio::spawn(server.serve(async move {
        let _ = stopped.await;
    }));

    let RawResponse { status, head, body } =
        request(UnixStream::connect(&socket).await.unwrap(), "GET", "/ping").await;
    assert_eq!(status, 200);
    assert!(
        head.to_ascii_lowercase()
            .contains("content-type: application/json")
    );
    assert!(body.ends_with(r#"{"status":"OK"}"#), "body was {body:?}");

    let RawResponse { status, body, .. } =
        request(TcpStream::connect(tcp).await.unwrap(), "GET", "/ping").await;
    assert_eq!(status, 200);
    assert!(body.ends_with(r#"{"status":"OK"}"#));

    let RawResponse { status, body, .. } =
        request(TcpStream::connect(tcp).await.unwrap(), "HEAD", "/ping").await;
    assert_eq!(status, 200);
    assert_eq!(body, "");

    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), serving)
        .await
        .expect("shutdown timed out")
        .unwrap()
        .unwrap();
    assert!(
        !socket.exists(),
        "socket file should be removed on shutdown"
    );
}

#[tokio::test]
async fn socket_only_with_url_base() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("s.sock");
    let config = config(Some(&socket), None, "/sonarr");
    assert_eq!(
        config.server.tcp_bind, None,
        "socket alone must not open TCP"
    );

    let server = Server::bind(&config.server, state()).await.unwrap();
    assert_eq!(server.tcp_address(), None);
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = tokio::spawn(server.serve(async move {
        let _ = stopped.await;
    }));

    let RawResponse { status, .. } = request(
        UnixStream::connect(&socket).await.unwrap(),
        "GET",
        "/sonarr/ping",
    )
    .await;
    assert_eq!(status, 200);
    let RawResponse { status, head, .. } =
        request(UnixStream::connect(&socket).await.unwrap(), "GET", "/ping").await;
    assert_eq!(status, 307);
    assert!(head.to_ascii_lowercase().contains("location: /sonarr/ping"));

    stop.send(()).unwrap();
    serving.await.unwrap().unwrap();
}

#[tokio::test]
async fn failed_bind_leaves_no_socket_behind() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("s.sock");
    // Occupy a TCP port so the second listener fails after the socket was bound.
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().to_string();
    let config = config(Some(&socket), Some(&port), "");

    assert!(Server::bind(&config.server, state()).await.is_err());
    assert!(
        !socket.exists(),
        "a failed start must not leave the socket file"
    );
}
