//! Movie release groups: Radarr's `ReleaseGroupParser` and
//! `FileExtensions.RemoveFileExtension` over its media extensions (GPLv3,
//! Copyright Team Radarr). Radarr's group pattern also refuses IMDb and
//! TMDB ids and a few language tags, its exception lists hold movie groups,
//! and it tries the exact exceptions first, where Sonarr tries them last.

use std::sync::LazyLock;

use crate::movie_quality_parser::is_movie_media_extension;
use crate::patterns;
use crate::text::parse_dotnet_int;
use crate::upstream_regex::{Options, UpstreamRegex};

static RELEASE_GROUP: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"-(?<releasegroup>[a-z0-9]+(?<part2>-[a-z0-9]+)?(?!.+?(?:480p|576p|720p|1080p|2160p)))(?<!(?:WEB-(DL|Rip)|Blu-Ray|480p|576p|720p|1080p|2160p|DTS-HD|DTS-X|DTS-MA|DTS-ES|-ES|-EN|-CAT|-ENG|-JAP|-GER|-FRA|-FRE|-ITA|-HDRip|\d{1,2}-bit|[ ._]\d{4}-\d{2}|-\d{2}|tmdb(id)?-(?<tmdbid>\d+)|(?<imdbid>tt\d{7,8}))(?:\k<part2>)?)(?:\b|[-._ ]|$)|[-._ ]\[(?<releasegroup>[a-z0-9]+)\]$",
        Options::IGNORE_CASE,
    )
});

static EXCEPTION_RELEASE_GROUP_EXACT: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"\b(?<releasegroup>KRaLiMaRKo|E\.N\.D|D\-Z0N3|Koten_Gars|BluDragon|ZØNEHD|HQMUX|VARYG|YIFY|YTS(.(MX|LT|AG))?|TMd|Eml HDTeam|LMain|DarQ|BEN THE MEN|TAoE|QxR|126811)\b",
        Options::IGNORE_CASE,
    )
});

/// Groups whose releases end with `Group)` or `Group]`.
static EXCEPTION_RELEASE_GROUP: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?<=[._ \[])(?<releasegroup>(Silence|afm72|Panda|Ghost|MONOLITH|Tigole|Joy|ImE|UTR|t3nzin|Anime Time|Project Angel|Hakata Ramen|HONE|GiLG|Vyndros|SEV|Garshasp|Kappa|Natty|RCVR|SAMPA|YOGI|r00t|EDGE2020|RZeroX|FreetheFish|Anna|Bandi|Qman|theincognito|HDO|DusIctv|DHD|CtrlHD|-ZR-|ADC|XZVN|RH|Kametsu|Celdra)(?=\]|\)))",
        Options::IGNORE_CASE,
    )
});

static CLEAN_RELEASE_GROUP: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(-(RP|1|NZBGeek|Obfuscated|Obfuscation|Scrambled|sample|Pre|postbot|xpost|Rakuv[a-z0-9]*|WhiteRev|BUYMORE|AsRequested|AlternativeToRequested|GEROV|Z0iDS3N|Chamele0n|4P|4Planet|AlteZachen|RePACKPOST))+$",
        Options::IGNORE_CASE,
    )
});

/// The title without a trailing video (by Radarr's list), `.par2` or
/// `.nzb` extension; other extensions stay.
#[must_use]
pub fn remove_movie_file_extension(title: &str) -> String {
    patterns::FILE_EXTENSION.replace_with(title, |found| {
        let extension = found.whole().as_str().to_lowercase();
        if is_movie_media_extension(&extension) || extension == ".par2" || extension == ".nzb" {
            String::new()
        } else {
            found.whole().as_str().to_owned()
        }
    })
}

/// The release group of a movie title (`-GROUP`, `[SubGroup]`, Radarr's
/// known exceptions); `None` when there is none or it looks like a
/// number, an episode or a hash.
#[must_use]
pub fn parse_movie_release_group(title: &str) -> Option<String> {
    // Radarr's pre-substitutions are none, so none run here.
    let title = remove_movie_file_extension(title.trim());
    let title = patterns::WEBSITE_PREFIX.replace(&title);
    let title = patterns::CLEAN_TORRENT_SUFFIX.replace(&title);

    if let Some(anime) = patterns::ANIME_RELEASE_GROUP.captures(&title) {
        return Some(anime.value("subgroup").to_owned());
    }
    let title = CLEAN_RELEASE_GROUP.replace_all(&title, "");
    for exceptions in [&*EXCEPTION_RELEASE_GROUP_EXACT, &*EXCEPTION_RELEASE_GROUP] {
        if let Some(last) = exceptions.captures_all(&title).pop() {
            return Some(last.value("releasegroup").to_owned());
        }
    }
    let last = RELEASE_GROUP.captures_all(&title).pop()?;
    let group = last.value("releasegroup");
    if parse_dotnet_int(group).is_some() || patterns::INVALID_RELEASE_GROUP.is_match(group) {
        return None;
    }
    Some(group.to_owned())
}
