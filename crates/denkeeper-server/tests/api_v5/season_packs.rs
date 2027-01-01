//! A season missing an episode moved onto its season pack (D257): the
//! wait the option sets, the pack chosen, the replacement written before
//! the grab, and the single downloads removed only once each has seeded
//! its indexer's seed time and the margin.

use denkeeper_db::library::{self, Coverage, NewEpisodeFile};
use denkeeper_server::search::season_pack_fill::fill_season_packs;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::command;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::{
    automatic_setup, episode_id, finished_torrent, import_folders, magnet_item, torznab_feed,
    write_file,
};

const DAY: i64 = 86_400;

/// A finished single of S01E0`episode` seeding for `days`.
fn single(n: u8, episode: i64, days: i64) -> Value {
    json!({
        "hashString": format!("{:040x}", n),
        "name": format!("Possible.Agents.S01E0{episode}.720p.HDTV.x264-GRP"),
        "downloadDir": "/downloads",
        "totalSize": 1000,
        "leftUntilDone": 0,
        "isFinished": true,
        "status": 6,
        "labels": ["tv-sonarr"],
        "eta": -1,
        "secondsSeeding": days * DAY,
    })
}

async fn fill(pool: &PgPool) -> String {
    fill_season_packs(pool, &command("FillSeasonPacks", json!({})))
        .await
        .unwrap()
        .unwrap()
}

async fn set_option(pool: &PgPool, options: Value) {
    sqlx::query("UPDATE media_management_config SET settings = settings || $1 WHERE id = 1")
        .bind(options)
        .execute(pool)
        .await
        .unwrap();
}

/// Each single still waited on: (hash, removed).
async fn singles(pool: &PgPool) -> Vec<(String, bool)> {
    sqlx::query_as(
        "SELECT lower(t.download_id), d.removed_at IS NOT NULL
         FROM season_replacement_downloads d JOIN tracked_downloads t ON t.id = d.tracked_download_id
         ORDER BY t.download_id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_season_missing_an_episode_moves_onto_its_pack_and_sheds_seeded_singles(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    // The indexer asks five days' seed time.
    sqlx::query(r#"UPDATE indexers SET settings = settings || '{"seedCriteria.seedTime": 7200}'"#)
        .execute(&pool)
        .await
        .unwrap();
    // S01E01 and S01E02 on disk in HDTV-720p; S01E03 missing.
    let second = i32::try_from(episode_id(&app, show.series, 1, 2).await).unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let second_file = library::insert_episode_file(
        &mut connection,
        &NewEpisodeFile {
            series_id: show.series,
            relative_path: "Season 1/s01e02.mkv".to_owned(),
            size: 1000,
            scene_name: None,
            release_group: Some("GRP".to_owned()),
            quality: json!({}),
        },
        &[Coverage {
            episode_id: second,
            part: 0,
        }],
    )
    .await
    .unwrap();
    drop(connection);
    sqlx::query("UPDATE episode_files SET quality = $1 WHERE series_id = $2")
        .bind(json!({"quality": {"id": 4}, "revision": {"version": 1, "real": 0}}))
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    // Their singles in the client, seeding 20 and 8 days, imported.
    transmission.with(|state| state.torrents = vec![single(0xa1, 1, 20), single(0xa2, 2, 8)]);
    let folders = TestFolders::new();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &folders)
        .await
        .unwrap();
    // As Denkeeper's grabs from the indexer left them.
    sqlx::query("UPDATE tracked_downloads SET state = 'imported', indexer = 'Jackett tracker'")
        .execute(&pool)
        .await
        .unwrap();
    for (hash, file) in [(0xa1_u8, show.file), (0xa2, second_file)] {
        sqlx::query(
            "INSERT INTO download_files (tracked_download_id, relative_path, size, state, episode_file_id)
             SELECT id, 'x.mkv', 1000, 'imported', $2 FROM tracked_downloads
             WHERE upper(download_id) = upper($1)",
        )
        .bind(format!("{hash:040x}"))
        .bind(file)
        .execute(&pool)
        .await
        .unwrap();
    }
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("sd", "Possible.Agents.S01.SDTV.XviD-GRP", 0x51),
            magnet_item("pack", "Possible.Agents.S01.720p.HDTV.x264-GRP", 0x52),
        ]);
    });

    assert_eq!(
        fill(&pool).await,
        "Replacing seasons missing episodes is off",
        "off by default"
    );
    set_option(&pool, json!({"seasonPackFill": "seed"})).await;
    assert_eq!(
        fill(&pool).await,
        "0 season(s) moved onto their pack; 0 searched, 1 waiting",
        "one single has seeded 8 of its 5 + 7 days"
    );
    set_option(
        &pool,
        json!({"seasonPackFill": "time", "seasonPackFillHours": 1_000_000}),
    )
    .await;
    assert_eq!(
        fill(&pool).await,
        "0 season(s) moved onto their pack; 0 searched, 1 waiting",
        "the fixture's episode aired less than a wait of 114 years ago"
    );
    assert!(
        transmission.calls("torrent-add").is_empty() && fake.requests().is_empty(),
        "nothing searched or grabbed while waiting"
    );

    set_option(&pool, json!({"seasonPackFill": "noLimit"})).await;
    assert_eq!(
        fill(&pool).await,
        "1 season(s) moved onto their pack; 1 searched, 0 waiting"
    );
    let added = transmission.calls("torrent-add");
    assert_eq!(added.len(), 1, "{added:?}");
    assert!(
        added[0].to_string().contains(&format!("{:040x}", 0x52)),
        "the HDTV pack, not the SDTV one, which would lose quality: {added:?}"
    );
    let (state, download_id): (String, String) =
        sqlx::query_as("SELECT state, download_id FROM season_replacements")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, "grabbed");
    assert!(
        denkeeper_db::downloads::grabbed_season_replacement(
            &pool,
            show.series,
            &download_id.to_lowercase()
        )
        .await
        .unwrap()
        .is_some(),
        "the pack's import finds its replacement, in any case"
    );
    assert_eq!(
        singles(&pool).await,
        [
            (format!("{:040x}", 0xa1), false),
            (format!("{:040x}", 0xa2), false)
        ],
        "both singles written with the replacement"
    );
    assert_eq!(
        fill(&pool).await,
        "No season is missing episodes",
        "a season under way isn't searched again"
    );

    // Nothing goes before the pack has replaced the season.
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &folders)
        .await
        .unwrap();
    assert!(transmission.calls("torrent-remove").is_empty());
    sqlx::query("UPDATE season_replacements SET state = 'imported'")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &folders)
        .await
        .unwrap();
    let removed = transmission.calls("torrent-remove");
    assert_eq!(removed.len(), 1, "{removed:?}");
    assert!(
        removed[0]
            .to_string()
            .to_lowercase()
            .contains(&format!("{:040x}", 0xa1)),
        "the single seeded 20 days: {removed:?}"
    );
    assert_eq!(
        singles(&pool).await,
        [
            (format!("{:040x}", 0xa1), true),
            (format!("{:040x}", 0xa2), false)
        ]
    );
    // Once the other has seeded its goal and the margin, it goes too.
    transmission.with(|state| state.torrents = vec![single(0xa2, 2, 13)]);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &folders)
        .await
        .unwrap();
    assert_eq!(
        singles(&pool).await,
        [
            (format!("{:040x}", 0xa1), true),
            (format!("{:040x}", 0xa2), true)
        ],
        "the first found gone, the second removed"
    );
    assert_eq!(transmission.calls("torrent-remove").len(), 2);
}

