//! [`ClientInfo`]: who is on the other end of a request, and how far to believe
//! `X-Forwarded-*`.
//!
//! Follows Sonarr's setup (ASP.NET `ForwardedHeaders` with `ForwardLimit = null`):
//! loopback and the configured `trusted_networks` are trusted proxies. Here a
//! connection on the Unix socket is trusted too, since only processes with
//! filesystem access to the socket (nginx) can open one. Headers from anyone
//! else are ignored, so a client can't fake its address, for example to get past
//! a "no auth for local addresses" rule later.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::extract::connect_info::{ConnectInfo, Connected};
use axum::extract::{Request, State};
use axum::http::HeaderMap;
use axum::http::header::HOST;
use axum::middleware::Next;
use axum::response::Response;
use axum::serve::IncomingStream;
use ipnet::IpNet;
use tokio::net::{TcpListener, UnixListener};

/// The transport a connection arrived on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Peer {
    /// The Unix socket: a local process with access to the socket file (nginx).
    Unix,
    Tcp(SocketAddr),
}

impl Connected<IncomingStream<'_, TcpListener>> for Peer {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Self {
        Peer::Tcp(*stream.remote_addr())
    }
}

impl Connected<IncomingStream<'_, UnixListener>> for Peer {
    fn connect_info(_stream: IncomingStream<'_, UnixListener>) -> Self {
        Peer::Unix
    }
}

/// What the app should believe about the original client. Request extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInfo {
    /// Original client address; `None` when unknown (a socket peer without
    /// `X-Forwarded-For`).
    pub ip: Option<IpAddr>,
    /// `http` or `https` as the client used it.
    pub scheme: &'static str,
    /// Host the client asked for, if any.
    pub host: Option<String>,
    /// The connection came from the Unix socket or a trusted proxy
    /// (loopback or `trusted_networks`), so a proxy's sign-in ("External")
    /// can be believed.
    pub via_trusted_proxy: bool,
    /// The connection came through the Unix socket, which only the local
    /// proxy reaches.
    pub unix_socket: bool,
    /// Every host the request named: its `Host`, then, from a trusted
    /// peer, each `X-Forwarded-Host` entry. A page's script can't set
    /// `Host` but can add `X-Forwarded-Host`, so the DNS rebinding check
    /// wants all of them allowed, not only the one [`Self::host`] keeps.
    pub named_hosts: Vec<String>,
}

/// Proxies whose forwarded headers are believed.
#[derive(Debug, Clone, Default)]
pub struct TrustedProxies {
    networks: Vec<IpNet>,
}

impl TrustedProxies {
    /// Trusts loopback plus `networks`.
    #[must_use]
    pub fn new(networks: Vec<IpNet>) -> Self {
        Self { networks }
    }

    #[must_use]
    pub fn is_trusted(&self, ip: IpAddr) -> bool {
        // An IPv4 client on a dual-stack socket shows up as ::ffff:a.b.c.d.
        let ip = ip.to_canonical();
        ip.is_loopback() || self.networks.iter().any(|net| net.contains(&ip))
    }

    fn peer_is_trusted(&self, peer: Peer) -> bool {
        match peer {
            Peer::Unix => true,
            Peer::Tcp(addr) => self.is_trusted(addr.ip()),
        }
    }
}

/// Works out the client from the connection and, when the connection is from a
/// trusted proxy, its forwarded headers.
#[must_use]
pub fn resolve(peer: Option<Peer>, headers: &HeaderMap, trusted: &TrustedProxies) -> ClientInfo {
    let peer_ip = match peer {
        Some(Peer::Tcp(addr)) => Some(addr.ip().to_canonical()),
        _ => None,
    };
    let host_header = header_text(headers, HOST.as_str()).map(str::to_owned);

    let unix_socket = matches!(peer, Some(Peer::Unix));
    let mut named_hosts: Vec<String> = host_header.iter().cloned().collect();

    if !peer.is_some_and(|peer| trusted.peer_is_trusted(peer)) {
        return ClientInfo {
            ip: peer_ip,
            scheme: "http",
            host: host_header,
            via_trusted_proxy: false,
            unix_socket,
            named_hosts,
        };
    }

    // Walk the chain from the nearest hop outwards. Each hop is the client of the
    // one after it; stop at the first hop we don't trust to tell the truth.
    // A hop that isn't an address leaves the client unknown, never the
    // trusted hop before it, which is likely loopback and so "local"
    // (the audit's S4).
    let mut ip = peer_ip;
    for entry in list_values(headers, "x-forwarded-for").iter().rev() {
        let Some(hop) = parse_forwarded_ip(entry) else {
            ip = None;
            break;
        };
        ip = Some(hop);
        if !trusted.is_trusted(hop) {
            break;
        }
    }

    let scheme = match list_values(headers, "x-forwarded-proto").last() {
        Some(proto) if proto.eq_ignore_ascii_case("https") => "https",
        _ => "http",
    };
    let forwarded_hosts = list_values(headers, "x-forwarded-host");
    let host = forwarded_hosts
        .last()
        .map(|host| (*host).to_owned())
        .or(host_header);
    named_hosts.extend(forwarded_hosts.into_iter().map(str::to_owned));

    ClientInfo {
        ip,
        scheme,
        host,
        via_trusted_proxy: true,
        unix_socket,
        named_hosts,
    }
}

