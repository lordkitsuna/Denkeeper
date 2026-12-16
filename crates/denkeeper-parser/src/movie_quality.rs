//! Movie qualities as upstream Radarr defines them (`NzbDrone.Core/Qualities`,
//! D100). Their ids differ from the shows' (Radarr's Bluray-480p is 20,
//! Sonarr's 13), so they are a table of their own; ids, names, sources,
//! resolutions and modifiers are part of the API v3 and stored data, so
//! they are copied exactly. Ported from Radarr (GPLv3, Copyright Team
//! Radarr).

use serde::Serialize;

/// Radarr's `QualitySource`, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MovieQualitySource {
    Unknown,
    Cam,
    Telesync,
    Telecine,
    Workprint,
    Dvd,
    Tv,
    Webdl,
    Webrip,
    Bluray,
}

/// Radarr's `Modifier`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Modifier {
    None,
    Regional,
    Screener,
    Rawhd,
    Brdisk,
    Remux,
}

/// One of Radarr's qualities. Equal when the ids are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct MovieQuality {
    pub id: i32,
    pub name: &'static str,
    pub source: MovieQualitySource,
    /// Lines (480, 720, ...); 0 when unknown.
    pub resolution: i32,
    pub modifier: Modifier,
}

const fn quality(
    id: i32,
    name: &'static str,
    source: MovieQualitySource,
    resolution: i32,
    modifier: Modifier,
) -> MovieQuality {
    MovieQuality {
        id,
        name,
        source,
        resolution,
        modifier,
    }
}

use Modifier as M;
use MovieQualitySource as S;

impl MovieQuality {
    pub const UNKNOWN: Self = quality(0, "Unknown", S::Unknown, 0, M::None);
    pub const WORKPRINT: Self = quality(24, "WORKPRINT", S::Workprint, 0, M::None);
    pub const CAM: Self = quality(25, "CAM", S::Cam, 0, M::None);
    pub const TELESYNC: Self = quality(26, "TELESYNC", S::Telesync, 0, M::None);
    pub const TELECINE: Self = quality(27, "TELECINE", S::Telecine, 0, M::None);
    pub const DVDSCR: Self = quality(28, "DVDSCR", S::Dvd, 480, M::Screener);
    pub const REGIONAL: Self = quality(29, "REGIONAL", S::Dvd, 480, M::Regional);
    pub const SDTV: Self = quality(1, "SDTV", S::Tv, 480, M::None);
    pub const DVD: Self = quality(2, "DVD", S::Dvd, 0, M::None);
    pub const DVDR: Self = quality(23, "DVD-R", S::Dvd, 480, M::Remux);
    pub const HDTV_720P: Self = quality(4, "HDTV-720p", S::Tv, 720, M::None);
    pub const HDTV_1080P: Self = quality(9, "HDTV-1080p", S::Tv, 1080, M::None);
    pub const HDTV_2160P: Self = quality(16, "HDTV-2160p", S::Tv, 2160, M::None);
    pub const WEBDL_480P: Self = quality(8, "WEBDL-480p", S::Webdl, 480, M::None);
    pub const WEBDL_720P: Self = quality(5, "WEBDL-720p", S::Webdl, 720, M::None);
    pub const WEBDL_1080P: Self = quality(3, "WEBDL-1080p", S::Webdl, 1080, M::None);
    pub const WEBDL_2160P: Self = quality(18, "WEBDL-2160p", S::Webdl, 2160, M::None);
    pub const BLURAY_480P: Self = quality(20, "Bluray-480p", S::Bluray, 480, M::None);
    pub const BLURAY_576P: Self = quality(21, "Bluray-576p", S::Bluray, 576, M::None);
    pub const BLURAY_720P: Self = quality(6, "Bluray-720p", S::Bluray, 720, M::None);
    pub const BLURAY_1080P: Self = quality(7, "Bluray-1080p", S::Bluray, 1080, M::None);
    pub const BLURAY_2160P: Self = quality(19, "Bluray-2160p", S::Bluray, 2160, M::None);
    pub const REMUX_1080P: Self = quality(30, "Remux-1080p", S::Bluray, 1080, M::Remux);
    pub const REMUX_2160P: Self = quality(31, "Remux-2160p", S::Bluray, 2160, M::Remux);
    pub const BRDISK: Self = quality(22, "BR-DISK", S::Bluray, 1080, M::Brdisk);
    pub const RAWHD: Self = quality(10, "Raw-HD", S::Tv, 1080, M::Rawhd);
    pub const WEBRIP_480P: Self = quality(12, "WEBRip-480p", S::Webrip, 480, M::None);
    pub const WEBRIP_720P: Self = quality(14, "WEBRip-720p", S::Webrip, 720, M::None);
    pub const WEBRIP_1080P: Self = quality(15, "WEBRip-1080p", S::Webrip, 1080, M::None);
    pub const WEBRIP_2160P: Self = quality(17, "WEBRip-2160p", S::Webrip, 2160, M::None);

    /// Upstream's `Quality.All`, in its declaration order.
    pub const ALL: [Self; 30] = [
        Self::UNKNOWN,
        Self::WORKPRINT,
        Self::CAM,
        Self::TELESYNC,
        Self::TELECINE,
        Self::DVDSCR,
        Self::REGIONAL,
        Self::SDTV,
        Self::DVD,
        Self::DVDR,
        Self::HDTV_720P,
        Self::HDTV_1080P,
        Self::HDTV_2160P,
        Self::WEBDL_480P,
        Self::WEBDL_720P,
        Self::WEBDL_1080P,
        Self::WEBDL_2160P,
        Self::BLURAY_480P,
        Self::BLURAY_576P,
        Self::BLURAY_720P,
        Self::BLURAY_1080P,
        Self::BLURAY_2160P,
        Self::REMUX_1080P,
        Self::REMUX_2160P,
        Self::BRDISK,
        Self::RAWHD,
        Self::WEBRIP_480P,
        Self::WEBRIP_720P,
        Self::WEBRIP_1080P,
        Self::WEBRIP_2160P,
    ];

    /// Upstream's `FindById`; `None` for an id Radarr doesn't have.
    #[must_use]
    pub fn find_by_id(id: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|quality| quality.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_found() {
        let mut ids: Vec<i32> = MovieQuality::ALL.iter().map(|quality| quality.id).collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            (0..=31)
                .filter(|id| *id != 11 && *id != 13)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            MovieQuality::find_by_id(30),
            Some(MovieQuality::REMUX_1080P)
        );
        assert_eq!(
            MovieQuality::find_by_id(13),
            None,
            "Sonarr's Bluray-480p id"
        );
        assert_eq!(
            serde_json::to_value(MovieQuality::DVDSCR).unwrap(),
            serde_json::json!({"id": 28, "name": "DVDSCR", "source": "dvd", "resolution": 480, "modifier": "screener"})
        );
    }
}
