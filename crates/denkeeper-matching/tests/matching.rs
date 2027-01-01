//! Matching scenarios (D14, D21) on small fictional libraries.
#![allow(clippy::unwrap_used)]

use chrono::{NaiveDate, TimeDelta};
use denkeeper_matching::episode_match::{Decision, EpisodeMatch, MatchedEpisode, match_episodes};
use denkeeper_matching::library::{Entry, EpisodeContent, OrderingData, SeriesKind, SeriesLibrary};
use denkeeper_parser::title_parser::parse_title;

fn episode(id: i32, title: &str, air_date: Option<NaiveDate>) -> EpisodeContent {
    EpisodeContent {
        id,
        title: Some(title.to_owned()),
        air_date,
    }
}

fn entry(episode_id: i32, season: i32, number: i32) -> Entry {
    Entry {
        episode_id,
        part: 0,
        season,
        episode: number,
        absolute: None,
    }
}

fn ordering(id: i32, kind: &str, display: bool, entries: Vec<Entry>) -> OrderingData {
    let mut seasons: Vec<i32> = entries.iter().map(|e| e.season).collect();
    seasons.sort_unstable();
    seasons.dedup();
    OrderingData {
        id,
        kind: kind.to_owned(),
        provider: "tmdb".to_owned(),
        name: kind.to_owned(),
        is_display: display,
        is_chosen: display && kind != "official",
        seasons: seasons.into_iter().map(|s| (s, None)).collect(),
        entries,
    }
}

fn matched(title: &str, library: &SeriesLibrary) -> EpisodeMatch {
    match_episodes(
        library,
        &parse_title(title).unwrap_or_else(|| panic!("{title} doesn't parse")),
    )
}

fn ids(found: &EpisodeMatch) -> Vec<i32> {
    found.episodes.iter().map(|e| e.episode_id).collect()
}

/// A two-part premiere (1, 2) the aired order numbers S01E01 and S01E02, and
/// the DVD order merges into one S01E01; "So the Drama" (3) follows.
fn two_parter(display_dvd: bool) -> SeriesLibrary {
    SeriesLibrary {
        series_id: 1,
        kind: SeriesKind::Standard,
        episodes: vec![
            episode(1, "Premiere Part One", None),
            episode(2, "Premiere Part Two", None),
            episode(3, "So the Drama", None),
            episode(4, "Grudge Match", None),
        ],
        orderings: vec![
            ordering(
                10,
                "official",
                !display_dvd,
                vec![
                    entry(1, 1, 1),
                    entry(2, 1, 2),
                    entry(3, 1, 3),
                    entry(4, 1, 4),
                ],
            ),
            ordering(
                20,
                "dvd",
                display_dvd,
                vec![
                    entry(1, 1, 1),
                    entry(2, 1, 1),
                    entry(3, 1, 2),
                    entry(4, 1, 3),
                ],
            ),
        ],
    }
}

#[test]
fn orderings_that_agree_settle_it() {
    // S01E04 exists only in the aired order; the DVD order has no E04.
    let found = matched(
        "Possible.Agents.S01E04.720p.HDTV.x264-GRP",
        &two_parter(false),
    );
    assert_eq!(ids(&found), vec![4]);
    assert_eq!(found.decided_by, Decision::Agreement);
    assert!(
        !found.is_ambiguous(),
        "orderings that agree leave nothing to choose: {found:?}"
    );
    // The whole season holds the same episodes in both orders.
    let pack = matched(
        "Possible.Agents.S01.1080p.BluRay.x264-GRP",
        &two_parter(false),
    );
    let mut pack_ids = ids(&pack);
    pack_ids.sort_unstable();
    assert_eq!(pack_ids, vec![1, 2, 3, 4]);
    assert_eq!(pack.decided_by, Decision::Agreement);
}

