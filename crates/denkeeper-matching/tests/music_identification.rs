//! Lidarr's identification fixtures (`MunkresFixture`, `DistanceFixture`,
//! `TrackDistanceFixture`, `AlbumDistanceFixture`, `TrackMappingFixture`),
//! ported from Lidarr (GPLv3, Copyright Team Lidarr). Upstream builds its
//! tracks and releases with NBuilder; the values it would give (titles
//! `Title1`, numbers and media counting from 1, today's dates) are
//! written out here. `DistanceFixture`'s made-up penalty names are real
//! ones here.

#![allow(clippy::unwrap_used, clippy::float_cmp)]

use chrono::{Datelike, NaiveDate};
use denkeeper_matching::munkres::munkres_cost;
use denkeeper_matching::music_distance::{
    Candidate, CandidateRelease, CandidateTrack, Distance, FileTrackInfo, LocalTrack, Penalty,
    TrackMapping, album_release_distance, best_release, map_release_tracks, total_track_number,
    track_distance,
};
use denkeeper_parser::music_title_parser::clean_track_title;

fn cost(rows: &[&[f64]]) -> f64 {
    munkres_cost(&rows.iter().map(|row| row.to_vec()).collect::<Vec<_>>())
}

#[test]
fn munkres_finds_the_cheapest_assignment() {
    assert_eq!(cost(&[&[1., 2., 3.], &[2., 4., 6.], &[3., 6., 9.]]), 10.0);
    assert_eq!(
        cost(&[
            &[400., 150., 400.],
            &[400., 450., 600.],
            &[300., 225., 300.]
        ]),
        850.0
    );
    assert_eq!(cost(&[&[10., 10., 8.], &[9., 8., 1.], &[9., 7., 4.]]), 18.0);
    assert_eq!(cost(&[&[5., 9., 1.], &[10., 3., 2.], &[8., 7., 4.]]), 12.0);
    assert_eq!(
        cost(&[
            &[12., 26., 17., 0., 0.],
            &[49., 43., 36., 10., 5.],
            &[97., 9., 66., 34., 0.],
            &[52., 42., 19., 36., 0.],
            &[15., 93., 55., 80., 0.],
        ]),
        48.0
    );
    assert_eq!(
        cost(&[
            &[12., 9., 27., 10., 23.],
            &[7., 13., 13., 30., 19.],
            &[25., 18., 26., 11., 26.],
            &[9., 28., 26., 23., 13.],
            &[16., 16., 24., 6., 9.],
        ]),
        51.0
    );
    assert_eq!(
        cost(&[
            &[37., 34., 29., 26., 19., 8., 9., 23., 19., 29.],
            &[9., 28., 20., 8., 18., 20., 14., 33., 23., 14.],
            &[15., 26., 12., 28., 6., 17., 9., 13., 21., 7.],
            &[2., 8., 38., 36., 39., 5., 36., 2., 38., 27.],
            &[30., 3., 33., 16., 21., 39., 7., 23., 28., 36.],
            &[7., 5., 19., 22., 36., 36., 24., 19., 30., 2.],
            &[34., 20., 13., 36., 12., 33., 9., 10., 23., 5.],
            &[7., 37., 22., 39., 33., 39., 10., 3., 13., 26.],
            &[21., 25., 23., 39., 31., 37., 32., 33., 38., 1.],
            &[17., 34., 40., 10., 29., 37., 40., 3., 25., 3.],
        ]),
        66.0
    );
    assert_eq!(
        cost(&[
            &[
                5., 4., 3., 9., 8., 9., 3., 5., 6., 9., 4., 10., 3., 5., 6., 6., 1., 8., 10., 2.
            ],
            &[
                10., 9., 9., 2., 8., 3., 9., 9., 10., 1., 7., 10., 8., 4., 2., 1., 4., 8., 4., 8.
            ],
            &[
                10., 4., 4., 3., 1., 3., 5., 10., 6., 8., 6., 8., 4., 10., 7., 2., 4., 5., 1., 8.
            ],
            &[
                2., 1., 4., 2., 3., 9., 3., 4., 7., 3., 4., 1., 3., 2., 9., 8., 6., 5., 7., 8.
            ],
            &[
                3., 4., 4., 1., 4., 10., 1., 2., 6., 4., 5., 10., 2., 2., 3., 9., 10., 9., 9., 10.
            ],
            &[
                1., 10., 1., 8., 1., 3., 1., 7., 1., 1., 2., 1., 2., 6., 3., 3., 4., 4., 8., 6.
            ],
            &[
                1., 8., 7., 10., 10., 3., 4., 6., 1., 6., 6., 4., 9., 6., 9., 6., 4., 5., 4., 7.
            ],
            &[
                8., 10., 3., 9., 4., 9., 3., 3., 4., 6., 4., 2., 6., 7., 7., 4., 4., 3., 4., 7.
            ],
            &[
                1., 3., 8., 2., 6., 9., 2., 7., 4., 8., 10., 8., 10., 5., 1., 3., 10., 10., 2., 9.
            ],
            &[
                2., 4., 1., 9., 2., 9., 7., 8., 2., 1., 4., 10., 5., 2., 7., 6., 5., 7., 2., 6.
            ],
            &[
                4., 5., 1., 4., 2., 3., 3., 4., 1., 8., 8., 2., 6., 9., 5., 9., 6., 3., 9., 3.
            ],
            &[
                3., 1., 1., 8., 6., 8., 8., 7., 9., 3., 2., 1., 8., 2., 4., 7., 3., 1., 2., 4.
            ],
            &[
                5., 9., 8., 6., 10., 4., 10., 3., 4., 10., 10., 10., 1., 7., 8., 8., 7., 7., 8., 8.
            ],
            &[
                1., 4., 6., 1., 6., 1., 2., 10., 5., 10., 2., 6., 2., 4., 5., 5., 3., 5., 1., 5.
            ],
            &[
                5., 6., 9., 10., 6., 6., 10., 6., 4., 1., 5., 3., 9., 5., 2., 10., 9., 9., 5., 1.
            ],
            &[
                10., 9., 4., 6., 9., 5., 3., 7., 10., 1., 6., 8., 1., 1., 10., 9., 5., 7., 7., 5.
            ],
            &[
                2., 6., 6., 6., 6., 2., 9., 4., 7., 5., 3., 2., 10., 3., 4., 5., 10., 9., 1., 7.
            ],
            &[
                5., 2., 4., 9., 8., 4., 8., 2., 4., 1., 3., 7., 6., 8., 1., 6., 8., 8., 10., 10.
            ],
            &[
                9., 6., 3., 1., 8., 5., 7., 8., 7., 2., 1., 8., 2., 8., 3., 7., 4., 8., 7., 7.
            ],
            &[
                8., 4., 4., 9., 7., 10., 6., 2., 1., 5., 8., 5., 1., 1., 1., 9., 1., 3., 5., 3.
            ],
        ]),
        22.0
    );
    assert_eq!(
        cost(&[
            &[400., 150., 400., 1.],
            &[400., 450., 600., 2.],
            &[300., 225., 300., 3.]
        ]),
        452.0
    );
    assert_eq!(
        cost(&[&[10., 10., 8., 11.], &[9., 8., 1., 1.], &[9., 7., 4., 10.]]),
        15.0
    );
    assert_eq!(
        cost(&[
            &[34., 26., 17., 12.],
            &[43., 43., 36., 10.],
            &[97., 47., 66., 34.],
            &[52., 42., 19., 36.],
            &[15., 93., 55., 80.],
        ]),
        70.0
    );
}

