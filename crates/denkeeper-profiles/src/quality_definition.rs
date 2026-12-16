//! Upstream's default quality definitions (`Quality.DefaultQualityDefinitions`):
//! the weight order and the default sizes new profiles start from.

use denkeeper_parser::quality::Quality;

/// Sizes are in MB per minute of runtime (`QualityDefinitionLimits`).
pub const SIZE_LIMIT_MIN: f64 = 0.0;
pub const SIZE_LIMIT_MAX: f64 = 1000.0;

/// One row of upstream's defaults. Qualities sharing a weight form a group
/// named `group_name` in a default profile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DefaultDefinition {
    pub quality: Quality,
    pub weight: i32,
    pub group_name: Option<&'static str>,
    pub min_size: Option<f64>,
    pub max_size: Option<f64>,
    pub preferred_size: Option<f64>,
}

const fn def(
    quality: Quality,
    weight: i32,
    group_name: Option<&'static str>,
    min_size: f64,
    max_size: Option<f64>,
) -> DefaultDefinition {
    DefaultDefinition {
        quality,
        weight,
        group_name,
        min_size: Some(min_size),
        max_size,
        preferred_size: Some(95.0),
    }
}

const DEFAULTS: [DefaultDefinition; 22] = [
    def(Quality::UNKNOWN, 1, None, 1.0, Some(199.9)),
    def(Quality::SDTV, 2, None, 2.0, Some(100.0)),
    def(Quality::WEBRIP_480P, 3, Some("WEB 480p"), 2.0, Some(100.0)),
    def(Quality::WEBDL_480P, 3, Some("WEB 480p"), 2.0, Some(100.0)),
    def(Quality::DVD, 4, None, 2.0, Some(100.0)),
    def(Quality::BLURAY_480P, 5, None, 2.0, Some(100.0)),
    def(Quality::BLURAY_576P, 6, None, 2.0, Some(100.0)),
    def(Quality::HDTV_720P, 7, None, 3.0, Some(125.0)),
    def(Quality::HDTV_1080P, 8, None, 4.0, Some(125.0)),
    def(Quality::RAWHD, 9, None, 4.0, None),
    def(Quality::WEBRIP_720P, 10, Some("WEB 720p"), 3.0, Some(130.0)),
    def(Quality::WEBDL_720P, 10, Some("WEB 720p"), 3.0, Some(130.0)),
    def(Quality::BLURAY_720P, 11, None, 4.0, Some(130.0)),
    def(
        Quality::WEBRIP_1080P,
        12,
        Some("WEB 1080p"),
        4.0,
        Some(130.0),
    ),
    def(
        Quality::WEBDL_1080P,
        12,
        Some("WEB 1080p"),
        4.0,
        Some(130.0),
    ),
    def(Quality::BLURAY_1080P, 13, None, 4.0, Some(155.0)),
    def(Quality::BLURAY_1080P_REMUX, 14, None, 35.0, None),
    def(Quality::HDTV_2160P, 15, None, 35.0, Some(199.9)),
    def(Quality::WEBRIP_2160P, 16, Some("WEB 2160p"), 35.0, None),
    def(Quality::WEBDL_2160P, 16, Some("WEB 2160p"), 35.0, None),
    def(Quality::BLURAY_2160P, 17, None, 35.0, None),
    def(Quality::BLURAY_2160P_REMUX, 18, None, 35.0, None),
];

/// Upstream's defaults in weight order.
#[must_use]
pub fn default_definitions() -> &'static [DefaultDefinition] {
    &DEFAULTS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_match_the_parser() {
        for definition in default_definitions() {
            assert_eq!(
                definition.weight,
                definition.quality.default_weight(),
                "{}",
                definition.quality.name
            );
        }
        assert_eq!(
            default_definitions().len(),
            Quality::ALL.len(),
            "every quality has a definition"
        );
    }
}