#[test]
fn an_episode_title_picks_the_ordering_the_release_used() {
    // S01E02 is Part Two in aired order but "So the Drama" on the DVD.
    let found = matched(
        "Possible.Agents.S01E02.So.the.Drama.720p.WEB-DL-GRP",
        &two_parter(false),
    );
    assert_eq!(found.decided_by, Decision::EpisodeTitle);
    assert_eq!(found.ordering_id, Some(20));
    assert_eq!(ids(&found), vec![3]);
    assert!(
        !found.is_ambiguous(),
        "the episode title settles the ordering: {found:?}"
    );

    // The DVD's merged S01E01 is both halves of the premiere.
    let merged = matched(
        "Possible.Agents.S01E01.Premiere.Part.Two.720p.WEB-DL-GRP",
        &two_parter(false),
    );
    assert_eq!(merged.decided_by, Decision::EpisodeTitle);
    assert_eq!(ids(&merged), vec![1, 2]);
}

#[test]
fn without_evidence_the_display_ordering_wins_and_says_so() {
    let found = matched(
        "Possible.Agents.S01E02.720p.HDTV.x264-GRP",
        &two_parter(false),
    );
    assert_eq!(found.decided_by, Decision::DisplayOrdering);
    assert_eq!(ids(&found), vec![2]);
    assert!(found.is_ambiguous(), "an import must not act on a default");
    assert_eq!(found.alternatives.len(), 1);
    assert_eq!(
        found.alternatives[0].episodes,
        vec![MatchedEpisode {
            episode_id: 3,
            part: 0
        }]
    );

    let dvd = matched(
        "Possible.Agents.S01E02.720p.HDTV.x264-GRP",
        &two_parter(true),
    );
    assert_eq!(
        dvd.decided_by,
        Decision::ChosenOrdering,
        "a displayed DVD order was chosen by the user"
    );
    assert_eq!(ids(&dvd), vec![3]);
    assert!(
        !dvd.is_ambiguous(),
        "the user's chosen ordering settles it (D239): {dvd:?}"
    );

    // The aired order, once the user picks it, settles it too (D246).
    let mut picked = two_parter(false);
    for ordering in &mut picked.orderings {
        ordering.is_chosen = ordering.is_display;
    }
    let aired = matched("Possible.Agents.S01E02.720p.HDTV.x264-GRP", &picked);
    assert_eq!(aired.decided_by, Decision::ChosenOrdering, "{aired:?}");
    assert_eq!(ids(&aired), vec![2], "the aired order's reading");
    assert!(
        !aired.is_ambiguous(),
        "a picked aired order is a choice: {aired:?}"
    );
}

/// One aired season of 6, and two episode groups that split it: seasons
/// of 2 ("production") and seasons of 1 ("tv"), so `S03E01` is episode 5
/// in one and 3 in the other; the aired order can't read it.
fn split_by_groups(display: &str) -> SeriesLibrary {
    SeriesLibrary {
        series_id: 1,
        kind: SeriesKind::Standard,
        episodes: (1..=6)
            .map(|n| episode(n, &format!("Case {n}"), None))
            .collect(),
        orderings: vec![
            ordering(
                10,
                "official",
                display == "official",
                (1..=6).map(|n| entry(n, 1, n)).collect(),
            ),
            ordering(
                20,
                "production",
                display == "production",
                (1..=6).map(|n| entry(n, (n + 1) / 2, 2 - n % 2)).collect(),
            ),
            ordering(
                30,
                "tv",
                display == "tv",
                (1..=6).map(|n| entry(n, n, 1)).collect(),
            ),
        ],
    }
}

#[test]
fn a_chosen_episode_group_settles_what_the_groups_disagree_on() {
    let title = "Fictional.Show.S03E01.1080p.WEB-DL-GRP";
    let by_default = matched(title, &split_by_groups("official"));
    assert_eq!(by_default.decided_by, Decision::FirstOrdering);
    assert!(
        by_default.is_ambiguous(),
        "with the aired order displayed nothing chose a group: {by_default:?}"
    );

    let chosen = matched(title, &split_by_groups("production"));
    assert_eq!(chosen.decided_by, Decision::ChosenOrdering);
    assert_eq!(chosen.ordering_id, Some(20));
    assert_eq!(ids(&chosen), vec![5], "S03E01 in seasons of 2");
    assert!(
        !chosen.is_ambiguous(),
        "the chosen group decides, so a scan may link the file: {chosen:?}"
    );
    assert_eq!(chosen.alternatives.len(), 1, "the other group's reading");

    let other = matched(title, &split_by_groups("tv"));
    assert_eq!(ids(&other), vec![3], "S03E01 in seasons of 1");
    assert!(!other.is_ambiguous(), "{other:?}");
}

