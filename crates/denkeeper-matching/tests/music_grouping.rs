//! Lidarr's `TrackGroupingServiceFixture` (GPLv3, Copyright Team Lidarr),
//! with NBuilder's generated titles written out (`Title1`, `Title2`...)
//! and a seeded generator for its random various artists' names.

#![allow(clippy::unwrap_used)]

use denkeeper_matching::music_distance::{FileTrackInfo, LocalTrack};
use denkeeper_matching::music_grouping::{
    group_tracks, is_various_artists, looks_like_single_release,
};

fn given_tracks(root: &str, artist: &str, album: &str, count: usize) -> Vec<LocalTrack> {
    (1..=count)
        .map(|index| LocalTrack {
            path: format!("{root}/Title{index}"),
            info: FileTrackInfo {
                artist_title: Some(artist.to_owned()),
                album_title: Some(album.to_owned()),
                ..FileTrackInfo::default()
            },
            ..LocalTrack::default()
        })
        .collect()
}

fn given_tracks_with_no_tags(root: &str, count: usize) -> Vec<LocalTrack> {
    (0..count)
        .map(|index| LocalTrack {
            path: format!("{root}/{index}.mp3"),
            ..LocalTrack::default()
        })
        .collect()
}

/// NBuilder's `RandomValueNamerShortStrings`: 1 to 99 characters of
/// `a`-`y`, `A`-`Y`, `0`-`7` (its bounds are exclusive), from a
/// xorshift generator seeded per repeat.
struct Random(u64);

impl Random {
    fn next(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below
    }

    fn text(&mut self) -> String {
        let allowed: Vec<char> = ('a'..='y').chain('A'..='Y').chain('0'..='8').collect();
        let length = 1 + self.next(99);
        (0..length)
            .map(|_| allowed[usize::try_from(self.next(allowed.len() as u64 - 1)).unwrap()])
            .collect()
    }
}

fn given_va_tracks(random: &mut Random, count: usize) -> Vec<LocalTrack> {
    (0..count)
        .map(|_| LocalTrack {
            path: format!("/music/incoming/{}", random.text()),
            info: FileTrackInfo {
                artist_title: Some(random.text()),
                album_title: Some("album".to_owned()),
                ..FileTrackInfo::default()
            },
            ..LocalTrack::default()
        })
        .collect()
}

/// Upstream repeats its random cases 100 times.
fn repeated(case: impl Fn(&mut Random)) {
    for seed in 1..=100 {
        case(&mut Random(0x9E37_79B9_7F4A_7C15 ^ seed));
    }
}

fn sizes(groups: &[Vec<LocalTrack>]) -> Vec<usize> {
    groups.iter().map(Vec::len).collect()
}

#[test]
fn single_artist_is_not_various_artists() {
    for count in [1, 2, 10] {
        let tracks = given_tracks("/music/incoming", "artist", "album", count);
        assert!(
            !is_various_artists(&tracks),
            "{count} tracks by one artist are not various artists"
        );
    }
}

#[test]
fn all_different_artists_is_various_artists() {
    repeated(|random| {
        let tracks = given_va_tracks(random, 10);
        assert!(
            is_various_artists(&tracks),
            "ten tracks by ten artists are various artists"
        );
    });
}

#[test]
fn two_artists_is_not_various_artists() {
    let mut tracks = given_tracks("/music/incoming", "artist1", "album", 10);
    tracks.extend(given_tracks("/music/incoming", "artist2", "album", 10));
    assert!(
        !is_various_artists(&tracks),
        "two artists are not various artists"
    );
}

#[test]
fn mostly_different_artists_is_various_artists() {
    repeated(|random| {
        let mut tracks = given_va_tracks(random, 10);
        tracks.extend(given_tracks("/music/incoming", "single_artist", "album", 2));
        assert!(
            is_various_artists(&tracks),
            "a few tracks by one artist among many artists is still various artists"
        );
    });
}

#[test]
fn va_artist_title_is_various_artists() {
    for artist in ["", "Various Artists", "Various", "VA", "Unknown"] {
        let tracks = given_tracks("/music/incoming", artist, "album", 10);
        assert!(is_various_artists(&tracks), "{artist}");
    }
}

