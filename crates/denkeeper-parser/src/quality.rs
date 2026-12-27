//! Qualities as upstream defines them (`NzbDrone.Core/Qualities`): ids,
//! names, sources and resolutions are part of the API and stored data, so
//! they are copied exactly. Ported from Sonarr (GPLv3, Copyright Team Sonarr).

use std::cmp::Ordering;

use serde::Serialize;

/// Upstream's `QualitySource`; the order matters ([`Quality::find_by_source_and_resolution`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QualitySource {
    Unknown,
    Television,
    TelevisionRaw,
    Web,
    WebRip,
    Dvd,
    Bluray,
    BlurayRaw,
}

/// Where a quality's part was read from (upstream's `QualityDetectionSource`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DetectionSource {
    #[default]
    Unknown,
    Name,
    Extension,
    MediaInfo,
}

/// One of upstream's qualities. Equal when the ids are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct Quality {
    pub id: i32,
    pub name: &'static str,
    pub source: QualitySource,
    /// Lines (480, 720, ...); 0 when unknown.
    pub resolution: i32,
}

const fn quality(id: i32, name: &'static str, source: QualitySource, resolution: i32) -> Quality {
    Quality {
        id,
        name,
        source,
        resolution,
    }
}

impl Quality {
    pub const UNKNOWN: Self = quality(0, "Unknown", QualitySource::Unknown, 0);
    pub const SDTV: Self = quality(1, "SDTV", QualitySource::Television, 480);
    pub const DVD: Self = quality(2, "DVD", QualitySource::Dvd, 480);
    pub const WEBDL_1080P: Self = quality(3, "WEBDL-1080p", QualitySource::Web, 1080);
    pub const HDTV_720P: Self = quality(4, "HDTV-720p", QualitySource::Television, 720);
    pub const WEBDL_720P: Self = quality(5, "WEBDL-720p", QualitySource::Web, 720);
    pub const BLURAY_720P: Self = quality(6, "Bluray-720p", QualitySource::Bluray, 720);
    pub const BLURAY_1080P: Self = quality(7, "Bluray-1080p", QualitySource::Bluray, 1080);
    pub const WEBDL_480P: Self = quality(8, "WEBDL-480p", QualitySource::Web, 480);
    pub const HDTV_1080P: Self = quality(9, "HDTV-1080p", QualitySource::Television, 1080);
    pub const RAWHD: Self = quality(10, "Raw-HD", QualitySource::TelevisionRaw, 1080);
    pub const WEBRIP_480P: Self = quality(12, "WEBRip-480p", QualitySource::WebRip, 480);
    pub const BLURAY_480P: Self = quality(13, "Bluray-480p", QualitySource::Bluray, 480);
    pub const WEBRIP_720P: Self = quality(14, "WEBRip-720p", QualitySource::WebRip, 720);
    pub const WEBRIP_1080P: Self = quality(15, "WEBRip-1080p", QualitySource::WebRip, 1080);
    pub const HDTV_2160P: Self = quality(16, "HDTV-2160p", QualitySource::Television, 2160);
    pub const WEBRIP_2160P: Self = quality(17, "WEBRip-2160p", QualitySource::WebRip, 2160);
    pub const WEBDL_2160P: Self = quality(18, "WEBDL-2160p", QualitySource::Web, 2160);
    pub const BLURAY_2160P: Self = quality(19, "Bluray-2160p", QualitySource::Bluray, 2160);
    pub const BLURAY_1080P_REMUX: Self =
        quality(20, "Bluray-1080p Remux", QualitySource::BlurayRaw, 1080);
    pub const BLURAY_2160P_REMUX: Self =
        quality(21, "Bluray-2160p Remux", QualitySource::BlurayRaw, 2160);
    pub const BLURAY_576P: Self = quality(22, "Bluray-576p", QualitySource::Bluray, 576);

    /// Upstream's `Quality.All`, in its order.
    pub const ALL: [Self; 22] = [
        Self::UNKNOWN,
        Self::SDTV,
        Self::DVD,
        Self::WEBRIP_480P,
        Self::WEBDL_480P,
        Self::BLURAY_480P,
        Self::BLURAY_576P,
        Self::HDTV_720P,
        Self::WEBRIP_720P,
        Self::WEBDL_720P,
        Self::BLURAY_720P,
        Self::BLURAY_1080P,
        Self::HDTV_1080P,
        Self::WEBRIP_1080P,
        Self::WEBDL_1080P,
        Self::RAWHD,
        Self::HDTV_2160P,
        Self::WEBRIP_2160P,
        Self::WEBDL_2160P,
        Self::BLURAY_2160P,
        Self::BLURAY_1080P_REMUX,
        Self::BLURAY_2160P_REMUX,
    ];

