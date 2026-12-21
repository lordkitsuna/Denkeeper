//! A Radarr database for tests: Radarr's schema at migration 236
//! (`tests/fixtures/radarr-schema.sql`, from the owner's database, no
//! data) with made-up rows written the way Radarr writes them. Needs the
//! `sqlite3` program; `None` without it.

use std::path::{Path, PathBuf};

const SCHEMA: &str = include_str!("../../tests/fixtures/radarr-schema.sql");

/// A tag; a root folder with Radarr's trailing slash; one renamed quality
/// definition with other sizes; a format with an edition condition and
/// one that isn't valid; `HD-1080p` (a group, two format scores, one for
/// the invalid format) and `Remux` (listing only two qualities); the
/// default delay profile with a torrent delay and a tagged one; a release
/// profile naming an indexer; a naming row Radarr's rules refuse; one
/// movie with its file; a monitored collection; an exclusion and one
/// without a TMDB id; a Torznab indexer (the one the release profile
/// names, using the client) and a PassThePopcorn one; Transmission with
/// Radarr's setting names; Discord with Radarr's events; a path mapping
/// whose local folder isn't here; Kodi's metadata on and a consumer
/// Denkeeper lacks; a StevenLu list and one in a root folder not here;
/// an auto tagging rule naming Radarr's tag and profile, and an empty
/// one.
pub const ROWS: &str = r#"
INSERT INTO VersionInfo (Version, AppliedOn, Description) VALUES (236, '2025-05-01 00:00:00', 'x');
INSERT INTO Tags (Id, Label) VALUES (1, 'kids');
INSERT INTO RootFolders (Id, Path) VALUES (1, '/movies/');
INSERT INTO QualityDefinitions (Id, Quality, Title, MinSize, MaxSize, PreferredSize)
VALUES (1, 0, 'Unknown', 0, 100, 95), (2, 7, 'BD-1080p', 50.4, 1000, 990);
INSERT INTO CustomFormats (Id, Name, Specifications, IncludeCustomFormatWhenRenaming)
VALUES (1, 'Director''s Cut', '[{"type":"EditionSpecification","body":{"name":"Director","negate":false,"required":true,"value":"Director"}}]', 1),
       (2, 'Broken', '[{"type":"ReleaseTitleSpecification","body":{"name":"bad","negate":false,"required":false,"value":"("}}]', 0);
INSERT INTO QualityProfiles (Id, Name, Cutoff, Items, Language, FormatItems, UpgradeAllowed, MinFormatScore, CutoffFormatScore)
VALUES (1, 'HD-1080p', 1001,
  '[{"quality":0,"items":[],"allowed":false},{"id":1001,"name":"WEB 1080p","items":[{"quality":3,"items":[],"allowed":true},{"quality":15,"items":[],"allowed":true}],"allowed":true},{"quality":7,"items":[],"allowed":true}]',
  -2, '[{"format":1,"score":10},{"format":2,"score":-5}]', 1, 0, 10),
 (2, 'Remux', 31, '[{"quality":30,"items":[],"allowed":true},{"quality":31,"items":[],"allowed":true}]', 1, '[]', 0, 0, 0);
INSERT INTO DelayProfiles (Id, EnableUsenet, EnableTorrent, PreferredProtocol, UsenetDelay, TorrentDelay, "Order", Tags, BypassIfHighestQuality, BypassIfAboveCustomFormatScore, MinimumCustomFormatScore)
VALUES (1, 1, 1, 1, 0, 60, 2147483647, '[]', 1, 0, NULL),
       (2, 1, 1, 2, 30, 0, 1, '[1]', 0, 0, NULL);
INSERT INTO ReleaseProfiles (Id, Required, Ignored, Tags, Name, Enabled, IndexerId)
VALUES (1, '["proper"]', '[]', '[1]', 'Proper only', 1, 2);
INSERT INTO NamingConfig (Id, MultiEpisodeStyle, ReplaceIllegalCharacters, StandardMovieFormat, MovieFolderFormat, ColonReplacementFormat, RenameMovies)
VALUES (1, 0, 1, '{Movie CleanTitle}', '{Movie Title} ({Release Year})', 1, 1);
INSERT INTO MovieMetadata (Id, TmdbId, ImdbId, Images, Genres, Title, CleanTitle, OriginalLanguage, Status, Runtime, Year, Recommendations)
VALUES (1, 910001, 'tt9100010', '[]', '[]', 'Possible Heist', 'possibleheist', 1, 3, 118, 2021, '[]');
INSERT INTO Movies (Id, Path, Monitored, QualityProfileId, Added, Tags, MovieFileId, MinimumAvailability, MovieMetadataId)
VALUES (1, '/movies/Possible Heist (2021)', 1, 1, '2022-01-02 03:04:05Z', '[1]', 1, 3, 1);
INSERT INTO MovieFiles (Id, MovieId, Quality, Size, DateAdded, SceneName, ReleaseGroup, RelativePath, Edition, Languages, IndexerFlags)
VALUES (1, 1, '{"quality":7,"revision":{"version":1,"real":0,"isRepack":false}}', 8589934592, '2022-01-03 00:00:00Z',
  'Possible.Heist.2021.1080p.BluRay.x264-GRP', 'GRP', 'Possible Heist (2021).mkv', '', '[1]', 0);
