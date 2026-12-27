//! The setup every outbound client starts from: the TLS crypto provider,
//! Denkeeper's User-Agent and the proxy in use (D97).

use crate::outbound_proxy::proxy;

/// The User-Agent most clients send, `denkeeper/<version>`. MusicBrainz,
/// AcoustID and the cover art services get their own (with a contact).
pub const USER_AGENT: &str = concat!("denkeeper/", env!("CARGO_PKG_VERSION"));

/// Installs ring as rustls's process-wide crypto provider, which reqwest's
/// `rustls-no-provider` build needs before a client is built (it panics
/// without one). Calling it again does nothing; a provider installed
/// earlier is kept.
///
/// `rustls::ClientConfig::builder()` installs the provider rustls's crate
/// features name, and ring is the only one compiled in (D9; aws-lc-rs is
/// a C library). That reaches ring without naming
/// `rustls::crypto::ring::default_provider`, which rustls deprecates for
/// lacking post-quantum key exchange (a cost accepted in G3).
///
/// # Panics
/// When rustls is built with a second provider (a dependency turning on
/// its `aws-lc-rs` feature) or with `custom-provider`, as rustls then
/// can't pick one. That is a build change, which this crate's tests catch.
pub fn install_crypto_provider() {
    // Only the side effect is wanted: the builder itself is dropped.
    let _ = rustls::ClientConfig::builder();
}

/// A `reqwest` builder with the crypto provider installed, [`USER_AGENT`]
/// and the proxy in use. Each client adds its own timeouts, redirect policy
/// and pool settings; one that needs another User-Agent sets it again,
/// which replaces this one.
pub fn client_builder() -> reqwest::ClientBuilder {
    install_crypto_provider();
    reqwest::Client::builder()
        .proxy(proxy())
        .user_agent(USER_AGENT)
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn the_installed_provider_is_rings() {
        install_crypto_provider();
        install_crypto_provider();
        let provider = rustls::crypto::CryptoProvider::get_default().expect("a provider");
        let suites: Vec<rustls::CipherSuite> = provider
            .cipher_suites
            .iter()
            .map(|suite| suite.suite())
            .collect();
        let ring_suites: Vec<rustls::CipherSuite> = rustls::crypto::ring::DEFAULT_CIPHER_SUITES
            .iter()
            .map(|suite| suite.suite())
            .collect();
        assert_eq!(suites, ring_suites, "ring's cipher suites");
        let groups: Vec<rustls::NamedGroup> = provider
            .kx_groups
            .iter()
            .map(|group| group.name())
            .collect();
        let ring_groups: Vec<rustls::NamedGroup> = rustls::crypto::ring::DEFAULT_KX_GROUPS
            .iter()
            .map(|group| group.name())
            .collect();
        assert_eq!(groups, ring_groups, "ring's key exchange groups");
    }

    /// The User-Agent headers one request from `builder` carries, read by a
    /// fake server on a local port.
    async fn user_agents_sent(builder: reqwest::ClientBuilder) -> Vec<String> {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("fake server");
        let port = listener.local_addr().expect("fake server").port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("fake server");
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                if stream.read(&mut byte).await.expect("fake server") == 0 {
                    break;
                }
                head.push(byte[0]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok")
                .await
                .expect("fake server");
            String::from_utf8_lossy(&head).into_owned()
        });

        let client = builder.build().expect("a client");
        let answer = client
            .get(format!("http://127.0.0.1:{port}/"))
            .send()
            .await
            .expect("an answer");
        assert_eq!(
            answer.text().await.expect("a body"),
            "ok",
            "the fake's body"
        );

        let head = server.await.expect("fake server");
        head.lines()
            .filter_map(|line| line.split_once(':'))
            .filter(|(name, _)| name.eq_ignore_ascii_case("user-agent"))
            .map(|(_, value)| value.trim().to_owned())
            .collect()
    }

    #[tokio::test]
    async fn requests_carry_denkeepers_user_agent() {
        let sent = user_agents_sent(client_builder()).await;
        assert_eq!(
            sent,
            [concat!("denkeeper/", env!("CARGO_PKG_VERSION"))],
            "one User-Agent, Denkeeper's"
        );
    }

    #[tokio::test]
    async fn a_client_s_own_user_agent_replaces_it() {
        let sent = user_agents_sent(client_builder().user_agent("Other/1.0 ( contact )")).await;
        assert_eq!(sent, ["Other/1.0 ( contact )"], "only the client's own");
    }
}
