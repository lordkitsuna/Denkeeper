//! Release profiles (upstream's `ReleaseProfile`, `TermMatcherService` and
//! the specifications that read them; D40): required and ignored terms,
//! the air date restriction and season packs before every episode aired.

use std::sync::Arc;

use denkeeper_parser::upstream_regex::{Options, UpstreamRegex};

/// One release profile.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReleaseProfile {
    pub id: i32,
    pub name: Option<String>,
    pub enabled: bool,
    /// "Must contain": at least one of them.
    pub required: Vec<String>,
    /// "Must not contain": none of them.
    pub ignored: Vec<String>,
    pub air_date_restriction: bool,
    /// Hours after the air date a release may be published.
    pub air_date_grace_period: i32,
    pub allow_season_pack_without_all_episodes_aired: bool,
    /// Empty: every indexer.
    pub indexer_ids: Vec<i32>,
    /// Empty: every series.
    pub tags: Vec<i32>,
    pub excluded_tags: Vec<i32>,
}

impl ReleaseProfile {
    /// Upstream's `EnabledForTags`: enabled, for the series' tags (or
    /// untagged) and none of its excluded tags, and for the indexer (or
    /// every indexer).
    #[must_use]
    pub fn applies(&self, series_tags: &[i32], indexer_id: i32) -> bool {
        self.enabled
            && (self.tags.is_empty() || self.tags.iter().any(|tag| series_tags.contains(tag)))
            && !self
                .excluded_tags
                .iter()
                .any(|tag| series_tags.contains(tag))
            && (self.indexer_ids.is_empty() || self.indexer_ids.contains(&indexer_id))
    }
}

/// Upstream's term matcher: `/pattern/modifiers` is a regex (modifiers `i`,
/// `x`, `m`, `s`, `n`), anything else a case-insensitive substring.
#[derive(Debug, Clone)]
pub enum TermMatcher {
    Contains(String),
    Regex(Arc<UpstreamRegex>),
}

impl TermMatcher {
    #[must_use]
    pub fn new(term: &str) -> Self {
        perl_regex(term).map_or_else(|| Self::Contains(term.to_lowercase()), Self::Regex)
    }

    #[must_use]
    pub fn is_match(&self, value: &str) -> bool {
        match self {
            Self::Contains(term) => value.to_lowercase().contains(term.as_str()),
            Self::Regex(regex) => regex.is_match(value),
        }
    }
}

/// Upstream's `PerlRegexFactory.TryCreateRegex`: `/(?<pattern>.*)/(?<modifiers>[a-z]*)`
/// anywhere in the term. A pattern that doesn't compile, or an unknown
/// modifier (upstream throws when it matches), falls back to the plain
/// term.
fn perl_regex(term: &str) -> Option<Arc<UpstreamRegex>> {
    let start = term.find('/')?;
    let rest = &term[start + 1..];
    // Greedy `.*`: the last `/` followed by lower-case letters only.
    let end = rest.rfind('/')?;
    let (pattern, modifiers) = (&rest[..end], &rest[end + 1..]);
    if !modifiers.chars().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    let mut options = Options::NONE;
    let mut inline = String::new();
    for modifier in modifiers.chars() {
        match modifier {
            'i' => options.ignore_case = true,
            'x' => options.ignore_pattern_whitespace = true,
            'm' => inline.push('m'),
            's' => inline.push('s'),
            // Explicit capture changes groups, not what matches.
            'n' => {}
            _ => return None,
        }
    }
    let pattern = if inline.is_empty() {
        pattern.to_owned()
    } else {
        format!("(?{inline}){pattern}")
    };
    crate::regex_cache::compiled(&pattern, options).ok()
}

/// Upstream's `ReleaseRestrictionsSpecification`: the first profile whose
/// required terms are all missing, else the first whose ignored terms are
/// present. `(reason, message)`.
#[must_use]
pub fn restriction_rejection(
    profiles: &[&ReleaseProfile],
    title: &str,
) -> Option<(&'static str, String)> {
    for profile in profiles
        .iter()
        .filter(|profile| !profile.required.is_empty())
    {
        if !profile
            .required
            .iter()
            .any(|term| TermMatcher::new(term).is_match(title))
        {
            return Some((
                "mustContainMissing",
                format!(
                    "Does not contain one of the required terms: {}",
                    profile.required.join(", ")
                ),
            ));
        }
    }
    for profile in profiles
        .iter()
        .filter(|profile| !profile.ignored.is_empty())
    {
        let found: Vec<&str> = profile
            .ignored
            .iter()
            .filter(|term| TermMatcher::new(term).is_match(title))
            .map(String::as_str)
            .collect();
        if !found.is_empty() {
            return Some((
                "mustNotContainPresent",
                format!("Contains these ignored terms: {}", found.join(", ")),
            ));
        }
    }
    None
}

