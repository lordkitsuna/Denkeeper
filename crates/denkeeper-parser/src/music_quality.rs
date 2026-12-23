//! Music qualities as upstream Lidarr defines them
//! (`NzbDrone.Core/Qualities/Quality.cs`; D177). Their ids are Lidarr's
//! own and part of API v1 and stored data, so they are copied exactly;
//! DSD (38) is Denkeeper's own, after Lidarr's last id (D191).
//! Ported from Lidarr (GPLv3, Copyright Team Lidarr).

use serde::Serialize;

/// One of Lidarr's qualities. Equal when the ids are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct MusicQuality {
    pub id: i32,
    pub name: &'static str,
}

const fn quality(id: i32, name: &'static str) -> MusicQuality {
    MusicQuality { id, name }
}

impl MusicQuality {
    pub const UNKNOWN: Self = quality(0, "Unknown");
    pub const MP3_192: Self = quality(1, "MP3-192");
    pub const MP3_VBR: Self = quality(2, "MP3-VBR-V0");
    pub const MP3_256: Self = quality(3, "MP3-256");
    pub const MP3_320: Self = quality(4, "MP3-320");
    pub const MP3_160: Self = quality(5, "MP3-160");
    pub const FLAC: Self = quality(6, "FLAC");
    pub const ALAC: Self = quality(7, "ALAC");
    pub const MP3_VBR_V2: Self = quality(8, "MP3-VBR-V2");
    pub const AAC_192: Self = quality(9, "AAC-192");
    pub const AAC_256: Self = quality(10, "AAC-256");
    pub const AAC_320: Self = quality(11, "AAC-320");
    pub const AAC_VBR: Self = quality(12, "AAC-VBR");
    pub const WAV: Self = quality(13, "WAV");
    pub const VORBIS_Q10: Self = quality(14, "OGG Vorbis Q10");
    pub const VORBIS_Q9: Self = quality(15, "OGG Vorbis Q9");
    pub const VORBIS_Q8: Self = quality(16, "OGG Vorbis Q8");
    pub const VORBIS_Q7: Self = quality(17, "OGG Vorbis Q7");
    pub const VORBIS_Q6: Self = quality(18, "OGG Vorbis Q6");
    pub const VORBIS_Q5: Self = quality(19, "OGG Vorbis Q5");
    pub const WMA: Self = quality(20, "WMA");
    pub const FLAC_24: Self = quality(21, "FLAC 24bit");
    pub const MP3_128: Self = quality(22, "MP3-128");
    pub const MP3_096: Self = quality(23, "MP3-96");
    pub const MP3_080: Self = quality(24, "MP3-80");
    pub const MP3_064: Self = quality(25, "MP3-64");
    pub const MP3_056: Self = quality(26, "MP3-56");
    pub const MP3_048: Self = quality(27, "MP3-48");
    pub const MP3_040: Self = quality(28, "MP3-40");
    pub const MP3_032: Self = quality(29, "MP3-32");
    pub const MP3_024: Self = quality(30, "MP3-24");
    pub const MP3_016: Self = quality(31, "MP3-16");
    pub const MP3_008: Self = quality(32, "MP3-8");
    pub const MP3_112: Self = quality(33, "MP3-112");
    pub const MP3_224: Self = quality(34, "MP3-224");
    pub const APE: Self = quality(35, "APE");
    pub const WAVPACK: Self = quality(36, "WavPack");
    pub const ALAC_24: Self = quality(37, "ALAC 24bit");
    /// Direct Stream Digital (`.dsf`, `.dff`): not Lidarr's (#4655), added
    /// after its ids (D191).
    pub const DSD: Self = quality(38, "DSD");

    /// Upstream's `Quality.All`, in its order (by weight, not by id).
    pub const ALL: [Self; 39] = [
        Self::UNKNOWN,
        Self::MP3_008,
        Self::MP3_016,
        Self::MP3_024,
        Self::MP3_032,
        Self::MP3_040,
        Self::MP3_048,
        Self::MP3_056,
        Self::MP3_064,
        Self::MP3_080,
        Self::MP3_096,
        Self::MP3_112,
        Self::MP3_128,
        Self::MP3_160,
        Self::MP3_192,
        Self::MP3_224,
        Self::MP3_VBR,
        Self::MP3_256,
        Self::MP3_320,
        Self::MP3_VBR_V2,
        Self::AAC_192,
        Self::AAC_256,
        Self::AAC_320,
        Self::AAC_VBR,
        Self::WMA,
        Self::VORBIS_Q10,
        Self::VORBIS_Q9,
        Self::VORBIS_Q8,
        Self::VORBIS_Q7,
        Self::VORBIS_Q6,
        Self::VORBIS_Q5,
        Self::FLAC,
        Self::ALAC,
        Self::APE,
        Self::WAVPACK,
        Self::FLAC_24,
        Self::ALAC_24,
        Self::WAV,
        Self::DSD,
    ];

    /// Upstream's `FindById`; `None` for an id Lidarr doesn't have.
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
        let mut ids: Vec<i32> = MusicQuality::ALL.iter().map(|quality| quality.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, (0..=38).collect::<Vec<_>>());
        assert_eq!(MusicQuality::find_by_id(21), Some(MusicQuality::FLAC_24));
        assert_eq!(MusicQuality::find_by_id(38), Some(MusicQuality::DSD));
        assert_eq!(MusicQuality::find_by_id(39), None);
        assert_eq!(
            serde_json::to_value(MusicQuality::MP3_VBR).unwrap(),
            serde_json::json!({"id": 2, "name": "MP3-VBR-V0"})
        );
    }
}