/// 2 seasons of 12, weekly, a three-month break between them; absolute
/// numbers only in the absolute ordering of the second library.
fn anime(with_absolute_ordering: bool) -> SeriesLibrary {
    let start = NaiveDate::from_ymd_opt(2020, 1, 1).unwrap();
    let mut episodes = Vec::new();
    let mut official = Vec::new();
    let mut absolute = Vec::new();
    for n in 1..=24 {
        let season = if n <= 12 { 1 } else { 2 };
        let weeks = i64::from(n - 1) + if season == 2 { 13 } else { 0 };
        episodes.push(episode(
            n,
            &format!("Episode {n}"),
            Some(start + TimeDelta::weeks(weeks)),
        ));
        official.push(entry(n, season, if season == 1 { n } else { n - 12 }));
        absolute.push(Entry {
            absolute: Some(n),
            ..entry(n, 1, n)
        });
    }
    let mut orderings = vec![ordering(10, "official", true, official)];
    if with_absolute_ordering {
        orderings.push(ordering(30, "absolute", false, absolute));
    }
    SeriesLibrary {
        series_id: 2,
        kind: SeriesKind::Anime,
        episodes,
        orderings,
    }
}

#[test]
fn absolute_numbers_count_across_seasons() {
    for library in [anime(false), anime(true)] {
        let found = matched(
            "[SubsPlease] Fictional Anime - 14 (1080p) [ABCD1234].mkv",
            &library,
        );
        assert_eq!(ids(&found), vec![14], "absolute 14 is S02E02");
        assert_eq!(found.decided_by, Decision::Agreement);
        let batch = matched("[SubsPlease] Fictional Anime - 13-15 (1080p)", &library);
        assert_eq!(ids(&batch), vec![13, 14, 15]);
    }
}

/// D228: a title naming a later season (`Show S2 - 03`) is that season's
/// episode, or the absolute number when it falls in that season, and never
/// an episode of another season.
#[test]
fn a_season_named_in_the_title_holds_the_absolute_number() {
    let standard = SeriesLibrary {
        kind: SeriesKind::Standard,
        ..anime(false)
    };
    for library in [anime(false), anime(true), standard] {
        let relative = matched("[SubsPlease] Fictional Anime S2 - 03 (1080p)", &library);
        assert_eq!(ids(&relative), vec![15], "S2 - 03 is S02E03, not S01E03");
        let counted_on = matched("[SubsPlease] Fictional Anime S2 - 15 (1080p)", &library);
        assert_eq!(ids(&counted_on), vec![15], "absolute 15 lies in season 2");
        let elsewhere = matched("[SubsPlease] Fictional Anime S2 - 05 (1080p)", &library);
        assert_eq!(ids(&elsewhere), vec![17], "S2 - 05 is S02E05");
        let missing = matched("[SubsPlease] Fictional Anime S3 - 03 (1080p)", &library);
        assert_eq!(
            missing.decided_by,
            Decision::NoMatch,
            "no season 3: not absolute 3 of season 1"
        );
    }
}

