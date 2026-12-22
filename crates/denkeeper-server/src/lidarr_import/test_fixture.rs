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

/// The library, given as `extra` where a test wants it: `Made Up Band`
/// (MusicBrainz id `ARTIST`, monitored, monitoring new albums, with the
/// tag and Lidarr's profiles, added in 2020) with `First` (unmonitored,
/// release `b1` monitored, both tracks in files, one more file whose
/// track MusicBrainz no longer lists), `Second` (monitored, any release)
/// and an album MusicBrainz doesn't list; an artist without a
/// MusicBrainz id; an excluded artist.
pub const LIBRARY_ROWS: &str = r#"
INSERT INTO ArtistMetadata (Id, ForeignArtistId, Name, Status, Images, Aliases, OldForeignArtistIds)
VALUES (1, '11111111-2222-3333-4444-555555555555', 'Made Up Band', 0, '[]', '[]', '[]'),
       (2, '', 'Nobody Known', 0, '[]', '[]', '[]');
INSERT INTO Artists (Id, CleanName, Path, Monitored, QualityProfileId, Tags, Added, MetadataProfileId, ArtistMetadataId, MonitorNewItems)
VALUES (1, 'madeupband', '/music/Made Up Band', 1, 1, '[1]', '2020-02-03 04:05:06Z', 2, 1, 2),
       (2, 'nobodyknown', '/music/Nobody Known', 1, 1, '[]', NULL, 1, 2, 0);
INSERT INTO Albums (Id, ForeignAlbumId, Title, CleanTitle, Images, Monitored, AlbumType, ArtistMetadataId, AnyReleaseOk, OldForeignAlbumIds)
VALUES (1, 'a1', 'First', 'first', '[]', 0, 'Album', 1, 0, '[]'),
       (2, 'a3', 'Second', 'second', '[]', 1, 'Album', 1, 1, '[]'),
       (3, 'zz', 'Lost Album', 'lostalbum', '[]', 1, 'Album', 1, 0, '[]');
INSERT INTO AlbumReleases (Id, ForeignReleaseId, AlbumId, Title, Status, Duration, Monitored, OldForeignReleaseIds)
VALUES (1, 'b1', 1, 'Release', 'Official', 2000, 1, '[]'),
       (2, 'b3', 2, 'Release', 'Official', 2000, 1, '[]');
INSERT INTO Tracks (Id, ForeignTrackId, Explicit, TrackFileId, Duration, MediumNumber, AbsoluteTrackNumber, ForeignRecordingId, AlbumReleaseId, ArtistMetadataId)
VALUES (1, 'b1-t1', 0, 1, 1000, 1, 1, 'b1-r1', 1, 1),
       (2, 'b1-t2', 0, 2, 1000, 1, 2, 'b1-r2', 1, 1),
       (3, 'gone-t9', 0, 3, 1000, 1, 9, 'gone-r9', 1, 1),
       (4, 'b3-t1', 0, 0, 1000, 1, 1, 'b3-r1', 2, 1);
INSERT INTO TrackFiles (Id, AlbumId, Quality, Size, SceneName, DateAdded, ReleaseGroup, MediaInfo, Modified, Path, OriginalFilePath, IndexerFlags)
VALUES (1, 1, '{"quality":6,"revision":{"version":2,"real":0,"isRepack":false}}', 31000000, 'Made.Up.Band-First-FLAC-GRP', '2021-01-02 03:04:05Z', 'GRP',
        '{"audioFormat":"FLAC","audioBitrate":900,"audioChannels":2,"audioBits":16,"audioSampleRate":44100}', '2021-01-01 00:00:00Z',
        '/music/Made Up Band/First (2001)/01 - One.flac', 'Made.Up.Band-First-FLAC-GRP/01.flac', 0),
       (2, 1, '{"quality":6,"revision":{"version":1,"real":0,"isRepack":false}}', 32000000, NULL, '2021-01-02 03:04:05Z', NULL,
        '{}', '2021-01-01 00:00:00Z', '/music/Made Up Band/First (2001)/02 - Two.flac', NULL, 0),
       (3, 1, '{"quality":4}', 9000000, NULL, '2021-01-02 03:04:05Z', NULL,
        '{}', '2021-01-01 00:00:00Z', '/music/Made Up Band/First (2001)/09 - Gone.mp3', NULL, 0);
