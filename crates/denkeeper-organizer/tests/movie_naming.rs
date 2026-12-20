//! Radarr's naming tests for `movie_file_name_builder` (D141): its
//! `NzbDrone.Core.Test/OrganizerTests` (`FileNameBuilderTests/*.cs`,
//! `GetMovieFolderFixture.cs`, `CleanFilenameFixture.cs`), ported from
//! Radarr (GPLv3, Copyright Team Radarr) at commit
//! 6aaf5d3880c5a8bf090c00e437ac3b313c8f2425. One test per upstream test,
//! its `TestCase` rows in a loop; a module per fixture.
//!
//! Adapted, not skipped:
//! - Translations come in `NamingMovie::translations` (Radarr's language
//!   ids: French 2, German 4) instead of upstream's
//!   `IMovieTranslationService` mock, which `GetLanguageTitle` falls back
//!   to when the movie's own translations are empty, as they are there.
//! - Qualities are given as Radarr's quality definition titles
//!   (`HDTV720p` is "HDTV-720p", `Bluray1080p` "Bluray-1080p", a bare
//!   `QualityModel()` "Unknown").
//! - `CleanFilenameFixture` calls the static `CleanFileName`, which isn't
//!   public here: the same function runs on the scene name when renaming
//!   is off (`GetOriginalTitle`, the default naming config), so the cases
//!   go through `build_movie_file_name` that way.
//!
//! Skipped (14 tests), all in `FileNameBuilderFixture`:
//! - Media info isn't read (D28), so its tokens have no values:
//!   `should_format_mediainfo_properly`,
//!   `should_format_languagecodes_properly`,
//!   `should_exclude_english_in_mediainfo_audio_language`,
//!   `should_format_mediainfo_3d_properly`,
//!   `should_replace_all_tokens_for_different_cultures` (expects
//!   `{MediaInfo AudioCodec}` as "DTS"), `should_format_audio_languages`,
//!   `should_format_audio_languages_all`,
//!   `should_format_subtitle_languages_all`,
//!   `should_include_hdr_for_mediainfo_videodynamicrange_with_valid_properties`.
//! - They verify calls on the `IUpdateMediaInfo` mock, which has no
//!   equivalent (no media info to update):
//!   `should_update_media_info_if_token_configured_and_revision_is_old`,
//!   `should_not_update_media_info_if_no_movie_path_available`,
//!   `should_not_update_media_info_if_token_not_configured_and_revision_is_old`,
//!   `should_not_update_media_info_if_token_configured_and_revision_is_current`,
//!   `should_not_update_media_info_if_token_configured_and_revision_is_newer`.
//!
//! Upstream's commented-out `should_replace_double_period_with_single_period`
//! and `should_replace_triple_period_with_single_period` aren't tests
//! there and aren't ported.

use denkeeper_organizer::ColonReplacement;
use denkeeper_organizer::NamingFormat;
use denkeeper_organizer::movie_file_name_builder::{
    MovieNamingConfig, NamingMovie, NamingMovieFile, build_movie_file_name, movie_folder,
};

const HDTV_720P: &str = "HDTV-720p";
const BLURAY_1080P: &str = "Bluray-1080p";
const UNKNOWN: &str = "Unknown";
const FRENCH: i32 = 2;
const GERMAN: i32 = 4;

/// `NamingConfig.Default` with `RenameMovies` on and this movie format.
fn renaming(format: &str) -> MovieNamingConfig {
    MovieNamingConfig {
        rename_movies: true,
        standard_movie_format: format.to_owned(),
        ..MovieNamingConfig::default()
    }
}

/// `NamingConfig.Default` with this movie folder format.
fn folders(format: &str) -> MovieNamingConfig {
    MovieNamingConfig {
        movie_folder_format: format.to_owned(),
        ..MovieNamingConfig::default()
    }
}

fn movie(title: &str) -> NamingMovie {
    NamingMovie {
        title: title.to_owned(),
        ..NamingMovie::default()
    }
}

/// The fixtures' `new MovieFile { Quality = new QualityModel(quality),
/// ReleaseGroup = "RadarrTest" }`.
fn file(quality_title: &str) -> NamingMovieFile {
    NamingMovieFile {
        quality_title: quality_title.to_owned(),
        release_group: Some("RadarrTest".to_owned()),
        ..NamingMovieFile::default()
    }
}

fn build(config: &MovieNamingConfig, movie: &NamingMovie, file: &NamingMovieFile) -> String {
    build_with(config, movie, file, &[])
}

fn build_with(
    config: &MovieNamingConfig,
    movie: &NamingMovie,
    file: &NamingMovieFile,
    formats: &[NamingFormat],
) -> String {
    build_movie_file_name(config, movie, file, formats).expect("the movie format isn't empty")
}

mod clean_collection_the_fixture {
    use super::*;

    fn with_collection(collection: Option<&str>) -> NamingMovie {
        NamingMovie {
            collection_title: collection.map(str::to_owned),
            ..movie("Movie Title")
        }
    }

    #[test]
    fn should_get_expected_title_back() {
        let cases = [
            (Some("The Badger's Collection"), "Badgers Collection, The"),
            (Some("@ The Movies Collection"), "@ The Movies Collection"),
            (
                Some("A Stupid/Idiotic Collection"),
                "Stupid Idiotic Collection, A",
            ),
            (
                Some("An Astounding & Amazing Collection"),
                "Astounding and Amazing Collection, An",
            ),
            (
                Some("The Amazing Animal-Hero's Collection (2001)"),
                "Amazing Animal-Heros Collection, The 2001",
            ),
            (Some("A Different Movië (AU)"), "Different Movie, A AU"),
            (Some("The Repairër (ZH) (2015)"), "Repairer, The ZH 2015"),
            (
                Some("The Eighth Sensë 2 (Thai)"),
                "Eighth Sense 2, The Thai",
            ),
            (
                Some("The Astonishing Jæg (Latin America)"),
                "Astonishing Jaeg, The Latin America",
            ),
            (Some("The Hampster Pack (B&F)"), "Hampster Pack, The BandF"),
            (
                Some("The Gásm: I (Almost) Got Away With It (1900)"),
                "Gasm I Almost Got Away With It, The 1900",
            ),
            (None, ""),
        ];
        let config = renaming("{Movie CleanCollectionThe}");
        for (collection, expected) in cases {
            let actual = build(&config, &with_collection(collection), &file(HDTV_720P));
            assert_eq!(actual, expected, "collection {collection:?}");
        }
    }