#[test]
fn a_part_two_pack_is_the_block_after_the_break() {
    // One TMDB season of 24 with a cour break after episode 12.
    let mut library = anime(false);
    library.orderings[0].entries = (1..=24).map(|n| entry(n, 1, n)).collect();
    library.orderings[0].seasons = vec![(1, None)];
    let found = matched("Fictional.Anime.S01.Part.2.1080p.WEB-DL-GRP", &library);
    assert_eq!(ids(&found), (13..=24).collect::<Vec<_>>());
    let first = matched("Fictional.Anime.S01.Part.1.1080p.WEB-DL-GRP", &library);
    assert_eq!(ids(&first), (1..=12).collect::<Vec<_>>());
    assert_eq!(
        matched("Fictional.Anime.S01.Part.3.1080p.WEB-DL-GRP", &library).decided_by,
        Decision::NoMatch
    );

    // An episode group that names its parts wins over air dates.
    let mut grouped = library.clone();
    grouped.orderings.push(OrderingData {
        seasons: vec![
            (1, Some("Season 1 Part 1".to_owned())),
            (2, Some("Season 1 Part 2".to_owned())),
        ],
        entries: (1..=24)
            .map(|n| entry(n, if n <= 10 { 1 } else { 2 }, n))
            .collect(),
        ..ordering(40, "alternate", false, Vec::new())
    });
    let by_title = matched("Fictional.Anime.S01.Part.2.1080p.WEB-DL-GRP", &grouped);
    assert_eq!(
        by_title.decided_by,
        Decision::DisplayOrdering,
        "the readings differ: 13-24 or 11-24"
    );
    assert!(
        by_title.is_ambiguous(),
        "the display ordering is only a default here: {by_title:?}"
    );

    // D266: titles naming only a part ("Part 2") in two seasons fit any
    // season's part 2, so neither decides: the season's own blocks do.
    let mut untitled = library.clone();
    untitled.orderings[0].seasons = vec![
        (1, Some("Part 1".to_owned())),
        (2, Some("Part 2".to_owned())),
        (3, Some("Part 1".to_owned())),
        (4, Some("Part 2".to_owned())),
    ];
    untitled.orderings[0].entries = (1..=24)
        .map(|n| entry(n, 1, n))
        .chain((25..=30).map(|n| entry(n, 2, n - 24)))
        .chain((31..=36).map(|n| entry(n, 4, n - 30)))
        .collect();
    let blocks = matched("Fictional.Anime.S01.Part.2.1080p.WEB-DL-GRP", &untitled);
    assert_eq!(
        ids(&blocks),
        (13..=24).collect::<Vec<_>>(),
        "season 1's second block, not season 2 or 4: {blocks:?}"
    );
    // The ordering's one "Part 2" still names it.
    untitled.orderings[0].seasons.truncate(2);
    let one = matched("Fictional.Anime.S01.Part.2.1080p.WEB-DL-GRP", &untitled);
    assert_eq!(ids(&one), (25..=30).collect::<Vec<_>>(), "{one:?}");
}

#[test]
fn specials_by_title_and_daily_rules() {
    let mut library = two_parter(false);
    library
        .episodes
        .push(episode(9, "The Christmas Special", None));
    library.orderings[0].entries.push(entry(9, 0, 1));
    let special = matched(
        "Possible.Agents.S01E00.The.Christmas.Special.720p.HDTV-GRP",
        &library,
    );
    assert_eq!(special.decided_by, Decision::SpecialTitle);
    assert_eq!(ids(&special), vec![9]);

    let date = NaiveDate::from_ymd_opt(2024, 3, 5).unwrap();
    library.episodes.push(episode(11, "Live", Some(date)));
    let standard = matched("Possible.Agents.2024.03.05.720p.HDTV-GRP", &library);
    assert_eq!(
        standard.decided_by,
        Decision::WrongSeriesType,
        "upstream's ValidateParsedEpisodeInfo"
    );
    library.kind = SeriesKind::Daily;
    let daily = matched("Possible.Agents.2024.03.05.720p.HDTV-GRP", &library);
    assert_eq!(
        (daily.decided_by, ids(&daily)),
        (Decision::AirDate, vec![11])
    );

    // D262, upstream's `FindOneByAirDate`: a special the same day is left
    // out; parts go by season and episode, not by id.
    library.episodes.push(episode(12, "Live Extra", Some(date)));
    library.orderings[0].entries.push(entry(12, 0, 2));
    let with_special = matched("Possible.Agents.2024.03.05.720p.HDTV-GRP", &library);
    assert_eq!(
        (with_special.decided_by, ids(&with_special)),
        (Decision::AirDate, vec![11])
    );
    let later = NaiveDate::from_ymd_opt(2024, 3, 6).unwrap();
    library
        .episodes
        .push(episode(13, "Second Half", Some(later)));
    library
        .episodes
        .push(episode(14, "First Half", Some(later)));
    library.orderings[0].entries.push(entry(13, 2, 1));
    library.orderings[0].entries.push(entry(14, 1, 5));
    let part = matched("Possible.Agents.2024.03.06.Part.1.720p.HDTV-GRP", &library);
    assert_eq!(
        (part.decided_by, ids(&part)),
        (Decision::AirDate, vec![14]),
        "{part:?}"
    );
}

