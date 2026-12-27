//! Posted form bodies, read for the UI's handlers.

use axum::body::Bytes;

/// The posted form's names and values, in the order sent.
pub(crate) fn posted(body: &Bytes) -> Vec<(String, String)> {
    form_urlencoded::parse(body).into_owned().collect()
}

/// The first value posted under `name`.
pub(crate) fn field<'a>(posted: &'a [(String, String)], name: &str) -> Option<&'a str> {
    posted
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// The number posted under `name`, trimmed; 0 when missing or not a
/// number.
pub(crate) fn number(posted: &[(String, String)], name: &str) -> i64 {
    field(posted, name)
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or_default()
}
