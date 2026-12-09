//! Rules upstream's download client validators share (`IsValidHost`,
//! `ValidUrlBase`).

/// Upstream's `IsValidHost`: a name of `[-_a-z0-9.]`, or an IP address
/// (IPv6 in brackets or bare).
pub(crate) fn is_valid_host(host: &str) -> bool {
    if !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return true;
    }
    let address = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(host);
    address.parse::<std::net::IpAddr>().is_ok() && (address == host || address.contains(':'))
}

/// Upstream's URL base rule `^(?!\/?https?://[-_a-z0-9.]+)`, case-insensitive.
pub(crate) fn starts_with_http_url(url_base: &str) -> bool {
    let lower = url_base.to_ascii_lowercase();
    let rest = lower.strip_prefix('/').unwrap_or(&lower);
    let after = rest
        .strip_prefix("https://")
        .or_else(|| rest.strip_prefix("http://"));
    after.is_some_and(|after| {
        after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    })
}