fn values(distance: &Distance, penalty: Penalty) -> Vec<f64> {
    distance
        .penalties()
        .iter()
        .find(|(known, _)| *known == penalty)
        .map(|(_, values)| values.clone())
        .unwrap_or_default()
}

#[test]
fn distance_penalties_add_as_lidarrs() {
    let mut distance = Distance::new();
    distance.add(Penalty::Album, 1.0);
    assert_eq!(values(&distance, Penalty::Album), [1.0]);

    let options = ["abc", "def", "ghi"];
    let mut distance = Distance::new();
    distance.add_equality(Penalty::Label, &"ghi", &options);
    distance.add_equality(Penalty::Label, &"xyz", &options);
    distance.add_equality(Penalty::Label, &"abc", &options);
    assert_eq!(values(&distance, Penalty::Label), [0.0, 1.0, 0.0]);

    let mut distance = Distance::new();
    distance.add_bool(Penalty::AlbumId, true);
    distance.add_bool(Penalty::AlbumId, false);
    assert_eq!(values(&distance, Penalty::AlbumId), [1.0, 0.0]);

    let mut distance = Distance::new();
    distance.add_number(Penalty::MediaCount, 1, 1);
    distance.add_number(Penalty::MediaCount, 1, 2);
    distance.add_number(Penalty::MediaCount, 2, 1);
    distance.add_number(Penalty::MediaCount, -1, 2);
    assert_eq!(
        values(&distance, Penalty::MediaCount),
        [0.0, 1.0, 1.0, 1.0, 1.0, 1.0]
    );

    let mut distance = Distance::new();
    distance.add_priority(Penalty::Country, &"abc", &["abc"]);
    distance.add_priority(Penalty::Country, &"def", &["abc", "def"]);
    distance.add_priority(Penalty::Country, &"xyz", &["abc", "def"]);
    assert_eq!(values(&distance, Penalty::Country), [0.0, 0.5, 1.0]);

    let mut distance = Distance::new();
    distance.add_priority_any(Penalty::Country, &["abc"], &["abc"]);
    distance.add_priority_any(Penalty::Country, &["def"], &["abc"]);
    distance.add_priority_any(Penalty::Country, &["abc", "xyz"], &["abc"]);
    distance.add_priority_any(Penalty::Country, &["def", "xyz"], &["abc", "def"]);
    assert_eq!(values(&distance, Penalty::Country), [0.0, 1.0, 0.0, 0.5]);

    let mut distance = Distance::new();
    distance.add_ratio(Penalty::Year, 25.0, 100.0);
    distance.add_ratio(Penalty::Year, 10.0, 5.0);
    distance.add_ratio(Penalty::Year, -5.0, 5.0);
    distance.add_ratio(Penalty::Year, 5.0, 0.0);
    assert_eq!(values(&distance, Penalty::Year), [0.25, 1.0, 0.0, 0.0]);

    let mut distance = Distance::new();
    distance.add_string(Penalty::Album, "abcd", "bcde");
    assert_eq!(values(&distance, Penalty::Album), [0.5]);
    let mut distance = Distance::new();
    distance.add_string(Penalty::Album, "", "bcd");
    assert_eq!(values(&distance, Penalty::Album), [1.0]);
    let mut distance = Distance::new();
    distance.add_string(Penalty::Album, "", "");
    assert_eq!(values(&distance, Penalty::Album), [0.0]);

    // test_add_string_null_handling: a missing value is a blank one.
    let mut distance = Distance::new();
    distance.add_string(Penalty::Album, "", "target");
    distance.add_string(Penalty::Artist, "value", "");
    distance.add_string(Penalty::Label, "", "");
    assert_eq!(
        distance.penalties(),
        [
            (Penalty::Album, vec![1.0]),
            (Penalty::Artist, vec![1.0]),
            (Penalty::Label, vec![0.0]),
        ]
    );
    assert_eq!(distance.reasons(), "[album, artist]");
}

