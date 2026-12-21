# Upstream test cases: what runs and what doesn't

The JSON files here are upstream's parser test cases, converted by
`convert.py` from Sonarr's `NzbDrone.Core.Test/ParserTests` at the reference
commit in `AGENTS.md` (GPLv3, Copyright Team Sonarr). `radarr/` holds
Radarr's, converted the same way from its reference commit (GPLv3,
Copyright Team Radarr; D106, D107), and `lidarr/` Lidarr's (GPLv3,
Copyright Team Lidarr; D177). Re-convert with:

```
python3 corpus/convert.py <sonarr>/src/NzbDrone.Core.Test/ParserTests corpus <Fixture>...
```

`[TestCase]` rows and `TestCaseSource` lists (`object[]` fields) are both
converted; commented-out cases are left out, as upstream doesn't run them.
Every converted case runs in `tests/` unless it is listed below with the
reason. Cases upstream marks `Ignore` are skipped as upstream skips them;
a method marked `Ignore` as a whole is passed to `run` as skipped (so
far Lidarr's `QualityParserFixture.should_parse_mp3_vbr_v2_quality`,
waiting upstream for VBR levels by bitrate range, and its
`ParserFixture.should_parse_quality_from_extension`, waiting for a track
parsing rework). Lidarr's `HashedReleaseFixture` and
`ArtistTitleInfoFixture` are ignored upstream as a whole and its
`MusicParserFixture` has only commented-out cases, so none of the three
is converted. Tests upstream writes without cases (`[Test]` methods) are
ported by hand in the matching file under `tests/`.

## Ported elsewhere

| Fixture | Where |
|---|---|
| `ValidateParsedEpisodeInfoFixture` | It checks a parse against a library series, so it lives with matching: `crates/denkeeper-matching/tests/matching.rs` (`specials_by_title_and_daily_rules`: a daily release matches nothing for a standard series and its episode for a daily one). Upstream's other two cases (not daily, warning logging) have no separate behaviour here. |

## Behaving differently from upstream

- Radarr's `ParseMovieTitle` means to turn reversed titles (`p0801`)
  around but formats the reversed `char[]` itself (`System.Char[]`), so
  upstream never parses one; the port reverses them as Sonarr does (D107).
  No upstream case covers it.

Upstream tests ported in spirit rather than literally:

- `CrapParserFixture.should_not_parse_random` (Sonarr's, Radarr's and Lidarr's) draws its random strings with
  .NET's `System.Random`; the port uses a fixed-seed xorshift generator, so a
  failure is repeatable. The property tested is the same.
- `ParsedEpisodeInfoFixture` and `IsPossibleSpecialEpisodeFixture` build
  `ParsedEpisodeInfo` objects by hand upstream; the port sets the same fields
  on a parsed value (`tests/title_parser.rs`).
