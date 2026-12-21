//! Lidarr's `AggregateFilenameInfoFixture` (GPLv3, Copyright Team
//! Lidarr), its generated cases written out as loops.

#![allow(clippy::unwrap_used)]

use denkeeper_matching::music_distance::{FileTrackInfo, LocalTrack};
use denkeeper_matching::music_filename::aggregate_filename_info;

fn given_tracks(files: &[String]) -> Vec<LocalTrack> {
    files
        .iter()
        .map(|file| LocalTrack {
            path: format!("/incoming/{file}"),
            info: FileTrackInfo {
                track_numbers: vec![0],
                ..FileTrackInfo::default()
            },
            ..LocalTrack::default()
        })
        .collect()
}

fn verify(track: &LocalTrack, artist: &str, title: &str, number: i32, disc: i32) {
    let file = &track.path;
    assert_eq!(track.info.artist_title.as_deref(), Some(artist), "{file}");
    assert_eq!(track.info.title.as_deref(), Some(title), "{file}");
    assert_eq!(track.info.track_numbers[0], number, "{file}");
    assert_eq!(track.info.disc_number, disc, "{file}");
}

#[test]
fn should_aggregate_filenames_example() {
    let mut tracks = given_tracks(&[
        "Adele - 19 - 101 - Daydreamer.mp3".to_owned(),
        "Adele - 19 - 102 - Best for Last.mp3".to_owned(),
        "Adele - 19 - 103 - Chasing Pavements.mp3".to_owned(),
        "Adele - 19 - 203 - That's It, I Quit, I'm Moving On.mp3".to_owned(),
    ]);
    aggregate_filename_info(&mut tracks);
    verify(&tracks[0], "Adele", "Daydreamer", 1, 1);
    verify(&tracks[1], "Adele", "Best for Last", 2, 1);
    verify(&tracks[2], "Adele", "Chasing Pavements", 3, 1);
    verify(
        &tracks[3],
        "Adele",
        "That's It, I Quit, I'm Moving On",
        3,
        2,
    );
}

const TOKENS: [&[&str]; 18] = [
    &["trackNum2", "artist", "title", "tag"],
    &["trackNum3", "artist", "title", "tag"],
    &["trackNum2", "artist", "tag", "title"],
    &["trackNum3", "artist", "tag", "title"],
    &["trackNum2", "artist", "title"],
    &["trackNum3", "artist", "title"],
    &["artist", "tag", "trackNum2", "title"],
    &["artist", "tag", "trackNum3", "title"],
    &["artist", "trackNum2", "title", "tag"],
    &["artist", "trackNum3", "title", "tag"],
    &["artist", "trackNum2", "title"],
    &["artist", "trackNum3", "title"],
    &["artist", "title", "tag"],
    &["artist", "tag", "title"],
    &["artist", "title"],
    &["trackNum2", "title"],
    &["trackNum3", "title"],
    &["title"],
];

const SEPARATORS: [(&str, &str); 3] = [(" - ", " "), ("_", " "), ("-", "_")];

/// Upstream's `otherCases`: tokens its file namer doesn't know, so the
/// names hold only the title.
const OTHER_CASES: [&[&str]; 2] = [&["track2", "title"], &["track3", "title"]];

fn given_filenames(fields: &[&str], separator: &str, whitespace: &str) -> Vec<String> {
    (1..=3)
        .map(|index: u32| {
            let components: Vec<String> = fields
                .iter()
                .filter_map(|field| match *field {
                    "artist" => Some("artist name".replace(' ', whitespace)),
                    "tag" => Some("tag string ignore".replace(' ', whitespace)),
                    "title" => Some(
                        format!(
                            "{} track title {index}",
                            char::from_u32(96 + index).unwrap()
                        )
                        .replace(' ', whitespace),
                    ),
                    "trackNum2" => Some(format!("{index:02}")),
                    "trackNum3" => Some(format!("{:03}", 100 + index)),
                    _ => None,
                })
                .collect();
            format!("{}.mp3", components.join(separator))
        })
        .collect()
}

fn verify_auto(tracks: &[LocalTrack], tokens: &[&str], whitespace: &str, case: &str) {
    for (index, track) in (1..).zip(tracks) {
        let info = &track.info;
        if tokens.contains(&"artist") {
            assert_eq!(
                info.artist_title.as_deref(),
                Some("artist name".replace(' ', whitespace).as_str()),
                "{case}"
            );
        }
        if tokens.contains(&"title") {
            let title = format!(
                "{} track title {index}",
                char::from_u32(96 + index).unwrap()
            )
            .replace(' ', whitespace);
            assert_eq!(info.title.as_deref(), Some(title.as_str()), "{case}");
        }
        if tokens.contains(&"trackNum2") || tokens.contains(&"trackNum3") {
            assert_eq!(
                info.track_numbers[0],
                i32::try_from(index).unwrap(),
                "{case}"
            );
        }
        let disc = i32::from(tokens.contains(&"trackNum3"));
        assert_eq!(info.disc_number, disc, "{case}");
    }
}

#[test]
fn should_aggregate_filenames_auto() {
    let mut cases: Vec<(&[&str], &str, &str)> = Vec::new();
    for tokens in TOKENS {
        for (separator, whitespace) in SEPARATORS {
            cases.push((tokens, separator, whitespace));
        }
    }
    for tokens in OTHER_CASES {
        cases.push((tokens, " ", " "));
    }
    assert_eq!(cases.len(), 56);
    for (number, (tokens, separator, whitespace)) in (1..).zip(cases) {
        let case = format!("should_aggregate_filenames_auto_{number}");
        let mut tracks = given_tracks(&given_filenames(tokens, separator, whitespace));
        aggregate_filename_info(&mut tracks);
        verify_auto(&tracks, tokens, whitespace, &case);
    }
}
