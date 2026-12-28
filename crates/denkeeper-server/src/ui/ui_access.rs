//! Who may see UI pages (D29): the session cookie, upstream's
//! "disabled for local addresses", external sign-in, and the same-origin
//! check on every POST.

use std::net::IpAddr;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{TimeDelta, Utc};
use denkeeper_db::commands::CommandActivity;

use crate::client_info::ClientInfo;
use crate::credentials;
use crate::ui::appearance::Appearance;
use crate::ui::sidebar_activity;
use crate::ui::ui_state::UiState;

pub const SESSION_COOKIE: &str = "denkeeper-session";
/// Upstream's forms cookie lifetime, sliding.
pub const SESSION_LIFETIME: TimeDelta = TimeDelta::days(7);

/// Who the request is from, for pages and sign-out.
#[derive(Debug, Clone)]
pub struct Viewer {
    /// The account; `None` when no sign-in was needed (external method, or a
    /// local address with sign-in disabled for those).
    pub username: Option<String>,
    /// The session's token hash, to sign it out.
    pub session: Option<Vec<u8>>,
    /// The UI settings' style, for the page frame (D125).
    pub appearance: Appearance,
    /// The queue's activity for the sidebar (D219), read for requests that
    /// render it; idle otherwise.
    pub activity: CommandActivity,
}

