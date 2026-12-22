//! Discord's embeds for Lidarr's notices (D177): Lidarr's `Discord.cs`
//! (`OnGrab`, `OnReleaseImport`, `OnRename`, `OnArtistAdd`,
//! `OnArtistDelete`, `OnAlbumDelete`, `OnTrackRetag`,
//! `OnDownloadFailure`, `OnImportFailure`), built from a [`Notice`]
//! with an artist.
// Ported from Lidarr's Notifications/Discord/Discord.cs (Copyright (c)
// Team Lidarr, GPLv3).

use serde_json::{Map, Value, json};

use crate::discord::payload;
use crate::discord_messages::{bytes, colors, field, selected};
use crate::events::Event;
use crate::music_messages::{deleted_files_message, message as line};
use crate::notice::{Notice, NoticeAlbum, NoticeArtist, notice_image};

const ICON: &str = "https://raw.githubusercontent.com/lidarr/Lidarr/develop/Logo/256.png";

/// Lidarr's `DiscordGrabFieldType` and `DiscordImportFieldType`: the
/// same numbers up to `Fanart` (9); the grab's go on to `Indexer` (10),
/// `CustomFormats` (11) and `CustomFormatScore` (12).
mod fields {
    pub const OVERVIEW: i64 = 0;
    pub const RATING: i64 = 1;
    pub const GENRES: i64 = 2;
    pub const QUALITY: i64 = 3;
    pub const GROUP: i64 = 4;
    pub const SIZE: i64 = 5;
    pub const LINKS: i64 = 6;
    pub const RELEASE: i64 = 7;
    pub const POSTER: i64 = 8;
    pub const FANART: i64 = 9;
    pub const INDEXER: i64 = 10;
    pub const CUSTOM_FORMATS: i64 = 11;
    pub const CUSTOM_FORMAT_SCORE: i64 = 12;
}

fn author(settings: &Map<String, Value>, instance_name: &str) -> Value {
    let name = settings
        .get("author")
        .and_then(Value::as_str)
        .filter(|author| !author.trim().is_empty())
        .unwrap_or(instance_name);
    json!({"name": name, "icon_url": ICON})
}

/// Lidarr's `GetTitle`: `Artist - Album + Album`, backticks escaped, at
/// most 256 characters.
fn title(artist: &NoticeArtist, albums: &[NoticeAlbum]) -> String {
    let albums: Vec<&str> = albums.iter().map(|album| album.title.as_str()).collect();
    let title = format!("{} - {}", artist.name, albums.join(" + ")).replace('`', "\\`");
    if title.encode_utf16().count() > 256 {
        let cut: String = char::decode_utf16(title.encode_utf16().take(253))
            .filter_map(Result::ok)
            .collect();
        format!("{}...", cut.trim_end_matches('\\'))
    } else {
        title
    }
}

/// Lidarr's `GetLinksString`.
fn links(artist: &NoticeArtist) -> String {
    format!(
        "[MusicBrainz](https://musicbrainz.org/artist/{})",
        artist.foreign_artist_id
    )
}

/// An overview cut at 300 characters, as Lidarr's.
fn overview(text: Option<&str>) -> String {
    let text = text.unwrap_or_default();
    if text.encode_utf16().count() <= 300 {
        return text.to_owned();
    }
    let cut: String = char::decode_utf16(text.encode_utf16().take(300))
        .filter_map(Result::ok)
        .collect();
    format!("{cut}...")
}

/// Lidarr's `Ratings.Value.ToString()`: `8.5`, `0`.
fn rating(value: f64) -> String {
    format!("{value}")
}

/// The embed every album message starts from: author, the artist's
/// MusicBrainz page, title, cover and fanart.
fn album_embed(
    settings: &Map<String, Value>,
    instance_name: &str,
    notice: &Notice,
    artist: &NoticeArtist,
    chosen: &[i64],
) -> Value {
    let mut embed = json!({
        "author": author(settings, instance_name),
        "url": format!("https://musicbrainz.org/artist/{}", artist.foreign_artist_id),
        "title": title(artist, &notice.albums),
        "timestamp": notice.occurred_at.to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
    });
    if chosen.contains(&fields::POSTER) {
        let cover = notice
            .albums
            .first()
            .and_then(|album| notice_image(&album.images, "cover"));
        embed["thumbnail"] = json!({"url": cover});
    }
    if chosen.contains(&fields::FANART) {
        embed["image"] = json!({"url": notice_image(&artist.images, "fanart")});
    }
    embed
}

/// The fields Lidarr's grab and import share, about the first album.
fn album_field(number: i64, album: Option<&NoticeAlbum>, artist: &NoticeArtist) -> Option<Value> {
    match number {
        fields::OVERVIEW => field(
            "Overview",
            overview(album.and_then(|album| album.overview.as_deref())),
            false,
        ),
        fields::RATING => field("Rating", rating(album?.rating?), false),
        fields::GENRES => field(
            "Genres",
            album?
                .genres
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
            false,
        ),
        fields::LINKS => field("Links", links(artist), false),
        _ => None,
    }
}