#[test]
fn distances_weigh_as_beets() {
    let mut distance = Distance::new();
    distance.add(Penalty::Album, 0.5);
    distance.add(Penalty::MediaCount, 0.25);
    distance.add(Penalty::MediaCount, 0.75);
    assert_eq!(distance.normalized_distance(), 0.5);

    let mut distance = Distance::new();
    distance.add(Penalty::Album, 0.5);
    distance.add(Penalty::MediaCount, 0.0);
    distance.add(Penalty::MediaCount, 0.0);
    assert_eq!(distance.max_distance(), 5.0);

    let mut distance = Distance::new();
    distance.add(Penalty::Album, 0.5);
    distance.add(Penalty::MediaCount, 0.25);
    distance.add(Penalty::MediaCount, 0.5);
    assert_eq!(distance.raw_distance(), 2.25);
    assert_eq!(Distance::new().normalized_distance(), 0.0);
}

/// NBuilder's tracks: `Title{n}`, numbered and on medium `n` from 1,
/// lasting `n` milliseconds, recording `ForeignRecordingId{n}`.
fn given_tracks(count: i32) -> Vec<CandidateTrack> {
    (1..=count)
        .map(|n| CandidateTrack {
            title: format!("Title{n}"),
            duration: i64::from(n),
            absolute_track_number: n,
            medium_number: n,
            foreign_recording_id: format!("ForeignRecordingId{n}"),
            old_foreign_recording_ids: Vec::new(),
            artist_name: "artist".to_owned(),
        })
        .collect()
}