    #[test]
    fn should_not_change_title() {
        let config = renaming("{Movie CleanCollectionThe}");
        for collection in ["A", "Anne", "Theodore", "3%"] {
            let actual = build(
                &config,
                &with_collection(Some(collection)),
                &file(HDTV_720P),
            );
            assert_eq!(actual, collection, "collection {collection:?}");
        }
    }
}

mod clean_title_fixture {
    use super::*;

    #[test]
    fn should_get_expected_title_back() {
        let cases = [
            ("Florence + the Machine", "Florence + the Machine"),
            ("Beyoncé X10", "Beyonce X10"),
            (
                "Girlfriends' Guide to Divorce",
                "Girlfriends Guide to Divorce",
            ),
            (
                "Rule #23: Never Lie to the Kids",
                "Rule #23 Never Lie to the Kids",
            ),
            (
                "Anne Hathaway/Florence + The Machine",
                "Anne Hathaway Florence + The Machine",
            ),
            ("Chris Rock/Prince", "Chris Rock Prince"),
            ("Karma's a B*tch!", "Karmas a B-tch!"),
            (
                "Ke$ha: My Crazy Beautiful Life",
                "Ke$ha My Crazy Beautiful Life",
            ),
            ("$#*! My Dad Says", "$#-! My Dad Says"),
            ("Free! - Iwatobi Swim Club", "Free! Iwatobi Swim Club"),
            (
                "Tamara Ecclestone: Billion $$ Girl",
                "Tamara Ecclestone Billion $$ Girl",
            ),
            (
                "Marvel's Agents of S.H.I.E.L.D.",
                "Marvels Agents of S.H.I.E.L.D",
            ),
            ("Castle (2009)", "Castle 2009"),
            ("Law & Order (UK)", "Law and Order UK"),
            ("Is this okay?", "Is this okay"),
            ("[a] title", "a title"),
            ("backslash \\ backlash", "backslash backlash"),
            ("I'm the Boss", "Im the Boss"),
            ("I've Been Caught", "Ive Been Caught"),
            ("I'm Lost", "Im Lost"),
            ("That'll Be The Day", "Thatll Be The Day"),
            ("I'd Rather Be Alone", "Id Rather Be Alone"),
            ("I Can't Die", "I Cant Die"),
            ("Won`t Get Fooled Again", "Wont Get Fooled Again"),
            ("Don’t Blink", "Dont Blink"),
            ("The ` Legend of Kings", "The Legend of Kings"),
            ("Joker: Folie à deux", "Joker Folie a deux"),
        ];
        let config = renaming("{Movie CleanTitle}");
        let file = NamingMovieFile {
            release_group: Some("SonarrTest".to_owned()),
            ..file(UNKNOWN)
        };
        for (title, expected) in cases {
            let actual = build(&config, &movie(title), &file);
            assert_eq!(actual, expected, "title {title:?}");
        }
    }
}

mod clean_title_the_fixture {
    use super::*;

    #[test]
    fn should_get_expected_title_back() {
        let cases = [
            ("The Mist", "Mist, The"),
            ("A Place to Call Home", "Place to Call Home, A"),
            (
                "An Adventure in Space and Time",
                "Adventure in Space and Time, An",
            ),
            ("The Flash (2010)", "Flash, The 2010"),
            ("A League Of Their Own (AU)", "League Of Their Own, A AU"),
            ("The Fixer (ZH) (2015)", "Fixer, The ZH 2015"),
            ("The Sixth Sense 2 (Thai)", "Sixth Sense 2, The Thai"),
            (
                "The Amazing Race (Latin America)",
                "Amazing Race, The Latin America",
            ),
            ("The Rat Pack (A&E)", "Rat Pack, The AandE"),
            (
                "The Climax: I (Almost) Got Away With It (2016)",
                "Climax I Almost Got Away With It, The 2016",
            ),
            // Upstream's `null` title.
            ("", ""),
        ];
        let config = renaming("{Movie CleanTitleThe}");
        for (title, expected) in cases {
            let actual = build(&config, &movie(title), &file(HDTV_720P));
            assert_eq!(actual, expected, "title {title:?}");
        }
    }

    #[test]
    fn should_not_change_title() {
        let config = renaming("{Movie CleanTitleThe}");
        for title in ["A", "Anne", "Theodore", "3%"] {
            let actual = build(&config, &movie(title), &file(HDTV_720P));
            assert_eq!(actual, title, "title {title:?}");
        }
    }
}

mod collection_the_fixture {
    use super::*;

    fn with_collection(collection: &str) -> NamingMovie {
        NamingMovie {
            collection_title: Some(collection.to_owned()),
            ..movie("Movie Title")
        }
    }

    #[test]
    fn should_get_expected_title_back() {
        let cases = [
            ("The Badger Collection", "Badger Collection, The"),
            ("The Mover Collection", "Mover Collection, The"),
            ("A Stupid Collection", "Stupid Collection, A"),
            ("An Astounding Collection", "Astounding Collection, An"),
            (
                "The Amazing Animal-Hero Collection (2001)",
                "Amazing Animal-Hero Collection, The (2001)",
            ),
            ("A Different Movie (AU)", "Different Movie, A (AU)"),
            ("The Repairer (ZH) (2015)", "Repairer, The (ZH) (2015)"),
            ("The Eighth Sense 2 (Thai)", "Eighth Sense 2, The (Thai)"),
            (
                "The Astonishing Jog (Latin America)",
                "Astonishing Jog, The (Latin America)",
            ),
            ("The Hampster Pack (B&F)", "Hampster Pack, The (B&F)"),
            (
                "The Gasm: I (Almost) Got Away With It (1900)",
                "Gasm - I (Almost) Got Away With It, The (1900)",
            ),
        ];
        let config = renaming("{Movie CollectionThe}");
        for (collection, expected) in cases {
            let actual = build(&config, &with_collection(collection), &file(HDTV_720P));
            assert_eq!(actual, expected, "collection {collection:?}");
        }
    }

    #[test]
    fn should_not_change_title() {
        let config = renaming("{Movie CollectionThe}");
        for collection in ["A", "Anne", "Theodore", "3%"] {
            let actual = build(&config, &with_collection(collection), &file(HDTV_720P));
            assert_eq!(actual, collection, "collection {collection:?}");
        }
    }
}

mod colon_replacement_fixture {
    use super::*;

    fn with_colons(format: ColonReplacement) -> MovieNamingConfig {
        MovieNamingConfig {
            colon_replacement: format,
            ..renaming("{Movie Title}")
        }
    }

