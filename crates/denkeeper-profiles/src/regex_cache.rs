//! Users' patterns compiled once per process (D179). Custom format
//! conditions are decoded, and release profile terms matched, every time
//! a judge loads or a queue, history or file list is shown; compiling a
//! TRaSH-sized set of patterns each time cost up to half a second.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;

use denkeeper_parser::upstream_regex::{Options, PatternError, UpstreamRegex};

/// Patterns kept before the cache starts over: far more than any
/// library's formats and profiles hold, so only years of edits reach it.
const MOST_KEPT: usize = 10_000;

type Cache = Mutex<HashMap<(String, Options), Arc<UpstreamRegex>>>;

/// `pattern` compiled with `options`, from the cache when it was before.
///
/// # Errors
/// The pattern doesn't compile (not cached).
pub(crate) fn compiled(
    pattern: &str,
    options: Options,
) -> Result<Arc<UpstreamRegex>, PatternError> {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(Cache::default);
    let key = (pattern.to_owned(), options);
    if let Some(regex) = cache.lock().ok().and_then(|kept| kept.get(&key).cloned()) {
        return Ok(regex);
    }
    let regex = Arc::new(UpstreamRegex::new(pattern, options)?);
    if let Ok(mut kept) = cache.lock() {
        if kept.len() >= MOST_KEPT {
            kept.clear();
        }
        kept.insert(key, regex.clone());
    }
    Ok(regex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_is_compiled_once() {
        let first = compiled(r"\bx26[45]\b", Options::IGNORE_CASE).expect("compiles");
        let again = compiled(r"\bx26[45]\b", Options::IGNORE_CASE).expect("compiles");
        assert!(
            Arc::ptr_eq(&first, &again),
            "the second lookup returns the cached regex"
        );
        let other = compiled(r"\bx26[45]\b", Options::NONE).expect("compiles");
        assert!(!Arc::ptr_eq(&first, &other), "options are part of the key");
        assert!(
            compiled("(", Options::NONE).is_err(),
            "an invalid pattern fails to compile"
        );
    }
}
