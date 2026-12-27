//! A Sonarr v4 database for tests: the owner's schema
//! (`tests/fixtures/sonarr-v4-schema.sql`) with a few rows written the way
//! Sonarr writes them. Needs the `sqlite3` program; `None` without it.

use std::path::{Path, PathBuf};

const SCHEMA: &str = include_str!("../../tests/fixtures/sonarr-v4-schema.sql");

/// Two series: Kim Possible (TMDB id known, one file holding S01E01-E02,
/// English, freeleech and internal, a multi-episode release)
/// and One Piece (anime, TVDB id only); a tag each, a profile with a
/// group and a format score, a Torznab indexer and Transmission, Discord and Plex connections, a delay
/// profile with a delay and one without, and a metadata writer that's off
/// (only the first is reported as not imported).
pub const ROWS: &str = r#"
INSERT INTO VersionInfo (Version, AppliedOn, Description) VALUES (214, '2024-05-01 00:00:00', 'x');
INSERT INTO Tags (Id, Label) VALUES (1, 'anime'), (2, 'cartoons');
INSERT INTO RootFolders (Id, Path) VALUES (1, '/tv');
INSERT INTO QualityDefinitions (Id, Quality, Title, MinSize, MaxSize, PreferredSize)
VALUES (1, 1, 'SDTV', 2, 100, 95), (2, 3, 'WEBDL-1080p', 4.5, 400, 380);
INSERT INTO CustomFormats (Id, Name, Specifications, IncludeCustomFormatWhenRenaming)
VALUES (1, 'x265', '[{"type":"ReleaseTitleSpecification","body":{"name":"x265","negate":false,"required":true,"value":"x265|HEVC"}},{"type":"SourceSpecification","body":{"name":"Web","negate":false,"required":false,"value":7}}]', 1);
INSERT INTO QualityProfiles (Id, Name, Cutoff, Items, UpgradeAllowed, FormatItems, MinFormatScore, CutoffFormatScore, MinUpgradeFormatScore)
VALUES (1, 'HD-1080p', 1000,
  '[{"quality":1,"items":[],"allowed":false},{"id":1000,"name":"WEB 1080p","items":[{"quality":3,"items":[],"allowed":true},{"quality":15,"items":[],"allowed":true}],"allowed":true},{"quality":7,"items":[],"allowed":true}]',
  1, '[{"format":1,"score":-100}]', 0, 50, 1);
INSERT INTO Series (Id, TvdbId, TvRageId, ImdbId, Title, TitleSlug, CleanTitle, Status, Images, Path, Monitored, SeasonFolder, Runtime, SeriesType, UseSceneNumbering, Year, Seasons, QualityProfileId, Tags, Added, TvMazeId, OriginalLanguage, MonitorNewItems, TmdbId)
VALUES
 (1, 77808, 0, 'tt0279600', 'Kim Possible', 'kim-possible', 'kimpossible', 1, '[]', '/tv/Kim Possible', 1, 1, 22, 0, 0, 2002,
  '[{"seasonNumber":0,"monitored":false},{"seasonNumber":1,"monitored":true}]', 1, '[2]', '2023-04-05 06:07:08Z', 0, 1, 0, 2045),
 (2, 81797, 0, NULL, 'One Piece', 'one-piece', 'onepiece', 0, '[]', '/tv/One Piece', 1, 0, 24, 2, 0, 1999,
  '[{"seasonNumber":1,"monitored":true}]', 1, '[1]', '2023-04-06 00:00:00Z', 0, 8, 1, 0);
INSERT INTO EpisodeFiles (Id, SeriesId, Quality, Size, DateAdded, SeasonNumber, SceneName, ReleaseGroup, MediaInfo, RelativePath, Languages, OriginalFilePath, IndexerFlags, ReleaseType)
VALUES (1, 1, '{"quality":3,"revision":{"version":2,"real":0,"isRepack":true}}', 734003200, '2023-04-05 06:10:00Z', 1,
  'Kim.Possible.S01E01E02.1080p.WEB-DL-GRP', 'GRP', '{}', 'Season 01/Kim Possible - S01E01-E02.mkv', '[1]',
  'Kim.Possible.S01E01E02.1080p.WEB-DL-GRP/kp.mkv', 9, 2);