    #[test]
    fn should_replace_colon_followed_by_space_with_space_dash_space_by_default() {
        let actual = build(
            &renaming("{Movie Title}"),
            &movie("CSI: Vegas"),
            &file(HDTV_720P),
        );
        assert_eq!(actual, "CSI - Vegas");
    }

    #[test]
    fn should_replace_colon_followed_by_space_with_expected_result() {
        let cases = [
            ("CSI: Vegas", ColonReplacement::Smart, "CSI - Vegas"),
            ("CSI: Vegas", ColonReplacement::Dash, "CSI- Vegas"),
            ("CSI: Vegas", ColonReplacement::Delete, "CSI Vegas"),
            ("CSI: Vegas", ColonReplacement::SpaceDash, "CSI - Vegas"),
            (
                "CSI: Vegas",
                ColonReplacement::SpaceDashSpace,
                "CSI - Vegas",
            ),
        ];
        for (title, format, expected) in cases {
            let actual = build(&with_colons(format), &movie(title), &file(HDTV_720P));
            assert_eq!(actual, expected, "{title:?} with {format:?}");
        }
    }

    #[test]
    fn should_replace_colon_with_expected_result() {
        let cases = [
            ("Movie:Title", ColonReplacement::Smart, "Movie-Title"),
            ("Movie:Title", ColonReplacement::Dash, "Movie-Title"),
            ("Movie:Title", ColonReplacement::Delete, "MovieTitle"),
            ("Movie:Title", ColonReplacement::SpaceDash, "Movie -Title"),
            (
                "Movie:Title",
                ColonReplacement::SpaceDashSpace,
                "Movie - Title",
            ),
        ];
        for (title, format, expected) in cases {
            let actual = build(&with_colons(format), &movie(title), &file(HDTV_720P));
            assert_eq!(actual, expected, "{title:?} with {format:?}");
        }
    }
}

mod custom_formats_fixture {
    use super::*;

    fn custom_formats() -> Vec<NamingFormat> {
        [
            ("INTERNAL", true),
            ("AMZN", true),
            ("NAME WITH SPACES", true),
            ("NotIncludedFormat", false),
        ]
        .into_iter()
        .map(|(name, include_when_renaming)| NamingFormat {
            name: name.to_owned(),
            include_when_renaming,
        })
        .collect()
    }

    fn check(cases: &[(&str, &str)], formats: &[NamingFormat]) {
        for (format, expected) in cases {
            let actual = build_with(
                &renaming(format),
                &movie("South Park"),
                &file(HDTV_720P),
                formats,
            );
            assert_eq!(actual, *expected, "format {format:?}");
        }
    }

    #[test]
    fn should_replace_custom_formats() {
        check(
            &[("{Custom Formats}", "INTERNAL AMZN NAME WITH SPACES")],
            &custom_formats(),
        );
    }

    #[test]
    fn should_replace_custom_formats_with_no_custom_formats() {
        check(&[("{Custom Formats}", "")], &[]);
    }

    #[test]
    fn should_replace_custom_formats_with_filtered_names() {
        check(
            &[
                ("{Custom Formats:-INTERNAL}", "AMZN NAME WITH SPACES"),
                ("{Custom Formats:-NAME WITH SPACES}", "INTERNAL AMZN"),
                ("{Custom Formats:-INTERNAL,NAME WITH SPACES}", "AMZN"),
                ("{Custom Formats:INTERNAL}", "INTERNAL"),
                ("{Custom Formats:NAME WITH SPACES}", "NAME WITH SPACES"),
                (
                    "{Custom Formats:INTERNAL,NAME WITH SPACES}",
                    "INTERNAL NAME WITH SPACES",
                ),
            ],
            &custom_formats(),
        );
    }

    #[test]
    fn should_not_replace_custom_formats_due_to_invalid_token() {
        check(
            &[
                ("{Custom Formats:-}", "{Custom Formats:-}"),
                ("{Custom Formats:}", "{Custom Formats:}"),
            ],
            &custom_formats(),
        );
    }

    #[test]
    fn should_replace_custom_format() {
        check(
            &[
                ("{Custom Format}", ""),
                ("{Custom Format:INTERNAL}", "INTERNAL"),
                ("{Custom Format:AMZN}", "AMZN"),
                ("{Custom Format:NAME WITH SPACES}", "NAME WITH SPACES"),
                ("{Custom Format:DOESNOTEXIST}", ""),
                (
                    "{Custom Format:INTERNAL} - {Custom Format:AMZN}",
                    "INTERNAL - AMZN",
                ),
                (
                    "{Custom Format:AMZN} - {Custom Format:INTERNAL}",
                    "AMZN - INTERNAL",
                ),
            ],
            &custom_formats(),
        );
    }

    #[test]
    fn should_replace_custom_format_with_no_custom_formats() {
        check(
            &[
                ("{Custom Format}", ""),
                ("{Custom Format:INTERNAL}", ""),
                ("{Custom Format:AMZN}", ""),
            ],
            &[],
        );
    }
}

mod edition_tags_fixture {
    use super::*;

    fn edition_file(edition: &str) -> NamingMovieFile {
        NamingMovieFile {
            edition: Some(edition.to_owned()),
            ..file(UNKNOWN)
        }
    }

    fn check(cases: &[(&str, &str, &str)]) {
        for (edition, format, expected) in cases {
            let actual = build(
                &renaming(format),
                &movie("Movie Title"),
                &edition_file(edition),
            );
            assert_eq!(actual, *expected, "edition {edition:?} in {format:?}");
        }
    }

    #[test]
    fn should_add_edition_tag() {
        let actual = build(
            &renaming("{Movie Title} [{Edition Tags}]"),
            &movie("Movie Title"),
            &edition_file("Uncut"),
        );
        assert_eq!(actual, "Movie Title [Uncut]");
    }

    #[test]
    fn should_conditional_hide_edition_tags() {
        for format in [
            "{Movie Title} {Edition Tags}",
            "{Movie Title} {{Edition Tags}}",
            "{Movie Title} {edition-{Edition Tags}}",
            "{Movie Title} {{edition-{Edition Tags}}}",
        ] {
            let actual = build(&renaming(format), &movie("Movie Title"), &edition_file(""));
            assert_eq!(actual, "Movie Title", "format {format:?}");
        }
    }

    #[test]
    fn should_handle_edition_curly_brackets() {
        let actual = build(
            &renaming("{Movie Title} {{Edition Tags}}"),
            &movie("Movie Title"),
            &edition_file("Uncut"),
        );
        assert_eq!(actual, "Movie Title {Uncut}");
    }

