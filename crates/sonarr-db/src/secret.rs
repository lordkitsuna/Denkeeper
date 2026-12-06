//! [`Secret`]: a string kept out of `Debug` output and logs.

use std::fmt;

/// A string that never shows up in `Debug` output or logs (connection URLs
/// carry passwords).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps `value`.
    #[must_use]
    pub fn new(value: String) -> Self {
        Self(value)
    }

    /// The real value. Only for handing to the code that needs it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_hides_the_value() {
        let shown = format!(
            "{:?}",
            Secret::new("postgres://user:hunter2@db/sonarr".to_owned())
        );
        assert!(!shown.contains("hunter2"), "secret leaked into {shown}");
        assert!(shown.contains("redacted"), "no redaction marker in {shown}");
    }
}