/// Middleware: adds [`ClientInfo`] to every request.
pub async fn layer(
    State(trusted): State<Arc<TrustedProxies>>,
    mut request: Request,
    next: Next,
) -> Response {
    let peer = request
        .extensions()
        .get::<ConnectInfo<Peer>>()
        .map(|info| info.0);
    let info = resolve(peer, request.headers(), &trusted);
    request.extensions_mut().insert(info);
    next.run(request).await
}

fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// All comma-separated entries across every instance of a header, in order.
fn list_values<'a>(headers: &'a HeaderMap, name: &str) -> Vec<&'a str> {
    let mut entries = Vec::new();
    for value in headers.get_all(name) {
        let Ok(text) = value.to_str() else {
            continue;
        };
        for entry in text.split(',') {
            let entry = entry.trim();
            if !entry.is_empty() {
                entries.push(entry);
            }
        }
    }
    entries
}

/// Accepts `1.2.3.4`, `1.2.3.4:5678`, `::1` and `[::1]:5678`.
fn parse_forwarded_ip(entry: &str) -> Option<IpAddr> {
    if let Ok(ip) = entry.parse::<IpAddr>() {
        return Some(ip.to_canonical());
    }
    entry
        .parse::<SocketAddr>()
        .ok()
        .map(|addr| addr.ip().to_canonical())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn address(text: &str) -> IpAddr {
        text.parse::<IpAddr>().unwrap()
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(*name, HeaderValue::from_str(value).unwrap());
        }
        map
    }

    fn tcp(ip: &str) -> Option<Peer> {
        Some(Peer::Tcp(SocketAddr::new(address(ip), 40000)))
    }

    fn trusting(networks: &[&str]) -> TrustedProxies {
        TrustedProxies::new(
            networks
                .iter()
                .map(|network| network.parse::<IpNet>().unwrap())
                .collect(),
        )
    }

    #[test]
    fn untrusted_peer_cannot_spoof_anything() {
        let h = headers(&[
            ("host", "real.example"),
            ("x-forwarded-for", "127.0.0.1"),
            ("x-forwarded-proto", "https"),
            ("x-forwarded-host", "fake.example"),
        ]);
        let info = resolve(tcp("203.0.113.9"), &h, &trusting(&[]));
        assert_eq!(info.ip, Some(address("203.0.113.9")));
        assert_eq!(info.scheme, "http");
        assert_eq!(info.host.as_deref(), Some("real.example"));
        assert!(
            !info.via_trusted_proxy,
            "a peer that isn't trusted is no proxy: {info:?}"
        );
    }

    #[test]
    fn loopback_proxy_is_trusted_by_default() {
        let h = headers(&[
            ("x-forwarded-for", "198.51.100.7"),
            ("x-forwarded-proto", "https"),
            ("x-forwarded-host", "tv.example"),
        ]);
        let info = resolve(tcp("127.0.0.1"), &h, &trusting(&[]));
        assert_eq!(info.ip, Some(address("198.51.100.7")));
        assert_eq!(info.scheme, "https");
        assert_eq!(info.host.as_deref(), Some("tv.example"));
        assert!(
            info.via_trusted_proxy,
            "a loopback peer is a trusted proxy: {info:?}"
        );
    }

    #[test]
    fn every_named_host_is_kept() {
        let h = headers(&[
            ("host", "rebind.example:8989"),
            ("x-forwarded-host", "localhost"),
        ]);
        let info = resolve(tcp("127.0.0.1"), &h, &trusting(&[]));
        assert_eq!(info.host.as_deref(), Some("localhost"));
        assert_eq!(info.named_hosts, ["rebind.example:8989", "localhost"]);
        assert!(
            !info.unix_socket,
            "a TCP peer is not the Unix socket: {info:?}"
        );
        let info = resolve(tcp("203.0.113.9"), &h, &trusting(&[]));
        assert_eq!(
            info.named_hosts,
            ["rebind.example:8989"],
            "untrusted: Host only"
        );
        let info = resolve(Some(Peer::Unix), &h, &trusting(&[]));
        assert!(info.unix_socket, "a Unix socket peer says so: {info:?}");
    }

    #[test]
    fn unix_socket_peer_is_trusted() {
        let h = headers(&[("x-forwarded-for", "198.51.100.7")]);
        let info = resolve(Some(Peer::Unix), &h, &trusting(&[]));
        assert_eq!(info.ip, Some(address("198.51.100.7")));
        assert!(
            info.via_trusted_proxy,
            "the Unix socket's peer is a trusted proxy: {info:?}"
        );
    }

    #[test]
    fn unix_socket_peer_without_forwarded_for_has_unknown_ip() {
        let info = resolve(Some(Peer::Unix), &headers(&[]), &trusting(&[]));
        assert_eq!(info.ip, None);
    }

    #[test]
    fn chain_stops_at_the_first_untrusted_hop() {
        // client spoofed 1.1.1.1, real client 198.51.100.7, then an internal proxy.
        let h = headers(&[("x-forwarded-for", "1.1.1.1, 198.51.100.7, 10.0.0.2")]);
        let info = resolve(tcp("10.0.0.1"), &h, &trusting(&["10.0.0.0/8"]));
        assert_eq!(info.ip, Some(address("198.51.100.7")));
    }

    #[test]
    fn repeated_headers_are_one_list() {
        let h = headers(&[
            ("x-forwarded-for", "198.51.100.7"),
            ("x-forwarded-for", "10.0.0.2"),
        ]);
        let info = resolve(tcp("10.0.0.1"), &h, &trusting(&["10.0.0.0/8"]));
        assert_eq!(info.ip, Some(address("198.51.100.7")));
    }

    #[test]
    fn unparseable_hop_stops_the_walk() {
        // Not the loopback proxy's address, which would count as local
        // (S4; ASP.NET, upstream's, keeps the proxy's).
        let h = headers(&[("x-forwarded-for", "198.51.100.7, unknown")]);
        let info = resolve(tcp("127.0.0.1"), &h, &trusting(&[]));
        assert_eq!(info.ip, None);
        // A readable chain still resolves, through a trusted hop too.
        let h = headers(&[("x-forwarded-for", "198.51.100.7, 127.0.0.2")]);
        let info = resolve(tcp("127.0.0.1"), &h, &trusting(&[]));
        assert_eq!(info.ip, Some(address("198.51.100.7")));
    }

    #[test]
    fn ports_brackets_and_mapped_addresses_are_understood() {
        assert_eq!(parse_forwarded_ip("1.2.3.4:80"), Some(address("1.2.3.4")));
        assert_eq!(
            parse_forwarded_ip("[2001:db8::1]:443"),
            Some(address("2001:db8::1"))
        );
        assert_eq!(
            parse_forwarded_ip("::ffff:10.0.0.1"),
            Some(address("10.0.0.1"))
        );
        let trusted = trusting(&["10.0.0.0/8"]);
        assert!(
            trusted.is_trusted(address("::ffff:10.1.2.3")),
            "an IPv4 address mapped into IPv6 is checked as IPv4"
        );
        assert!(
            trusted.is_trusted(address("::1")),
            "loopback is trusted beside the networks named"
        );
        assert!(
            !trusted.is_trusted(address("11.0.0.1")),
            "an address outside the networks named is not trusted"
        );
    }

    #[test]
    fn unknown_proto_falls_back_to_http() {
        let h = headers(&[("x-forwarded-proto", "gopher")]);
        assert_eq!(resolve(tcp("127.0.0.1"), &h, &trusting(&[])).scheme, "http");
    }
}
