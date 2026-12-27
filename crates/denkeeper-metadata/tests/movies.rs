//! Movies end to end (D99): a fake TMDB serving a fictional movie, looked
//! up, added and refreshed into a real PostgreSQL 19. Run:
//! DATABASE_URL=postgres://... cargo test -p denkeeper-metadata --features db-tests
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use denkeeper_db::Secret;
use denkeeper_db::movies::{self, NewMovie};
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_metadata::{MovieRefreshError, lookup_movies, refresh_movie};
use serde_json::{Value, json};
use sqlx::PgPool;

/// A fictional movie; nothing here is real TMDB data.
const MOVIE: i64 = 910_001;

fn details(title: &str) -> Value {
    json!({
        "id": MOVIE, "imdb_id": "tt9100010", "title": title, "original_title": "Possible Heist",
        "original_language": "en", "overview": "A crew plans one last job.",
        "release_date": "2021-03-05", "runtime": 118, "homepage": "https://example.invalid/heist",
        "popularity": 3.5, "vote_average": 6.8, "vote_count": 210,
        "poster_path": "/poster.jpg", "backdrop_path": "/fanart.jpg",
        "genres": [{"id": 80, "name": "Crime"}],
        "production_companies": [{"name": "Imaginary Pictures"}],
        "belongs_to_collection": {"id": 920_001, "name": "Possible Heist Collection"},
        "alternative_titles": {"titles": [{"iso_3166_1": "DE", "title": "Der letzte Coup"}]},
        "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [
            {"type": 3, "release_date": "2021-03-05T00:00:00.000Z", "certification": "PG-13"},
            {"type": 4, "release_date": "2021-04-20T00:00:00.000Z", "certification": ""}
        ]}]},
        "videos": {"results": [{"key": "trailer1", "site": "YouTube", "type": "Trailer", "official": true}]},
        "keywords": {"keywords": [{"id": 1, "name": "heist"}]},
        "translations": {"translations": [
            {"iso_639_1": "pt", "iso_3166_1": "BR", "data": {"title": "O Último Golpe", "overview": "Um último trabalho."}},
            {"iso_639_1": "de", "iso_3166_1": "AT", "data": {"title": "Der letzte Coup", "overview": ""}},
            {"iso_639_1": "xx", "iso_3166_1": "XX", "data": {"title": "Ein Coup", "overview": ""}},
            {"iso_639_1": "fr", "iso_3166_1": "FR", "data": {"title": "", "overview": "Un dernier coup."}}
        ]}
    })
}