#[test]
fn nothing_fits() {
    let found = matched("Possible.Agents.S05E01.720p.HDTV-GRP", &two_parter(false));
    assert_eq!(found.decided_by, Decision::NoMatch);
    assert!(
        found.episodes.is_empty(),
        "a season the series lacks matches no episode: {found:?}"
    );
}

/// XEM's scene numbers for some shows start again each season, so scene
/// absolute 1 is every season's first episode (D248).
#[test]
fn a_scene_absolute_number_held_by_several_episodes_reads_nothing() {
    // Two aired seasons of 3; the scene ordering numbers each from 1.
    let aired: Vec<Entry> = (1..=6)
        .map(|n| entry(n, (n + 2) / 3, (n - 1) % 3 + 1))
        .collect();
    let scene: Vec<Entry> = aired
        .iter()
        .map(|aired| Entry {
            absolute: Some(aired.episode),
            ..*aired
        })
        .collect();
    let library = SeriesLibrary {
        series_id: 1,
        kind: SeriesKind::Standard,
        episodes: Vec::new(),
        orderings: vec![
            ordering(10, "official", true, aired),
            OrderingData {
                provider: "scene".to_owned(),
                name: "Scene (XEM)".to_owned(),
                ..ordering(20, "scene", false, scene)
            },
        ],
    };
    let found = matched("[SubsGroup] Made Up Show - 02 [1080p].mkv", &library);
    assert_eq!(ids(&found), vec![2], "the aired order's second episode");
    assert_eq!(
        found.decided_by,
        Decision::Agreement,
        "the scene ordering can't read a number two seasons share: {found:?}"
    );
    assert!(!found.is_ambiguous(), "{found:?}");
}

/// TMDB's "OAD" groups hold only specials, laid out as their own season 1,
/// so their `S01E01` is an OAD only by layout (D249).
#[test]
fn a_group_of_specials_alone_doesnt_compete_unless_displayed() {
    // Aired: three regular episodes and two specials (ids 4 and 5).
    let mut aired: Vec<Entry> = (1..=3).map(|n| entry(n, 1, n)).collect();
    aired.extend([entry(4, 0, 1), entry(5, 0, 2)]);
    let oads = vec![entry(5, 1, 1), entry(4, 1, 2)];
    let library = |display_oads: bool| SeriesLibrary {
        series_id: 1,
        kind: SeriesKind::Standard,
        episodes: Vec::new(),
        orderings: vec![
            ordering(10, "official", !display_oads, aired.clone()),
            ordering(20, "dvd", display_oads, oads.clone()),
        ],
    };
    let found = matched("Made.Up.Show.S01E01.1080p.BluRay-GRP", &library(false));
    assert_eq!(ids(&found), vec![1], "the aired order's first episode");
    assert_eq!(
        found.decided_by,
        Decision::Agreement,
        "the OAD group doesn't read it: {found:?}"
    );
    assert!(!found.is_ambiguous(), "{found:?}");

    let picked = matched("Made.Up.Show.S01E01.1080p.BluRay-GRP", &library(true));
    assert_eq!(
        (ids(&picked), picked.decided_by),
        (vec![5], Decision::ChosenOrdering),
        "displayed, the group reads as the user picked it: {picked:?}"
    );
}