fn today() -> NaiveDate {
    chrono::Utc::now().date_naive()
}

/// NBuilder's release of `tracks`, with `media` media and the
/// countries given.
fn given_release(
    title: &str,
    tracks: &[CandidateTrack],
    media: usize,
    countries: &[&str],
) -> CandidateRelease {
    CandidateRelease {
        foreign_release_id: "ForeignReleaseId1".to_owned(),
        old_foreign_release_ids: Vec::new(),
        title: title.to_owned(),
        disambiguation: "Disambiguation1".to_owned(),
        release_date: Some(today()),
        media_formats: (1..=media).map(|n| format!("Format{n}")).collect(),
        countries: countries.iter().map(|&name| name.to_owned()).collect(),
        labels: vec!["label".to_owned()],
        album_title: title.to_owned(),
        album_release_date: Some(today()),
        album_artist_foreign_id: "ForeignArtistId1".to_owned(),
        album_artist_name: "artist".to_owned(),
        tracks: tracks.to_vec(),
    }
}

fn given_local(track: &CandidateTrack, release: &CandidateRelease) -> LocalTrack {
    LocalTrack {
        info: FileTrackInfo {
            title: Some(track.title.clone()),
            clean_title: Some(clean_track_title(&track.title)),
            artist_title: Some(track.artist_name.clone()),
            album_title: Some(release.title.clone()),
            track_numbers: vec![track.absolute_track_number],
            disc_number: track.medium_number,
            disc_count: i32::try_from(release.media_formats.len()).unwrap(),
            country: Some("United States".to_owned()),
            year: u32::try_from(release.album_release_date.map_or(0, |date| date.year())).unwrap(),
            label: release.labels.first().cloned(),
            disambiguation: Some(release.disambiguation.clone()),
            album_mb_id: None,
            release_mb_id: Some(release.foreign_release_id.clone()),
            recording_mb_id: Some(track.foreign_recording_id.clone()),
            duration: 0.0,
        },
        path: String::new(),
        acoust_id_results: None,
    }
}

#[test]
fn track_distances_are_lidarrs() {
    let track = CandidateTrack {
        title: "one".to_owned(),
        ..given_tracks(1).remove(0)
    };
    let release = given_release("album", std::slice::from_ref(&track), 1, &[]);
    let local = given_local(&track, &release);
    let distance =
        |local: &LocalTrack| track_distance(local, &track, 1, true).normalized_distance();
    assert!(distance(&local) == 0.0, "identical tracks");

    let mut featured = local.clone();
    featured.info.clean_title = Some(clean_track_title("one (feat. two)"));
    assert!(
        distance(&featured) == 0.0,
        "feat. removed from the file's title"
    );

    let mut other = local.clone();
    other.info.clean_title = Some("foo".to_owned());
    assert!(distance(&other) > 0.0, "a different title");

    let mut other = local.clone();
    other.info.artist_title = Some("foo".to_owned());
    assert!(distance(&other) > 0.0, "a different artist");

    let mut various = local;
    various.info.artist_title = Some("Various Artists".to_owned());
    assert!(distance(&various) == 0.0, "various artists tolerated");
}