fn grab(
    settings: &Map<String, Value>,
    notice: &Notice,
    artist: &NoticeArtist,
    instance_name: &str,
) -> Option<Value> {
    let release = notice.release.clone().unwrap_or_default();
    let chosen = selected(settings, "grabFields");
    let mut embed = album_embed(settings, instance_name, notice, artist, &chosen);
    embed["description"] = json!("Album Grabbed");
    embed["color"] = json!(colors::STANDARD);
    let album = notice.albums.first();
    let found: Vec<Value> = chosen
        .iter()
        .filter_map(|number| match *number {
            fields::QUALITY => field("Quality", release.quality.clone(), true),
            fields::GROUP => field(
                "Group",
                release.release_group.clone().unwrap_or_default(),
                false,
            ),
            fields::SIZE => field("Size", bytes(release.size), true),
            fields::RELEASE => field("Release", format!("```{}```", release.title), false),
            fields::CUSTOM_FORMATS => {
                field("Custom Formats", release.custom_formats.join("|"), false)
            }
            fields::CUSTOM_FORMAT_SCORE => field(
                "Custom Format Score",
                release.custom_format_score.to_string(),
                false,
            ),
            fields::INDEXER => field(
                "Indexer",
                release.indexer.clone().unwrap_or_default(),
                false,
            ),
            other => album_field(other, album, artist),
        })
        .collect();
    embed["fields"] = json!(found);
    Some(embed)
}

fn import(
    settings: &Map<String, Value>,
    notice: &Notice,
    artist: &NoticeArtist,
    instance_name: &str,
) -> Option<Value> {
    let chosen = selected(settings, "importFields");
    let mut embed = album_embed(settings, instance_name, notice, artist, &chosen);
    let upgrade = notice.is_upgrade();
    embed["description"] = json!(if upgrade {
        "Album Upgraded"
    } else {
        "Album Imported"
    });
    embed["color"] = json!(if upgrade {
        colors::UPGRADE
    } else {
        colors::SUCCESS
    });
    let album = notice.albums.first();
    let first = notice.files.first();
    let found: Vec<Value> = chosen
        .iter()
        .filter_map(|number| match *number {
            fields::QUALITY => field("Quality", first?.quality.clone(), true),
            fields::GROUP => field(
                "Group",
                first?.release_group.clone().unwrap_or_default(),
                false,
            ),
            fields::SIZE => field(
                "Size",
                bytes(notice.files.iter().map(|file| file.size).sum()),
                true,
            ),
            fields::RELEASE => field(
                "Release",
                first?.scene_name.clone().unwrap_or_default(),
                false,
            ),
            fields::POSTER | fields::FANART => None,
            other => album_field(other, album, artist),
        })
        .collect();
    embed["fields"] = json!(found);
    Some(embed)
}

