//! `/api/v5/settings/general` (upstream's v5 `HostConfigController`;
//! D56). The owner's option B: listening, the URL base, trusted networks,
//! allowed hosts and the log level are written to the config file and
//! apply after a restart (`GET` shows what the file holds, and a change is
//! a change from it); sign-in settings and
//! the account change at once; the proxy applies at once to every
//! outbound request (D97); the application URL is kept and given to the
//! import script (D96); instance name and certificate validation are kept
//! for clients; the backup folder, interval and
//! retention drive backups (D60); updates, SSL, OIDC and analytics are
//! accepted and ignored. The API key can't be changed here
//! (D11).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{GeneralSettingsResource, ValidationFailure};
use denkeeper_db::Secret;
use denkeeper_db::auth::{self, AuthSettings};
use denkeeper_db::client_settings;
use serde_json::json;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::{laid_over, read_body};
use crate::config::normalize_url_base;
use crate::config_file::{self, GeneralChange, RunningGeneral, SaveError};
use crate::credentials;

/// Upstream's log levels, as Denkeeper's `log.level` takes them.
const LOG_LEVELS: [&str; 5] = ["trace", "debug", "info", "warn", "error"];

/// What the config file holds ([`config_file::saved`]); without one
/// recorded (tests), what the API state knows.
async fn saved(api: &ApiState) -> Result<RunningGeneral, ApiError> {
    let saved = tokio::task::spawn_blocking(config_file::saved)
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    Ok(saved.unwrap_or_else(|| RunningGeneral {
        tcp_bind: None,
        url_base: api.url_base.to_string(),
        trusted_networks: Vec::new(),
        allowed_hosts: Vec::new(),
        log_level: "info".to_owned(),
    }))
}

/// `bindAddress` and `port` for `tcp_bind`: `*` and 0 for the Unix socket
/// only (D56).
fn shown_bind(bind: Option<SocketAddr>) -> (String, i32) {
    match bind {
        Some(bind) if bind.ip().is_unspecified() => ("*".to_owned(), i32::from(bind.port())),
        Some(bind) => (bind.ip().to_string(), i32::from(bind.port())),
        None => ("*".to_owned(), 0),
    }
}

async fn current(api: &ApiState, id: i32) -> Result<GeneralSettingsResource, ApiError> {
    let stored = client_settings::general_settings(&api.pool).await?;
    let mut settings: GeneralSettingsResource = denkeeper_api::case_insensitive::from_value(stored)
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "general settings unreadable; upstream's defaults used");
            GeneralSettingsResource::default()
        });
    let saved = saved(api).await?;
    let (bind_address, port) = shown_bind(saved.tcp_bind);
    settings.bind_address = Some(bind_address);
    settings.port = port;
    settings.url_base = Some(saved.url_base);
    settings.trusted_networks = Some(saved.trusted_networks.join(","));
    settings.allowed_hosts = Some(saved.allowed_hosts.join(","));
    settings.log_level = Some(saved.log_level);
    let sign_in = auth::auth_settings(&api.pool).await?;
    settings.authentication_method = sign_in.method;
    settings.authentication_required = sign_in.required;
    settings.username = Some(
        auth::first_user(&api.pool)
            .await?
            .map(|user| user.username)
            .unwrap_or_default(),
    );
    settings.password = Some(String::new());
    settings.password_confirmation = Some(String::new());
    settings.api_key = Some(api.api_key.expose().to_owned());
    settings.id = id;
    Ok(settings)
}

pub async fn get(State(api): State<ApiState>) -> Result<Json<GeneralSettingsResource>, ApiError> {
    get_by_id(State(api), Path(1)).await
}

/// Upstream answers with the id asked (`GetResourceById`).
pub async fn get_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<GeneralSettingsResource>, ApiError> {
    Ok(Json(current(&api, id).await?))
}

fn rule(
    property: &str,
    code: &str,
    message: impl Into<String>,
    attempted: serde_json::Value,
) -> ValidationFailure {
    ValidationFailure::rule(property, code, message.into(), attempted)
}