/// `AlbumDistanceFixture`'s tracks: all on medium 1.
fn album_tracks(count: i32) -> Vec<CandidateTrack> {
    given_tracks(count)
        .into_iter()
        .map(|track| CandidateTrack {
            medium_number: 1,
            ..track
        })
        .collect()
}

fn album_release(tracks: &[CandidateTrack]) -> CandidateRelease {
    let media = tracks
        .iter()
        .map(|track| track.medium_number)
        .max()
        .unwrap();
    given_release(
        "album",
        tracks,
        usize::try_from(media).unwrap(),
        &["United States"],
    )
}

/// `AlbumDistanceFixture.GivenMapping`: the files and tracks paired in
/// order.
fn given_mapping(files: &[LocalTrack], tracks: &[CandidateTrack]) -> TrackMapping {
    let mapping: Vec<_> = files
        .iter()
        .zip(tracks)
        .enumerate()
        .map(|(index, (file, track))| {
            (
                index,
                index,
                track_distance(file, track, total_track_number(track, tracks), false),
            )
        })
        .collect();
    TrackMapping {
        local_extra: (mapping.len()..files.len()).collect(),
        mb_extra: (mapping.len()..tracks.len()).collect(),
        mapping,
    }
}

fn album_distance(files: &[LocalTrack], release: &CandidateRelease, mapping: &TrackMapping) -> f64 {
    album_release_distance(files, release, mapping, today().year()).normalized_distance()
}

fn locals(tracks: &[CandidateTrack], release: &CandidateRelease) -> Vec<LocalTrack> {
    tracks
        .iter()
        .map(|track| given_local(track, release))
        .collect()
}

#[test]
fn album_distances_are_lidarrs() {
    let tracks = album_tracks(3);
    let release = album_release(&tracks);
    let files = locals(&tracks, &release);
    assert_eq!(
        album_distance(&files, &release, &given_mapping(&files, &tracks)),
        0.0,
        "identical"
    );

    // Incomplete: the second file gone; upstream's mapping pairs in order.
    let mut incomplete = files.clone();
    incomplete.remove(1);
    let mapping = given_mapping(&incomplete, &tracks);
    let distance = album_distance(&incomplete, &release, &mapping);
    assert!(distance > 0.0 && distance < 0.2, "{distance}");

    let mut other = release.clone();
    other.album_artist_name = "different artist".to_owned();
    assert!(
        album_distance(&files, &other, &given_mapping(&files, &tracks)) > 0.0,
        "a different album artist adds distance"
    );

    let mut various = release.clone();
    various.album_artist_name = "Various Artists".to_owned();
    various.album_artist_foreign_id = "89ad4ac3-39f7-470e-963a-56509c546377".to_owned();
    assert_eq!(
        album_distance(&files, &various, &given_mapping(&files, &tracks)),
        0.0
    );

    let shuffled: Vec<LocalTrack> = [0, 2, 1].iter().map(|&i| files[i].clone()).collect();
    let distance = album_distance(&shuffled, &release, &given_mapping(&shuffled, &tracks));
    assert!(distance > 0.0 && distance < 0.2, "out of order: {distance}");

    let mut two_media = album_tracks(3);
    two_media[2].absolute_track_number = 1;
    two_media[2].medium_number = 2;
    let release2 = album_release(&two_media);
    let files2 = locals(&two_media, &release2);
    assert_eq!(
        album_distance(&files2, &release2, &given_mapping(&files2, &two_media)),
        0.0
    );

    let mut absolute = files2;
    absolute[2].info.disc_number = 2;
    absolute[2].info.track_numbers = vec![3];
    assert_eq!(
        album_distance(&absolute, &release2, &given_mapping(&absolute, &two_media)),
        0.0,
        "absolute track numbering"
    );

    // test_null_album_year and test_null_release_year.
    for date in [None, NaiveDate::from_ymd_opt(2007, 1, 1), Some(today())] {
        let matches = date.is_none_or(|date| date.year() == today().year());
        let mut no_album_date = release.clone();
        no_album_date.album_release_date = None;
        no_album_date.release_date = date;
        let mut no_release_date = release.clone();
        no_release_date.album_release_date = date;
        no_release_date.release_date = None;
        for candidate in [no_album_date, no_release_date] {
            let distance = album_distance(&files, &candidate, &given_mapping(&files, &tracks));
            assert_eq!(distance == 0.0, matches, "{date:?}: {distance}");
        }
    }
}