/// One season, aired order only, with titles as file names spell them
/// differently (an apostrophe), one title inside another, and an episode
/// titled as the series.
fn titled_season() -> SeriesLibrary {
    SeriesLibrary {
        series_id: 1,
        kind: SeriesKind::Standard,
        episodes: vec![
            episode(1, "Smells Like Fresh Paint", None),
            episode(2, "We'll Never Have Lisbon", None),
            episode(3, "Big Week", None),
            episode(4, "Big Week Ahead", None),
            episode(5, "Signs", None),
            episode(6, "Possible Agents", None),
        ],
        orderings: vec![ordering(
            10,
            "official",
            true,
            (1..=6).map(|n| entry(n, 3, n)).collect(),
        )],
    }
}

fn file_matched(path: &str, library: &SeriesLibrary) -> EpisodeMatch {
    let parsed = denkeeper_parser::title_parser::parse_path(path)
        .unwrap_or_else(|| panic!("{path} doesn't parse"));
    let name = path.rsplit('/').next().unwrap();
    denkeeper_matching::file_match::match_file(library, &parsed, name)
}

/// D254: a file read as the whole season is the episode its title names;
/// one whose title names another episode than its number is left to be
/// checked; a title the library spells otherwise changes nothing.
#[test]
fn a_files_episode_title_finds_or_checks_its_episode() {
    let library = titled_season();
    let pack = "/downloads/Possible.Agents.S03.1080p.WEB-GROUP";

    let found = file_matched(&format!("{pack}/Well.Never.Have.Lisbon.mkv"), &library);
    assert_eq!(
        (ids(&found), found.decided_by),
        (vec![2], Decision::EpisodeTitle),
        "the title, apostrophe dropped, names the episode: {found:?}"
    );
    let found = file_matched(&format!("{pack}/Big.Week.Ahead.mkv"), &library);
    assert_eq!(ids(&found), vec![4], "the longer title wins: {found:?}");
    let found = file_matched(&format!("{pack}/Behind.The.Scenes.mkv"), &library);
    assert_eq!(
        ids(&found),
        vec![1, 2, 3, 4, 5, 6],
        "no title: the whole season, refused later as before"
    );

    let agreed = file_matched(&format!("{pack}/E05.Signs.mkv"), &library);
    assert_eq!(
        (ids(&agreed), agreed.decided_by),
        (vec![5], Decision::Agreement)
    );
    let several = file_matched(&format!("{pack}/E01.Well.Never.Have.Lisbon.mkv"), &library);
    assert_eq!(
        (
            several.decided_by,
            several.alternatives.first().map(|reading| reading
                .episodes
                .iter()
                .map(|e| e.episode_id)
                .collect::<Vec<_>>())
        ),
        (Decision::TitleDisagrees, Some(vec![2])),
        "a dotted title of several words, its last one kept: {several:?}"
    );
    let disagrees = file_matched(&format!("{pack}/E01.Signs.mkv"), &library);
    assert_eq!(ids(&disagrees), vec![1], "the number's reading stays shown");
    assert_eq!(disagrees.decided_by, Decision::TitleDisagrees);
    assert!(disagrees.is_ambiguous(), "left for Manual Import");
    assert_eq!(
        disagrees.alternatives[0].episodes[0].episode_id, 5,
        "the title's episode is the alternative"
    );
    let part = file_matched(&format!("{pack}/E04.Big.Week.mkv"), &library);
    assert!(
        !part.is_ambiguous(),
        "a title that is part of the file's own isn't another's: {part:?}"
    );
    let other_spelling = file_matched(&format!("{pack}/E02.Never.Lisbon.mkv"), &library);
    assert_eq!(
        (ids(&other_spelling), other_spelling.is_ambiguous()),
        (vec![2], false),
        "a title spelled otherwise: the number, as before"
    );
    let designs = file_matched(&format!("{pack}/E01.Designs.mkv"), &library);
    assert!(
        !designs.is_ambiguous(),
        "titles match whole words: {designs:?}"
    );

    // Found in a real library's downloads: the series' name before the
    // numbers, and a phrase inside the file's longer title, name no other
    // episode.
    let named = file_matched(
        "/downloads/Possible.Agents.S03E02.Lisbon.Again.1080p.WEB-DL-GROUP.mkv",
        &library,
    );
    assert!(
        !named.is_ambiguous(),
        "an episode titled as the series isn't named by the series' name: {named:?}"
    );
    let inside = file_matched(&format!("{pack}/E02.Waiting.For.Signs.mkv"), &library);
    assert!(
        !inside.is_ambiguous(),
        "a title inside the file's own longer one names nothing: {inside:?}"
    );
    let found = file_matched(
        "/downloads/Possible.Agents.S03.1080p-GROUP/Possible.Agents.Behind.The.Scenes.mkv",
        &library,
    );
    assert_eq!(
        found.episodes.len(),
        6,
        "the series' name finds no episode of a whole season: {found:?}"
    );
}