/// Upstream's `AirDateSpecification`'s profile: the one with the
/// restriction and the longest grace period. `Some(hours)` when it
/// restricts.
#[must_use]
pub fn air_date_grace_hours(profiles: &[&ReleaseProfile]) -> Option<i32> {
    profiles
        .iter()
        .max_by_key(|profile| (profile.air_date_restriction, profile.air_date_grace_period))
        .filter(|profile| profile.air_date_restriction)
        .map(|profile| profile.air_date_grace_period)
}

/// Upstream's `FullSeasonSpecification`: a pack may come before every
/// episode aired only when every applying profile allows it (the most
/// restrictive wins), and there is one.
#[must_use]
pub fn allows_early_season_pack(profiles: &[&ReleaseProfile]) -> bool {
    !profiles.is_empty()
        && profiles
            .iter()
            .all(|profile| profile.allow_season_pack_without_all_episodes_aired)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(required: &[&str], ignored: &[&str]) -> ReleaseProfile {
        ReleaseProfile {
            enabled: true,
            required: required.iter().map(|t| (*t).to_owned()).collect(),
            ignored: ignored.iter().map(|t| (*t).to_owned()).collect(),
            ..ReleaseProfile::default()
        }
    }

    #[test]
    fn terms_are_substrings_or_perl_regexes() {
        assert!(
            TermMatcher::new("WEB-DL").is_match("Show.S01E01.1080p.web-dl"),
            "a plain term matches as a case-insensitive substring"
        );
        assert!(
            !TermMatcher::new("x265").is_match("Show.S01E01.x264"),
            "a term absent from the title does not match"
        );
        assert!(
            TermMatcher::new("/\\bHEVC\\b/i").is_match("Show.hevc.mkv"),
            "a slashed term is a regex with its i flag"
        );
        assert!(
            !TermMatcher::new("/\\bHEVC\\b/").is_match("Show.hevc.mkv"),
            "case kept without i"
        );
        assert!(
            TermMatcher::new("/x26[45]/").is_match("Show.x265"),
            "a regex term without flags matches"
        );
        assert!(
            matches!(TermMatcher::new("/abc/q"), TermMatcher::Contains(_)),
            "unknown modifier"
        );
    }

    #[test]
    fn restrictions_follow_upstream() {
        let needs = profile(&["1080p", "720p"], &[]);
        let avoids = profile(&[], &["CAM", "/\\bTS\\b/i", "HDTV"]);
        let both = [&needs, &avoids];
        assert_eq!(restriction_rejection(&both, "Show.S01E01.1080p.WEB"), None);
        assert_eq!(
            restriction_rejection(&both, "Show.S01E01.480p.WEB").unwrap(),
            (
                "mustContainMissing",
                "Does not contain one of the required terms: 1080p, 720p".to_owned()
            )
        );
        assert_eq!(
            restriction_rejection(&both, "Show.S01E01.1080p.ts.HDTV").unwrap(),
            (
                "mustNotContainPresent",
                "Contains these ignored terms: /\\bTS\\b/i, HDTV".to_owned()
            )
        );
    }

    #[test]
    fn profiles_apply_by_tag_indexer_and_exclusion() {
        let mut tagged = profile(&["x"], &[]);
        tagged.tags = vec![1];
        tagged.excluded_tags = vec![2];
        tagged.indexer_ids = vec![5];
        assert!(
            tagged.applies(&[1], 5),
            "a tagged series on the profile's indexer gets the profile"
        );
        assert!(!tagged.applies(&[1, 2], 5), "excluded");
        assert!(!tagged.applies(&[3], 5), "other tags");
        assert!(!tagged.applies(&[1], 6), "other indexer");
        tagged.enabled = false;
        assert!(
            !tagged.applies(&[1], 5),
            "a disabled profile applies to nothing"
        );
    }

    #[test]
    fn air_date_and_season_packs_pick_the_strictest() {
        let mut short = profile(&[], &[]);
        short.air_date_restriction = true;
        short.air_date_grace_period = 2;
        let mut long = short.clone();
        long.air_date_grace_period = 6;
        let free = profile(&["x"], &[]);
        assert_eq!(air_date_grace_hours(&[&short, &long, &free]), Some(6));
        assert_eq!(air_date_grace_hours(&[&free]), None);
        let mut early = profile(&[], &[]);
        early.allow_season_pack_without_all_episodes_aired = true;
        assert!(
            allows_early_season_pack(&[&early]),
            "one profile allowing early packs is enough"
        );
        assert!(
            !allows_early_season_pack(&[&early, &free]),
            "a profile without the flag forbids early packs"
        );
        assert!(
            !allows_early_season_pack(&[]),
            "no profile means no early packs"
        );
    }
}