    #[test]
    fn should_handle_edition_tag_curly_brackets() {
        let actual = build(
            &renaming("{Movie Title} {{edition-{Edition Tags}}}"),
            &movie("Movie Title"),
            &edition_file("Uncut"),
        );
        assert_eq!(actual, "Movie Title {{edition-Uncut}}");
    }

    #[test]
    fn should_always_lowercase_ordinals() {
        let title = "{Movie Title} [{Edition Tags}]";
        let lower = "{Movie Title} [{edition tags}]";
        let upper = "{Movie Title} [{EDITION TAGS}]";
        check(&[
            (
                "1st anniversary edition",
                title,
                "Movie Title [1st Anniversary Edition]",
            ),
            (
                "2nd Anniversary edition",
                title,
                "Movie Title [2nd Anniversary Edition]",
            ),
            (
                "3rd anniversary Edition",
                title,
                "Movie Title [3rd Anniversary Edition]",
            ),
            (
                "4th anNiverSary eDitIOn",
                title,
                "Movie Title [4th Anniversary Edition]",
            ),
            (
                "5th anniversary edition",
                title,
                "Movie Title [5th Anniversary Edition]",
            ),
            (
                "6th anNiverSary EDITION",
                title,
                "Movie Title [6th Anniversary Edition]",
            ),
            (
                "7TH anniversary edition",
                title,
                "Movie Title [7th Anniversary Edition]",
            ),
            (
                "8Th anniversary edition",
                title,
                "Movie Title [8th Anniversary Edition]",
            ),
            (
                "9tH anniversary edition",
                title,
                "Movie Title [9th Anniversary Edition]",
            ),
            (
                "10th anniversary edition",
                lower,
                "Movie Title [10th anniversary edition]",
            ),
            (
                "10TH anniversary edition",
                lower,
                "Movie Title [10th anniversary edition]",
            ),
            (
                "10Th anniversary edition",
                lower,
                "Movie Title [10th anniversary edition]",
            ),
            (
                "10th anniversary edition",
                title,
                "Movie Title [10th Anniversary Edition]",
            ),
            (
                "10TH anniversary edition",
                title,
                "Movie Title [10th Anniversary Edition]",
            ),
            (
                "10Th anniversary edition",
                title,
                "Movie Title [10th Anniversary Edition]",
            ),
            (
                "10th anniversary edition",
                upper,
                "Movie Title [10TH ANNIVERSARY EDITION]",
            ),
            (
                "10TH anniversary edition",
                upper,
                "Movie Title [10TH ANNIVERSARY EDITION]",
            ),
            (
                "10Th anniversary edition",
                upper,
                "Movie Title [10TH ANNIVERSARY EDITION]",
            ),
            ("35mm edition", lower, "Movie Title [35mm edition]"),
            ("35MM EDITION", lower, "Movie Title [35mm edition]"),
            ("35mm edition", title, "Movie Title [35mm Edition]"),
            ("35MM EDITION", title, "Movie Title [35mm Edition]"),
            ("35mm edition", upper, "Movie Title [35MM EDITION]"),
            ("35MM EDITION", upper, "Movie Title [35MM EDITION]"),
        ]);
    }

    #[test]
    fn should_always_uppercase_special_strings() {
        let title = "{Movie Title} [{Edition Tags}]";
        let lower = "{Movie Title} [{edition tags}]";
        let upper = "{Movie Title} [{EDITION TAGS}]";
        check(&[
            ("imax", lower, "Movie Title [imax]"),
            ("IMAX", lower, "Movie Title [imax]"),
            ("Imax", lower, "Movie Title [imax]"),
            ("imax", title, "Movie Title [IMAX]"),
            ("IMAX", title, "Movie Title [IMAX]"),
            ("Imax", title, "Movie Title [IMAX]"),
            ("imax", upper, "Movie Title [IMAX]"),
            ("IMAX", upper, "Movie Title [IMAX]"),
            ("Imax", upper, "Movie Title [IMAX]"),
            ("imax edition", lower, "Movie Title [imax edition]"),
            ("imax edition", title, "Movie Title [IMAX Edition]"),
            ("Imax edition", upper, "Movie Title [IMAX EDITION]"),
            ("imax version", title, "Movie Title [IMAX Version]"),
            ("IMAX-edition", title, "Movie Title [IMAX-Edition]"),
            ("IMAX_edition", title, "Movie Title [IMAX_Edition]"),
            ("IMAX.eDiTioN", title, "Movie Title [IMAX.Edition]"),
            ("IMAX ed.", lower, "Movie Title [imax ed.]"),
            ("IMAX ed.", title, "Movie Title [IMAX Ed.]"),
            ("Imax-ed.", title, "Movie Title [IMAX-Ed.]"),
            ("imax.Ed", title, "Movie Title [IMAX.Ed]"),
            ("Imax_ed", title, "Movie Title [IMAX_Ed]"),
            ("3d", lower, "Movie Title [3d]"),
            ("3D", lower, "Movie Title [3d]"),
            ("3d", title, "Movie Title [3D]"),
            ("3D", title, "Movie Title [3D]"),
            ("3d", upper, "Movie Title [3D]"),
            ("3D", upper, "Movie Title [3D]"),
            ("hdr", lower, "Movie Title [hdr]"),
            ("HDR", lower, "Movie Title [hdr]"),
            ("Hdr", lower, "Movie Title [hdr]"),
            ("hdr", title, "Movie Title [HDR]"),
            ("HDR", title, "Movie Title [HDR]"),
            ("Hdr", title, "Movie Title [HDR]"),
            ("hdr", upper, "Movie Title [HDR]"),
            ("HDR", upper, "Movie Title [HDR]"),
            ("Hdr", upper, "Movie Title [HDR]"),
            ("dv", lower, "Movie Title [dv]"),
            ("DV", lower, "Movie Title [dv]"),
            ("Dv", lower, "Movie Title [dv]"),
            ("dv", title, "Movie Title [DV]"),
            ("DV", title, "Movie Title [DV]"),
            ("Dv", title, "Movie Title [DV]"),
            ("dv", upper, "Movie Title [DV]"),
            ("DV", upper, "Movie Title [DV]"),
            ("Dv", upper, "Movie Title [DV]"),
            ("sdr", lower, "Movie Title [sdr]"),
            ("SDR", lower, "Movie Title [sdr]"),
            ("Sdr", lower, "Movie Title [sdr]"),
            ("sdr", title, "Movie Title [SDR]"),
            ("SDR", title, "Movie Title [SDR]"),
            ("Sdr", title, "Movie Title [SDR]"),
            ("sdr", upper, "Movie Title [SDR]"),
            ("SDR", upper, "Movie Title [SDR]"),
            ("Sdr", upper, "Movie Title [SDR]"),
            ("THEATRICAL", title, "Movie Title [Theatrical]"),
            ("director's CUt", title, "Movie Title [Director's Cut]"),
        ]);
    }
}