    #[must_use]
    pub fn by_id(id: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|quality| quality.id == id)
    }

    /// Weight in upstream's default quality definitions: the order qualities
    /// rank in until profiles say otherwise.
    #[must_use]
    pub fn default_weight(self) -> i32 {
        match self.id {
            1 => 2,
            12 | 8 => 3,
            2 => 4,
            13 => 5,
            22 => 6,
            4 => 7,
            9 => 8,
            10 => 9,
            14 | 5 => 10,
            6 => 11,
            15 | 3 => 12,
            7 => 13,
            20 => 14,
            16 => 15,
            17 | 18 => 16,
            19 => 17,
            21 => 18,
            _ => 1,
        }
    }

    /// Upstream's `QualityFinder.FindBySourceAndResolution`: the exact
    /// quality, else the nearest one at that resolution with a source at
    /// least as good.
    #[must_use]
    pub fn find_by_source_and_resolution(source: QualitySource, resolution: i32) -> Self {
        if let Some(found) = Self::ALL
            .into_iter()
            .find(|q| q.source == source && q.resolution == resolution)
        {
            return found;
        }
        // 576p from TV or web isn't rolled up to Bluray 576p.
        if resolution < 720 {
            match source {
                QualitySource::Television => return Self::SDTV,
                QualitySource::Web => return Self::WEBDL_480P,
                QualitySource::WebRip => return Self::WEBRIP_480P,
                _ => {}
            }
        }
        let mut at_resolution: Vec<Self> = Self::ALL
            .into_iter()
            .filter(|q| q.resolution == resolution)
            .collect();
        at_resolution.sort_by_key(|q| q.source);
        at_resolution
            .into_iter()
            .find(|q| q.source >= source)
            .unwrap_or(Self::UNKNOWN)
    }
}

impl std::fmt::Display for Quality {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.name)
    }
}

/// Upstream's `Revision`: version (2 for a proper or repack), how many
/// `REAL` tags, and whether it is a repack. Equality ignores `is_repack`, as
/// upstream's.
#[derive(Debug, Clone, Copy, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Revision {
    pub version: i32,
    pub real: i32,
    pub is_repack: bool,
}

impl Default for Revision {
    fn default() -> Self {
        Self {
            version: 1,
            real: 0,
            is_repack: false,
        }
    }
}

impl PartialEq for Revision {
    fn eq(&self, other: &Self) -> bool {
        self.version == other.version && self.real == other.real
    }
}

impl PartialOrd for Revision {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// `REAL` outranks a higher version, as upstream.
impl Ord for Revision {
    fn cmp(&self, other: &Self) -> Ordering {
        self.real
            .cmp(&other.real)
            .then(self.version.cmp(&other.version))
    }
}

/// Upstream's `QualityModel`: a quality, its revision and where each part
/// came from (the detection sources aren't serialized, as upstream).
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityModel {
    pub quality: Quality,
    pub revision: Revision,
    #[serde(skip)]
    pub source_detection_source: DetectionSource,
    #[serde(skip)]
    pub resolution_detection_source: DetectionSource,
    #[serde(skip)]
    pub revision_detection_source: DetectionSource,
}

impl Default for QualityModel {
    fn default() -> Self {
        Self::new(Quality::UNKNOWN)
    }
}

impl QualityModel {
    #[must_use]
    pub fn new(quality: Quality) -> Self {
        Self {
            quality,
            revision: Revision::default(),
            source_detection_source: DetectionSource::Unknown,
            resolution_detection_source: DetectionSource::Unknown,
            revision_detection_source: DetectionSource::Unknown,
        }
    }
}

/// Quality and revision; detection sources don't count, as upstream.
impl PartialEq for QualityModel {
    fn eq(&self, other: &Self) -> bool {
        self.quality == other.quality && self.revision == other.revision
    }
}

impl Eq for QualityModel {}

impl PartialOrd for QualityModel {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Default weight, then revision (upstream's `CompareTo`). Two qualities of
/// one weight group (WEBDL and WEBRip at a resolution) compare equal there.
impl Ord for QualityModel {
    fn cmp(&self, other: &Self) -> Ordering {
        self.quality
            .default_weight()
            .cmp(&other.quality.default_weight())
            .then(self.revision.cmp(&other.revision))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finder_and_ordering() {
        assert_eq!(
            Quality::find_by_source_and_resolution(QualitySource::Web, 576),
            Quality::WEBDL_480P
        );
        assert_eq!(
            Quality::find_by_source_and_resolution(QualitySource::Dvd, 1080),
            Quality::BLURAY_1080P
        );
        assert_eq!(
            Quality::find_by_source_and_resolution(QualitySource::Bluray, 576),
            Quality::BLURAY_576P
        );
        let proper = QualityModel {
            revision: Revision {
                version: 2,
                ..Revision::default()
            },
            ..QualityModel::new(Quality::HDTV_720P)
        };
        assert!(
            proper > QualityModel::new(Quality::HDTV_720P),
            "a proper ranks above the first version of its quality"
        );
        assert!(
            QualityModel::new(Quality::BLURAY_720P) > proper,
            "a better quality ranks above a proper of a lesser one"
        );
        let real = Revision {
            real: 1,
            ..Revision::default()
        };
        assert!(
            real > Revision {
                version: 3,
                ..Revision::default()
            },
            "REAL outranks a higher version"
        );
        assert_eq!(Quality::by_id(22), Some(Quality::BLURAY_576P));
        assert_eq!(Quality::by_id(11), None, "HDTV-480p was retired upstream");
    }
}