/// D255: a season the aired order lacks, read differently by the groups:
/// one numbers two specials as its season 4, two others the season's
/// first episodes. The reading two groups share is the one shown; the
/// file stays held.
#[test]
fn the_reading_most_orderings_share_comes_first_when_no_default_reads_it() {
    let library = SeriesLibrary {
        series_id: 1,
        kind: SeriesKind::Standard,
        episodes: vec![
            episode(1, "A Side Story", None),
            episode(2, "Another Side Story", None),
            episode(3, "Becoming a Noble", None),
            episode(4, "A Family Reunion", None),
        ],
        orderings: vec![
            ordering(
                10,
                "official",
                true,
                vec![
                    entry(1, 0, 1),
                    entry(2, 0, 2),
                    entry(3, 2, 1),
                    entry(4, 2, 2),
                ],
            ),
            ordering(
                20,
                "digital",
                false,
                vec![
                    entry(1, 4, 1),
                    entry(2, 4, 2),
                    entry(3, 5, 1),
                    entry(4, 5, 2),
                ],
            ),
            ordering(
                30,
                "production",
                false,
                vec![
                    entry(1, 0, 1),
                    entry(2, 0, 2),
                    entry(3, 4, 1),
                    entry(4, 4, 2),
                ],
            ),
            ordering(
                40,
                "tv",
                false,
                vec![
                    entry(1, 0, 1),
                    entry(2, 0, 2),
                    entry(3, 4, 1),
                    entry(4, 4, 2),
                ],
            ),
        ],
    };
    let found = matched("Possible.Agents.S04E01.720p.HDTV.x264-GRP", &library);
    assert_eq!(
        (ids(&found), found.decided_by),
        (vec![3], Decision::MostOrderings),
        "the reading two groups share: {found:?}"
    );
    assert!(found.is_ambiguous(), "still left to be checked");
    assert_eq!(found.alternatives.len(), 1, "the other reading is offered");
}