mod file_name_builder_fixture {
    use super::*;

    /// The fixture's movie: "South Park", originally "South of the Park",
    /// with German and French translations.
    fn south_park() -> NamingMovie {
        NamingMovie {
            original_title: Some("South of the Park".to_owned()),
            translations: vec![
                (GERMAN, "German South Park".to_owned()),
                (FRENCH, "French South Park".to_owned()),
            ],
            ..movie("South Park")
        }
    }

    fn proper() -> NamingMovieFile {
        NamingMovieFile {
            revision_version: 2,
            ..file(HDTV_720P)
        }
    }

    fn real() -> NamingMovieFile {
        NamingMovieFile {
            revision_real: 1,
            ..file(HDTV_720P)
        }
    }

    fn not_renaming() -> MovieNamingConfig {
        MovieNamingConfig::default()
    }

    /// The fixture's movie and file with this format.
    fn name(format: &str) -> String {
        build(&renaming(format), &south_park(), &file(HDTV_720P))
    }

    #[test]
    fn should_replace_movie_space_title() {
        assert_eq!(name("{Movie Title}"), "South Park");
    }

    #[test]
    fn should_replace_movie_underscore_title() {
        assert_eq!(name("{Movie_Title}"), "South_Park");
    }

    #[test]
    fn should_replace_movie_dot_title() {
        assert_eq!(name("{Movie.Title}"), "South.Park");
    }

    #[test]
    fn should_replace_movie_dash_title() {
        assert_eq!(name("{Movie-Title}"), "South-Park");
    }

    #[test]
    fn should_replace_movie_title_with_all_caps() {
        assert_eq!(name("{MOVIE TITLE}"), "SOUTH PARK");
    }

    #[test]
    fn should_replace_movie_title_with_random_casing_should_keep_original_casing() {
        assert_eq!(name("{mOvIe-tItLE}"), "South-Park");
    }

    #[test]
    fn should_replace_movie_title_with_all_lower_case() {
        assert_eq!(name("{movie title}"), "south park");
    }

    #[test]
    fn should_replace_translated_movie_title() {
        assert_eq!(name("{Movie Title:FR}"), "French South Park");
    }

    #[test]
    fn should_replace_translated_movie_title_with_base_title_if_invalid_code() {
        assert_eq!(name("{Movie Title:JP}"), "South Park");
    }

    #[test]
    fn should_replace_translated_movie_title_with_base_title_if_no_translation_exists() {
        assert_eq!(name("{Movie Title:JA}"), "South Park");
    }

    #[test]
    fn should_replace_translated_movie_title_with_fallback_if_no_translation_exists() {
        assert_eq!(name("{Movie Title:JP|FR}"), "French South Park");
    }

    #[test]
    fn should_replace_translated_movie_title_with_original_if_no_translation_or_fallback_exists() {
        assert_eq!(name("{Movie Title:JP|CN}"), "South Park");
    }

    #[test]
    fn should_cleanup_movie_title() {
        let movie = NamingMovie {
            title: "South Park (1997)".to_owned(),
            ..south_park()
        };
        let actual = build(&renaming("{Movie.CleanTitle}"), &movie, &file(HDTV_720P));
        assert_eq!(actual, "South.Park.1997");
    }

    #[test]
    fn should_replace_movie_original_title() {
        assert_eq!(name("{Movie OriginalTitle}"), "South of the Park");
    }

    #[test]
    fn should_replace_movie_certification() {
        let movie = NamingMovie {
            certification: Some("R".to_owned()),
            ..south_park()
        };
        let actual = build(&renaming("{Movie Certification}"), &movie, &file(HDTV_720P));
        assert_eq!(actual, "R");
    }

    #[test]
    fn should_replace_movie_collection() {
        let movie = NamingMovie {
            collection_title: Some("South Part Collection".to_owned()),
            ..south_park()
        };
        let actual = build(&renaming("{Movie Collection}"), &movie, &file(HDTV_720P));
        assert_eq!(actual, "South Part Collection");
    }

    #[test]
    fn should_be_empty_for_null_collection() {
        assert_eq!(name("{Movie Collection}"), "");
    }

    #[test]
    fn should_replace_quality_title() {
        assert_eq!(name("{Quality Title}"), "HDTV-720p");
    }

    #[test]
    fn should_replace_quality_proper_with_proper() {
        let actual = build(&renaming("{Quality Proper}"), &south_park(), &proper());
        assert_eq!(actual, "Proper");
    }

    #[test]
    fn should_replace_quality_real_with_real() {
        let actual = build(&renaming("{Quality Real}"), &south_park(), &real());
        assert_eq!(actual, "REAL");
    }

    #[test]
    fn should_replace_all_contents_in_pattern() {
        assert_eq!(
            name("{Movie Title} [{Quality Title}]"),
            "South Park [HDTV-720p]"
        );
    }

    #[test]
    fn use_file_name_when_scene_name_is_null() {
        let file = NamingMovieFile {
            relative_path: Some("30 Rock - S01E01 - Test".to_owned()),
            ..file(HDTV_720P)
        };
        let actual = build(&not_renaming(), &south_park(), &file);
        assert_eq!(actual, "30 Rock - S01E01 - Test");
    }

    #[test]
    fn use_path_when_scene_name_and_relative_path_are_null() {
        // `C:\Test\Unsorted\Movie - S01E01 - Test` made OS agnostic.
        let file = NamingMovieFile {
            path: Some("/C/Test/Unsorted/Movie - S01E01 - Test".to_owned()),
            ..file(HDTV_720P)
        };
        let actual = build(&not_renaming(), &south_park(), &file);
        assert_eq!(actual, "Movie - S01E01 - Test");
    }

    #[test]
    fn use_file_name_when_scene_name_is_not_null() {
        let file = NamingMovieFile {
            scene_name: Some("30.Rock.S01E01.xvid-LOL".to_owned()),
            relative_path: Some("30 Rock - S01E01 - Test".to_owned()),
            ..file(HDTV_720P)
        };
        let actual = build(&not_renaming(), &south_park(), &file);
        assert_eq!(actual, "30.Rock.S01E01.xvid-LOL");
    }

