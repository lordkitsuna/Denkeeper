//! A Lidarr database for tests: Lidarr's schema at migration 81
//! (`tests/fixtures/lidarr-schema.sql`, derived by hand from Lidarr's
//! migrations, as no Lidarr database was at hand) with made-up rows
//! written the way Lidarr writes them. Needs the `sqlite3` program;
//! `None` without it.

use std::path::{Path, PathBuf};

const SCHEMA: &str = include_str!("../../tests/fixtures/lidarr-schema.sql");

/// A tag; a root folder with Lidarr's trailing slash naming metadata
/// profile 2 and quality profile 1, monitoring the first album and new
/// albums, with the tag; one renamed quality definition with other
/// sizes; a format matching FLAC releases and one that isn't valid;
/// `Lossless` (a group, the cutoff, scores for both formats) and one
/// listing only MP3-320; metadata profiles `Standard` (Lidarr's), `Albums
/// only`, Lidarr's built-in `None` and one allowing no release status;
/// the default delay profile preferring torrents with a usenet delay and
/// a tagged one; a release profile requiring FLAC, one limited to an
/// indexer and one restricting nothing; Lidarr's naming with a dash for
/// colons.
pub const ROWS: &str = r#"
INSERT INTO VersionInfo (Version, AppliedOn, Description) VALUES (81, '2025-05-01 00:00:00', 'x');
INSERT INTO Tags (Id, Label) VALUES (1, 'loud');
INSERT INTO RootFolders (Id, Path, Name, DefaultMetadataProfileId, DefaultQualityProfileId, DefaultMonitorOption, DefaultTags, DefaultNewItemMonitorOption)
VALUES (1, '/music/', 'Music', 2, 1, 5, '[1]', 2);
INSERT INTO QualityDefinitions (Id, Quality, Title, MinSize, MaxSize, PreferredSize)
VALUES (1, 0, 'Unknown', 0, 350, 195), (2, 6, 'FLAC lossless', 10, 1400, 1000);
INSERT INTO CustomFormats (Id, Name, Specifications, IncludeCustomFormatWhenRenaming)
VALUES (1, 'FLAC release', '[{"type":"ReleaseTitleSpecification","body":{"name":"FLAC","negate":false,"required":true,"value":"\\bFLAC\\b"}}]', 0),
       (2, 'Broken', '[{"type":"ReleaseTitleSpecification","body":{"name":"bad","negate":false,"required":false,"value":"("}}]', 0);
INSERT INTO QualityProfiles (Id, Name, Cutoff, Items, UpgradeAllowed, FormatItems, MinFormatScore, CutoffFormatScore)
VALUES (1, 'Lossless', 1000,
  '[{"quality":0,"items":[],"allowed":false},{"quality":4,"items":[],"allowed":true},{"id":1000,"name":"Lossless","items":[{"quality":6,"items":[],"allowed":true},{"quality":7,"items":[],"allowed":true}],"allowed":true}]',
  1, '[{"format":1,"score":10},{"format":2,"score":-5}]', 0, 10),
 (2, 'MP3 only', 4, '[{"quality":4,"items":[],"allowed":true}]', 0, '[]', 0, 0);
INSERT INTO MetadataProfiles (Id, Name, PrimaryAlbumTypes, SecondaryAlbumTypes, ReleaseStatuses)
VALUES (1, 'Standard',
  '[{"primaryAlbumType":0,"allowed":true},{"primaryAlbumType":1,"allowed":true},{"primaryAlbumType":2,"allowed":false}]',
  '[{"secondaryAlbumType":0,"allowed":true},{"secondaryAlbumType":1,"allowed":false}]',
  '[{"releaseStatus":0,"allowed":true}]'),
 (2, 'Albums only', '[{"primaryAlbumType":0,"allowed":true},{"primaryAlbumType":1,"allowed":false}]',
  '[{"secondaryAlbumType":0,"allowed":true}]', '[{"releaseStatus":0,"allowed":true},{"releaseStatus":1,"allowed":false}]'),
 (3, 'None', '[{"primaryAlbumType":0,"allowed":false}]', '[{"secondaryAlbumType":0,"allowed":false}]', '[{"releaseStatus":0,"allowed":false}]'),
 (4, 'Nothing official', '[{"primaryAlbumType":0,"allowed":true}]', '[{"secondaryAlbumType":0,"allowed":true}]', '[{"releaseStatus":0,"allowed":false}]');
INSERT INTO DelayProfiles (Id, "Order", Tags, Name, Items, BypassIfHighestQuality, BypassIfAboveCustomFormatScore, MinimumCustomFormatScore)
VALUES (1, 2147483647, '[]', NULL,
  '[{"name":"Torrent","protocol":"TorrentDownloadProtocol","allowed":true,"delay":0},{"name":"Usenet","protocol":"UsenetDownloadProtocol","allowed":true,"delay":45}]',
  1, 0, NULL),
 (2, 1, '[1]', NULL,
  '[{"name":"Usenet","protocol":"UsenetDownloadProtocol","allowed":true,"delay":0},{"name":"Torrent","protocol":"TorrentDownloadProtocol","allowed":false,"delay":120}]',
  0, 1, 50);
INSERT INTO ReleaseProfiles (Id, Required, Ignored, Tags, Enabled, IndexerId)
VALUES (1, '["FLAC"]', '["MP3"]', '[1]', 1, 0),
       (2, '["WEB"]', '[]', '[]', 1, 3),
       (3, '[]', '[]', '[]', 1, 0);
INSERT INTO NamingConfig (Id, ReplaceIllegalCharacters, ArtistFolderFormat, RenameTracks, StandardTrackFormat, MultiDiscTrackFormat, ColonReplacementFormat)
VALUES (1, 1, '{Artist Name}', 1, '{track:00} {Track Title}', '{medium:0}-{track:00} {Track Title}', 1);
"#;

/// A fresh `lidarr.db` in `folder` with `ROWS` and `extra` SQL.
pub fn lidarr_database(folder: &Path, extra: &str) -> Option<PathBuf> {
    std::process::Command::new("sqlite3")
        .arg("-version")
        .output()
        .ok()?;
    let path = folder.join("lidarr.db");
    let mut child = std::process::Command::new("sqlite3")
        .arg("-bail")
        .arg(&path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    {
        use std::io::Write;
        let mut stdin = child.stdin.take()?;
        stdin.write_all(SCHEMA.as_bytes()).ok()?;
        stdin.write_all(ROWS.as_bytes()).ok()?;
        stdin.write_all(extra.as_bytes()).ok()?;
    }
    assert!(child.wait().ok()?.success(), "the fixture loads");
    Some(path)
}
