//! [`cleanse_message`]: an indexer's error text without what could give
//! access to it (D192; after upstream's `CleanseLogMessage`).

/// What a removed part is replaced with, as upstream.
const REMOVED: &str = "(removed)";

/// Names whose `name=value` values are removed: any name ending in one of
/// these, case ignored (`apikey`, `passkey`, `rsskey`, `access_token`).
const SECRET_NAME_ENDINGS: [&str; 11] = [
    "key", "token", "auth", "cookie", "sid", "pass", "password", "passwd", "pwd", "secret",
    "session",
];

/// `message` with each of `secrets` (the indexer's own API key), every
/// URL past its host (`scheme://host/(removed)`, any user and password
/// dropped) and the value of every `apikey=`, `passkey=`, `token=` and
/// alike removed. Indexers (and Jackett or Prowlarr in front of trackers)
/// put their own text in errors, tracker URLs with passkeys included;
/// it is stored, shown on the health pages and sent with health
/// notifications.
#[must_use]
pub fn cleanse_message(message: &str, secrets: &[&str]) -> String {
    let mut cleansed = message.to_owned();
    for secret in secrets {
        let secret = secret.trim();
        if !secret.is_empty() {
            cleansed = cleansed.replace(secret, REMOVED);
        }
    }
    remove_assigned_secrets(&remove_urls(&cleansed))
}

fn is_scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
}

/// Where the run of `keep` characters that ends `text` starts.
fn run_start(text: &str, keep: fn(char) -> bool) -> usize {
    text.char_indices()
        .rev()
        .find(|(_, c)| !keep(*c))
        .map_or(0, |(index, c)| index + c.len_utf8())
}

/// Every `scheme://…` cut to `scheme://host`, with `/(removed)` for a
/// path or query that followed.
fn remove_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let before = &rest[..at];
        let scheme_start = run_start(before, is_scheme_char);
        let scheme = &before[scheme_start..];
        let after = &rest[at + 3..];
        if !scheme.starts_with(|c: char| c.is_ascii_alphabetic()) {
            out.push_str(&rest[..at + 3]);
            rest = after;
            continue;
        }
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .unwrap_or(after.len());
        let url = &after[..end];
        let authority_end = url.find(['/', '?', '#']).unwrap_or(url.len());
        let host = url[..authority_end]
            .rsplit('@')
            .next()
            .unwrap_or_default();
        out.push_str(before);
        out.push_str("://");
        out.push_str(host);
        if authority_end < url.len() {
            out.push('/');
            out.push_str(REMOVED);
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn is_secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    SECRET_NAME_ENDINGS
        .iter()
        .any(|ending| name.ends_with(ending))
}

/// The value of every `name=value` whose name is a secret's.
fn remove_assigned_secrets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('=') {
        let before = &rest[..at];
        let name = &before[run_start(before, is_name_char)..];
        out.push_str(before);
        out.push('=');
        let after = &rest[at + 1..];
        if is_secret_name(name) {
            let end = after
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '&' | ';' | ',' | '"' | '\'' | '<' | '>' | ')')
                })
                .unwrap_or(after.len());
            if end > 0 {
                out.push_str(REMOVED);
            }
            rest = &after[end..];
        } else {
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_indexers_own_key_is_removed() {
        assert_eq!(
            cleanse_message("Invalid API key 0123abcd given", &["0123abcd"]),
            "Invalid API key (removed) given"
        );
        assert_eq!(
            cleanse_message("nothing secret", &["", "  "]),
            "nothing secret",
            "no key, nothing replaced"
        );
    }

    #[test]
    fn urls_keep_only_their_host() {
        assert_eq!(
            cleanse_message(
                "Torznab error detected: Couldn't fetch https://tracker.example/rss/0f1e2d3c/feed?x=1 (HTTP 404)",
                &[]
            ),
            "Torznab error detected: Couldn't fetch https://tracker.example/(removed) (HTTP 404)"
        );
        assert_eq!(
            cleanse_message("see http://user:secret@host.example:9117", &[]),
            "see http://host.example:9117",
            "user and password dropped"
        );
        assert_eq!(
            cleanse_message("odd ://thing and ftp://files.example/a", &[]),
            "odd ://thing and ftp://files.example/(removed)"
        );
    }

    #[test]
    fn assigned_secrets_lose_their_values() {
        assert_eq!(
            cleanse_message(
                "Request failed: apikey=abc&t=search passkey=XYZ, rsskey=q; Token=t1 sid=9 q=x",
                &[]
            ),
            "Request failed: apikey=(removed)&t=search passkey=(removed), rsskey=(removed); Token=(removed) sid=(removed) q=x"
        );
        assert_eq!(
            cleanse_message("cookie=a=b; uid=7 empty_token=", &[]),
            "cookie=(removed); uid=7 empty_token=",
            "the value up to a separator; an empty one stays empty"
        );
        assert_eq!(
            cleanse_message("Ünïcode authkey=ß and more", &[]),
            "Ünïcode authkey=(removed) and more"
        );
    }
}