    #[test]
    fn should_replace_illegal_characters_when_renaming_is_disabled() {
        let config = MovieNamingConfig {
            replace_illegal_characters: true,
            colon_replacement: ColonReplacement::Smart,
            ..not_renaming()
        };
        let file = NamingMovieFile {
            scene_name: Some("30.Rock.S01E01.xvid:LOL".to_owned()),
            relative_path: Some("30 Rock - S01E01 - Test".to_owned()),
            ..file(HDTV_720P)
        };
        let actual = build(&config, &south_park(), &file);
        assert_eq!(actual, "30.Rock.S01E01.xvid-LOL");
    }

    #[test]
    fn should_should_replace_release_group() {
        assert_eq!(name("{Release Group}"), "RadarrTest");
    }

    #[test]
    fn should_be_able_to_use_original_title() {
        let file = NamingMovieFile {
            scene_name: Some("30.Rock.S01E01.xvid-LOL".to_owned()),
            relative_path: Some("30 Rock - S01E01 - Test".to_owned()),
            ..file(HDTV_720P)
        };
        let actual = build(
            &renaming("{Movie Title} - {Original Title}"),
            &movie("30 Rock"),
            &file,
        );
        assert_eq!(actual, "30 Rock - 30.Rock.S01E01.xvid-LOL");
    }

    #[test]
    fn should_include_affixes_if_value_not_empty() {
        assert_eq!(
            name("{Movie.Title}.{_Quality.Title_}"),
            "South.Park._HDTV-720p"
        );
    }

    #[test]
    fn should_remove_duplicate_non_word_characters() {
        let actual = build(
            &renaming("{Movie.Title}"),
            &movie("Venture Bros."),
            &file(HDTV_720P),
        );
        assert_eq!(actual, "Venture.Bros");
    }

    #[test]
    fn should_use_existing_filename_when_scene_name_is_not_available() {
        let file = NamingMovieFile {
            relative_path: Some("existing.file.mkv".to_owned()),
            ..file(HDTV_720P)
        };
        let actual = build(&renaming("{Original Title}"), &south_park(), &file);
        assert_eq!(actual, "existing.file");
    }

    #[test]
    fn should_be_able_to_use_only_original_title() {
        let file = NamingMovieFile {
            scene_name: Some("30.Rock.S01E01.xvid-LOL".to_owned()),
            relative_path: Some("30 Rock - S01E01 - Test".to_owned()),
            ..file(HDTV_720P)
        };
        let actual = build(&renaming("{Original Title}"), &movie("30 Rock"), &file);
        assert_eq!(actual, "30.Rock.S01E01.xvid-LOL");
    }

    #[test]
    fn should_not_include_quality_proper_when_release_is_not_a_proper() {
        assert_eq!(name("{Quality Title} {Quality Proper}"), "HDTV-720p");
    }

    #[test]
    fn should_wrap_proper_in_square_brackets() {
        let actual = build(
            &renaming("{Movie Title} [{Quality Title}] {[Quality Proper]}"),
            &south_park(),
            &proper(),
        );
        assert_eq!(actual, "South Park [HDTV-720p] [Proper]");
    }

    #[test]
    fn should_not_wrap_proper_in_square_brackets_when_not_a_proper() {
        assert_eq!(
            name("{Movie Title} [{Quality Title}] {[Quality Proper]}"),
            "South Park [HDTV-720p]"
        );
    }

    #[test]
    fn should_replace_quality_full_with_quality_title_only_when_not_a_proper() {
        assert_eq!(
            name("{Movie Title} [{Quality Full}]"),
            "South Park [HDTV-720p]"
        );
    }

    #[test]
    fn should_replace_quality_full_with_quality_title_and_proper_only_when_a_proper() {
        let actual = build(
            &renaming("{Movie Title} [{Quality Full}]"),
            &south_park(),
            &proper(),
        );
        assert_eq!(actual, "South Park [HDTV-720p Proper]");
    }

    #[test]
    fn should_replace_quality_full_with_quality_title_and_real_when_a_real() {
        let actual = build(
            &renaming("{Movie Title} [{Quality Full}]"),
            &south_park(),
            &real(),
        );
        assert_eq!(actual, "South Park [HDTV-720p REAL]");
    }

    #[test]
    fn should_trim_extra_separators_from_end_when_quality_proper_is_not_included() {
        for separator in [' ', '-', '.', '_'] {
            let format =
                format!("{{Quality{separator}Title}}{separator}{{Quality{separator}Proper}}");
            assert_eq!(name(&format), "HDTV-720p", "separator {separator:?}");
        }
    }

    #[test]
    fn should_trim_extra_separators_from_middle_when_quality_proper_is_not_included() {
        for separator in [' ', '-', '.', '_'] {
            let format = format!(
                "{{Quality{separator}Title}}{separator}{{Quality{separator}Proper}}{separator}{{Movie{separator}Title}}"
            );
            assert_eq!(
                name(&format),
                format!("HDTV-720p{separator}South{separator}Park"),
                "separator {separator:?}"
            );
        }
    }

    #[test]
    fn should_be_able_to_use_original_filename_only() {
        let file = NamingMovieFile {
            scene_name: Some("30.Rock.S01E01.xvid-LOL".to_owned()),
            relative_path: Some("30 Rock - S01E01 - Test".to_owned()),
            ..file(HDTV_720P)
        };
        let actual = build(&renaming("{Original Filename}"), &movie("30 Rock"), &file);
        assert_eq!(actual, "30 Rock - S01E01 - Test");
    }

    #[test]
    fn should_use_radarr_as_release_group_when_not_available() {
        let file = NamingMovieFile {
            release_group: None,
            ..file(HDTV_720P)
        };
        let actual = build(&renaming("{Release Group}"), &south_park(), &file);
        assert_eq!(actual, "Radarr");
    }

    #[test]
    fn should_not_use_radarr_as_release_group_if_pattern_has_separator() {
        let file = NamingMovieFile {
            release_group: None,
            ..file(HDTV_720P)
        };
        for (format, expected) in [
            ("{Movie Title}{-Release Group}", "South Park"),
            ("{Movie Title}{ Release Group}", "South Park"),
            ("{Movie Title}{ [Release Group]}", "South Park"),
        ] {
            let actual = build(&renaming(format), &south_park(), &file);
            assert_eq!(actual, expected, "format {format:?}");
        }
    }