INSERT INTO Episodes (Id, SeriesId, SeasonNumber, EpisodeNumber, Title, EpisodeFileId, AbsoluteEpisodeNumber, Monitored, AirDateUtc, AirDate, UnverifiedSceneNumbering, TvdbId, Runtime)
VALUES
 (1, 1, 1, 1, 'Crush', 1, NULL, 1, '2002-06-07 22:00:00Z', '2002-06-07', 0, 123, 22),
 (2, 1, 1, 2, 'Bueller''s Day Off', 1, NULL, 1, '2002-06-14 22:00:00Z', '2002-06-14', 0, 124, 22),
 (3, 1, 1, 3, 'Sink or Swim', 0, NULL, 0, '2002-06-21 22:00:00Z', '2002-06-21', 0, 125, 22),
 (4, 2, 1, 1, 'Romance Dawn', 0, 1, 1, '1999-10-20 00:00:00Z', '1999-10-20', 0, 200, 24);
INSERT INTO Indexers (Id, Name, Implementation, Settings, ConfigContract, EnableRss, EnableAutomaticSearch, EnableInteractiveSearch, Priority, Tags, DownloadClientId, SeasonSearchMaximumSingleEpisodeAge)
VALUES (1, 'Jackett', 'Torznab',
  '{"minimumSeeders":1,"seedCriteria":{"seedRatio":1.5},"baseUrl":"http://jackett:9117/api/v2.0/indexers/all/results/torznab/","apiPath":"/api","apiKey":"not-a-real-key","categories":[5030,5040],"animeCategories":[5070]}',
  'TorznabSettings', 1, 1, 1, 25, '[]', 0, 0);
INSERT INTO DownloadClients (Id, Enable, Name, Implementation, Settings, ConfigContract, Priority, RemoveCompletedDownloads, RemoveFailedDownloads, Tags)
VALUES (1, 1, 'Transmission', 'Transmission',
  '{"host":"localhost","port":9091,"useSsl":false,"urlBase":"/transmission/","username":"user","password":"not-a-real-password","tvCategory":"tv-sonarr","recentTvPriority":"last","olderTvPriority":"first","addPaused":false}',
  'TransmissionSettings', 1, 1, 0, '[]');
INSERT INTO Notifications (Id, Name, OnGrab, OnDownload, Settings, Implementation, ConfigContract, OnUpgrade, Tags, OnRename, OnHealthIssue, IncludeHealthWarnings, OnSeriesDelete, OnEpisodeFileDelete, OnEpisodeFileDeleteForUpgrade)
VALUES (1, 'Discord', 1, 1,
  '{"webHookUrl":"https://discord.invalid/api/webhooks/1/not-a-real-token","username":"Sonarr","grabFields":[0,1,2],"importFields":[0,1,2,3],"manualInteractionFields":[0,1,2]}',
  'Discord', 'DiscordSettings', 1, '[2]', 0, 1, 0, 0, 0, 0),
 (2, 'Plex', 0, 1, '{}', 'PlexServer', 'PlexServerSettings', 1, '[]', 1, 0, 0, 0, 0, 0);
INSERT INTO DelayProfiles (Id, EnableUsenet, EnableTorrent, PreferredProtocol, UsenetDelay, TorrentDelay, "Order", Tags)
VALUES (1, 1, 1, 1, 0, 120, 2147483647, '[]'),
       (2, 1, 1, 1, 0, 0, 1, '[]');
INSERT INTO Metadata (Id, Enable, Name, Implementation, Settings, ConfigContract)
VALUES (1, 0, 'Kodi', 'XbmcMetadata', '{}', 'XbmcMetadataSettings');
"#;

/// A fresh `sonarr.db` in `folder` with `ROWS` and `extra` SQL.
pub fn sonarr_database(folder: &Path, extra: &str) -> Option<PathBuf> {
    std::process::Command::new("sqlite3")
        .arg("-version")
        .output()
        .ok()?;
    let path = folder.join("sonarr.db");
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