/// Upstream's `AllowedHostsParser.Parse` (split at commas and semicolons,
/// each once), the names as `Config` keeps `server.allowed_hosts`:
/// lowercase, without a trailing dot.
fn allowed_hosts(sent: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    for host in sent.split([',', ';']) {
        let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if !host.is_empty() && !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    hosts
}

/// Upstream's `AllowedHostsParser.IsValidHost`: an IP address or a DNS
/// name, so no protocol, port or path. Its `*.` wildcards are refused:
/// the sign-in gate matches names exactly.
fn is_valid_host(host: &str) -> bool {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .is_ok()
        || host.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

/// Keeps what the file holds for each config file field the client left
/// out or sent as null. The resource's defaults would otherwise change the
/// file: a missing `port` opened a TCP listener on 8989 at every address, a
/// missing `urlBase` removed the URL base. Upstream's clients send every
/// field; an explicit `port` 0 is still the Unix socket only (D56).
fn keep_unsent(
    request: &mut GeneralSettingsResource,
    sent: &serde_json::Value,
    saved: &RunningGeneral,
) {
    // Names as `case_insensitive` reads them.
    let given = |name: &str| {
        sent.as_object().is_some_and(|fields| {
            fields
                .iter()
                .any(|(key, value)| key.eq_ignore_ascii_case(name) && !value.is_null())
        })
    };
    let (bind_address, port) = shown_bind(saved.tcp_bind);
    if !given("bindAddress") {
        request.bind_address = Some(bind_address);
    }
    if !given("port") {
        request.port = port;
    }
    if !given("urlBase") {
        request.url_base = Some(saved.url_base.clone());
    }
    if !given("trustedNetworks") {
        request.trusted_networks = Some(saved.trusted_networks.join(","));
    }
    if !given("allowedHosts") {
        request.allowed_hosts = Some(saved.allowed_hosts.join(","));
    }
    if !given("logLevel") {
        request.log_level = Some(saved.log_level.clone());
    }
}

/// Upstream's `PrivateValue`, the mask its `GET` shows for a secret.
const MASK: &str = "********";

/// Upstream's `SaveSettings`: a secret sent back as the mask keeps its
/// stored value (`current`'s), and a password sent as the mask changes
/// nothing (its `IsMatchingPassword` passes it without the confirmation).
fn keep_masked(request: &mut GeneralSettingsResource, current: &GeneralSettingsResource) {
    if request.password.as_deref() == Some(MASK) {
        request.password = Some(String::new());
        request.password_confirmation = Some(String::new());
    }
    for (sent, stored) in [
        (&mut request.proxy_password, &current.proxy_password),
        (&mut request.ssl_cert_password, &current.ssl_cert_password),
        (&mut request.oidc_client_secret, &current.oidc_client_secret),
    ] {
        if sent.as_deref() == Some(MASK) {
            sent.clone_from(stored);
        }
    }
}

/// The config file change the request asks for, against what the file
/// holds (not what runs: a change back before the restart must reach the
/// file); the failures of the values it can't take.
fn config_change(
    request: &GeneralSettingsResource,
    saved: &RunningGeneral,
    failures: &mut Vec<ValidationFailure>,
) -> GeneralChange {
    let mut change = GeneralChange::default();
    let bind = request
        .bind_address
        .as_deref()
        .map(str::trim)
        .unwrap_or("*");
    let ip: Option<IpAddr> = if bind.is_empty() || bind == "*" {
        Some(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
    } else {
        bind.parse().ok()
    };
    match (ip, u16::try_from(request.port)) {
        (None, _) => failures.push(rule(
            "BindAddress",
            "IpValidation",
            "Enter a valid IP address or '*' for all interfaces",
            json!(request.bind_address),
        )),
        (_, Err(_)) => failures.push(rule(
            "Port",
            "InclusiveBetweenValidator",
            format!(
                "'Port' must be between 0 and 65535. You entered {}.",
                request.port
            ),
            json!(request.port),
        )),
        (Some(ip), Ok(port)) => {
            let wanted = (port != 0).then_some(SocketAddr::new(ip, port));
            if wanted != saved.tcp_bind {
                change.tcp_bind = Some(wanted);
            }
        }
    }
    // `server.allowed_hosts` (D180), which upstream keeps in its config
    // file too.
    let hosts = allowed_hosts(request.allowed_hosts.as_deref().unwrap_or_default());
    if hosts.iter().all(|host| is_valid_host(host)) {
        if hosts != saved.allowed_hosts {
            change.allowed_hosts = Some(hosts);
        }
    } else {
        failures.push(rule(
            "AllowedHosts",
            "PredicateValidator",
            "Must be a comma separated list of host names or IP addresses only, without a protocol or port",
            json!(request.allowed_hosts),
        ));
    }
    match normalize_url_base(request.url_base.as_deref().unwrap_or_default()) {
        Ok(url_base) if url_base != saved.url_base => change.url_base = Some(url_base),
        Ok(_) => {}
        Err(error) => failures.push(rule(
            "UrlBase",
            "",
            error.to_string(),
            json!(request.url_base),
        )),
    }
    let networks: Vec<String> = request
        .trusted_networks
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|network| !network.is_empty())
        .map(str::to_owned)
        .collect();
    let bad: Vec<&str> = networks
        .iter()
        .filter(|network| {
            network.parse::<ipnet::IpNet>().is_err() && network.parse::<IpAddr>().is_err()
        })
        .map(String::as_str)
        .collect();
    if bad.is_empty() {
        if networks != saved.trusted_networks {
            change.trusted_networks = Some(networks);
        }
    } else {
        failures.push(rule(
            "TrustedNetworks",
            "",
            format!("Invalid network: {}", bad.join(", ")),
            json!(request.trusted_networks),
        ));
    }
    let level = request
        .log_level
        .as_deref()
        .unwrap_or("info")
        .trim()
        .to_lowercase();
    if LOG_LEVELS.contains(&level.as_str()) {
        if level != saved.log_level.to_lowercase() {
            change.log_level = Some(level);
        }
    } else {
        failures.push(rule(
            "LogLevel",
            "",
            format!("Log level must be one of {}", LOG_LEVELS.join(", ")),
            json!(request.log_level),
        ));
    }
    change
}

/// 202 with the settings as they will be once the server restarts.
/// Upstream's backup rules (`GeneralSettingsController`).
fn backup_rules(request: &GeneralSettingsResource, failures: &mut Vec<ValidationFailure>) {
    let folder = request.backup_folder.as_deref().unwrap_or_default().trim();
    if folder.split(['/', '\\']).any(|segment| segment == "..") {
        failures.push(rule(
            "BackupFolder",
            "",
            "Must not contain parent directory traversal",
            json!(request.backup_folder),
        ));
    } else if folder.starts_with('/') && !crate::disk::is_valid_path(folder) {
        failures.push(rule(
            "BackupFolder",
            "",
            "Invalid Path",
            json!(request.backup_folder),
        ));
    }
    if !(1..=7).contains(&request.backup_interval) {
        failures.push(rule(
            "BackupInterval",
            "InclusiveBetweenValidator",
            "'Backup Interval' must be between 1 and 7.",
            json!(request.backup_interval),
        ));
    }
    if !(1..=90).contains(&request.backup_retention) {
        failures.push(rule(
            "BackupRetention",
            "InclusiveBetweenValidator",
            "'Backup Retention' must be between 1 and 90.",
            json!(request.backup_retention),
        ));
    }
}

pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let sent: serde_json::Value = read_body(&headers, &body, "general settings")?;
    // Laid over what is stored and in the file, so a field left out keeps
    // its value: the host settings in the database (proxy, backups,
    // instance name, sign-in) too, not only the config file's.
    let shown = current(&api, id).await?;
    let mut request: GeneralSettingsResource = laid_over(&shown, &sent, "general settings")?;
    let saved = saved(&api).await?;
    keep_unsent(&mut request, &sent, &saved);
    keep_masked(&mut request, &shown);
    let mut failures = Vec::new();
    if let Some(key) = request.api_key.as_deref().filter(|key| !key.is_empty())
        && key != api.api_key.expose()
    {
        failures.push(rule(
            "ApiKey",
            "",
            "The API key can't be changed here; set [auth] api_key in the config file",
            serde_json::Value::Null,
        ));
    }
    let method = request.authentication_method.trim();
    if !["forms", "external"]
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(method))
    {
        failures.push(rule(
            "AuthenticationMethod",
            "",
            "Denkeeper signs in with forms or behind an external sign-in only",
            json!(request.authentication_method),
        ));
    }
    let required = request.authentication_required.trim();
    if !["enabled", "disabledForLocalAddresses"]
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(required))
    {
        failures.push(rule(
            "AuthenticationRequired",
            "",
            "Authentication Required must be enabled or disabledForLocalAddresses",
            json!(request.authentication_required),
        ));
    }
    let password = request.password.as_deref().unwrap_or_default();
    let username = request
        .username
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_owned();
    if !password.is_empty() && request.password_confirmation.as_deref() != Some(password) {
        failures.push(rule(
            "PasswordConfirmation",
            "EqualValidator",
            "Must match Password",
            serde_json::Value::Null,
        ));
    }
    backup_rules(&request, &mut failures);
    let change = config_change(&request, &saved, &mut failures);
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }

    // Dry run (D178): the config file can't be written.
    if !change.is_empty() && crate::dry_run::active() {
        return Err(ApiError::BadRequest(format!(
            "{}: the config file can't change while dry run mode is on",
            crate::dry_run::NOT_DONE
        )));
    }
    if !change.is_empty() {
        let saving = change.clone();
        let saved = tokio::task::spawn_blocking(move || config_file::save(&saving))
            .await
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        match saved {
            Ok(()) => tracing::info!(?change, "config file updated; applies after a restart"),
            Err(error @ SaveError::NoFile) => return Err(ApiError::BadRequest(error.to_string())),
            Err(error) => return Err(ApiError::Internal(error.to_string())),
        }
    }
    let sign_in = AuthSettings {
        method: if method.eq_ignore_ascii_case("external") {
            "external"
        } else {
            "forms"
        }
        .to_owned(),
        required: if required.eq_ignore_ascii_case("enabled") {
            "enabled"
        } else {
            "disabledForLocalAddresses"
        }
        .to_owned(),
    };
    auth::set_auth_settings(&api.pool, &sign_in).await?;
    if let Some(user) = auth::first_user(&api.pool).await?
        && (!password.is_empty() || (!username.is_empty() && username != user.username))
    {
        let hash = if password.is_empty() {
            user.password_hash.clone()
        } else {
            credentials::hash_password(Secret::new(password.to_owned()))
                .await
                .map_err(|error| ApiError::Internal(error.to_string()))?
        };
        let name = if username.is_empty() {
            user.username.clone()
        } else {
            username
        };
        auth::update_user(&api.pool, user.id, &name, &hash, None).await?;
    }
    let mut kept = request.clone();
    kept.password = None;
    kept.password_confirmation = None;
    kept.api_key = None;
    let stored =
        serde_json::to_value(&kept).map_err(|error| ApiError::Internal(error.to_string()))?;
    client_settings::save_general_settings(&api.pool, &stored).await?;
    // The proxy applies at once (D97), unlike the config file's fields.
    crate::outbound_proxy::apply(&kept);
    crate::scheduler::apply_backup_interval(&api.pool, request.backup_interval).await?;

    // The config file's values as saved, not yet running, as `GET` shows.
    let answer = current(&api, id).await?;
    Ok((StatusCode::ACCEPTED, Json(answer)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_hosts_read_as_upstreams_list() {
        assert_eq!(
            allowed_hosts(" Denkeeper.LAN.;tv.lan, ,denkeeper.lan"),
            ["denkeeper.lan", "tv.lan"],
            "split at commas and semicolons, each once, as the config keeps them"
        );
        assert!(allowed_hosts("").is_empty(), "none");
        for valid in ["denkeeper.lan", "tv", "192.168.1.5", "fd00::5", "[fd00::5]"] {
            assert!(is_valid_host(valid), "{valid} is a host");
        }
        for invalid in [
            "http://denkeeper.lan",
            "denkeeper.lan:8989",
            "denkeeper.lan/tv",
            "*.lan",
            "a..lan",
            "two words",
        ] {
            assert!(!is_valid_host(invalid), "{invalid} is not a host");
        }
    }

    #[test]
    fn a_change_back_before_the_restart_reaches_the_file() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let file = folder.path().join("denkeeper.toml");
        std::fs::write(
            &file,
            "[server]\nurl_base = \"\"\n\n[log]\nlevel = \"info\"\n",
        )
        .expect("written");
        let saved = || config_file::saved_in(&file, |_| None).expect("a valid config");
        let running = saved();
        let (bind_address, port) = shown_bind(running.tcp_bind);
        let request = |level: &str, url_base: &str| GeneralSettingsResource {
            bind_address: Some(bind_address.clone()),
            port,
            url_base: Some(url_base.to_owned()),
            log_level: Some(level.to_owned()),
            ..GeneralSettingsResource::default()
        };
        let change = |request: &GeneralSettingsResource, against: &RunningGeneral| {
            let mut failures = Vec::new();
            let change = config_change(request, against, &mut failures);
            assert!(failures.is_empty(), "taken: {failures:?}");
            change
        };

        let first = change(&request("debug", "/tv"), &saved());
        assert_eq!(
            first,
            GeneralChange {
                url_base: Some("/tv".to_owned()),
                log_level: Some("debug".to_owned()),
                ..GeneralChange::default()
            },
            "only what was asked"
        );
        config_file::save_to(&file, &first).expect("saved");
        let pending = saved();
        assert_eq!(
            (pending.log_level.as_str(), pending.url_base.as_str()),
            ("debug", "/tv"),
            "shown as saved, before the restart"
        );

        let back = request("info", "");
        assert!(
            change(&back, &running).is_empty(),
            "against what runs, the change back would be lost"
        );
        let second = change(&back, &saved());
        assert_eq!(
            (second.log_level.as_deref(), second.url_base.as_deref()),
            (Some("info"), Some("")),
            "the change back is a change to the file"
        );
        config_file::save_to(&file, &second).expect("saved");
        assert_eq!(saved(), running, "the file says what runs again");
    }

    #[test]
    fn fields_left_out_keep_what_the_file_holds() {
        let saved = RunningGeneral {
            tcp_bind: Some("127.0.0.1:9000".parse().expect("an address")),
            url_base: "/tv".to_owned(),
            trusted_networks: vec!["10.0.0.0/8".to_owned()],
            allowed_hosts: vec!["tv.lan".to_owned()],
            log_level: "warn".to_owned(),
        };
        let change = |sent: serde_json::Value| {
            let mut request: GeneralSettingsResource =
                denkeeper_api::case_insensitive::from_value(sent.clone()).expect("a resource");
            keep_unsent(&mut request, &sent, &saved);
            let mut failures = Vec::new();
            let change = config_change(&request, &saved, &mut failures);
            assert!(failures.is_empty(), "taken: {failures:?}");
            change
        };

        assert!(
            change(json!({"authenticationMethod": "forms"})).is_empty(),
            "no port, URL base, networks, hosts or level: all kept"
        );
        assert!(
            change(json!({"bindAddress": null, "URLBASE": null, "logLevel": null})).is_empty(),
            "null keeps too"
        );
        assert_eq!(
            change(json!({"PORT": 9001, "logLevel": "debug"})),
            GeneralChange {
                tcp_bind: Some(Some("127.0.0.1:9001".parse().expect("an address"))),
                log_level: Some("debug".to_owned()),
                ..GeneralChange::default()
            },
            "what is sent changes, on the address kept"
        );
        assert_eq!(
            change(json!({"port": 0, "urlBase": ""})),
            GeneralChange {
                tcp_bind: Some(None),
                url_base: Some(String::new()),
                ..GeneralChange::default()
            },
            "an explicit 0 is still the Unix socket only, an empty URL base none"
        );
    }
}