    #[test]
    fn should_use_existing_casing_for_release_group() {
        for group in ["0SEC", "2HD", "IMMERSE"] {
            let file = NamingMovieFile {
                release_group: Some(group.to_owned()),
                ..file(HDTV_720P)
            };
            let actual = build(&renaming("{Release Group}"), &south_park(), &file);
            assert_eq!(actual, group, "release group {group:?}");
        }
    }
}

mod id_fixture {
    use super::*;

    fn with_ids() -> NamingMovie {
        NamingMovie {
            imdb_id: Some("tt12345".to_owned()),
            tmdb_id: 123_456,
            ..movie("Movie Title")
        }
    }

    #[test]
    fn should_add_imdb_id() {
        let actual = movie_folder(&folders("{Movie Title} ({ImdbId})"), &with_ids());
        assert_eq!(actual, "Movie Title (tt12345)");
    }

    #[test]
    fn should_add_tmdb_id() {
        let actual = movie_folder(&folders("{Movie Title} ({TmdbId})"), &with_ids());
        assert_eq!(actual, "Movie Title (123456)");
    }

    #[test]
    fn should_add_imdb_tag() {
        let actual = movie_folder(&folders("{Movie Title} {imdb-{ImdbId}}"), &with_ids());
        assert_eq!(actual, "Movie Title {imdb-tt12345}");
    }

    #[test]
    fn should_skip_imdb_tag_if_null() {
        let movie = NamingMovie {
            imdb_id: None,
            ..with_ids()
        };
        for format in [
            "{Movie Title} {imdb-{ImdbId}}",
            "{Movie Title} {imdbid-{ImdbId}}",
            "{Movie Title} {{imdb-{ImdbId}}}",
            "{Movie Title} {{imdbid-{ImdbId}}}",
        ] {
            let actual = movie_folder(&folders(format), &movie);
            assert_eq!(actual, "Movie Title", "format {format:?}");
        }
    }

    #[test]
    fn should_handle_imdb_tag_curly_brackets() {
        let actual = movie_folder(&folders("{Movie Title} {{imdb-{ImdbId}}}"), &with_ids());
        assert_eq!(actual, "Movie Title {{imdb-tt12345}}");
    }

    #[test]
    fn should_handle_tmdb_tag_curly_brackets() {
        let actual = movie_folder(&folders("{Movie Title} {{tmdb-{TmdbId}}}"), &with_ids());
        assert_eq!(actual, "Movie Title {{tmdb-123456}}");
    }
}

mod movie_title_first_character_fixture {
    use super::*;

    #[test]
    fn should_get_expected_folder_name_back() {
        let cases = [
            ("The Mist", "M", "The Mist"),
            ("A", "A", "A"),
            ("30 Rock", "3", "30 Rock"),
            ("The '80s Greatest", "8", "The '80s Greatest"),
            ("좀비버스", "좀", "좀비버스"),
            ("¡Mucha Lucha!", "M", "¡Mucha Lucha!"),
            (".hack", "H", "hack"),
            ("Ütopya", "U", "Ütopya"),
            ("Æon Flux", "A", "Æon Flux"),
        ];
        let config = folders("{Movie TitleFirstCharacter}\\{Movie Title}");
        for (title, parent, child) in cases {
            let actual = movie_folder(&config, &movie(title));
            assert_eq!(actual, format!("{parent}/{child}"), "title {title:?}");
        }
    }

    #[test]
    fn should_be_able_to_use_lower_case_first_character() {
        let config = folders("{movie titlefirstcharacter}\\{movie title}");
        assert_eq!(movie_folder(&config, &movie("Westworld")), "w/westworld");
    }
}

mod original_title_fixture {
    use super::*;

    fn my_movie_file(scene_name: Option<&str>, relative_path: Option<&str>) -> NamingMovieFile {
        NamingMovieFile {
            scene_name: scene_name.map(str::to_owned),
            relative_path: relative_path.map(str::to_owned),
            ..file(HDTV_720P)
        }
    }

    #[test]
    fn should_not_recursively_include_current_filename() {
        let actual = build(
            &renaming("{Movie Title} {[Original Title]}"),
            &movie("My Movie"),
            &my_movie_file(None, Some("My Movie")),
        );
        assert_eq!(actual, "My Movie");
    }

    #[test]
    fn should_include_original_title_if_not_current_file_name() {
        let actual = build(
            &renaming("{Movie Title} {[Original Title]}"),
            &movie("My Movie"),
            &my_movie_file(Some("my.movie.2008"), Some("My Movie")),
        );
        assert_eq!(actual, "My Movie [my.movie.2008]");
    }

    #[test]
    fn should_include_current_filename_if_not_renaming_files() {
        let actual = build(
            &MovieNamingConfig::default(),
            &movie("My Movie"),
            &my_movie_file(Some("my.movie.2008"), None),
        );
        assert_eq!(actual, "my.movie.2008");
    }

    #[test]
    fn should_include_current_filename_if_not_including_multiple_naming_tokens() {
        let actual = build(
            &renaming("{Original Title}"),
            &movie("My Movie"),
            &my_movie_file(None, Some("My Movie")),
        );
        assert_eq!(actual, "My Movie");
    }
}

mod reserved_device_name_fixture {
    use super::*;

    const CASES: [(&str, i32, &str); 2] = [
        ("Con Game", 2021, "Con_Game (2021)"),
        ("Com1 Sat", 2021, "Com1_Sat (2021)"),
    ];

    fn titled(title: &str, year: i32) -> NamingMovie {
        NamingMovie {
            year,
            ..movie(title)
        }
    }

    #[test]
    fn should_replace_reserved_device_name_in_movies_folder() {
        let config = folders("{Movie.Title} ({Release Year})");
        for (title, year, expected) in CASES {
            let actual = movie_folder(&config, &titled(title, year));
            assert_eq!(actual, expected, "title {title:?}");
        }
    }

    #[test]
    fn should_replace_reserved_device_name_in_file_name() {
        let config = renaming("{Movie.Title} ({Release Year})");
        for (title, year, expected) in CASES {
            let actual = build(&config, &titled(title, year), &file(HDTV_720P));
            assert_eq!(actual, expected, "title {title:?}");
        }
    }
}

mod title_the_fixture {
    use super::*;

