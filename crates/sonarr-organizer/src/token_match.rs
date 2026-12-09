//! [`TokenMatch`]: one `{token}` of a naming format (upstream's
//! `TokenMatch`), and the token table the builder fills.

use std::collections::HashMap;

/// A `{prefix Token separator Word:format suffix}` as the title pattern
/// read it.
#[derive(Debug, Clone, Default)]
pub(crate) struct TokenMatch {
    pub prefix: String,
    pub separator: String,
    pub suffix: String,
    pub token: String,
    /// After the `:`; `None` when blank.
    pub custom_format: Option<String>,
}

impl TokenMatch {
    /// Upstream's `DefaultValue`: the default only when the token has no
    /// prefix or suffix.
    pub fn default_value(&self, default: &str) -> String {
        if self.prefix.is_empty() && self.suffix.is_empty() {
            default.to_owned()
        } else {
            String::new()
        }
    }

    /// The custom format as a length (upstream's `GetMaxLengthFromFormatter`):
    /// 0 when it isn't a number.
    pub fn max_length(&self) -> i64 {
        self.custom_format
            .as_deref()
            .and_then(|format| format.trim().parse().ok())
            .unwrap_or(0)
    }
}

/// A token's value; `None` keeps the token as written (upstream's `null`).
pub(crate) type Handler<'a> = Box<dyn Fn(&TokenMatch) -> Option<String> + 'a>;

/// Upstream's token dictionary, keyed as its
/// `FileNameBuilderTokenEqualityComparer` compares: no spaces, underscores
/// or other non-word characters, any case.
#[derive(Default)]
pub(crate) struct Tokens<'a> {
    handlers: HashMap<String, Handler<'a>>,
}

impl<'a> Tokens<'a> {
    pub fn set(&mut self, token: &str, handler: impl Fn(&TokenMatch) -> Option<String> + 'a) {
        self.handlers.insert(simplify(token), Box::new(handler));
    }

    /// A token whose value doesn't depend on the match.
    pub fn text(&mut self, token: &str, value: String) {
        self.set(token, move |_| Some(value.clone()));
    }

    /// The token's value; unknown tokens are empty.
    pub fn value(&self, matched: &TokenMatch) -> Option<String> {
        match self.handlers.get(&simplify(&matched.token)) {
            Some(handler) => handler(matched),
            None => Some(String::new()),
        }
    }
}

pub(crate) fn simplify(token: &str) -> String {
    token
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
