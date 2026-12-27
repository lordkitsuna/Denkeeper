//! The general settings' proxy (D97), upstream's `HttpProxySettings` and
//! `HttpProxySettingsProvider`: every client asks for it per request
//! through [`proxy`], so a change applies at once, cached clients included.

use std::fmt;
use std::net::IpAddr;
use std::sync::{Arc, RwLock};

use reqwest::Url;
use url::Host;

/// Upstream's `ProxyType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyKind {
    Http,
    Socks4,
    /// Host names are resolved by the proxy (`socks5h`), as upstream's
    /// SOCKS5 sends them.
    Socks5,
}

/// The proxy and which hosts go around it.
#[derive(Clone, PartialEq, Eq)]
pub struct ProxySettings {
    pub kind: ProxyKind,
    /// Upstream uses 127.0.0.1 when it is empty.
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    /// Upstream's bypass filter, comma-separated: host patterns where `*`
    /// matches anything (`*.example.com`), addresses, or address ranges
    /// (`10.0.0.0/8`).
    pub bypass_filter: String,
    /// Local hosts go direct: loopback addresses, `localhost` and names
    /// without a dot (as .NET's `WebProxy`).
    pub bypass_local_addresses: bool,
}

impl fmt::Debug for ProxySettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxySettings")
            .field("kind", &self.kind)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &"[redacted]")
            .field("bypass_filter", &self.bypass_filter)
            .field("bypass_local_addresses", &self.bypass_local_addresses)
            .finish()
    }
}

impl ProxySettings {
    /// The proxy as a URL with its credentials; `None` if the host doesn't
    /// make one.
    #[must_use]
    pub fn url(&self) -> Option<Url> {
        let scheme = match self.kind {
            ProxyKind::Http => "http",
            ProxyKind::Socks4 => "socks4",
            ProxyKind::Socks5 => "socks5h",
        };
        let host = self.host.trim();
        let host = if host.is_empty() { "127.0.0.1" } else { host };
        let host = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        let mut url = Url::parse(&format!("{scheme}://{host}:{}", self.port)).ok()?;
        if !self.username.is_empty() {
            url.set_username(&self.username).ok()?;
            url.set_password(Some(&self.password)).ok()?;
        }
        Some(url)
    }

    /// Upstream's `ShouldProxyBeBypassed` for a request's host.
    #[must_use]
    pub fn bypassed(&self, url: &Url) -> bool {
        let Some(host) = url.host() else {
            return true;
        };
        let address = match &host {
            Host::Ipv4(address) => Some(IpAddr::V4(*address)),
            Host::Ipv6(address) => Some(IpAddr::V6(*address)),
            Host::Domain(_) => None,
        };
        let name = match &host {
            Host::Domain(name) => (*name).to_owned(),
            _ => address
                .map(|address| address.to_string())
                .unwrap_or_default(),
        };
        if self.bypass_local_addresses {
            let local = match address {
                Some(address) => address.is_loopback(),
                None => name.eq_ignore_ascii_case("localhost") || !name.contains('.'),
            };
            if local {
                return true;
            }
        }
        self.bypass_filter
            .split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .any(|entry| {
                wildcard_match(entry, &name)
                    || address.is_some_and(|address| in_range(entry, address))
            })
    }
}

/// `pattern` with `*` for any run of characters, ignoring case.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let text: Vec<char> = text.to_lowercase().chars().collect();
    // Classic two-pointer match with backtracking to the last `*`.
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if p < pattern.len() && pattern[p] == text[t] {
            p += 1;
            t += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

/// Whether `address` is in `range` (`10.0.0.0/8`, `fd00::/8`).
fn in_range(range: &str, address: IpAddr) -> bool {
    let Some((network, bits)) = range.split_once('/') else {
        return false;
    };
    let (Ok(network), Ok(bits)) = (network.trim().parse::<IpAddr>(), bits.trim().parse::<u32>())
    else {
        return false;
    };
    match (network, address) {
        (IpAddr::V4(network), IpAddr::V4(address)) if bits <= 32 => {
            let mask = u32::MAX.checked_shl(32 - bits).unwrap_or(0);
            u32::from(network) & mask == u32::from(address) & mask
        }
        (IpAddr::V6(network), IpAddr::V6(address)) if bits <= 128 => {
            let mask = u128::MAX.checked_shl(128 - bits).unwrap_or(0);
            u128::from(network) & mask == u128::from(address) & mask
        }
        _ => false,
    }
}

fn slot() -> &'static RwLock<Option<Arc<ProxySettings>>> {
    static CURRENT: RwLock<Option<Arc<ProxySettings>>> = RwLock::new(None);
    &CURRENT
}