    #[test]
    fn should_get_expected_title_back() {
        let cases = [
            ("The Mist", "Mist, The"),
            ("A Place to Call Home", "Place to Call Home, A"),
            (
                "An Adventure in Space and Time",
                "Adventure in Space and Time, An",
            ),
            ("The Flash (2010)", "Flash, The (2010)"),
            ("A League Of Their Own (AU)", "League Of Their Own, A (AU)"),
            ("The Fixer (ZH) (2015)", "Fixer, The (ZH) (2015)"),
            ("The Sixth Sense 2 (Thai)", "Sixth Sense 2, The (Thai)"),
            (
                "The Amazing Race (Latin America)",
                "Amazing Race, The (Latin America)",
            ),
            ("The Rat Pack (A&E)", "Rat Pack, The (A&E)"),
            (
                "The Climax: I (Almost) Got Away With It (2016)",
                "Climax - I (Almost) Got Away With It, The (2016)",
            ),
        ];
        let config = renaming("{Movie TitleThe}");
        for (title, expected) in cases {
            let actual = build(&config, &movie(title), &file(HDTV_720P));
            assert_eq!(actual, expected, "title {title:?}");
        }
    }

    #[test]
    fn should_not_change_title() {
        let config = renaming("{Movie TitleThe}");
        for title in ["A", "Anne", "Theodore", "3%"] {
            let actual = build(&config, &movie(title), &file(HDTV_720P));
            assert_eq!(actual, title, "title {title:?}");
        }
    }
}

mod truncated_movie_title_fixture {
    use super::*;

    #[test]
    fn should_truncate_series_title() {
        let movie = movie("The Fantastic Life of Mr. Sisko");
        for (format, expected) in [
            ("{Movie Title:16}", "The Fantastic..."),
            ("{Movie TitleThe:17}", "Fantastic Life..."),
            ("{Movie CleanTitle:-13}", "...Mr. Sisko"),
        ] {
            let actual = movie_folder(&folders(format), &movie);
            assert_eq!(actual, expected, "format {format:?}");
        }
    }
}

mod truncated_release_group_fixture {
    use super::*;

    const LONG_GROUP: &str = "IWishIWasALittleBitTallerIWishIWasABallerIWishIHadAGirlWhoLookedGoodIWouldCallHerIWishIHadARabbitInAHatWithABatAndASixFourImpala";

    fn check(format: &str, expected: &str) {
        let movie = NamingMovie {
            year: 2024,
            ..movie("The Fantastic Life of Mr. Sisko")
        };
        let file = NamingMovieFile {
            release_group: Some(LONG_GROUP.to_owned()),
            ..file(BLURAY_1080P)
        };
        let actual = build(&renaming(format), &movie, &file);
        assert!(
            actual.chars().count() <= 255,
            "{actual:?} is longer than 255 characters"
        );
        assert_eq!(actual, expected, "format {format:?}");
    }

    #[test]
    fn should_truncate_from_beginning() {
        check(
            "{Movie Title} ({Release Year}) {Quality Full}-{ReleaseGroup:12}",
            "The Fantastic Life of Mr. Sisko (2024) Bluray-1080p-IWishIWas...",
        );
    }

    #[test]
    fn should_truncate_from_from_end() {
        check(
            "{Movie Title} ({Release Year}) {Quality Full}-{ReleaseGroup:-17}",
            "The Fantastic Life of Mr. Sisko (2024) Bluray-1080p-...ASixFourImpala",
        );
    }
}

mod get_movie_folder_fixture {
    use super::*;

    #[test]
    fn should_use_movie_folder_format_to_build_folder_name() {
        let cases = [
            (
                "Arrival",
                2016,
                "{Movie Title} ({Release Year})",
                "Arrival (2016)",
            ),
            (
                "The Big Short",
                2015,
                "{Movie TitleThe} ({Release Year})",
                "Big Short, The (2015)",
            ),
            (
                "The Big Short",
                2015,
                "{Movie Title} ({Release Year})",
                "The Big Short (2015)",
            ),
        ];
        for (title, year, format, expected) in cases {
            let movie = NamingMovie {
                year,
                ..movie(title)
            };
            assert_eq!(
                movie_folder(&folders(format), &movie),
                expected,
                "{title:?} in {format:?}"
            );
        }
    }

    #[test]
    fn should_use_movie_folder_format_and_collection_format_to_build_folder_name() {
        let cases = [
            (
                Some("The Y-Women Collection"),
                "The Y-Women 14",
                2005,
                "{Movie CollectionThe}/{Movie TitleThe} ({Release Year})",
                Some("Y-Women Collection, The"),
                "Y-Women 14, The (2005)",
            ),
            (
                Some("A Decade's Worth of Changes"),
                "The First Year",
                1980,
                "{Movie CleanCollectionThe}/{Movie TitleThe} ({Release Year})",
                Some("Decades Worth of Changes, A"),
                "First Year, The (1980)",
            ),
            (
                None,
                "Just a Movie",
                1999,
                "{Movie Title} ({Release Year})",
                None,
                "Just a Movie (1999)",
            ),
            (
                None,
                "Collectionless Slop",
                1949,
                "{Movie CollectionThe}/{Movie TitleThe} ({Release Year})",
                None,
                "Collectionless Slop (1949)",
            ),
        ];
        for (collection, title, year, format, expected_collection, expected_title) in cases {
            let movie = NamingMovie {
                collection_title: collection.map(str::to_owned),
                year,
                ..movie(title)
            };
            let expected = match expected_collection {
                Some(collection) => format!("{collection}/{expected_title}"),
                None => expected_title.to_owned(),
            };
            assert_eq!(
                movie_folder(&folders(format), &movie),
                expected,
                "{title:?} in {format:?}"
            );
        }
    }
}

mod clean_filename_fixture {
    use super::*;

    /// Upstream's static `CleanFileName(name)` (the default naming
    /// config), as renaming-off applies it to the scene name.
    fn clean_file_name(name: &str) -> String {
        let file = NamingMovieFile {
            scene_name: Some(name.to_owned()),
            ..file(HDTV_720P)
        };
        build(&MovieNamingConfig::default(), &movie("Movie"), &file)
    }

    #[test]
    fn should_replace_invalid_characters() {
        assert_eq!(
            clean_file_name("Mission: Impossible - no [HDTV-720p]"),
            "Mission - Impossible - no [HDTV-720p]"
        );
    }

    #[test]
    fn should_remove_periods_from_start() {
        assert_eq!(clean_file_name(".45 (2006)"), "45 (2006)");
    }

    #[test]
    fn should_remove_spaces_from_start_and_end() {
        for (name, expected) in [
            (" The Movie Title", "The Movie Title"),
            ("The Movie Title ", "The Movie Title"),
            (" The Movie Title ", "The Movie Title"),
        ] {
            assert_eq!(clean_file_name(name), expected, "name {name:?}");
        }
    }
}