INSERT INTO Collections (Id, TmdbId, QualityProfileId, RootFolderPath, MinimumAvailability, SearchOnAdd, Title, CleanTitle, Images, Monitored, Tags)
VALUES (1, 910100, 2, '/movies/', 2, 0, 'Heist Collection', 'heistcollection', '[]', 1, '[1]');
INSERT INTO ImportExclusions (Id, TmdbId, MovieTitle, MovieYear) VALUES (1, 603, 'The Matrix', 1999), (2, 0, '', 0);
INSERT INTO DownloadClients (Id, Enable, Name, Implementation, Settings, ConfigContract, Priority, RemoveCompletedDownloads, RemoveFailedDownloads, Tags)
VALUES (1, 1, 'Transmission', 'Transmission',
  '{"host":"localhost","port":9091,"useSsl":false,"urlBase":"/transmission/","username":"user","password":"not-a-real-password","movieCategory":"radarr","recentMoviePriority":"last","olderMoviePriority":"first","addPaused":false}',
  'TransmissionSettings', 1, 1, 0, '[]');
INSERT INTO Indexers (Id, Name, Implementation, Settings, ConfigContract, EnableRss, EnableAutomaticSearch, EnableInteractiveSearch, Priority, Tags, DownloadClientId)
VALUES (1, 'PassThePopcorn', 'PassThePopcorn', '{}', 'PassThePopcornSettings', 0, 1, 1, 25, '[]', 0),
 (2, 'Jackett', 'Torznab',
  '{"minimumSeeders":1,"seedCriteria":{"seedRatio":1.5},"baseUrl":"http://jackett:9117/api/v2.0/indexers/all/results/torznab/","apiPath":"/api","apiKey":"not-a-real-key","categories":[2000,2040]}',
  'TorznabSettings', 1, 1, 1, 20, '[1]', 1);
INSERT INTO Notifications (Id, Name, OnGrab, OnDownload, Settings, Implementation, ConfigContract, OnUpgrade, Tags, OnRename, OnHealthIssue, IncludeHealthWarnings, OnMovieDelete, OnMovieFileDelete, OnMovieFileDeleteForUpgrade, OnApplicationUpdate, OnMovieAdded, OnHealthRestored, OnManualInteractionRequired)
VALUES (1, 'Discord', 1, 1,
  '{"webHookUrl":"https://discord.invalid/api/webhooks/1/not-a-real-token","username":"Radarr"}',
  'Discord', 'DiscordSettings', 1, '[]', 0, 1, 0, 0, 0, 0, 0, 1, 0, 0);
INSERT INTO RemotePathMappings (Id, Host, RemotePath, LocalPath) VALUES (1, 'seedbox', '/downloads/', '/nowhere-here/downloads/');
INSERT INTO Metadata (Id, Enable, Name, Implementation, Settings, ConfigContract)
VALUES (1, 1, 'Kodi (XBMC) / Emby', 'XbmcMetadata', '{"movieMetadata":true,"useMovieNfo":true,"movieMetadataURL":false,"movieImages":false}', 'XbmcMetadataSettings'),
 (2, 0, 'Old Consumer', 'OldMetadata', '{}', 'OldMetadataSettings');
INSERT INTO ImportLists (Id, Enabled, Name, Implementation, ConfigContract, Settings, EnableAuto, RootFolderPath, QualityProfileId, MinimumAvailability, Tags, SearchOnAdd, Monitor)
VALUES (1, 1, 'StevenLu', 'StevenLuImport', 'StevenLuSettings', '{"link":"https://lists.invalid/movies.json"}', 1, '/movies/', 1, 2, '[1]', 1, 1),
 (2, 1, 'Elsewhere', 'StevenLuImport', 'StevenLuSettings', '{"link":"https://lists.invalid/other.json"}', 0, '/elsewhere/', 1, 3, '[]', 0, 0);
INSERT INTO AutoTagging (Id, Name, Specifications, RemoveTagsAutomatically, Tags)
VALUES (1, 'Kids heists',
  '[{"type":"TagSpecification","body":{"name":"Kids","value":1,"negate":false,"required":true}},{"type":"GenreSpecification","body":{"name":"Crime","value":["Crime"],"negate":false,"required":false}},{"type":"QualityProfileSpecification","body":{"name":"HD","value":1,"negate":true,"required":false}}]',
  0, '[1]'),
 (2, 'Empty', '[]', 0, '[]');
"#;

/// A fresh `radarr.db` in `folder` with `ROWS` and `extra` SQL.
pub fn radarr_database(folder: &Path, extra: &str) -> Option<PathBuf> {
    std::process::Command::new("sqlite3")
        .arg("-version")
        .output()
        .ok()?;
    let path = folder.join("radarr.db");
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