/// Middleware: lets a request through with a [`Viewer`], or sends it to the
/// sign-in page (`returnUrl` keeps where it was going).
pub async fn require_viewer(
    State(ui): State<UiState>,
    mut request: Request,
    next: Next,
) -> Response {
    let client = request.extensions().get::<ClientInfo>().cloned();
    let viewer = match viewer(&ui, request.headers(), client.as_ref()).await {
        Ok(viewer) => viewer,
        Err(error) => {
            tracing::error!(%error, "reading the sign-in state failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let Some((mut viewer, refresh)) = viewer else {
        let target = request
            .uri()
            .path_and_query()
            .map_or("/", |path| path.as_str());
        let login = format!("{}/login?returnUrl={}", ui.url_base, percent_encode(target));
        return Redirect::to(&login).into_response();
    };
    viewer.appearance = Appearance::read(&ui.pool).await;
    if sidebar_activity::wanted_for(request.uri().path()) {
        viewer.activity = sidebar_activity::read(&ui.pool).await;
    }
    request.extensions_mut().insert(viewer);
    let mut response = next.run(request).await;
    if let Some(cookie) = refresh
        && let Ok(value) = cookie.parse()
    {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

/// The viewer, and a refreshed cookie for a persistent session (so the
/// browser's expiry slides with the database's).
async fn viewer(
    ui: &UiState,
    headers: &HeaderMap,
    client: Option<&ClientInfo>,
) -> Result<Option<(Viewer, Option<String>)>, denkeeper_db::sqlx::Error> {
    let settings = denkeeper_db::auth::auth_settings(&ui.pool).await?;
    // A proxy signs in only for requests it sent: anyone reaching the
    // port directly signs in with the form. Over TCP a page rebound to a
    // trusted address (loopback) reaches the port too, so there the
    // hosts it named must be allowed as well; only the proxy reaches the
    // Unix socket.
    if settings.method == "external"
        && client.is_some_and(|client| {
            client.via_trusted_proxy
                && (client.unix_socket || hosts_allowed(client, &ui.allowed_hosts))
        })
    {
        return Ok(Some((anonymous(), None)));
    }
    if let Some(token) = cookie(headers, SESSION_COOKIE) {
        let hash = credentials::token_hash(token);
        let now = Utc::now();
        if let Some(session) =
            denkeeper_db::auth::session(&ui.pool, &hash, now, now + SESSION_LIFETIME).await?
        {
            let refresh = session
                .persistent
                .then(|| session_cookie(ui, client, Some(token), CookieLife::Persistent));
            return Ok(Some((
                Viewer {
                    username: Some(session.username),
                    session: Some(hash),
                    appearance: Appearance::default(),
                    activity: CommandActivity::default(),
                },
                refresh,
            )));
        }
    }
    if settings.required != "disabledForLocalAddresses" {
        return Ok(None);
    }
    let Some(ip) = client.and_then(|client| client.ip) else {
        return Ok(None);
    };
    // DNS rebinding: a page elsewhere whose name now points here would
    // otherwise count as local too. Only hosts the client named as an
    // address, `localhost` or an allowed name skip signing in.
    if !client.is_some_and(|client| hosts_allowed(client, &ui.allowed_hosts)) {
        return Ok(None);
    }
    // Radarr's `TrustCgnatIpAddresses` (D171): carrier-grade NAT
    // addresses count as local when the host settings say so.
    let local = is_local_address(ip)
        || (is_cgnat_address(ip)
            && denkeeper_db::client_settings::general_settings(&ui.pool)
                .await?
                .get("trustCgnatIpAddresses")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false));
    if local {
        return Ok(Some((anonymous(), None)));
    }
    Ok(None)
}

/// Whether every host `client` named passes [`host_allowed`] (and it
/// named one): its `Host` header, which a page's script can't set, and
/// each `X-Forwarded-Host`, which it can.
fn hosts_allowed(client: &ClientInfo, allowed: &[String]) -> bool {
    !client.named_hosts.is_empty()
        && client
            .named_hosts
            .iter()
            .all(|host| host_allowed(Some(host), allowed))
}

/// Whether `host` (`name[:port]`, from `Host` or a trusted proxy's
/// `X-Forwarded-Host`) may be let in as a local address: an IP address,
/// `localhost` (or a name under it), or one of `allowed`.
#[must_use]
pub fn host_allowed(host: Option<&str>, allowed: &[String]) -> bool {
    let Some(host) = host else {
        return false;
    };
    let name = host_name(host.trim())
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    name.parse::<IpAddr>().is_ok()
        || name == "localhost"
        || name.ends_with(".localhost")
        || allowed.contains(&name)
}

/// Radarr's `IsCgnatIpAddress`: 100.64.0.0/10 (an IPv4-mapped IPv6
/// address read as its IPv4 one, as [`is_local_address`] does).
pub fn is_cgnat_address(address: IpAddr) -> bool {
    let v4 = match address {
        IpAddr::V4(v4) => Some(v4),
        IpAddr::V6(v6) => v6.to_ipv4_mapped(),
    };
    v4.is_some_and(|v4| {
        let [a, b, ..] = v4.octets();
        a == 100 && (64..=127).contains(&b)
    })
}

fn anonymous() -> Viewer {
    Viewer {
        username: None,
        session: None,
        appearance: Appearance::default(),
        activity: CommandActivity::default(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CookieLife {
    /// Ends with the browser.
    Browser,
    /// Lasts [`SESSION_LIFETIME`].
    Persistent,
}

/// `Set-Cookie` for `token`; `None` clears the cookie. `Secure` when the
/// client used https; the path is the URL base so a sub-path install doesn't
/// send it to other apps on the host.
pub fn session_cookie(
    ui: &UiState,
    client: Option<&ClientInfo>,
    token: Option<&str>,
    life: CookieLife,
) -> String {
    let path = if ui.url_base.is_empty() {
        "/"
    } else {
        &ui.url_base
    };
    let secure = if client.is_some_and(|client| client.scheme == "https") {
        "; Secure"
    } else {
        ""
    };
    match (token, life) {
        (None, _) => {
            format!("{SESSION_COOKIE}=; Path={path}; Max-Age=0; HttpOnly; SameSite=Lax{secure}")
        }
        (Some(token), CookieLife::Browser) => {
            format!("{SESSION_COOKIE}={token}; Path={path}; HttpOnly; SameSite=Lax{secure}")
        }
        (Some(token), CookieLife::Persistent) => format!(
            "{SESSION_COOKIE}={token}; Path={path}; Max-Age={}; HttpOnly; SameSite=Lax{secure}",
            SESSION_LIFETIME.num_seconds()
        ),
    }
}

/// Middleware: refuses a POST whose `Origin` (or, without one, `Referer`)
/// isn't this host, so another site can't submit the UI's forms.
pub async fn same_origin(request: Request, next: Next) -> Response {
    if request.method() == Method::GET || request.method() == Method::HEAD {
        return next.run(request).await;
    }
    let host = request
        .extensions()
        .get::<ClientInfo>()
        .and_then(|client| client.host.clone());
    let headers = request.headers();
    let source = headers
        .get(header::ORIGIN)
        .or_else(|| headers.get(header::REFERER))
        .and_then(|value| value.to_str().ok());
    let allowed = match (source, host) {
        (Some(source), Some(host)) => same_authority(source, &host),
        _ => false,
    };
    if !allowed {
        return (StatusCode::FORBIDDEN, "Cross-site request refused").into_response();
    }
    next.run(request).await
}

/// Middleware for the GET pages that act (D192): an interactive search
/// runs the indexers with the user's accounts and the words the URL
/// gives, so another site mustn't be able to open one in the user's
/// browser (the session cookie is `SameSite=Lax`, sent on top-level
/// navigations, and a local address may need no cookie at all).
///
/// Refused when the browser's `Sec-Fetch-Site` says another site
/// (`cross-site` or `same-site`), or when a sent `Origin` or `Referer`
/// isn't this host. Links from Denkeeper's own pages are `same-origin`;
/// a typed address or bookmark (`none`, or no header at all) goes
/// through.
pub async fn same_origin_navigation(request: Request, next: Next) -> Response {
    let host = request
        .extensions()
        .get::<ClientInfo>()
        .and_then(|client| client.host.as_deref());
    if !navigation_allowed(request.headers(), host) {
        return (StatusCode::FORBIDDEN, "Cross-site request refused").into_response();
    }
    next.run(request).await
}

/// [`same_origin_navigation`]'s rule over the request's headers and the
/// host it named.
fn navigation_allowed(headers: &HeaderMap, host: Option<&str>) -> bool {
    let fetch_site = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok());
    if fetch_site.is_some_and(|site| {
        site.eq_ignore_ascii_case("cross-site") || site.eq_ignore_ascii_case("same-site")
    }) {
        return false;
    }
    let source = headers
        .get(header::ORIGIN)
        .or_else(|| headers.get(header::REFERER))
        .and_then(|value| value.to_str().ok());
    match (source, host) {
        (None, _) => true,
        (Some(source), Some(host)) => same_authority(source, host),
        (Some(_), None) => false,
    }
}

/// Whether the `Origin` or `Referer` URL `source` names `host`: the same
/// name, and the same port when `host` says which. Behind nginx `$host`
/// drops the port, so then names alone are compared; a `Host` (or
/// `X-Forwarded-Host $http_host`) with the port refuses another port's
/// pages on the same name.
fn same_authority(source: &str, host: &str) -> bool {
    let Some(authority) = authority(source) else {
        return false;
    };
    if !host_name(authority).eq_ignore_ascii_case(host_name(host)) {
        return false;
    }
    match port_of(host) {
        None => true,
        Some(port) => {
            let default = match source.split_once("://").map(|(scheme, _)| scheme) {
                Some(scheme) if scheme.eq_ignore_ascii_case("https") => Some(443),
                Some(scheme) if scheme.eq_ignore_ascii_case("http") => Some(80),
                _ => None,
            };
            port_of(authority).or(default) == Some(port)
        }
    }
}

/// The port of `host[:port]`, if it has one.
fn port_of(authority: &str) -> Option<u16> {
    let rest = &authority[host_name(authority).len()..];
    rest.strip_prefix(':')?.parse().ok()
}

/// `host[:port]` of an absolute URL.
fn authority(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some(&rest[..end]).filter(|authority| !authority.is_empty())
}

/// `host` without its port; IPv6 literals keep their brackets.
fn host_name(authority: &str) -> &str {
    if authority.starts_with('[') {
        return authority.split_inclusive(']').next().unwrap_or(authority);
    }
    authority
        .rsplit_once(':')
        .map_or(authority, |(name, _)| name)
}

pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    for value in headers.get_all(header::COOKIE) {
        let Ok(text) = value.to_str() else {
            continue;
        };
        for pair in text.split(';') {
            if let Some((key, value)) = pair.trim().split_once('=')
                && key == name
                && !value.is_empty()
            {
                return Some(value);
            }
        }
    }
    None
}

/// Upstream's `IPAddressExtensions.IsLocalAddress`: loopback, RFC 1918,
/// IPv4 link local, and IPv6 link local, unique local and site local.
pub fn is_local_address(address: IpAddr) -> bool {
    let address = match address {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(address, IpAddr::V4),
        IpAddr::V4(_) => address,
    };
    if address.is_loopback() {
        return true;
    }
    match address {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            (a == 169 && b == 254)
                || a == 10
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && b == 168)
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            // fe80::/10 link local, fc00::/7 unique local, fec0::/10 site local.
            (first & 0xffc0) == 0xfe80 || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfec0
        }
    }
}

/// Encodes a query value: everything but unreserved characters and `/`.
pub fn percent_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// Where to go after signing in: a path inside the app, never another site
/// (`//host`, `\\host` and absolute URLs fall back to `/`).
pub fn safe_return_path(return_url: Option<&str>) -> &str {
    match return_url {
        Some(path)
            if path.starts_with('/')
                && !path.starts_with("//")
                && !path.starts_with("/\\")
                // Browsers drop tabs and line breaks from a `Location`,
                // so `/\t/host` would become `//host`: no control
                // characters at all.
                && !path.chars().any(char::is_control) =>
        {
            path
        }
        _ => "/",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cgnat_addresses_are_radarrs() {
        for address in ["100.64.0.1", "100.127.255.254", "::ffff:100.100.1.1"] {
            assert!(is_cgnat_address(address.parse().unwrap()), "{address}");
        }
        for address in ["100.63.255.255", "100.128.0.0", "10.0.0.1", "fd00::1"] {
            assert!(!is_cgnat_address(address.parse().unwrap()), "{address}");
        }
    }

    #[test]
    fn local_addresses_are_upstreams() {
        for local in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.0.1",
            "::1",
            "fe80::1",
            "fd00::1",
            "fec0::1",
            "::ffff:192.168.1.1",
        ] {
            assert!(is_local_address(local.parse().unwrap()), "{local} is local");
        }
        for remote in [
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "2001:db8::1",
            "::ffff:8.8.8.8",
        ] {
            assert!(
                !is_local_address(remote.parse().unwrap()),
                "{remote} is not local"
            );
        }
    }

    #[test]
    fn return_paths_stay_inside_the_app() {
        assert_eq!(safe_return_path(Some("/series?x=1")), "/series?x=1");
        assert_eq!(safe_return_path(Some("//evil.example")), "/");
        assert_eq!(safe_return_path(Some("/\\evil.example")), "/");
        assert_eq!(safe_return_path(Some("/\t/evil.example")), "/");
        assert_eq!(safe_return_path(Some("https://evil.example")), "/");
        assert_eq!(safe_return_path(None), "/");
    }

    #[test]
    fn every_named_host_must_be_allowed() {
        let allowed = ["denkeeper.lan".to_owned()];
        let client = |hosts: &[&str]| ClientInfo {
            ip: None,
            scheme: "http",
            host: hosts.last().map(|host| (*host).to_owned()),
            via_trusted_proxy: true,
            unix_socket: false,
            named_hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        };
        assert!(
            hosts_allowed(&client(&["127.0.0.1:8989"]), &allowed),
            "a host that is allowed, with its port, passes"
        );
        assert!(
            hosts_allowed(&client(&["localhost", "denkeeper.lan"]), &allowed),
            "every host the request names is allowed"
        );
        assert!(
            !hosts_allowed(&client(&["rebind.example:8989", "localhost"]), &allowed),
            "a script's X-Forwarded-Host doesn't hide its Host"
        );
        assert!(
            !hosts_allowed(&client(&[]), &allowed),
            "a request that names no host is refused"
        );
    }

    #[test]
    fn hosts_allowed_without_signing_in() {
        let allowed = ["denkeeper.lan".to_owned()];
        for host in [
            "192.168.1.5",
            "192.168.1.5:8989",
            "[fd00::5]:8989",
            "localhost",
            "LOCALHOST:8989",
            "tv.localhost",
            "denkeeper.lan",
            "Denkeeper.lan.:80",
        ] {
            assert!(host_allowed(Some(host), &allowed), "{host}");
        }
        for host in [
            "rebind.example",
            "denkeeper.lan.example",
            "localhost.example",
        ] {
            assert!(!host_allowed(Some(host), &allowed), "{host}");
        }
        assert!(
            !host_allowed(None, &allowed),
            "a request without a Host is refused"
        );
    }

    #[test]
    fn origins_compare_by_authority() {
        assert_eq!(
            authority("https://sonarr.example:8443/x"),
            Some("sonarr.example:8443")
        );
        assert_eq!(authority("http://host"), Some("host"));
        assert_eq!(authority("null"), None);
        assert_eq!(host_name("sonarr.example:8443"), "sonarr.example");
        assert_eq!(host_name("[::1]:8989"), "[::1]");
        assert!(
            same_authority("http://sonarr.example:8443/x", "sonarr.example"),
            "an origin's port is ignored when the host names none"
        );
        assert!(
            same_authority("http://sonarr.example:8989/x", "Sonarr.Example:8989"),
            "host names compare with their case ignored"
        );
        assert!(
            same_authority("https://sonarr.example/x", "sonarr.example:443"),
            "https without a port is port 443"
        );
        assert!(
            same_authority("http://[::1]:8989/", "[::1]:8989"),
            "an IPv6 origin compares with its brackets"
        );
        assert!(
            !same_authority("http://sonarr.example:8080/x", "sonarr.example:8989"),
            "another port's page"
        );
        assert!(
            !same_authority("http://sonarr.example/x", "sonarr.example:8989"),
            "http without a port is port 80, not 8989"
        );
        assert!(
            !same_authority("http://other.example:8989/", "sonarr.example:8989"),
            "another host's page is another origin"
        );
        assert_eq!(percent_encode("/series?a=b c"), "/series%3Fa%3Db%20c");
    }

    #[test]
    fn search_pages_open_only_from_here() {
        let headers = |pairs: &[(&'static str, &'static str)]| {
            let mut headers = HeaderMap::new();
            for (name, value) in pairs {
                headers.insert(*name, value.parse().unwrap());
            }
            headers
        };
        let host = Some("denkeeper.lan:8989");
        assert!(
            navigation_allowed(&headers(&[]), host),
            "a typed address or old browser"
        );
        assert!(
            navigation_allowed(&headers(&[("sec-fetch-site", "none")]), host),
            "an address typed by the user opens the page"
        );
        assert!(
            navigation_allowed(
                &headers(&[
                    ("sec-fetch-site", "same-origin"),
                    ("referer", "http://denkeeper.lan:8989/series/show")
                ]),
                host
            ),
            "a link from one of our own pages opens the page"
        );
        assert!(
            !navigation_allowed(&headers(&[("sec-fetch-site", "cross-site")]), host),
            "a link from another site is refused"
        );
        assert!(
            !navigation_allowed(&headers(&[("sec-fetch-site", "same-site")]), host),
            "a link from a sibling site is refused"
        );
        assert!(
            !navigation_allowed(&headers(&[("referer", "http://evil.example/page")]), host),
            "an old browser's Referer from elsewhere"
        );
        assert!(
            !navigation_allowed(&headers(&[("origin", "http://evil.example")]), host),
            "an old browser's Origin from elsewhere is refused"
        );
        assert!(
            !navigation_allowed(&headers(&[("referer", "http://denkeeper.lan:8989/")]), None),
            "a Referer can't be checked without a Host, so it is refused"
        );
    }
}
