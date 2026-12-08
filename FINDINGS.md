# Findings

Research notes about upstream Sonarr behaviour, with `file:line` evidence at the
reference commit in AGENTS.md (paths under `src/NzbDrone.Core/` unless noted).
**Verified** means read in the code; **inferred** means reasoned from it, not
reproduced in a running Sonarr.

## Command queue

- **Verified:** duplicate detection can merge commands that differ.
  `Messaging/Commands/CommandEqualityComparer.cs:42-45` returns `true` (equal) as
  soon as one property is null on both commands, without comparing the remaining
  properties. Collections compare as sets (`:57-58`), so order and duplicates are
  ignored, which is intended.
  We: store the command-specific arguments as `jsonb` and dedupe on the whole
  value; callers sort id lists so set semantics still hold.
- **Verified:** after a restart every `started` command becomes `orphaned`
  (`Messaging/Commands/CommandRepository.cs:32-34`, called from
  `CommandQueueManager.cs:279`); nothing is retried.
  We: leases; an expired lease is requeued while attempts remain (D6).
- **Verified:** exclusivity rules live in memory in `CommandQueue.cs:160-215`
  (disk access, long running, exclusive). We apply the same rules in the claim
  transaction.
- **Verified:** finished commands are deleted after a day
  (`CommandRepository.cs:25-30`).

## API layer (D11, D12)

- **Verified:** unexpected errors send the full exception, stack trace included,
  to the client: `Sonarr.Http/ErrorManagement/SonarrErrorPipeline.cs` sets
  `Description = exception?.ToString()` for everything not mapped to a known
  type.
- **Verified:** `POST /api/v5/command` records `Request.Headers["UserAgent"]`
  (`Sonarr.Api.V5/Commands/CommandController.cs`, `StartCommand`); the header is
  `User-Agent`, so `clientUserAgent` is always empty for API clients.
- **Verified:** an unknown command name hits `.Single(...)`, which throws
  `InvalidOperationException`, mapped to 400 with that stack trace (same files).
- **Verified:** "authentication disabled for local addresses" refuses any request
  with `X-Forwarded-For` (`Sonarr.Http/Authentication/UiAuthorizationHandler.cs`,
  `IsClientAddressKnown`), so behind a reverse proxy it never applies.
- **Verified:** `CommandResource.StateChangeTime` returns `Started ?? Ended`
  (`Sonarr.Api.V5/Commands/CommandResource.cs`), not a status change time.
- **Verified:** cancelling an unknown id answers 409 like a running one
  (`CommandQueueManager.Cancel` → `RemoveIfQueued` false → `NzbDroneClientException(Conflict)`).
- **Verified:** the API key check reads the `apikey` query first and stops there
  even when it is empty (`Sonarr.Http/Authentication/ApiKeyAuthenticationHandler.cs`,
  `ParseApiKey`).

## Library reads (step 5b, D16)
- **Verified:** `GET /api/v5/episode` with no filter answers 400 with an
  `ErrorModel` body (`Sonarr.Api.V5/Episodes/EpisodeController.cs:52` throws
  `BadRequestException`; `Sonarr.Http/ErrorManagement/SonarrErrorPipeline.cs:40`
  writes `ApiException`s as `ErrorModel`), although the spec lists that 400 with
  no content. We follow the runtime.
- **Verified:** precedence is `seriesId` (+ `seasonNumber`), then `episodeIds`,
  then `episodeFileId` (`EpisodeController.cs:34-52`); an unknown `seriesId`
  gives an empty list, not 404.
- **Verified:** `GET /api/v5/series?tvdbId=` filters whenever the parameter is
  present (`Series/SeriesController.cs:127-129`).

## Episode orderings, season parts and grab overrides (D14)

- **Verified:** one numbering per series. v5 `Series.SeasonType` picks one of the
  `SeasonTypes` Skyhook offers (`Tv/Series.cs:67-68`, `Tv/SeasonType.cs`); the
  episodes are fetched for that type only (`MetadataSource/SkyHook/SkyHookProxy.cs:42-48`),
  and changing it refetches (`Tv/SeriesEditedService.cs:21`).
- **Verified:** partial season packs are parsed and then refused. The parser's
  `seasonpart` group (`Parser/Parser.cs:101`, `:225`, matching `Part`, `Vol` and
  `p`) sets `SeasonPart` and `IsPartialSeason` (`:1116-1123`); nothing maps the
  part to episodes, and import rejects the files with "Partial season packs are
  not supported" (`MediaFiles/EpisodeImport/ImportDecisionMaker.cs:126-130`).
- **Verified:** the grab override is used for the grab only.
  `Sonarr.Api.V5/Release/ReleaseController.cs:101-128` replaces the release's
  episodes with `Override.EpisodeIds`; at import each file is mapped from its own
  parsed name (`MediaFiles/EpisodeImport/Aggregation/Aggregators/AggregateEpisodes.cs:67-95`),
  so the declared episodes don't help match files.

## Season searches and per-episode queries (D10)

- **Verified:** anime season search (`IndexerSearch/ReleaseSearchService.cs:410-461`)
  sends a season query per season, then an episode query for *every* searched
  episode unless all episodes of the season have an air date in the past or
  within 24 h (`:425`, `:455-458`). The episode queries run whatever the season
  query found; nothing checks whether a pack already covers the season.
- **Verified:** an episode without an air date makes
  `allEpisodesAiredOrAiringSoon` false (`:425`), so one undated episode sends a
  finished season to one query per episode per indexer.
- **Verified:** for Newznab, the anime season query only uses season-specific
  alias titles unless the indexer's "Anime Standard Format Search" is on
  (`Indexers/Newznab/NewznabRequestGenerator.cs:449-489`); the setting is a plain
  `bool`, so off by default (`Indexers/Newznab/NewznabSettings.cs:81-82`). For a
  typical series the season query then sends nothing.
- **Verified:** standard series send one season query per scene mapping and no
  per-episode queries (`ReleaseSearchService.cs:131-158`); Newznab's
  `tvsearch&season=N` also returns single episodes, which is why that works.
  Anime releases are numbered absolutely (`- 13`), so season queries miss them;
  that is why anime falls back to episodes.
- **Verified:** a missing search with more than one episode in a season becomes a
  season search (`IndexerSearch/EpisodeSearchService.cs:70-74`).
- **Inferred, not reproduced:** the "every episode, every time" behaviour the
  owner sees comes from the undated-episode rule above, the standard-format
  setting being off, or both.

## Queue items stuck on "already imported"
See D8 in `docs/DECISIONS.md`. Evidence: `Download/CompletedDownloadService.cs:168`
and `:225-296` (completion judged by episodes parsed from the title),
`MediaFiles/EpisodeImport/Specifications/AlreadyImportedSpecification.cs:67,73`
(rejection), `CompletedDownloadService.cs:221` (rejections block the item).

## Unparseable files inside a season pack
- **Verified (ported):** a file whose name doesn't parse takes the download's
  episode info, so in a season pack it is rejected with "Single episode file
  contains all episodes in seasons" rather than "Unable to parse"
  (`EpisodeImport/Aggregation/Aggregators/AggregateEpisodes.cs`,
  `Specifications/FullSeasonSpecification.cs`). sonarr-rs keeps this; the
  file blocks the download until the user deals with it, while the pack's
  good files are imported (D8, D28).