/// `TrackMappingFixture`'s files: the tracks as tagged.
fn mapping_files(tracks: &[CandidateTrack]) -> Vec<LocalTrack> {
    let release = given_release("album", tracks, 1, &[]);
    locals(tracks, &release)
}

fn pairs(mapping: &TrackMapping) -> Vec<(usize, usize)> {
    let mut pairs: Vec<_> = mapping
        .mapping
        .iter()
        .map(|(file, track, _)| (*file, *track))
        .collect();
    pairs.sort_unstable();
    pairs
}

#[test]
fn files_map_to_tracks_as_lidarrs() {
    // test_reorder_when_track_numbers_incorrect.
    let tracks = given_tracks(3);
    let mut files = mapping_files(&tracks);
    files[2].info.track_numbers = vec![2];
    files[1].info.track_numbers = vec![3];
    let files: Vec<LocalTrack> = [0, 2, 1].iter().map(|&i| files[i].clone()).collect();
    let mapping = map_release_tracks(&files, &tracks);
    assert_eq!(pairs(&mapping), [(0, 0), (1, 2), (2, 1)]);
    assert!(
        mapping.local_extra.is_empty() && mapping.mb_extra.is_empty(),
        "reordered files map to their tracks with nothing left over: {mapping:?}"
    );

    // test_order_works_with_invalid_track_numbers.
    let mut files = mapping_files(&tracks);
    for file in &mut files {
        file.info.track_numbers = vec![1];
    }
    let mapping = map_release_tracks(&files, &tracks);
    assert_eq!(pairs(&mapping), [(0, 0), (1, 1), (2, 2)]);

    // test_order_works_with_missing_tracks.
    let mut files = mapping_files(&tracks);
    files.remove(1);
    let mapping = map_release_tracks(&files, &tracks);
    assert_eq!(pairs(&mapping), [(0, 0), (1, 2)]);
    assert!(
        mapping.local_extra.is_empty(),
        "every file still maps when a track is missing: {mapping:?}"
    );
    assert_eq!(mapping.mb_extra, [1]);

    // test_order_works_with_extra_tracks.
    let files = mapping_files(&tracks);
    let mut fewer = tracks;
    fewer.remove(1);
    let mapping = map_release_tracks(&files, &fewer);
    assert_eq!(pairs(&mapping), [(0, 0), (2, 1)]);
    assert_eq!(mapping.local_extra, [1]);
    assert!(
        mapping.mb_extra.is_empty(),
        "every track has a file: {mapping:?}"
    );
}

/// Not upstream's: `GetBestRelease` picks the closest candidate, takes a
/// candidate's existing files with the files, and finds nothing without
/// candidates.
#[test]
fn the_closest_candidate_is_the_best_release() {
    let tracks = given_tracks(3);
    let right = given_release("album", &tracks, 1, &["United States"]);
    let files: Vec<LocalTrack> = tracks
        .iter()
        .enumerate()
        .map(|(index, track)| LocalTrack {
            path: format!("/in/{index}.flac"),
            ..given_local(track, &right)
        })
        .collect();
    let wrong = given_release("other", &given_tracks(9), 2, &["Japan"]);
    let candidates = [
        Candidate {
            release: wrong,
            existing: Vec::new(),
        },
        Candidate {
            release: right,
            existing: vec![files[2].clone()],
        },
    ];
    let found = best_release(&files[..2], &candidates, today().year()).unwrap();
    assert_eq!(found.candidate, 1);
    assert_eq!(found.files.len(), 3, "the existing file with the two");
    assert_eq!(found.existing, 1);
    assert_eq!(found.mapping.mapping.len(), 3);
    assert!(
        found.distance.normalized_distance() < 0.1,
        "the closest candidate is near: {}",
        found.distance.normalized_distance()
    );

    assert!(
        best_release(&files, &[], today().year()).is_none(),
        "no candidates give no release"
    );
}
