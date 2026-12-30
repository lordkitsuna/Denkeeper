//! Media info read with a stand-in ffprobe (D241), against a real
//! PostgreSQL 19. Its own test binary: the ffprobe in use is the
//! process's, as it is for a server.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test media_info
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`.
#![allow(clippy::unwrap_used)]

use axum::http::StatusCode;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_test_support::app::{TestApp, TestFolders};
use denkeeper_test_support::fixtures::{MOVIE, tmdb_client};
use denkeeper_test_support::http::send;
use denkeeper_test_support::program::stand_in_program;
use serde_json::{Value, json};
use sqlx::PgPool;

/// A stand-in ffprobe: 10-bit AV1 at 1920x800 with Japanese audio, and
/// a commentary in English, for every file.
fn stand_in(folder: &std::path::Path) -> std::path::PathBuf {
    let program = folder.join("ffprobe");
    stand_in_program(
        &program,
        r#"#!/bin/sh
case "$*" in
  *-show_pixel_formats*)
    echo '{"pixel_formats": [{"name": "yuv420p10le", "components": [{"bit_depth": 10}]}]}' ;;
  *)
    echo '{"streams": [{"codec_type": "video", "codec_name": "av1", "width": 1920, "height": 800,
      "pix_fmt": "yuv420p10le"},
      {"codec_type": "audio", "codec_name": "flac", "channel_layout": "stereo", "tags": {"language": "jpn"}},
      {"codec_type": "audio", "codec_name": "aac", "channel_layout": "stereo",
       "tags": {"language": "eng", "title": "Commentary"}}],
      "format": {"format_name": "matroska,webm"}}' ;;
esac
"#,
    );
    program
}

fn movie_details() -> Value {
    json!({
        "id": MOVIE, "imdb_id": "tt9100010", "title": "Possible Heist",
        "original_title": "Possible Heist", "original_language": "en",
        "overview": "A crew plans one last job.", "release_date": "2021-03-05",
        "runtime": 118, "popularity": 3.5, "vote_average": 6.8, "vote_count": 210,
        "poster_path": "/poster.jpg", "genres": [{"id": 80, "name": "Crime"}],
        "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [
            {"type": 3, "release_date": "2021-03-05T00:00:00.000Z", "certification": "PG-13"}
        ]}]}
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_scan_takes_the_videos_resolution_and_audio_languages(pool: PgPool) {
    let programs = tempfile::tempdir().unwrap();
    assert!(
        denkeeper_server::media_info::probe::init_with(stand_in(programs.path())).await,
        "the stand-in answers as ffprobe"
    );
    let folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = TestApp::new(pool.clone())
        .with_stub_commands(&["RefreshMovie", "RefreshCollections"])
        .with_tmdb(Some(tmdb_client(&tmdb)))
        .with_folders(folders.cloned())
        .router();
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = i32::try_from(added.body["id"].as_i64().unwrap()).unwrap();
    let folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    // A source in the name, no resolution: the extension alone would
    // guess 720p.
    std::fs::write(
        folder.join("Possible.Heist.2021.BluRay.AV1-GRP.mkv"),
        vec![7_u8; 2048],
    )
    .unwrap();

    let scan = || async {
        denkeeper_server::import::movie_disk_scan::scan_movie(&pool, &folders.cloned(), movie_id)
            .await
            .unwrap()
    };
    let stored = || async {
        sqlx::query_as::<_, (i32, Vec<i32>, Option<Value>)>(
            "SELECT quality_id, languages, media_info FROM movie_files WHERE movie_id = $1",
        )
        .bind(movie_id)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    assert_eq!(scan().await.added, 1, "the file is the movie's");
    let (quality, languages, media) = stored().await;
    assert_eq!(
        quality, 7,
        "Bluray-1080p: the name's source, the video's size"
    );
    assert_eq!(
        languages,
        [MovieLanguage::JAPANESE.id],
        "the audio's language, past the commentary"
    );
    let media = media.unwrap();
    assert_eq!(
        (
            &media["width"],
            &media["videoFormat"],
            &media["videoBitDepth"]
        ),
        (&json!(1920), &json!("av1"), &json!(10)),
        "the model is kept on the row: {media}"
    );

    // With Analyse video files off, a file already in the library isn't
    // read (upstream's `EnableMediaInfo`).
    sqlx::query("DELETE FROM movie_files WHERE movie_id = $1")
        .bind(movie_id)
        .execute(&pool)
        .await
        .unwrap();
    let settings = send(&app, "GET", "/api/v3/config/mediamanagement", None).await;
    let mut changed = settings.body.clone();
    changed["enableMediaInfo"] = json!(false);
    let put = send(
        &app,
        "PUT",
        &format!("/api/v3/config/mediamanagement/{}", settings.body["id"]),
        Some(changed),
    )
    .await;
    assert_eq!(put.status, StatusCode::ACCEPTED, "{}", put.body);
    assert_eq!(scan().await.added, 1, "recorded again");
    let (quality, _, media) = stored().await;
    assert_eq!(quality, 6, "Bluray-720p, the extension's guess");
    assert_eq!(media, None, "nothing was read");
}