#[test]
fn va_in_artist_name_is_not_various_artists() {
    for artist in ["Va?!", "Va Va Voom", "V.A. Jr.", "Ca Va"] {
        let tracks = given_tracks("/music/incoming", artist, "album", 10);
        assert!(!is_various_artists(&tracks), "{artist}");
    }
}

#[test]
fn should_group_single_artist_album() {
    for count in [1, 2, 10] {
        let tracks = given_tracks("/music/incoming", "artist", "album", count);
        assert!(
            !is_various_artists(&tracks),
            "{count} tracks by one artist are not various artists"
        );
        assert!(
            looks_like_single_release(&tracks),
            "{count} tracks of one album are one release"
        );
        assert_eq!(sizes(&group_tracks(tracks)), [count]);
    }
}

#[test]
fn should_group_multi_disc_release() {
    for media in ["cd", "disc", "disk"] {
        let mut tracks = given_tracks(
            &format!("/music/incoming/artist - album/{media} 1"),
            "artist",
            "album",
            10,
        );
        tracks.extend(given_tracks(
            &format!("/music/incoming/artist - album/{media} 2"),
            "artist",
            "album",
            5,
        ));
        assert!(
            !is_various_artists(&tracks),
            "an album split into {media} folders is not various artists"
        );
        assert!(
            looks_like_single_release(&tracks),
            "an album split into {media} folders is one release"
        );
        assert_eq!(sizes(&group_tracks(tracks)), [15], "{media}");
    }
}

#[test]
fn should_not_group_two_different_albums_by_same_artist() {
    let mut tracks = given_tracks("/music/incoming/artist - album1", "artist", "album1", 10);
    tracks.extend(given_tracks(
        "/music/incoming/artist - album2",
        "artist",
        "album2",
        5,
    ));
    assert!(
        !is_various_artists(&tracks),
        "two albums by one artist are not various artists"
    );
    assert!(
        !looks_like_single_release(&tracks),
        "two albums by one artist are two releases"
    );
    assert_eq!(sizes(&group_tracks(tracks)), [10, 5]);
}

#[test]
fn should_group_albums_with_typos() {
    let mut tracks = given_tracks(
        "/music/incoming/artist - album",
        "artist",
        "Rastaman Vibration (Remastered)",
        10,
    );
    tracks.extend(given_tracks(
        "/music/incoming/artist - album",
        "artist",
        "Rastaman Vibration (Remastered",
        5,
    ));
    assert!(
        !is_various_artists(&tracks),
        "an album with a typo in some tags is not various artists"
    );
    assert!(
        looks_like_single_release(&tracks),
        "an album with a typo in some tags is still one release"
    );
    assert_eq!(sizes(&group_tracks(tracks)), [15]);
}

#[test]
fn should_not_group_two_different_tracks_in_same_directory() {
    let mut tracks = given_tracks("/music/incoming", "artist", "album1", 1);
    tracks.extend(given_tracks("/music/incoming", "artist", "album2", 1));
    assert!(
        !is_various_artists(&tracks),
        "two single tracks by one artist are not various artists"
    );
    assert!(
        !looks_like_single_release(&tracks),
        "two single tracks from different albums are two releases"
    );
    assert_eq!(sizes(&group_tracks(tracks)), [1, 1]);
}

#[test]
fn should_separate_two_albums_in_same_directory() {
    let mut tracks = given_tracks("/music/incoming/artist discog", "artist", "album1", 10);
    tracks.extend(given_tracks(
        "/music/incoming/artist disog",
        "artist",
        "album2",
        5,
    ));
    assert!(
        !is_various_artists(&tracks),
        "two albums by one artist in one folder are not various artists"
    );
    assert!(
        !looks_like_single_release(&tracks),
        "two albums in one folder are two releases"
    );
    assert_eq!(sizes(&group_tracks(tracks)), [10, 5]);
}

