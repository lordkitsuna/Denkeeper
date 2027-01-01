//! `/series/{slug}/season/{number}/pack`: Replace with Season Pack (D258),
//! the season's move onto its pack (D257) by hand. The page shows how far
//! each download of the season has seeded against its goal and the
//! margin, with the shortest seed time so far for the user to judge;
//! searches the packs that lose nothing against the season's files (the
//! results fetched by the page's script, `?list=1`); and on confirmation
//! grabs the one picked, whose import replaces the season's files. The
//! singles are then removed once seeded, as for the automatic move.

use std::time::Duration;

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_db::downloads;
use denkeeper_db::library::{self, EpisodeFilter};
use serde::Deserialize;

use crate::search::grab::ReleaseSource;
use crate::search::season_pack_fill::{moves_season, pack_choices, pack_request};
use crate::search::series_judge::SeriesJudge;
use crate::season_packs::fill_settings;
use crate::season_packs::replacement::{self, StartedBy};
use crate::season_packs::seed_status::{self, SeedRow, Seeding};
use crate::ui::form::{field, posted};
use crate::ui::format::format_bytes;
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_summary;
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// `12 d 4 h`, `5 h 10 min`, `12 min`.
fn span(duration: Duration) -> String {
    let minutes = duration.as_secs() / 60;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes} min"),
        (0, _) => format!("{hours} h {minutes} min"),
        _ => format!("{days} d {hours} h"),
    }
}

/// Where a download stands, in words.
fn seeding_text(seeding: Seeding) -> String {
    match seeding {
        Seeding::Met => "Seeded its goal and the margin".to_owned(),
        Seeding::Left(left) => format!("{} to go", span(left)),
        Seeding::NoGoal => "Its indexer sets no seed time: you decide".to_owned(),
        Seeding::NotReported => "Its client doesn't report seed time".to_owned(),
        Seeding::Gone => "No longer in its client".to_owned(),
        Seeding::NotTorrent => "Usenet: nothing to seed".to_owned(),
    }
}

struct DownloadRow {
    title: String,
    episodes: String,
    client: String,
    seeded: String,
    goal: String,
    status: String,
    done: bool,
}

fn download_row(row: &SeedRow) -> DownloadRow {
    DownloadRow {
        title: row.title.clone(),
        episodes: row
            .episodes
            .iter()
            .map(|episode| format!("E{episode:02}"))
            .collect::<Vec<_>>()
            .join(", "),
        client: row.client_name.clone(),
        seeded: row.seeded.map(span).unwrap_or_default(),
        goal: row.goal.map(span).unwrap_or_default(),
        status: seeding_text(row.seeding),
        done: row.seeding.done(),
    }
}

/// A replacement as the page shows it.
struct ReplacementView {
    state: &'static str,
    release: String,
    message: Option<String>,
    /// Singles removed of those it waits on.
    removed: usize,
    singles: usize,
}

struct PackRow {
    /// `indexer id:guid`, as the confirmation posts it.
    key: String,
    title: String,
    quality: String,
    size: String,
    indexer: String,
}

#[derive(Template)]
#[template(path = "series_season_pack.html")]
struct SeasonPackPage {
    frame: PageFrame,
    back: String,
    heading: String,
    notice: Option<String>,
    margin: String,
    rows: Vec<DownloadRow>,
    shortest: Option<String>,
    problems: Vec<String>,
    all_done: bool,
    /// Files of the season no known download is behind.
    unknown: usize,
    missing: usize,
    replacement: Option<ReplacementView>,
    /// The packs are being searched: the script fetches `list_url`.
    searching: bool,
    search_url: String,
    list_url: String,
}

