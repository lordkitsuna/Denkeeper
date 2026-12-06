# Upstream test cases: what runs and what doesn't

The JSON files here are upstream's parser test cases, converted by
`convert.py` from Sonarr's `NzbDrone.Core.Test/ParserTests` at the reference
commit in `AGENTS.md` (GPLv3, Copyright Team Sonarr). Re-convert with:

```
python3 corpus/convert.py <sonarr>/src/NzbDrone.Core.Test/ParserTests corpus <Fixture>...
```

`[TestCase]` rows and `TestCaseSource` lists (`object[]` fields) are both
converted; commented-out cases are left out, as upstream doesn't run them.
Every converted case runs in `tests/` unless it is listed below with the
reason. Cases upstream marks `Ignore` are skipped as upstream skips them
(none so far). Tests upstream writes without cases (`[Test]` methods) are
ported by hand in the matching file under `tests/`.

## Waiting for a later step

| Fixture | Why |
|---|---|
| `ValidateParsedEpisodeInfoFixture` | Checks a parse against a library series (`Series.SeriesType`); it moves with upstream's `ParsingService` into the matching step. |

## Behaving differently from upstream

None. Two upstream tests are ported in spirit rather than literally:

- `CrapParserFixture.should_not_parse_random` draws its random strings with
  .NET's `System.Random`; the port uses a fixed-seed xorshift generator, so a
  failure is repeatable. The property tested is the same.
- `ParsedEpisodeInfoFixture` and `IsPossibleSpecialEpisodeFixture` build
  `ParsedEpisodeInfo` objects by hand upstream; the port sets the same fields
  on a parsed value (`tests/title_parser.rs`).
