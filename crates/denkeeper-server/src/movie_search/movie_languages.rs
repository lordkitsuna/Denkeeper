//! Radarr's `AggregateLanguages` for a movie release: which languages a
//! release is taken to have, as Radarr language ids.

use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_parser::movie_language_parser::parse_movie_languages;
use denkeeper_parser::movie_title_parser::{has_multiple_movie_languages, normalize_movie_title};
use denkeeper_parser::parsed_movie_info::ParsedMovieInfo;

/// The movie a release was matched to, as the aggregation reads it.
#[derive(Debug, Clone, Copy)]
pub struct LanguageMovie<'a> {
    pub title: &'a str,
    /// Radarr's language id; 0 (unknown) when TMDB gave none.
    pub original_language: i32,
}

fn only_unknown(languages: &[i32]) -> bool {
    languages.is_empty() || (languages.len() == 1 && languages[0] == MovieLanguage::UNKNOWN.id)
}

fn ids(languages: &[MovieLanguage]) -> Vec<i32> {
    languages.iter().map(|language| language.id).collect()
}

/// Radarr's `AggregateLanguages`: the indexer's languages (`given`) when it
/// gave some, else the title's without those only the movie's title brought;
/// the indexer's multi languages (`multi`) for a "multi" release; the movie's
/// language when nothing is left, and it in place of `Original`. Without a
/// movie: the indexer's languages, else the title's.
#[must_use]
pub fn release_languages(
    parsed: &ParsedMovieInfo,
    release_title: &str,
    given: &[i32],
    multi: &[i32],
    movie: Option<LanguageMovie<'_>>,
) -> Vec<i32> {
    let Some(movie) = movie else {
        return if given.is_empty() {
            ids(&parsed.languages)
        } else {
            given.to_vec()
        };
    };
    let mut languages = if given.is_empty() {
        let mut tokens = if parsed.simple_release_title.is_empty() {
            parsed.release_title.clone()
        } else {
            parsed.simple_release_title.clone()
        };
        let normalized_tokens = normalize_movie_title(&tokens);
        let mut removed: Vec<i32> = Vec::new();
        let title_languages = parse_movie_languages(movie.title);
        if !title_languages.contains(&MovieLanguage::UNKNOWN) {
            let normalized_title = normalize_movie_title(movie.title);
            // Radarr finds the title in the normalized tokens and cuts that
            // span from the raw ones.
            if let Some(start) = normalized_tokens.find(&normalized_title)
                && let Some(span) = tokens.get(start..start + normalized_title.len())
            {
                let span = span.to_owned();
                tokens = tokens.replacen(&span, "", 1);
                removed.extend(ids(&title_languages));
            }
        }
        let still_there = ids(&parse_movie_languages(&tokens));
        removed.retain(|id| !still_there.contains(id));
        ids(&parsed.languages)
            .into_iter()
            .filter(|id| !removed.contains(id))
            .collect()
    } else {
        given.to_vec()
    };
    if !release_title.trim().is_empty()
        && !multi.is_empty()
        && has_multiple_movie_languages(release_title)
    {
        if only_unknown(&languages) {
            languages = multi.to_vec();
        } else {
            for id in multi {
                if !languages.contains(id) {
                    languages.push(*id);
                }
            }
        }
    }
    if only_unknown(&languages) {
        languages = vec![movie.original_language];
    }
    if let Some(position) = languages
        .iter()
        .position(|id| *id == MovieLanguage::ORIGINAL.id)
    {
        languages.remove(position);
        if languages.contains(&movie.original_language) {
            languages.push(MovieLanguage::UNKNOWN.id);
        } else {
            languages.push(movie.original_language);
        }
    }
    languages
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_parser::movie_title_parser::parse_movie_title;

    const ENGLISH: i32 = 1;
    const FRENCH: i32 = 2;
    const GERMAN: i32 = 4;

    fn languages(
        title: &str,
        given: &[i32],
        multi: &[i32],
        movie: &str,
        original: i32,
    ) -> Vec<i32> {
        let parsed = parse_movie_title(title, false).expect("parses");
        release_languages(
            &parsed,
            title,
            given,
            multi,
            Some(LanguageMovie {
                title: movie,
                original_language: original,
            }),
        )
    }

    #[test]
    fn the_movies_language_fills_in_and_titles_dont_count() {
        // Radarr's AggregateLanguagesFixture cases.
        assert_eq!(
            languages(
                "Movie.Title.2008.WEB-DL.1080p",
                &[],
                &[],
                "Movie Title",
                FRENCH
            ),
            [FRENCH]
        );
        assert_eq!(
            languages(
                "Movie.Title.2008.French.WEB-DL.1080p",
                &[],
                &[],
                "Movie Title",
                ENGLISH
            ),
            [FRENCH]
        );
        assert_eq!(
            languages(
                "Movie.Title.2008.WEB-DL.1080p",
                &[GERMAN],
                &[],
                "Movie Title",
                FRENCH
            ),
            [GERMAN]
        );
        assert_eq!(
            languages(
                "The.Italian.Job.2008.WEB-DL.1080p",
                &[],
                &[],
                "The Italian Job",
                ENGLISH
            ),
            [ENGLISH],
            "the language in the movie's title isn't the release's"
        );
        assert_eq!(
            languages(
                "Movie.Title.2008.MULTi.WEB-DL.1080p",
                &[],
                &[FRENCH, GERMAN],
                "Movie Title",
                ENGLISH
            ),
            [FRENCH, GERMAN]
        );
        assert_eq!(
            languages(
                "Movie.Title.2008.French.MULTi.WEB-DL.1080p",
                &[],
                &[FRENCH, GERMAN],
                "Movie Title",
                ENGLISH
            ),
            [FRENCH, GERMAN]
        );
    }
}