/// Replaces the proxy (`None`: direct). A poisoned lock (a panic while
/// replacing it) leaves it as it was.
pub fn set_proxy(settings: Option<ProxySettings>) {
    if let Ok(mut current) = slot().write() {
        *current = settings.map(Arc::new);
    }
}

/// The proxy in use, if any.
#[must_use]
pub fn current() -> Option<Arc<ProxySettings>> {
    slot().read().ok().and_then(|current| current.clone())
}

/// For `reqwest::ClientBuilder::proxy`: each request goes through the
/// proxy in use unless its host is bypassed. Without one, reqwest's own
/// rules (the `*_PROXY` environment variables) still apply.
#[must_use]
pub fn proxy() -> reqwest::Proxy {
    reqwest::Proxy::custom(|url| {
        let settings = current()?;
        if settings.bypassed(url) {
            return None;
        }
        settings.url()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(kind: ProxyKind) -> ProxySettings {
        ProxySettings {
            kind,
            host: "proxy.lan".to_owned(),
            port: 3128,
            username: String::new(),
            password: String::new(),
            bypass_filter: "*.internal, 10.0.0.0/8 ,tracker.example".to_owned(),
            bypass_local_addresses: true,
        }
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn urls_by_kind_with_credentials() {
        assert_eq!(
            settings(ProxyKind::Http).url().unwrap().as_str(),
            "http://proxy.lan:3128/"
        );
        assert_eq!(
            settings(ProxyKind::Socks4).url().unwrap().scheme(),
            "socks4"
        );
        let mut socks = settings(ProxyKind::Socks5);
        socks.host = String::new();
        socks.username = "me".to_owned();
        socks.password = "p@ss word".to_owned();
        let built = socks.url().unwrap();
        assert_eq!(built.scheme(), "socks5h");
        assert_eq!(
            built.host_str(),
            Some("127.0.0.1"),
            "upstream's default host"
        );
        assert_eq!(built.username(), "me");
        assert_eq!(built.password(), Some("p%40ss%20word"));
        let mut six = settings(ProxyKind::Http);
        six.host = "::1".to_owned();
        assert_eq!(six.url().unwrap().host_str(), Some("[::1]"));
        assert!(
            !format!("{socks:?}").contains("p@ss"),
            "no password in logs"
        );
    }

    #[test]
    fn local_hosts_and_the_filter_go_direct() {
        let proxied = settings(ProxyKind::Http);
        for direct in [
            "http://localhost:9091/",
            "http://127.0.0.1/",
            "http://[::1]/",
            "http://nas:8080/",
            "http://box.internal/",
            "http://BOX.INTERNAL/",
            "http://10.1.2.3/",
            "https://tracker.example/",
        ] {
            assert!(proxied.bypassed(&url(direct)), "{direct}");
        }
        for through in [
            "https://api.themoviedb.org/3",
            "http://192.168.1.5/",
            "http://internal.example/",
            "https://tracker.example.org/",
        ] {
            assert!(!proxied.bypassed(&url(through)), "{through}");
        }
        let mut strict = proxied;
        strict.bypass_local_addresses = false;
        strict.bypass_filter = String::new();
        assert!(
            !strict.bypassed(&url("http://localhost/")),
            "without the local bypass, localhost goes through the proxy"
        );
    }

    #[test]
    fn wildcards_and_ranges() {
        assert!(
            wildcard_match("*.a.com", "x.y.a.com"),
            "a star matches several labels"
        );
        assert!(
            wildcard_match("a*c", "abbbc"),
            "a star matches a run of characters"
        );
        assert!(
            !wildcard_match("a*c", "abbbd"),
            "the text after a star still has to match"
        );
        assert!(wildcard_match("*", ""), "a lone star matches an empty host");
        assert!(
            in_range("fd00::/8", "fd12::1".parse().unwrap()),
            "an IPv6 address falls in its prefix"
        );
        assert!(
            !in_range("10.0.0.0/8", "fd12::1".parse().unwrap()),
            "an IPv6 address is outside an IPv4 range"
        );
        assert!(
            in_range("0.0.0.0/0", "8.8.8.8".parse().unwrap()),
            "a zero-length prefix covers every IPv4 address"
        );
        assert!(
            !in_range("10.0.0.0/33", "10.0.0.1".parse().unwrap()),
            "a prefix longer than 32 bits covers nothing"
        );
    }
}