/// The Discord message for a music `notice`; `None` for events Lidarr's
/// Discord doesn't send.
pub(crate) fn message(
    settings: &Map<String, Value>,
    notice: &Notice,
    artist: &NoticeArtist,
    instance_name: &str,
) -> Option<Value> {
    let failure = |content: &str, title: String, color: i64| {
        let text = line(notice).unwrap_or_default();
        payload(
            settings,
            Some(&format!("{content}: {text}")),
            vec![json!({
                "author": author(settings, instance_name),
                "description": text,
                "title": title,
                "text": text,
                "color": color,
            })],
        )
    };
    Some(match notice.event {
        Event::Grab => payload(
            settings,
            None,
            vec![grab(settings, notice, artist, instance_name)?],
        ),
        Event::ReleaseImport => payload(
            settings,
            None,
            vec![import(settings, notice, artist, instance_name)?],
        ),
        Event::Rename => payload(
            settings,
            Some("Renamed"),
            vec![json!({"title": artist.name})],
        ),
        Event::ArtistAdd => payload(
            settings,
            Some("Artist Added"),
            vec![json!({"title": artist.name, "description": line(notice)?})],
        ),
        Event::ArtistDelete => payload(
            settings,
            Some("Artist Deleted"),
            vec![json!({
                "title": artist.name,
                "description": deleted_files_message("Artist", notice.deleted_files),
            })],
        ),
        Event::AlbumDelete => payload(
            settings,
            Some("Album Deleted"),
            vec![json!({
                "title": notice.albums.first()?.title,
                "description": deleted_files_message("Album", notice.deleted_files),
            })],
        ),
        Event::TrackRetag => {
            let text = line(notice)?;
            payload(
                settings,
                Some(&format!("Track file tags updated: {text}")),
                vec![json!({
                    "author": author(settings, instance_name),
                    "title": "Track File Tags Updated",
                    "text": text,
                })],
            )
        }
        Event::DownloadFailure => failure(
            "Download Failed",
            notice
                .release
                .as_ref()
                .map(|release| release.title.clone())
                .unwrap_or_default(),
            colors::DANGER,
        ),
        Event::ImportFailure => failure(
            "Import Failed",
            match notice.albums.first() {
                Some(album) => album.title.clone(),
                None => line(notice).unwrap_or_default(),
            },
            colors::WARNING,
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notice::{NoticeFile, NoticeRelease};

    fn sample(event: Event) -> (Notice, NoticeArtist) {
        let mut notice = Notice::new(event);
        let artist = NoticeArtist {
            name: "Made Up Band".to_owned(),
            foreign_artist_id: "mbid-artist".to_owned(),
            images: vec![json!({"coverType": "fanart", "remoteUrl": "https://f"})],
            ..NoticeArtist::default()
        };
        notice.artist = Some(artist.clone());
        notice.albums = vec![NoticeAlbum {
            title: "First `Album`".to_owned(),
            overview: Some("x".repeat(310)),
            images: vec![json!({"coverType": "cover", "remoteUrl": "https://c"})],
            rating: Some(8.5),
            ..NoticeAlbum::default()
        }];
        (notice, artist)
    }

    #[test]
    fn grabs_are_lidarrs_embeds() {
        let (mut notice, artist) = sample(Event::Grab);
        notice.release = Some(NoticeRelease {
            title: "Made.Up.Band-FLAC".to_owned(),
            quality: "FLAC".to_owned(),
            size: 1_572_864,
            indexer: Some("Fake".to_owned()),
            ..NoticeRelease::default()
        });
        let settings: Map<String, Value> =
            serde_json::from_value(json!({"grabFields": [0, 1, 3, 5, 7, 8, 9, 10, 12]})).unwrap();
        let payload = message(&settings, &notice, &artist, "Denkeeper").unwrap();
        let embed = &payload["embeds"][0];
        assert_eq!(embed["title"], "Made Up Band - First \\`Album\\`");
        assert_eq!(embed["description"], "Album Grabbed");
        assert_eq!(embed["url"], "https://musicbrainz.org/artist/mbid-artist");
        assert_eq!(embed["thumbnail"]["url"], "https://c");
        assert_eq!(embed["image"]["url"], "https://f");
        assert_eq!(embed["author"]["name"], "Denkeeper");
        let names: Vec<&str> = embed["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "Overview",
                "Rating",
                "Quality",
                "Size",
                "Release",
                "Indexer",
                "Custom Format Score"
            ]
        );
        assert_eq!(
            embed["fields"][0]["value"],
            format!("{}...", "x".repeat(300))
        );
        assert_eq!(embed["fields"][1]["value"], "8.5");
        assert_eq!(embed["fields"][3]["value"], "1.5 MB");
        assert_eq!(embed["fields"][4]["value"], "```Made.Up.Band-FLAC```");
    }

    #[test]
    fn imports_and_the_rest_are_lidarrs() {
        let (mut notice, artist) = sample(Event::ReleaseImport);
        notice.files = vec![
            NoticeFile {
                quality: "FLAC".to_owned(),
                size: 1024,
                ..NoticeFile::default()
            },
            NoticeFile {
                size: 1024,
                ..NoticeFile::default()
            },
        ];
        notice.replaced_files = vec![NoticeFile::default()];
        let settings: Map<String, Value> =
            serde_json::from_value(json!({"importFields": [3, 5, 6]})).unwrap();
        let embed = &message(&settings, &notice, &artist, "Denkeeper").unwrap()["embeds"][0];
        assert_eq!(embed["description"], "Album Upgraded");
        assert_eq!(embed["color"], colors::UPGRADE);
        assert_eq!(
            embed["fields"],
            json!([
                {"name": "Quality", "value": "FLAC", "inline": true},
                {"name": "Size", "value": "2 KB", "inline": true},
                {"name": "Links", "value": "[MusicBrainz](https://musicbrainz.org/artist/mbid-artist)"}
            ])
        );
        let (mut deleted, artist) = sample(Event::AlbumDelete);
        deleted.deleted_files = true;
        assert_eq!(
            message(&Map::new(), &deleted, &artist, "Denkeeper").unwrap(),
            json!({"content": "Album Deleted", "embeds": [{
                "title": "First `Album`",
                "description": "Album removed and all files were deleted"
            }]})
        );
        let (mut failed, artist) = sample(Event::DownloadFailure);
        failed.failure_message = Some("Couldn't find the files".to_owned());
        failed.release = Some(NoticeRelease {
            title: "Made.Up.Band-FLAC".to_owned(),
            ..NoticeRelease::default()
        });
        let payload = message(&Map::new(), &failed, &artist, "Denkeeper").unwrap();
        assert_eq!(
            payload["content"],
            "Download Failed: Couldn't find the files"
        );
        assert_eq!(payload["embeds"][0]["title"], "Made.Up.Band-FLAC");
        assert_eq!(payload["embeds"][0]["color"], colors::DANGER);
    }
}