/// The pack's import replaces the season's files though they are of the
/// same quality, which an import refuses as no upgrade otherwise, and
/// adds the missing episode; the replacement is then imported.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_pack_replaces_the_seasons_files_of_the_same_quality(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, _app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    // The fixture's file record for S01E01 has nothing on disk; its DVD
    // order swaps S01E01 and S01E02, so the aired order is picked (D246).
    sqlx::query("DELETE FROM episode_files WHERE id = $1")
        .bind(show.file)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE series SET numbering_chosen = true WHERE id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let season = folders.series.join("Season 1");
    for episode in [1, 2] {
        write_file(
            &season.join(format!("Possible Agents - S01E0{episode}.mkv")),
            1024,
        );
    }
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 2, "{scanned:?}");
    set_option(&pool, json!({"seasonPackFill": "noLimit"})).await;
    let name = "Possible.Agents.S01.720p.HDTV.x264-OTHER";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("pack", name, 0x52)]));
    assert_eq!(
        fill(&pool).await,
        "1 season(s) moved onto their pack; 1 searched, 0 waiting"
    );
    for episode in 1..=3 {
        write_file(
            &folders.downloads.join(name).join(format!(
                "Possible.Agents.S01E0{episode}.720p.HDTV.x264-OTHER.mkv"
            )),
            2048,
        );
    }
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 0x52),
            name,
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let files: Vec<(String, i64)> = sqlx::query_as(
        "SELECT relative_path, size FROM episode_files WHERE series_id = $1 ORDER BY relative_path",
    )
    .bind(show.series)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        files,
        (1..=3)
            .map(|episode| (
                format!("Season 1/Possible.Agents.S01E0{episode}.720p.HDTV.x264-OTHER.mkv"),
                2048
            ))
            .collect::<Vec<_>>(),
        "the pack's files replace the season's and fill the gap"
    );
    let state: String = sqlx::query_scalar("SELECT state FROM season_replacements")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "imported");
}
