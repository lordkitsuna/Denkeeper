//! The general settings' proxy put in use for every outbound client
//! (D97): at start and when `/settings/general` saves.

use denkeeper_api::GeneralSettingsResource;
use denkeeper_db::client_settings;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_http::{ProxyKind, ProxySettings};

/// The proxy the settings ask for; `None` when it is off. An unknown type
/// or a port out of range turns it off, logged.
#[must_use]
pub fn from_settings(settings: &GeneralSettingsResource) -> Option<ProxySettings> {
    if !settings.proxy_enabled {
        return None;
    }
    let kind = match settings.proxy_type.to_ascii_lowercase().as_str() {
        "http" => ProxyKind::Http,
        "socks4" => ProxyKind::Socks4,
        "socks5" => ProxyKind::Socks5,
        other => {
            tracing::warn!(proxy_type = other, "unknown proxy type; proxy not used");
            return None;
        }
    };
    let Ok(port) = u16::try_from(settings.proxy_port) else {
        tracing::warn!(
            port = settings.proxy_port,
            "proxy port out of range; proxy not used"
        );
        return None;
    };
    Some(ProxySettings {
        kind,
        host: settings.proxy_hostname.clone().unwrap_or_default(),
        port,
        username: settings.proxy_username.clone().unwrap_or_default(),
        password: settings.proxy_password.clone().unwrap_or_default(),
        bypass_filter: settings.proxy_bypass_filter.clone().unwrap_or_default(),
        bypass_local_addresses: settings.proxy_bypass_local_addresses,
    })
}

/// Puts `settings`' proxy in use.
pub fn apply(settings: &GeneralSettingsResource) {
    let proxy = from_settings(settings);
    match &proxy {
        Some(proxy) => {
            tracing::info!(kind = ?proxy.kind, host = %proxy.host, port = proxy.port, "outbound proxy in use");
        }
        None => tracing::debug!("no outbound proxy"),
    }
    denkeeper_http::set_proxy(proxy);
}

/// Puts the stored settings' proxy in use (at start).
///
/// # Errors
/// The database's.
pub async fn apply_stored(pool: &PgPool) -> Result<(), sqlx::Error> {
    apply(&stored_settings(pool).await?);
    Ok(())
}

/// The proxy the stored settings ask for (`None`: off), as
/// [`apply_stored`] reads it. The health check reads this rather than
/// the proxy in use (upstream's `ProxyCheck` reads the settings too).
///
/// # Errors
/// The database's.
pub async fn stored(pool: &PgPool) -> Result<Option<ProxySettings>, sqlx::Error> {
    Ok(from_settings(&stored_settings(pool).await?))
}

/// The stored general settings; ones that don't read are the defaults
/// (no proxy), logged.
async fn stored_settings(pool: &PgPool) -> Result<GeneralSettingsResource, sqlx::Error> {
    let stored = client_settings::general_settings(pool).await?;
    let settings: GeneralSettingsResource = denkeeper_api::case_insensitive::from_value(stored)
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "general settings unreadable; no outbound proxy");
            GeneralSettingsResource::default()
        });
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_make_the_proxy() {
        let mut settings = GeneralSettingsResource {
            proxy_hostname: Some("proxy.lan".to_owned()),
            proxy_port: 1080,
            proxy_type: "socks5".to_owned(),
            proxy_username: Some("me".to_owned()),
            proxy_password: Some("secret".to_owned()),
            proxy_bypass_filter: Some("*.lan".to_owned()),
            proxy_bypass_local_addresses: false,
            ..GeneralSettingsResource::default()
        };
        assert_eq!(from_settings(&settings), None, "off unless enabled");
        settings.proxy_enabled = true;
        let proxy = from_settings(&settings).expect("a proxy");
        assert_eq!(proxy.kind, ProxyKind::Socks5);
        assert_eq!((proxy.host.as_str(), proxy.port), ("proxy.lan", 1080));
        assert_eq!(
            (proxy.username.as_str(), proxy.password.as_str()),
            ("me", "secret")
        );
        assert_eq!(proxy.bypass_filter, "*.lan");
        assert!(
            !proxy.bypass_local_addresses,
            "the local-address bypass is read as off"
        );
        settings.proxy_type = "HTTP".to_owned();
        assert_eq!(
            from_settings(&settings).map(|proxy| proxy.kind),
            Some(ProxyKind::Http)
        );
        settings.proxy_port = 70000;
        assert_eq!(from_settings(&settings), None);
        settings.proxy_port = 8080;
        settings.proxy_type = "gopher".to_owned();
        assert_eq!(from_settings(&settings), None);
    }
}
