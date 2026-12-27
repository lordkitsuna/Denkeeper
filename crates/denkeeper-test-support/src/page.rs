//! UI requests as the server's tests send them: a page or a form from a
//! TCP peer, with the session cookie if any, and the answer as text.

use std::net::SocketAddr;

use axum::Router;
use axum::body::{self, Body};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use denkeeper_server::client_info::Peer;
use tower::ServiceExt;

/// The password of the account the UI suites make.
pub const PASSWORD: &str = "correct horse battery";
/// A peer outside every trusted network (a documentation address).
pub const REMOTE: &str = "203.0.113.7:50000";

/// The most of a page read, in bytes.
const BODY_LIMIT: usize = 1 << 22;

/// A page's answer.
pub struct Reply {
    pub status: StatusCode,
    pub location: Option<String>,
    /// Every `Set-Cookie` header, in order.
    pub set_cookie: Vec<String>,
    pub body: String,
}

/// One UI request; [`Call::get`] and [`Call::post`] fill in a browser's
/// usual values, and a test changes the fields it needs.
pub struct Call<'a> {
    pub method: &'a str,
    pub uri: &'a str,
    /// The peer's address (`ip:port`), as the TCP listener reports it.
    pub peer: &'a str,
    /// The `Host` header.
    pub host: &'a str,
    pub cookie: Option<&'a str>,
    pub origin: Option<&'a str>,
    /// A form body, sent as `application/x-www-form-urlencoded`.
    pub form: Option<&'a str>,
    /// Other headers (`Sec-Fetch-Site`, `Referer`).
    pub headers: &'a [(&'static str, &'a str)],
}

impl<'a> Call<'a> {
    /// `GET uri` from [`REMOTE`] to `sonarr.test`.
    pub fn get(uri: &'a str) -> Self {
        Self {
            method: "GET",
            uri,
            peer: REMOTE,
            host: "sonarr.test",
            cookie: None,
            origin: None,
            form: None,
            headers: &[],
        }
    }

    /// `POST uri` with `form` from [`REMOTE`] to `sonarr.test`, from a
    /// page of the same origin.
    pub fn post(uri: &'a str, form: &'a str) -> Self {
        Self {
            method: "POST",
            uri,
            peer: REMOTE,
            host: "sonarr.test",
            cookie: None,
            origin: Some("http://sonarr.test"),
            form: Some(form),
            headers: &[],
        }
    }
}

/// Sends `call` through `app` and reads the answer.
///
/// # Panics
///
/// When the peer isn't an `ip:port`, the request can't be built, the
/// router fails, or the answer is over 4 MiB or isn't UTF-8.
pub async fn send(app: &Router, call: Call<'_>) -> Reply {
    let mut request = Request::builder()
        .method(call.method)
        .uri(call.uri)
        .header(header::HOST, call.host);
    if let Some(cookie) = call.cookie {
        request = request.header(header::COOKIE, cookie);
    }
    if let Some(origin) = call.origin {
        request = request.header(header::ORIGIN, origin);
    }
    for (name, value) in call.headers {
        request = request.header(*name, *value);
    }
    let body = match call.form {
        Some(form) => {
            request = request.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            Body::from(form.to_owned())
        }
        None => Body::empty(),
    };
    let mut request = request.body(body).expect("a valid request");
    let peer: SocketAddr = call.peer.parse().expect("the peer is an ip:port");
    request
        .extensions_mut()
        .insert(ConnectInfo(Peer::Tcp(peer)));
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("the router answers");
    let status = response.status();
    let location = response
        .headers()
        .get(header::LOCATION)
        .map(|value| value.to_str().expect("a text Location").to_owned());
    let set_cookie = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().expect("a text Set-Cookie").to_owned())
        .collect();
    let bytes = body::to_bytes(response.into_body(), BODY_LIMIT)
        .await
        .expect("a page within the limit");
    Reply {
        status,
        location,
        set_cookie,
        body: String::from_utf8(bytes.to_vec()).expect("a UTF-8 page"),
    }
}

/// Signs in as the default account with [`PASSWORD`], going back to
/// `/series`, and returns the session's `name=value` cookie. Checks the
/// redirect and the cookie's flags: `HttpOnly`, `SameSite=Lax`, and a
/// week's `Max-Age` exactly when `remember` is set.
///
/// # Panics
///
/// When signing in fails or the answer isn't as above.
pub async fn sign_in(app: &Router, remember: bool) -> String {
    let form = format!(
        "username=Denkeeper&password={}&returnUrl=%2Fseries{}",
        PASSWORD.replace(' ', "+"),
        if remember { "&rememberMe=on" } else { "" }
    );
    let reply = send(app, Call::post("/login", &form)).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(
        reply.location.as_deref(),
        Some("/series"),
        "back where it was going"
    );
    let cookie = &reply.set_cookie[0];
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"),
        "{cookie}"
    );
    assert_eq!(cookie.contains("Max-Age=604800"), remember, "{cookie}");
    cookie
        .split(';')
        .next()
        .expect("a cookie has a name=value")
        .to_owned()
}
