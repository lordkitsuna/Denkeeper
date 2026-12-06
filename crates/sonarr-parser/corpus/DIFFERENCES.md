# Upstream test cases: what runs and what doesn't

The JSON files here are upstream's parser test cases, converted by
`convert.py` from Sonarr's `NzbDrone.Core.Test/ParserTests` at the reference
commit in `AGENTS.md` (GPLv3, Copyright Team Sonarr). Re-convert with:

```
python3 corpus/convert.py <sonarr>/src/NzbDrone.Core.Test/ParserTests corpus <Fixture>...
```

Every case runs in `tests/` unless it is listed below with the reason. Cases
upstream marks `Ignore` are skipped as upstream skips them (none so far).

## Waiting for a later step

| Fixture | Methods | Cases | Why |
|---|---|---|---|
| `LanguageParserFixture` | `should_add_original_language_to_german_release_with_dl_tag`, `should_not_add_original_language_to_german_release_when_title_contains_web_dl`, `should_add_original_language_and_english_to_german_release_with_ml_tag`, `should_parse_original_title_from_release_name`, `should_parse_english_and_ukranian`, `should_parse_turkish_and_ukranian`, `should_parse_azerbaijani`, `should_parse_uzbek` | 19 | They call `Parser.ParseTitle`, ported in step 6b. |

## Behaving differently from upstream

None.

## Not converted (test sources written as code)

`QualityParserFixture`'s `parsing_our_own_quality_enum_name` and
`should_parse_quality_from_other_source` take `TestCaseSource` lists; they are
ported by hand in `tests/quality_parser.rs`, with every entry.
`LanguageParserFixture.should_parse_subtitle_language_regardless_of_culture`
has no cases; it is ported by hand in `tests/language_parser.rs`.