#[test]
fn should_separate_many_albums_in_same_directory() {
    let mut tracks = Vec::new();
    for index in 0..100 {
        tracks.extend(given_tracks(
            "/music",
            &format!("artist{index}"),
            &format!("album{index}"),
            10,
        ));
    }
    assert!(
        !looks_like_single_release(&tracks),
        "a hundred albums in one folder are not one release"
    );
    let groups = group_tracks(tracks);
    assert_eq!(groups.len(), 100);
    assert!(
        groups.iter().all(|group| group.len() == 10),
        "every album keeps its ten tracks"
    );
}

#[test]
fn should_separate_two_albums_by_different_artists_in_same_directory() {
    let mut tracks = given_tracks("/music/incoming", "artist1", "album1", 10);
    tracks.extend(given_tracks("/music/incoming", "artist2", "album2", 5));
    assert!(
        !is_various_artists(&tracks),
        "two artists are not various artists"
    );
    assert!(
        !looks_like_single_release(&tracks),
        "two artists' albums in one folder are two releases"
    );
    assert_eq!(sizes(&group_tracks(tracks)), [10, 5]);
}

#[test]
fn should_group_va_release() {
    repeated(|random| {
        let tracks = given_va_tracks(random, 10);
        assert!(
            is_various_artists(&tracks),
            "ten tracks by ten artists are various artists"
        );
        assert!(
            looks_like_single_release(&tracks),
            "a various artists album is one release"
        );
        assert_eq!(sizes(&group_tracks(tracks)), [10]);
    });
}

#[test]
fn should_not_group_two_albums_by_different_artists_with_same_title() {
    let mut tracks = given_tracks("/music/incoming/album", "artist1", "album", 10);
    tracks.extend(given_tracks("/music/incoming/album", "artist2", "album", 5));
    assert!(
        !is_various_artists(&tracks),
        "two artists with one album title are not various artists"
    );
    assert!(
        !looks_like_single_release(&tracks),
        "two artists' albums of one title are two releases"
    );
    assert_eq!(sizes(&group_tracks(tracks)), [10, 5]);
}

#[test]
fn should_not_fail_if_all_tags_null() {
    let tracks = given_tracks_with_no_tags("/music/incoming/album", 10);
    assert!(
        !is_various_artists(&tracks),
        "untagged tracks are not various artists"
    );
    assert!(
        looks_like_single_release(&tracks),
        "untagged tracks in one folder are one release"
    );
    assert_eq!(sizes(&group_tracks(tracks)), [10]);
}

#[test]
fn should_not_fail_if_some_tags_null() {
    let mut tracks = given_tracks("/music/incoming/album", "artist1", "album", 10);
    tracks.extend(given_tracks_with_no_tags("/music/incoming/album", 2));
    assert!(
        !is_various_artists(&tracks),
        "a few untagged tracks are not various artists"
    );
    assert!(
        looks_like_single_release(&tracks),
        "a few untagged tracks join the tagged album"
    );
    assert_eq!(sizes(&group_tracks(tracks)), [12]);
}

#[test]
fn should_cope_with_one_album_in_subfolder_of_another() {
    let mut tracks = given_tracks("/music/incoming/album", "artist1", "album", 10);
    tracks.extend(given_tracks(
        "/music/incoming/album/anotheralbum",
        "artist2",
        "album2",
        10,
    ));
    assert!(
        !is_various_artists(&tracks),
        "an album nested in another's folder is not various artists"
    );
    assert!(
        !looks_like_single_release(&tracks),
        "an album nested in another's folder is a release of its own"
    );
    assert_eq!(sizes(&group_tracks(tracks)), [10, 10]);
}

#[test]
fn multi_disc_folders_are_found_as_upstreams_pattern() {
    // Not upstream's: the hand-written `^(?<root>.*marker[\W_]*)\d`.
    let tracks = |folders: &[&str]| -> Vec<LocalTrack> {
        folders
            .iter()
            .flat_map(|folder| given_tracks(folder, "artist", "album", 2))
            .collect()
    };
    let groups = group_tracks(tracks(&["/in/x CD_1", "/in/x CD_2", "/in/x CD_3"]));
    assert_eq!(sizes(&groups), [6]);
}