#[derive(Template)]
#[template(path = "series_season_pack_list.html")]
struct PackList {
    action: String,
    season: i32,
    packs: Vec<PackRow>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct PackQuery {
    /// `1`: the page opens searching.
    search: Option<String>,
    /// `1`: only the pack list, for the page's script.
    list: Option<String>,
    notice: Option<String>,
}

/// The season's monitored episodes without a file.
async fn missing_episodes(
    ui: &UiState,
    series_id: i32,
    season: i32,
) -> Result<Vec<i32>, denkeeper_db::sqlx::Error> {
    Ok(library::episode_views(
        &ui.pool,
        &EpisodeFilter {
            series_ids: Some(vec![series_id]),
            season_number: Some(season),
            ..EpisodeFilter::default()
        },
    )
    .await?
    .into_iter()
    .filter(|episode| episode.monitored && episode.episode_file_id.is_none())
    .map(|episode| episode.id)
    .collect())
}

/// `GET`: the seed status and the last replacement; with `?search=1` the
/// pack list's place, and with `?list=1` the list alone, searched now and
/// kept in the release cache for the confirmation.
pub async fn show(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path((slug, season)): Path<(String, i32)>,
    Query(query): Query<PackQuery>,
) -> Response {
    let here = format!("/series/{slug}/season/{season}/pack");
    let series = match series_summary::series_by_slug(&ui, &slug).await {
        // Never the specials (D258, D260).
        Ok(Some(_)) if season < 1 => return other_pages::not_found_page(&ui, &viewer, &here),
        Ok(Some((series, _))) => series,
        Ok(None) => return other_pages::not_found_page(&ui, &viewer, &here),
        Err(error) => return page_frame::server_error(&error),
    };
    let missing = match missing_episodes(&ui, series.id, season).await {
        Ok(missing) => missing,
        Err(error) => return page_frame::server_error(&error),
    };
    let action = format!("{}{here}", ui.url_base);
    if query.list.as_deref() == Some("1") {
        return pack_list(&ui, series.id, season, &missing, action).await;
    }
    let settings = match fill_settings::season_pack_settings(&ui.pool).await {
        Ok(settings) => settings,
        Err(error) => return page_frame::server_error(&error),
    };
    let seeds =
        match seed_status::season_seeds(&ui.pool, series.id, season, settings.seed_margin).await {
            Ok(seeds) => seeds,
            Err(error) => return page_frame::server_error(&error),
        };
    let known: std::collections::HashSet<i32> =
        match downloads::season_file_downloads(&ui.pool, series.id, season).await {
            Ok(found) => found.iter().map(|download| download.episode_id).collect(),
            Err(error) => return page_frame::server_error(&error),
        };
    let with_files = match library::episode_views(
        &ui.pool,
        &EpisodeFilter {
            series_ids: Some(vec![series.id]),
            season_number: Some(season),
            ..EpisodeFilter::default()
        },
    )
    .await
    {
        Ok(episodes) => episodes
            .iter()
            .filter(|episode| episode.episode_file_id.is_some() && !known.contains(&episode.id))
            .count(),
        Err(error) => return page_frame::server_error(&error),
    };
    let replacement = match downloads::latest_season_replacement(&ui.pool, series.id, season).await
    {
        Ok(Some(found)) => {
            let singles = downloads::replacement_singles(&ui.pool, found.id)
                .await
                .unwrap_or_default();
            Some(ReplacementView {
                state: match found.state.as_str() {
                    "grabbing" => "Grabbing the pack",
                    "grabbed" => "The pack is downloading; its import replaces the season",
                    "imported" => "The pack replaced the season; singles go once seeded",
                    _ => "Didn't happen",
                },
                release: found.release_title,
                message: found.message,
                removed: singles
                    .iter()
                    .filter(|(_, removed)| removed.is_some())
                    .count(),
                singles: singles.len(),
            })
        }
        Ok(None) => None,
        Err(error) => return page_frame::server_error(&error),
    };
    let page = SeasonPackPage {
        frame: PageFrame::new(
            &ui,
            &viewer,
            &format!("{}: Replace Season {season} with Its Pack", series.title),
            &here,
        ),
        back: format!("{}/series/{slug}#season-{season}", ui.url_base),
        heading: format!("Replace Season {season} with Its Pack"),
        notice: query.notice.filter(|notice| !notice.is_empty()),
        margin: span(settings.seed_margin),
        rows: seeds.rows.iter().map(download_row).collect(),
        shortest: seeds.shortest_seeded().map(span),
        problems: seeds.problems.clone(),
        all_done: seeds.all_done(),
        unknown: with_files,
        missing: missing.len(),
        replacement,
        searching: query.search.as_deref() == Some("1"),
        search_url: format!("{action}?search=1"),
        list_url: format!("{action}?list=1"),
    };
    page_frame::render(&page, StatusCode::OK)
}

/// The packs that may replace the season, searched now.
async fn pack_list(
    ui: &UiState,
    series_id: i32,
    season: i32,
    missing: &[i32],
    action: String,
) -> Response {
    let found = async {
        let identities = library::series_identities(&ui.pool).await?;
        let queue = downloads::queue_downloads(&ui.pool).await?;
        pack_choices(
            &ui.pool,
            &identities,
            &queue,
            series_id,
            season,
            missing,
            true,
        )
        .await
    };
    let packs = match found.await {
        Ok(Some(choices)) => choices.packs,
        Ok(None) => Vec::new(),
        Err(error) => return page_frame::server_error(&error),
    };
    ui.api().releases().store(&packs).await;
    let list = PackList {
        action,
        season,
        packs: packs
            .iter()
            .map(|decision| PackRow {
                key: format!("{}:{}", decision.indexer_id, decision.release.guid),
                title: decision.release.title.clone(),
                quality: decision
                    .parsed
                    .as_ref()
                    .map(|parsed| parsed.quality.quality.name.to_string())
                    .unwrap_or_default(),
                size: format_bytes(decision.release.size),
                indexer: decision.indexer.clone(),
            })
            .collect(),
    };
    page_frame::render(&list, StatusCode::OK)
}

/// `POST`: grabs the pack picked (`pack`, `indexer id:guid`, found in the
/// release cache and judged again), starting the replacement; back to the
/// page with what happened.
pub async fn replace(
    State(ui): State<UiState>,
    Path((slug, season)): Path<(String, i32)>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let back = |notice: &str| {
        let notice: String = form_urlencoded::byte_serialize(notice.as_bytes()).collect();
        Redirect::to(&format!(
            "{}/series/{slug}/season/{season}/pack?notice={notice}",
            ui.url_base
        ))
        .into_response()
    };
    if season < 1 {
        return (
            StatusCode::NOT_FOUND,
            "The specials aren't replaced by a pack",
        )
            .into_response();
    }
    if field(&posted, "confirm") != Some("yes") {
        return (StatusCode::BAD_REQUEST, "The replacement wasn't confirmed").into_response();
    }
    let Some((indexer_id, guid)) = field(&posted, "pack")
        .and_then(|key| key.split_once(':'))
        .and_then(|(id, guid)| Some((id.parse::<i32>().ok()?, guid.to_owned())))
    else {
        return back("Pick a pack first.");
    };
    let series_id = match library::series_id_by_slug(&ui.pool, &slug).await {
        Ok(Some(id)) => id,
        Ok(None) => return back("The series is gone."),
        Err(error) => return page_frame::server_error(&error),
    };
    let Some(decision) = ui.api().releases().find(indexer_id, &guid).await else {
        return back("That search is more than 30 minutes old: search again.");
    };
    let judged = async {
        let queue = downloads::queue_downloads(&ui.pool).await?;
        let judge = SeriesJudge::load(&ui.pool, series_id, &queue).await?;
        let missing = missing_episodes(&ui, series_id, season).await?;
        Ok::<_, denkeeper_db::sqlx::Error>(judge.map(|judge| (judge, missing)))
    };
    let (judge, missing) = match judged.await {
        Ok(Some(judged)) => judged,
        Ok(None) => return back("The series is gone."),
        Err(error) => return page_frame::server_error(&error),
    };
    if !moves_season(&decision, &judge, season, &missing) {
        return back("The pack no longer fits the season: search again.");
    }
    let request = pack_request(decision, &judge, ReleaseSource::UserInvokedSearch);
    match replacement::replace_season(&ui.pool, &request, season, StartedBy::Manual).await {
        Ok(_) => back("The pack was sent to the download client; its import replaces the season."),
        Err(error) => back(&error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_read_in_days_hours_or_minutes() {
        assert_eq!(span(Duration::from_secs(12 * 60)), "12 min");
        assert_eq!(span(Duration::from_secs(5 * 3600 + 600)), "5 h 10 min");
        assert_eq!(
            span(Duration::from_secs(12 * 86_400 + 4 * 3600 + 59)),
            "12 d 4 h"
        );
        assert_eq!(
            seeding_text(Seeding::Left(Duration::from_secs(2 * 86_400))),
            "2 d 0 h to go"
        );
    }
}
