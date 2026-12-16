//! Stylesheet, script and images compiled into the binary (D29), served at
//! `/static/<name>?v=<content hash>`.

use std::sync::LazyLock;

use axum::extract::{Path, RawQuery};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};

struct Asset {
    name: &'static str,
    content_type: &'static str,
    bytes: &'static [u8],
    /// First 16 hex digits of the content's SHA-256.
    version: String,
}

static ASSETS: LazyLock<Vec<Asset>> = LazyLock::new(|| {
    let files: [(&str, &str, &[u8]); 3] = [
        (
            "denkeeper.css",
            "text/css; charset=utf-8",
            include_bytes!("../../static/denkeeper.css"),
        ),
        (
            "denkeeper.js",
            "text/javascript; charset=utf-8",
            include_bytes!("../../static/denkeeper.js"),
        ),
        (
            "logo.svg",
            "image/svg+xml",
            include_bytes!("../../static/logo.svg"),
        ),
    ];
    let mut assets = Vec::with_capacity(files.len());
    for (name, content_type, bytes) in files {
        let digest = Sha256::digest(bytes);
        let version = digest
            .iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assets.push(Asset {
            name,
            content_type,
            bytes,
            version,
        });
    }
    assets
});

/// The URL of a static file under `url_base`, versioned by its content.
///
/// # Panics
/// When `name` isn't one of the compiled-in files: a typo in a template's
/// caller, caught by the page tests.
pub fn asset_url(url_base: &str, name: &str) -> String {
    let asset = ASSETS
        .iter()
        .find(|asset| asset.name == name)
        .unwrap_or_else(|| panic!("no static file named {name}"));
    format!("{url_base}/static/{}?v={}", asset.name, asset.version)
}

/// `GET /static/{name}`. With the current version in the query the file is
/// cached for a year (its URL changes with its content); without, browsers
/// check back.
pub async fn serve(Path(name): Path<String>, RawQuery(query): RawQuery) -> Response {
    let Some(asset) = ASSETS.iter().find(|asset| asset.name == name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let current = query.as_deref() == Some(&format!("v={}", asset.version));
    let cache = if current {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        [
            (header::CONTENT_TYPE, asset.content_type),
            (header::CACHE_CONTROL, cache),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        asset.bytes,
    )
        .into_response()
}