fn client(fake: &FakeTmdb) -> TmdbClient {
    TmdbClient::with_base_url(
        Secret::new("test-key".to_owned()),
        fake.base_url.clone(),
        Duration::ZERO,
    )
    .unwrap()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movies_are_looked_up_added_and_refreshed(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    let tmdb = client(&fake);
    fake.serve(&format!("/movie/{MOVIE}"), details("Possible Heist"));
    fake.serve(
        "/find/tt9100010",
        json!({"tv_results": [], "movie_results": [{"id": MOVIE, "title": "Possible Heist"}]}),
    );
    fake.serve(
        "/search/movie",
        json!({"results": [{"id": MOVIE, "title": "Possible Heist", "release_date": "2021-03-05",
                            "poster_path": "/poster.jpg"}]}),
    );

    let by_id = lookup_movies(&tmdb, "imdb:tt9100010", "US").await.unwrap();
    assert_eq!(by_id.len(), 1);
    let found = &by_id[0];
    assert_eq!(found.title_slug, format!("possible-heist-{MOVIE}"));
    assert_eq!(found.metadata.certification.as_deref(), Some("PG-13"));
    assert_eq!(found.metadata.status, "released");
    let by_title = lookup_movies(&tmdb, "Possible Heist (2021)", "US")
        .await
        .unwrap();
    assert_eq!(by_title[0].metadata.year, 2021);
    let searched = fake
        .seen()
        .into_iter()
        .find(|seen| seen.path == "/search/movie")
        .unwrap();
    assert!(searched.query.contains("year=2021"), "{}", searched.query);
    assert!(
        lookup_movies(&tmdb, "tmdb:1", "US")
            .await
            .unwrap()
            .is_empty(),
        "unknown id"
    );

    let mut connection = pool.acquire().await.unwrap();
    let tag: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('films') RETURNING id")
        .fetch_one(&mut *connection)
        .await
        .unwrap();
    let id = movies::insert_movie(
        &mut connection,
        &NewMovie {
            metadata: found.metadata.clone(),
            title_slug: found.title_slug.clone(),
            path: "/movies/Possible Heist (2021)".to_owned(),
            monitored: true,
            minimum_availability: "released".to_owned(),
            quality_profile_id: 1,
            tags: vec![tag],
            add_options: Some(json!({"searchForMovie": false})),
        },
    )
    .await
    .unwrap();
    drop(connection);
    let added = movies::movie(&pool, id).await.unwrap().unwrap();
    assert_eq!(added.tags, [tag]);
    assert_eq!(
        added.collection_title.as_deref(),
        Some("Possible Heist Collection")
    );
    assert_eq!(added.last_refreshed, None, "adding isn't a refresh");
    let titles = movies::alternative_titles(&pool, &[id]).await.unwrap();
    assert_eq!(titles.len(), 1);
    assert_eq!(titles[0].2, "Der letzte Coup");

    // A refresh writes TMDB's changes; the user's settings stay.
    fake.serve(&format!("/movie/{MOVIE}"), details("Possible Heist: Redux"));
    refresh_movie(&pool, &tmdb, id, "US").await.unwrap();
    let refreshed = movies::movie(&pool, id).await.unwrap().unwrap();
    assert_eq!(refreshed.title, "Possible Heist: Redux");
    assert_eq!(refreshed.sort_title, "possible heist redux");
    assert_eq!(refreshed.path, "/movies/Possible Heist (2021)");
    assert!(
        refreshed.last_refreshed.is_some(),
        "a refresh records when it ran"
    );
    assert_eq!(refreshed.youtube_trailer_id.as_deref(), Some("trailer1"));
    // Radarr's CleanMovieTitle, and the translations with Radarr's
    // language ids: Portuguese (Brazil) by country, German by language
    // alone, Unknown for a code Radarr lacks; none without a title (D127).
    assert_eq!(refreshed.clean_title, "possibleheistredux");
    let translated: Vec<(String, String, i32)> = movies::translations(&pool, &[id])
        .await
        .unwrap()
        .into_iter()
        .map(|(_, t)| (t.title, t.clean_title, t.language_id))
        .collect();
    assert_eq!(
        translated,
        [
            ("Ein Coup".to_owned(), "eincoup".to_owned(), 0),
            ("Der letzte Coup".to_owned(), "derletztecoup".to_owned(), 4),
            ("O Último Golpe".to_owned(), "oultimogolpe".to_owned(), 30),
        ]
    );
    // What movie matching loads (D128).
    let identities = movies::movie_identities(&pool).await.unwrap();
    assert_eq!(identities.len(), 1);
    let identity = &identities[0];
    assert_eq!(
        (identity.id, identity.tmdb_id, identity.year),
        (id, 910_001, 2021)
    );
    assert_eq!(identity.imdb_id.as_deref(), Some("tt9100010"));
    assert_eq!(identity.clean_title, "possibleheistredux");
    assert_eq!(
        identity.clean_original_title.as_deref(),
        Some("possibleheist")
    );
    assert_eq!(identity.alternative_titles, ["derletztecoup"]);
    assert_eq!(
        identity.translations,
        ["oultimogolpe", "derletztecoup", "eincoup"]
    );

    // A title chosen among its others is kept by refreshes (D191).
    assert!(
        !movies::set_title_choice(&pool, id, Some("Not Its Title"))
            .await
            .unwrap(),
        "a title the movie lacks is refused"
    );
    assert!(
        movies::set_title_choice(&pool, id, Some("Der letzte Coup"))
            .await
            .unwrap(),
        "one of the movie's translations can be chosen"
    );
    let choices = movies::title_choices(&pool, id).await.unwrap().unwrap();
    assert_eq!(choices.tmdb_title, "Possible Heist: Redux");
    assert_eq!(choices.chosen.as_deref(), Some("Der letzte Coup"));
    assert_eq!(choices.others, ["Possible Heist", "Der letzte Coup"]);
    fake.serve(
        &format!("/movie/{MOVIE}"),
        details("Possible Heist: Reloaded"),
    );
    refresh_movie(&pool, &tmdb, id, "US").await.unwrap();
    let kept = movies::movie(&pool, id).await.unwrap().unwrap();
    assert_eq!(kept.title, "Der letzte Coup");
    assert_eq!(
        kept.clean_title, "possibleheistreloaded",
        "matching keeps TMDB's"
    );
    let choices = movies::title_choices(&pool, id).await.unwrap().unwrap();
    assert_eq!(choices.tmdb_title, "Possible Heist: Reloaded");
    assert!(
        movies::set_title_choice(&pool, id, None).await.unwrap(),
        "the chosen title can be cleared"
    );
    let back = movies::movie(&pool, id).await.unwrap().unwrap();
    assert_eq!(back.title, "Possible Heist: Reloaded");

    // Gone from TMDB: kept, marked deleted.
    fake.forget(&format!("/movie/{MOVIE}"));
    refresh_movie(&pool, &tmdb, id, "US").await.unwrap();
    let gone = movies::movie(&pool, id).await.unwrap().unwrap();
    assert_eq!(gone.status, "deleted");
    assert!(
        matches!(
            refresh_movie(&pool, &tmdb, id + 1, "US").await,
            Err(MovieRefreshError::MissingMovie(_))
        ),
        "refreshing a movie that is not stored fails"
    );
    assert!(
        movies::delete_movie(&pool, id).await.unwrap(),
        "a stored movie is deleted"
    );
    assert!(
        movies::translations(&pool, &[id]).await.unwrap().is_empty(),
        "deleting a movie removes its translations"
    );
    assert!(
        movies::alternative_titles(&pool, &[id])
            .await
            .unwrap()
            .is_empty(),
        "deleting a movie removes its alternative titles"
    );
}
