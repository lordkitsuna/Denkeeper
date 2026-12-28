//! The running commands at the foot of the sidebar (D219), and
//! `/system/activity`, which sends that block alone.

use axum::http::StatusCode;
use denkeeper_db::sqlx::PgPool;
use denkeeper_test_support::html;
use denkeeper_test_support::page::{Call, send, sign_in};

use crate::{app, setup, signed_in};

/// A command row as the queue would hold it: `started` ones with a lease.
/// `number` keeps two commands of one name apart (one active per body).
async fn add_command(
    pool: &PgPool,
    number: i32,
    name: &str,
    status: &str,
    trigger: &str,
    message: Option<&str>,
) {
    sqlx::query(
        "INSERT INTO commands (name, body, trigger, status, message,
                               started_at, lease_owner, lease_expires_at)
         VALUES ($1, jsonb_build_object('number', $5::int4), $2, $3, $4,
                 CASE WHEN $3 = 'started' THEN now() END,
                 CASE WHEN $3 = 'started' THEN gen_random_uuid() END,
                 CASE WHEN $3 = 'started' THEN now() + interval '1 hour' END)",
    )
    .bind(name)
    .bind(trigger)
    .bind(status)
    .bind(message)
    .bind(number)
    .execute(pool)
    .await
    .unwrap();
}

/// The sidebar block's element in `page`.
fn block(page: &str) -> html::Element<'_> {
    html::elements(page, "div")
        .into_iter()
        .find(|element| element.has_attribute("data-sidebar-activity"))
        .unwrap_or_else(|| panic!("the page has the sidebar block: {page}"))
}

/// The running commands' texts in `page`'s block.
fn running(page: &str) -> Vec<String> {
    html::elements(block(page).inner_html(), "li")
        .iter()
        .map(html::Element::text)
        .collect()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_sidebar_shows_running_commands_on_every_page(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    // Idle: the block is there for the script, but hidden and empty.
    let idle = signed_in(&app, "GET", "/series", &cookie, None).await;
    assert_eq!(idle.status, StatusCode::OK, "{}", idle.body);
    assert!(
        block(&idle.body).has_attribute("hidden") && running(&idle.body).is_empty(),
        "nothing shown when idle: {}",
        idle.body
    );
    assert!(
        !idle.body.contains("queued</span>"),
        "no queued count when idle: {}",
        idle.body
    );

    // Housekeeping alone (running or queued) still shows nothing.
    add_command(
        &pool,
        1,
        "RefreshMonitoredDownloads",
        "started",
        "scheduled",
        None,
    )
    .await;
    add_command(&pool, 2, "CheckHealth", "queued", "scheduled", None).await;
    add_command(&pool, 3, "ImportListSync", "queued", "scheduled", None).await;
    let housekeeping = signed_in(&app, "GET", "/series", &cookie, None).await;
    assert!(
        block(&housekeeping.body).has_attribute("hidden"),
        "housekeeping is hidden: {}",
        housekeeping.body
    );

    // A search running with a message, an import list sync someone asked
    // for, and a season search waiting.
    add_command(
        &pool,
        4,
        "EpisodeSearch",
        "started",
        "manual",
        Some("Searching 3 episodes"),
    )
    .await;
    add_command(&pool, 5, "ImportListSync", "started", "manual", None).await;
    add_command(&pool, 6, "SeasonSearch", "queued", "manual", None).await;
    let busy = signed_in(&app, "GET", "/series", &cookie, None).await;
    let shown = block(&busy.body);
    assert!(
        !shown.has_attribute("hidden"),
        "the block shows: {}",
        busy.body
    );
    assert_eq!(
        running(&busy.body),
        vec![
            "Episode Search Searching 3 episodes".to_owned(),
            "Import List Sync".to_owned()
        ],
        "the running commands, by their task names, with the message; \
         housekeeping left out"
    );
    assert!(
        html::has_text(
            shown.inner_html(),
            "span",
            "sidebar-task-message",
            "Searching 3 episodes"
        ),
        "the message is shown apart from the name: {}",
        busy.body
    );
    assert!(
        html::has_text(shown.inner_html(), "span", "sidebar-queued", "1 queued"),
        "only the season search counts as queued: {}",
        busy.body
    );
    assert!(
        html::has_link(shown.inner_html(), "/system/tasks"),
        "the block leads to System > Tasks: {}",
        busy.body
    );
    assert!(
        !shown.inner_html().contains("Refresh Monitored Downloads"),
        "housekeeping stays out of the list: {}",
        busy.body
    );

    // Any page has it, not only the system pages.
    let calendar = signed_in(&app, "GET", "/calendar", &cookie, None).await;
    assert_eq!(
        running(&calendar.body).len(),
        2,
        "the calendar has the block too: {}",
        calendar.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_activity_fragment_sends_the_block_alone_to_signed_in_viewers(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");

    let anonymous = send(&app, Call::get("/system/activity")).await;
    assert_eq!(
        anonymous.location.as_deref(),
        Some("/login?returnUrl=/system/activity"),
        "signing in comes first: {}",
        anonymous.body
    );

    let cookie = sign_in(&app, false).await;
    let idle = signed_in(&app, "GET", "/system/activity", &cookie, None).await;
    assert_eq!(idle.status, StatusCode::OK, "{}", idle.body);
    assert!(
        block(&idle.body).has_attribute("hidden"),
        "an idle queue sends the hidden block: {}",
        idle.body
    );

    add_command(&pool, 1, "MoviesSearch", "started", "manual", None).await;
    add_command(&pool, 2, "AlbumSearch", "queued", "manual", None).await;
    add_command(&pool, 3, "ArtistSearch", "queued", "manual", None).await;
    let busy = signed_in(&app, "GET", "/system/activity", &cookie, None).await;
    assert_eq!(busy.status, StatusCode::OK, "{}", busy.body);
    assert!(
        !busy.body.contains("<nav") && !busy.body.contains("<html"),
        "only the block: {}",
        busy.body
    );
    assert_eq!(
        running(&busy.body),
        vec!["Movies Search".to_owned()],
        "the running search: {}",
        busy.body
    );
    assert!(
        html::has_text(&busy.body, "span", "sidebar-queued", "2 queued"),
        "the queued count: {}",
        busy.body
    );
}