/// Reported from a user's library: a story-arc group reads `S02E08` as an
/// episode titled "Rem", found inside "Remux" in the file's name, which
/// beat the ordering the user picked. Titles are whole words.
#[test]
fn an_episode_title_inside_a_longer_word_decides_nothing() {
    let library = SeriesLibrary {
        series_id: 1,
        kind: SeriesKind::Standard,
        episodes: vec![
            episode(1, "Rem", None),
            episode(2, "The Value of Life", None),
        ],
        orderings: vec![
            ordering(
                10,
                "official",
                false,
                vec![entry(1, 1, 11), entry(2, 1, 33)],
            ),
            ordering(
                20,
                "production",
                true,
                vec![entry(1, 1, 11), entry(2, 2, 8)],
            ),
            ordering(
                30,
                "story arc",
                false,
                vec![entry(1, 2, 8), entry(2, 3, 20)],
            ),
        ],
    };
    let found = matched(
        "Possible.Agents.S02E08.1080p.BluRay.Remux.AVC.FLAC.2.0-GRP",
        &library,
    );
    assert_eq!(
        (ids(&found), found.decided_by),
        (vec![2], Decision::ChosenOrdering),
        "the ordering picked decides: {found:?}"
    );
    // D262: a one-word title only right after the numbers, where a name
    // puts it; a tag or the group further on, or nothing after the
    // numbers (the whole name then), decides nothing.
    for name in [
        "Possible.Agents.S02E08.1080p.WEB-DL.Rem-GRP",
        "Possible.Agents.S02E08.1080p.WEB-DL-REM",
        "Rem.S02E08",
    ] {
        let found = matched(name, &library);
        assert_eq!(
            (ids(&found), found.decided_by),
            (vec![2], Decision::ChosenOrdering),
            "{name}: {found:?}"
        );
    }
    // A longer title further on still counts; two readings' titles in
    // one name leave the choice to the orderings.
    let later = matched(
        "Possible.Agents.S02E08.Part.Two.-.The.Value.of.Life.1080p-GRP",
        &library,
    );
    let both = matched(
        "Possible.Agents.S02E08.Rem.-.The.Value.of.Life.1080p-GRP",
        &library,
    );
    assert_eq!(
        (ids(&later), later.decided_by, ids(&both), both.decided_by),
        (
            vec![2],
            Decision::EpisodeTitle,
            vec![2],
            Decision::ChosenOrdering
        ),
        "{later:?} {both:?}"
    );
    let titled = matched("Possible.Agents.S02E08.Rem.1080p.WEB-DL-GRP", &library);
    assert_eq!(
        (ids(&titled), titled.decided_by),
        (vec![1], Decision::EpisodeTitle),
        "the whole title still decides: {titled:?}"
    );
    // Found by the audit: a longer title may run on, and `_` joins the
    // titles of a multi-episode file.
    let plural = matched(
        "Possible.Agents.S02E08.Rems.Values.Of.Lifes.1080p-GRP",
        &library,
    );
    assert_eq!(
        (ids(&plural), plural.decided_by),
        (vec![2], Decision::ChosenOrdering),
        "a short title doesn't run on: {plural:?}"
    );
    let glued = matched(
        "Possible.Agents.S02E08.The.Value.of.LifeBluRay.1080p-GRP",
        &library,
    );
    let joined = matched("Possible.Agents.S02E08.Rem_The.Fan.1080p-GRP", &library);
    assert_eq!(
        (
            ids(&glued),
            glued.decided_by,
            ids(&joined),
            joined.decided_by
        ),
        (
            vec![2],
            Decision::EpisodeTitle,
            vec![1],
            Decision::EpisodeTitle
        ),
        "{glued:?} {joined:?}"
    );
}

/// D268: XEM's scene numbering breaks a tie only by confirming the
/// display ordering's reading, and never over one the user chose.
#[test]
fn scene_numbering_confirms_the_default_only() {
    let scene = |entries: Vec<Entry>| OrderingData {
        provider: "scene".to_owned(),
        ..ordering(30, "scene", false, entries)
    };
    let title = "Possible.Agents.S01E02.720p.HDTV.x264-GRP";
    // The aired order (shown, not chosen) reads 2, the DVD order 3.
    let mut confirming = two_parter(false);
    confirming
        .orderings
        .push(scene(vec![entry(1, 1, 1), entry(2, 1, 2), entry(3, 1, 3)]));
    let settled = matched(title, &confirming);
    assert_eq!(
        (ids(&settled), settled.decided_by, settled.is_ambiguous()),
        (vec![2], Decision::SceneNumbering, false),
        "{settled:?}"
    );
    let mut against = two_parter(false);
    against
        .orderings
        .push(scene(vec![entry(1, 1, 1), entry(3, 1, 2)]));
    let held = matched(title, &against);
    assert_eq!(
        (ids(&held), held.decided_by, held.is_ambiguous()),
        (vec![2], Decision::DisplayOrdering, true),
        "against the display, XEM decides nothing: {held:?}"
    );
    let mut chosen = two_parter(true);
    chosen
        .orderings
        .push(scene(vec![entry(1, 1, 1), entry(2, 1, 2), entry(3, 1, 3)]));
    let picked = matched(title, &chosen);
    assert_eq!(
        (ids(&picked), picked.decided_by),
        (vec![3], Decision::ChosenOrdering),
        "the user's choice stands: {picked:?}"
    );
}
