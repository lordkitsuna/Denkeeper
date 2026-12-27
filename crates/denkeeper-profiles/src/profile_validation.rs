//! Upstream's quality profile validators (`QualityItemsValidator`,
//! `QualityCutoffValidator`, `QualityProfileResourceValidator`), with
//! upstream's property names and messages.

use std::collections::HashSet;

use denkeeper_parser::quality::Quality;

use crate::quality_definition::{SIZE_LIMIT_MAX, SIZE_LIMIT_MIN};
use crate::quality_profile::{ProfileItem, QualityProfile};

/// One failed rule: the property as upstream names it and its message.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileIssue {
    pub property: String,
    /// The FluentValidation validator upstream reports (`errorCode`).
    pub code: &'static str,
    pub message: String,
}

fn issue(
    property: impl Into<String>,
    code: &'static str,
    message: impl Into<String>,
) -> ProfileIssue {
    ProfileIssue {
        property: property.into(),
        code,
        message: message.into(),
    }
}

/// Every rule upstream checks on a profile. Empty when it is valid.
#[must_use]
pub fn validate_profile(profile: &QualityProfile) -> Vec<ProfileIssue> {
    let mut issues = Vec::new();
    if profile.name.trim().is_empty() {
        issues.push(issue(
            "Name",
            "NotEmptyValidator",
            "'Name' must not be empty.",
        ));
    }
    if profile.min_upgrade_format_score < 1 {
        issues.push(issue(
            "MinUpgradeFormatScore",
            "GreaterThanOrEqualValidator",
            "'Min Upgrade Format Score' must be greater than or equal to '1'.",
        ));
    }
    let cutoff_allowed = profile.items.iter().any(|item| {
        let names_cutoff = match item.quality {
            Some(quality) => quality.id == profile.cutoff,
            None => item.id == profile.cutoff,
        };
        names_cutoff && item.allowed
    });
    if !cutoff_allowed {
        issues.push(issue(
            "Cutoff",
            "ValidCutoffValidator",
            "Cutoff must be an allowed quality or group",
        ));
    }
    issues.extend(
        item_rule_failures(&profile.items)
            .into_iter()
            .map(|(code, message)| issue("Items", code, message)),
    );
    for (position, item) in profile.items.iter().enumerate() {
        size_issues(&format!("Items[{position}]"), item, &mut issues);
        for (inner_position, inner) in item.items.iter().enumerate() {
            size_issues(
                &format!("Items[{position}].Items[{inner_position}]"),
                inner,
                &mut issues,
            );
        }
    }
    // Upstream's rule: the positive scores together, or the best one, must
    // reach the minimum.
    let positive: i32 = profile
        .format_items
        .iter()
        .map(|item| item.score)
        .filter(|score| *score > 0)
        .sum();
    let best = profile
        .format_items
        .iter()
        .map(|item| item.score)
        .max()
        .unwrap_or(0);
    if positive < profile.min_format_score && best < profile.min_format_score {
        issues.push(issue(
            "",
            "",
            "Minimum Custom Format Score can never be satisfied",
        ));
    }
    issues
}

/// `ValidItems`: the list rules, in upstream's order.
fn item_rule_failures(items: &[ProfileItem]) -> Vec<(&'static str, &'static str)> {
    let mut failures = Vec::new();
    let is_group = |item: &ProfileItem| item.quality.is_none();
    let named = |item: &ProfileItem| {
        item.name
            .as_deref()
            .is_some_and(|name| !name.trim().is_empty())
    };
    if items.is_empty() {
        failures.push(("NotEmptyValidator", "'Items' must not be empty."));
    }
    if !items.iter().any(|item| item.allowed) {
        failures.push((
            "AllowedValidator",
            "Must contain at least one allowed quality",
        ));
    }
    if items.iter().any(|item| named(item) && !is_group(item)) {
        failures.push((
            "QualityNameValidator",
            "Individual qualities should not be named",
        ));
    }
    if items
        .iter()
        .any(|item| named(item) && item.items.len() <= 1)
    {
        failures.push((
            "GroupItemValidator",
            "Groups must contain multiple qualities",
        ));
    }
    if items.iter().any(|item| is_group(item) && item.id == 0) {
        failures.push(("ItemGroupIdValidator", "Groups must have an ID"));
    }
    let mut ids = HashSet::new();
    if !items
        .iter()
        .filter(|item| item.id > 0)
        .all(|item| ids.insert(item.id))
    {
        failures.push(("UniqueIdValidator", "Groups must have a unique ID"));
    }
    let mut seen = HashSet::new();
    let mut every_entry_a_quality = true;
    let mut unique = true;
    for item in items {
        let qualities: Vec<Option<Quality>> = if is_group(item) {
            item.items.iter().map(|inner| inner.quality).collect()
        } else {
            vec![item.quality]
        };
        for quality in qualities {
            match quality {
                Some(quality) => unique &= seen.insert(quality.id),
                None => every_entry_a_quality = false,
            }
        }
    }
    if !every_entry_a_quality {
        failures.push(("GroupQualityValidator", "Groups can only contain qualities"));
    }
    if !unique {
        failures.push((
            "UniqueQualityIdValidator",
            "Qualities can only be used once",
        ));
    }
    if Quality::ALL
        .iter()
        .any(|quality| !seen.contains(&quality.id))
    {
        failures.push(("AllQualitiesValidator", "Must contain all qualities"));
    }
    if items.iter().any(|item| is_group(item) && !named(item)) {
        failures.push(("ItemGroupNameValidator", "Groups must have a name"));
    }
    failures
}