INSERT INTO ImportListExclusions (Id, ForeignId, Name) VALUES (1, '99999999-2222-3333-4444-555555555555', 'Excluded Band');
"#;

/// The providers, given as `extra` where a test wants them: a
/// Transmission client; a Newznab indexer (Lidarr's id 3, the one release
/// profile 2 names) using it, and a kind Denkeeper lacks; a Discord
/// connection; a mapping whose local folder doesn't exist; a MusicBrainz
/// series list into `/music/` and one into a folder that isn't a root;
/// Kodi's consumer and an unknown one; an auto tagging rule naming the
/// tag and a metadata profile, and an empty one. Keys and hosts are made
/// up.
pub const PROVIDER_ROWS: &str = r#"
INSERT INTO DownloadClients (Id, Enable, Name, Implementation, Settings, ConfigContract, Priority, RemoveCompletedDownloads, RemoveFailedDownloads, Tags)
VALUES (1, 1, 'Transmission', 'Transmission',
  '{"host":"localhost","port":9091,"useSsl":false,"urlBase":"/transmission/","username":"user","password":"not-a-real-password","musicCategory":"lidarr","recentMusicPriority":0,"olderMusicPriority":0,"addPaused":false}',
  'TransmissionSettings', 1, 1, 0, '[]');
INSERT INTO Indexers (Id, Name, Implementation, Settings, ConfigContract, EnableRss, EnableAutomaticSearch, EnableInteractiveSearch, Priority, Tags, DownloadClientId)
VALUES (3, 'NZBgeek', 'Newznab',
  '{"baseUrl":"http://nzb.invalid","apiPath":"/api","apiKey":"not-a-real-key","categories":[3000,3010]}',
  'NewznabSettings', 1, 1, 1, 20, '[1]', 1),
 (4, 'Redacted', 'Redacted', '{}', 'RedactedSettings', 1, 1, 1, 25, '[]', 0);
INSERT INTO Notifications (Id, Name, OnGrab, Settings, Implementation, ConfigContract, OnUpgrade, Tags, OnRename, OnReleaseImport, OnHealthIssue, IncludeHealthWarnings, OnDownloadFailure, OnImportFailure, OnTrackRetag, OnApplicationUpdate, OnArtistDelete, OnAlbumDelete, OnHealthRestored, OnArtistAdd)
VALUES (1, 'Discord', 1,
  '{"webHookUrl":"https://discord.invalid/api/webhooks/1/not-a-real-token","username":"Lidarr"}',
  'Discord', 'DiscordSettings', 0, '[]', 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1);
INSERT INTO RemotePathMappings (Id, Host, RemotePath, LocalPath) VALUES (1, 'seedbox', '/downloads/', '/nowhere-here/downloads/');
INSERT INTO ImportLists (Id, Name, Implementation, Settings, ConfigContract, EnableAutomaticAdd, RootFolderPath, ShouldMonitor, ProfileId, MetadataProfileId, Tags, MonitorNewItems, ShouldSearch, ShouldMonitorExisting)
VALUES (1, 'Series list', 'MusicBrainzSeries', '{"seriesId":"4b5f2897-9b05-4799-b895-6620e27143e7"}', 'MusicBrainzSeriesSettings', 1, '/music/', 1, 1, 2, '[1]', 2, 0, 1),
 (2, 'Elsewhere', 'MusicBrainzSeries', '{"seriesId":"5b5f2897-9b05-4799-b895-6620e27143e7"}', 'MusicBrainzSeriesSettings', 1, '/elsewhere/', 2, 1, 1, '[]', 0, 1, 0);
INSERT INTO Metadata (Id, Enable, Name, Implementation, Settings, ConfigContract)
VALUES (1, 1, 'Kodi (XBMC) / Emby', 'XbmcMetadata', '{"artistMetadata":true,"albumMetadata":false,"artistImages":true,"albumImages":false}', 'XbmcMetadataSettings'),
 (2, 0, 'Old Consumer', 'OldMetadata', '{}', 'OldMetadataSettings');
INSERT INTO AutoTagging (Id, Name, Specifications, RemoveTagsAutomatically, Tags)
VALUES (1, 'Loud albums',
  '[{"type":"TagSpecification","body":{"name":"Loud","value":1,"negate":false,"required":true}},{"type":"MetadataProfileSpecification","body":{"name":"Albums","value":2,"negate":true,"required":false}}]',
  1, '[1]'),
 (2, 'Empty', '[]', 0, '[]');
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
