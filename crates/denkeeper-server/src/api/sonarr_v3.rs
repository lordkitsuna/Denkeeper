//! Sonarr's API v3 under `/sonarr/api/v3` (D230), served by the v5
//! handlers in process: a request's path is the v5 path of the same
//! resource ([`v5_path`]), its body and the answer are converted where
//! the two versions differ (`sonarr_v3_convert`), and a `Location` the v5
//! handler sets points back under v3. A successful answer then keeps only
//! the fields its v3 schema names (`sonarr_v3_schema`).

use axum::Router;
use axum::body::{self, Body};
use axum::extract::{ConnectInfo, MatchedPath, Request};
use axum::http::uri::PathAndQuery;
use axum::http::{Extensions, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use tower::ServiceExt;

use crate::api::{sonarr_v3_convert, sonarr_v3_schema};
use crate::client_info::{ClientInfo, Peer};

/// Where Sonarr's v3 is served.
pub const PREFIX: &str = "/sonarr/api/v3";
const FEED_PREFIX: &str = "/sonarr/feed/v3";

/// Largest response converted (a big library's series list is well
/// under it). Bodies that aren't converted pass through unread.
const MAX_BODY: usize = 256 * 1024 * 1024;

/// Largest request body read to convert it or to find its id: a client's
/// edits are small, and each read buffers the whole body (the audit's
/// S11).
const MAX_REQUEST_BODY: usize = 16 * 1024 * 1024;

/// The v3 resources whose update takes its id from the path or, without
/// one, from the body: upstream's `RestPutById` is `{id:int?}`, and Ombi
/// sends `PUT /api/v3/series/` with the id in the series.
pub const PUT_BY_BODY_ID: &[&str] = &[
    "/autotagging",
    "/config/downloadclient",
    "/config/host",
    "/config/importlist",
    "/config/indexer",
    "/config/mediamanagement",
    "/config/naming",
    "/config/ui",
    "/customfilter",
    "/customformat",
    "/delayprofile",
    "/downloadclient",
    "/episode",
    "/episodefile",
    "/importlist",
    "/importlistexclusion",
    "/indexer",
    "/languageprofile",
    "/metadata",
    "/notification",
    "/qualitydefinition",
    "/qualityprofile",
    "/releaseprofile",
    "/remotepathmapping",
    "/series",
    "/tag",
];

/// Every literal segment of the v3 routes, as the routes spell them.
const LITERALS: &[&str] = &[
    "Sonarr.ics",
    "action",
    "api",
    "autotagging",
    "backup",
    "blocklist",
    "bulk",
    "calendar",
    "command",
    "config",
    "customfilter",
    "customformat",
    "cutoff",
    "delayprofile",
    "detail",
    "details",
    "diskspace",
    "downloadclient",
    "editor",
    "episode",
    "episodefile",
    "examples",
    "failed",
    "feed",
    "file",
    "filesystem",
    "folder",
    "grab",
    "health",
    "history",
    "host",
    "import",
    "importlist",
    "importlistexclusion",
    "indexer",
    "language",
    "languageprofile",
    "limits",
    "log",
    "lookup",
    "manualimport",
    "mediacover",
    "mediafiles",
    "mediamanagement",
    "metadata",
    "missing",
    "monitor",
    "naming",
    "notification",
    "paged",
    "parse",
    "push",
    "qualitydefinition",
    "qualityprofile",
    "queue",
    "release",
    "releaseprofile",
    "remotepathmapping",
    "rename",
    "reorder",
    "restart",
    "restore",
    "rootfolder",
    "schema",
    "seasonpass",
    "series",
    "shutdown",
    "since",
    "sonarr",
    "sonarr.ics",
    "status",
    "system",
    "tag",
    "task",
    "test",
    "testall",
    "type",
    "ui",
    "update",
    "upload",
    "v3",
    "wanted",
];

/// A v3 path as its route is written, when it isn't already: ASP.NET
/// matches a route's literal segments in any case and with a trailing
/// slash, and clients rely on it (Ombi sends `/api/v3/Episode/` and
/// `/api/v3/Command/`). A segment changes only when its lowercase
/// form is a literal of the routes, which it then takes; parameter values
/// keep their case.
/// `None` for a path outside v3 or already as written.
#[must_use]
pub fn normal_path(path: &str) -> Option<String> {
    if !(path.starts_with(PREFIX) || path.starts_with(FEED_PREFIX)) {
        return None;
    }
    let trimmed = path.trim_end_matches('/');
    let normal = trimmed
        .split('/')
        .map(|segment| {
            LITERALS
                .iter()
                .find(|literal| literal.eq_ignore_ascii_case(segment))
                .map_or_else(|| segment.to_owned(), |literal| (*literal).to_owned())
        })
        .collect::<Vec<String>>()
        .join("/");
    (normal != path).then_some(normal)
}

/// The v5 path serving the v3 path `path` (matched as `route`, the
/// template under [`PREFIX`]): `config/host` is v5's `settings/general`,
/// `config/...` its `settings/...`, `notification` its `connection`, and
/// the v3 routes v5 has under another name are mapped by their route.
#[must_use]
pub fn v5_path(route: &str, path: &str) -> String {
    match route {
        "/qualitydefinition/update" => return "/api/v5/qualitydefinition".to_owned(),
        "/episodefile/editor" => return "/api/v5/episodefile/bulk".to_owned(),
        "/importlistexclusion/paged" => return "/api/v5/importlistexclusion".to_owned(),
        _ => {}
    }
    if let Some(rest) = path.strip_prefix(FEED_PREFIX) {
        return format!("/feed/v5{rest}");
    }
    let rest = path.strip_prefix(PREFIX).unwrap_or(path);
    let rest = if let Some(after) = rest.strip_prefix("/config/host") {
        format!("/settings/general{after}")
    } else if let Some(after) = rest.strip_prefix("/config/") {
        format!("/settings/{after}")
    } else if let Some(after) = rest.strip_prefix("/notification") {
        format!("/connection{after}")
    } else {
        rest.to_owned()
    };
    format!("/api/v5{rest}")
}

/// v3's queue removal query (`removeFromClient`, default true;
/// `blocklist`, `skipRedownload`, `changeCategory`, default false) as
/// v5's `removalMethod` and `blocklistMethod` (D261), as upstream's v3
/// `QueueController` reads them; a query already in v5's terms is kept.
fn v5_queue_removal(query: &str) -> String {
    let pairs: Vec<(String, String)> = form_urlencoded::parse(query.as_bytes())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    let flag = |name: &str, default: bool| {
        pairs
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map_or(default, |(_, value)| value.eq_ignore_ascii_case("true"))
    };
    let has = |name: &str| pairs.iter().any(|(key, _)| key.eq_ignore_ascii_case(name));
    let mut out = form_urlencoded::Serializer::new(String::new());
    for (key, value) in &pairs {
        out.append_pair(key, value);
    }
    if !has("removalMethod") {
        let removal = if flag("changeCategory", false) {
            "changeCategory"
        } else if flag("removeFromClient", true) {
            "removeFromClient"
        } else {
            "ignore"
        };
        out.append_pair("removalMethod", removal);
    }
    if !has("blocklistMethod") {
        let blocklist = match (flag("blocklist", false), flag("skipRedownload", false)) {
            (false, _) => "doNotBlocklist",
            (true, true) => "blocklistOnly",
            (true, false) => "blocklistAndSearch",
        };
        out.append_pair("blocklistMethod", blocklist);
    }
    out.finish()
}

/// A v5 `Location` (`/api/v5/series/3`) as the v3 path.
fn v3_location(location: &str) -> String {
    let Some(rest) = location.strip_prefix("/api/v5") else {
        return location.to_owned();
    };
    let rest = if let Some(after) = rest.strip_prefix("/settings/general") {
        format!("/config/host{after}")
    } else if let Some(after) = rest.strip_prefix("/settings/") {
        format!("/config/{after}")
    } else if let Some(after) = rest.strip_prefix("/connection") {
        format!("/notification{after}")
    } else {
        rest.to_owned()
    };
    format!("{PREFIX}{rest}")
}

fn is_json(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"))
}

/// Serves the v3 `request` through `inner`, the v5 routes (see the
/// module docs). The key was checked on the v3 path.
pub async fn forward(inner: Router, request: Request) -> Response {
    let matched = request
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_owned())
        .unwrap_or_default();
    let mut route = matched
        .strip_prefix(PREFIX)
        .or_else(|| matched.strip_prefix(FEED_PREFIX))
        .unwrap_or(&matched)
        .to_owned();
    let method = request.method().clone();
    let (mut parts, mut body) = request.into_parts();
    let mut path = parts.uri.path().to_owned();
    if method == Method::PUT && PUT_BY_BODY_ID.contains(&route.as_str()) {
        let Ok(bytes) = body::to_bytes(body, MAX_REQUEST_BODY).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        let id = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|value| value["id"].as_i64())
            .unwrap_or(0);
        path = format!("{path}/{id}");
        route = format!("{route}/{{id}}");
        body = Body::from(bytes);
    }
    let target = v5_path(&route, &path);
    let mut query = parts.uri.query().map(str::to_owned);
    if method == Method::DELETE && route.starts_with("/queue") {
        query = Some(v5_queue_removal(query.as_deref().unwrap_or("")));
    }
    let path_and_query = match &query {
        Some(query) => format!("{target}?{query}"),
        None => target,
    };
    let Ok(path_and_query) = path_and_query.parse::<PathAndQuery>() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let mut uri_parts = parts.uri.clone().into_parts();
    uri_parts.path_and_query = Some(path_and_query);
    let Ok(uri) = Uri::from_parts(uri_parts) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    parts.uri = uri;
    // A fresh set: the outer route's path parameters ride in axum's own
    // extension and would join the v5 route's. What the outer layers add
    // about the caller comes along.
    let mut extensions = Extensions::new();
    if let Some(client) = parts.extensions.get::<ClientInfo>() {
        extensions.insert(client.clone());
    }
    if let Some(peer) = parts.extensions.get::<ConnectInfo<Peer>>() {
        extensions.insert(*peer);
    }
    parts.extensions = extensions;
    let body = if sonarr_v3_convert::converts_request(&method, &route) && is_json(&parts.headers) {
        let Ok(bytes) = body::to_bytes(body, MAX_REQUEST_BODY).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(mut value) => {
                sonarr_v3_convert::request(&method, &route, &mut value);
                parts.headers.remove(header::CONTENT_LENGTH);
                Body::from(value.to_string())
            }
            // The v5 handler answers what it makes of it.
            Err(_) => Body::from(bytes),
        }
    } else {
        body
    };
    let response = inner
        .oneshot(Request::from_parts(parts, body))
        .await
        .unwrap_or_else(|never| match never {});
    let (mut parts, body) = response.into_parts();
    parts.status = sonarr_v3_convert::status(&method, &route, parts.status);
    if let Some(location) = parts
        .headers
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .map(v3_location)
        && let Ok(value) = HeaderValue::from_str(&location)
    {
        parts.headers.insert(header::LOCATION, value);
    }
    if !is_json(&parts.headers) {
        return Response::from_parts(parts, body);
    }
    let Ok(bytes) = body::to_bytes(body, MAX_BODY).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Ok(mut value) = serde_json::from_slice::<Value>(&bytes) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    if parts.status.is_success() {
        sonarr_v3_convert::response(&method, &route, query.as_deref(), &mut value);
        sonarr_v3_schema::prune(&method, &route, parts.status, &mut value);
    }
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(value.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v3_queue_removal_reads_as_v5s() {
        assert_eq!(
            v5_queue_removal(""),
            "removalMethod=removeFromClient&blocklistMethod=doNotBlocklist",
            "v3's defaults"
        );
        assert_eq!(
            v5_queue_removal("removeFromClient=false&blocklist=true&skipRedownload=true"),
            "removeFromClient=false&blocklist=true&skipRedownload=true&removalMethod=ignore&blocklistMethod=blocklistOnly"
        );
        assert_eq!(
            v5_queue_removal("changeCategory=true&blocklist=true"),
            "changeCategory=true&blocklist=true&removalMethod=changeCategory&blocklistMethod=blocklistAndSearch"
        );
        assert_eq!(
            v5_queue_removal("removalMethod=ignore&blocklistMethod=blocklistOnly"),
            "removalMethod=ignore&blocklistMethod=blocklistOnly",
            "already v5's"
        );
    }

    #[test]
    fn literal_segments_match_in_any_case_and_with_a_slash() {
        assert_eq!(
            normal_path("/sonarr/api/v3/Episode/").as_deref(),
            Some("/sonarr/api/v3/episode"),
            "Ombi's spelling"
        );
        assert_eq!(
            normal_path("/sonarr/api/v3/log/file/Sonarr.TXT"),
            None,
            "a file name keeps its case"
        );
        assert_eq!(
            normal_path("/sonarr/api/v3/series/3"),
            None,
            "already as written"
        );
        assert_eq!(normal_path("/api/v5/Series/"), None, "not v3");
    }

    #[test]
    fn v3_paths_are_v5_paths() {
        assert_eq!(
            v5_path("/series/{id}", "/sonarr/api/v3/series/3"),
            "/api/v5/series/3"
        );
        assert_eq!(
            v5_path("/config/host", "/sonarr/api/v3/config/host"),
            "/api/v5/settings/general"
        );
        assert_eq!(
            v5_path("/config/naming/{id}", "/sonarr/api/v3/config/naming/1"),
            "/api/v5/settings/naming/1"
        );
        assert_eq!(
            v5_path("/notification/test", "/sonarr/api/v3/notification/test"),
            "/api/v5/connection/test"
        );
        assert_eq!(
            v5_path(
                "/qualitydefinition/update",
                "/sonarr/api/v3/qualitydefinition/update"
            ),
            "/api/v5/qualitydefinition"
        );
        assert_eq!(
            v5_path(
                "/calendar/sonarr.ics",
                "/sonarr/feed/v3/calendar/sonarr.ics"
            ),
            "/feed/v5/calendar/sonarr.ics"
        );
    }

    #[test]
    fn locations_point_back_under_v3() {
        assert_eq!(v3_location("/api/v5/series/3"), "/sonarr/api/v3/series/3");
        assert_eq!(
            v3_location("/api/v5/connection/2"),
            "/sonarr/api/v3/notification/2"
        );
        assert_eq!(v3_location("/elsewhere"), "/elsewhere");
    }
}