/// `QualityProfileQualityItemResourceValidator`: sizes within the limits and
/// min ≤ preferred ≤ max.
fn size_issues(path: &str, item: &ProfileItem, issues: &mut Vec<ProfileIssue>) {
    if let Some(min) = item.min_size
        && min < SIZE_LIMIT_MIN
    {
        issues.push(issue(
            format!("{path}.MinSize"),
            "GreaterThanOrEqualTo",
            format!("'Min Size' must be greater than or equal to '{SIZE_LIMIT_MIN}'."),
        ));
    }
    if let Some(preferred) = item.preferred_size {
        let low = item.min_size.unwrap_or(SIZE_LIMIT_MIN);
        let high = item.max_size.unwrap_or(SIZE_LIMIT_MAX);
        if preferred < low {
            issues.push(issue(
                format!("{path}.PreferredSize"),
                "GreaterThanOrEqualTo",
                format!("'Preferred Size' must be greater than or equal to '{low}'."),
            ));
        }
        if preferred > high {
            issues.push(issue(
                format!("{path}.PreferredSize"),
                "LessThanOrEqualTo",
                format!("'Preferred Size' must be less than or equal to '{high}'."),
            ));
        }
    }
    if let Some(max) = item.max_size {
        let low = item.preferred_size.unwrap_or(SIZE_LIMIT_MIN);
        if max < low {
            issues.push(issue(
                format!("{path}.MaxSize"),
                "GreaterThanOrEqualTo",
                format!("'Max Size' must be greater than or equal to '{low}'."),
            ));
        }
        if max > SIZE_LIMIT_MAX {
            issues.push(issue(
                format!("{path}.MaxSize"),
                "LessThanOrEqualTo",
                format!("'Max Size' must be less than or equal to '{SIZE_LIMIT_MAX}'."),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quality_profile::{default_profile, default_profiles};

    fn messages(profile: &QualityProfile) -> Vec<String> {
        validate_profile(profile)
            .into_iter()
            .map(|found| found.message)
            .collect()
    }

    #[test]
    fn defaults_are_valid() {
        for profile in default_profiles() {
            assert!(validate_profile(&profile).is_empty(), "{}", profile.name);
        }
    }

    #[test]
    fn cutoff_must_be_allowed() {
        let mut profile = default_profile("x", Some(Quality::SDTV), &[Quality::SDTV]);
        profile.cutoff = Quality::DVD.id;
        assert_eq!(
            messages(&profile),
            ["Cutoff must be an allowed quality or group"]
        );
        profile.cutoff = Quality::WEBDL_480P.id;
        assert_eq!(
            messages(&profile).len(),
            1,
            "a grouped quality isn't a cutoff: its group is"
        );
    }

    #[test]
    fn every_quality_once() {
        let mut profile = default_profile("x", Some(Quality::SDTV), &[Quality::SDTV]);
        let removed = profile.items.remove(4);
        assert!(
            messages(&profile).contains(&"Must contain all qualities".to_owned()),
            "a profile missing a quality is refused: {:?}",
            messages(&profile)
        );
        profile.items.push(removed.clone());
        profile.items.push(removed);
        assert!(
            messages(&profile).contains(&"Qualities can only be used once".to_owned()),
            "a quality listed twice is refused: {:?}",
            messages(&profile)
        );
    }

    #[test]
    fn groups_rules() {
        let mut profile = default_profile("x", Some(Quality::SDTV), &[Quality::SDTV]);
        let group = profile
            .items
            .iter_mut()
            .find(|item| item.quality.is_none())
            .expect("a group");
        group.name = None;
        group.id = 0;
        let found = messages(&profile);
        assert!(
            found.contains(&"Groups must have a name".to_owned()),
            "{found:?}"
        );
        assert!(
            found.contains(&"Groups must have an ID".to_owned()),
            "{found:?}"
        );
        profile.items[0].name = Some("Unknown".to_owned());
        assert!(
            messages(&profile).contains(&"Individual qualities should not be named".to_owned()),
            "a named single quality is refused: {:?}",
            messages(&profile)
        );
    }

    #[test]
    fn sizes_in_order() {
        let mut profile = default_profile("x", Some(Quality::SDTV), &[Quality::SDTV]);
        profile.items[1].preferred_size = Some(150.0);
        profile.items[1].max_size = Some(1200.0);
        let found = validate_profile(&profile);
        let properties: Vec<&str> = found.iter().map(|found| found.property.as_str()).collect();
        assert_eq!(
            properties,
            ["Items[1].MaxSize"],
            "preferred is within min and max"
        );
        profile.items[1].max_size = Some(100.0);
        let properties: Vec<String> = validate_profile(&profile)
            .into_iter()
            .map(|found| found.property)
            .collect();
        assert_eq!(properties, ["Items[1].PreferredSize", "Items[1].MaxSize"]);
    }

    #[test]
    fn the_minimum_format_score_must_be_reachable() {
        let mut profile = default_profile("x", Some(Quality::SDTV), &[Quality::SDTV]);
        profile.min_format_score = 30;
        profile.format_items = vec![
            crate::FormatItem {
                format_id: 1,
                score: 20,
            },
            crate::FormatItem {
                format_id: 2,
                score: 15,
            },
            crate::FormatItem {
                format_id: 3,
                score: -50,
            },
        ];
        assert!(validate_profile(&profile).is_empty(), "20 + 15 reach 30");
        profile.min_format_score = 40;
        assert_eq!(
            messages(&profile),
            ["Minimum Custom Format Score can never be satisfied"]
        );
    }
}
