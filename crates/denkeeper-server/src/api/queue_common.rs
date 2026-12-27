//! What the queues share: Sonarr's (`/api/v5/queue`), Radarr's
//! (`/api/v3/queue`; D138, D139) and Lidarr's (`/api/v1/queue`; D177).
//! The RSS sync a held release waits for, a grab's failure as an answer,
//! the bulk request, a removal's client step and an ignored download's
//! history data; and for the movie and music queues, the removal's
//! arguments and their paging.

use axum::body::Bytes;
use axum::http::HeaderMap;
use chrono::{DateTime, Utc};
use denkeeper_db::commands::command_names;
use denkeeper_db::downloads::{self, TrackedDownload};
use denkeeper_db::sqlx::PgPool;
use denkeeper_download::RemoveData;
use denkeeper_profiles::Library;

use crate::api::api_error::ApiError;
use crate::api::query::{Paging, Query};
use crate::search::grab::{GrabError, connect};
use crate::search::pending::GrabNowError;

/// When the RSS sync runs next, for a held release's due time (upstream's
/// `PendingReleaseService` adds the RSS interval as set).
#[derive(Debug, Clone, Copy)]
pub(crate) struct RssSchedule {
    /// The `RssSync` task's interval; 15 minutes without the task.
    interval: chrono::Duration,
    /// Its last run (or start) plus the interval; `now` if it never ran.
    next: DateTime<Utc>,
}

impl RssSchedule {
    /// The `RssSync` task's schedule as it stands at `now`.
    pub(crate) async fn read(pool: &PgPool, now: DateTime<Utc>) -> Result<Self, ApiError> {
        let task = denkeeper_db::commands::scheduled_tasks(pool)
            .await?
            .into_iter()
            .find(|task| task.name == command_names::RSS_SYNC);
        let interval = chrono::Duration::minutes(i64::from(
            task.as_ref().map_or(15, |task| task.interval_minutes),
        ));
        let next = task
            .and_then(|task| task.last_execution.max(task.last_start))
            .map_or(now, |last| last + interval);
        Ok(Self { interval, next })
    }

    /// When a release published at `published` and held `delay_minutes`
    /// is due: at the next RSS sync if its delay is over by then, else at
    /// the sync after the delay.
    pub(crate) fn due(self, published: DateTime<Utc>, delay_minutes: i32) -> DateTime<Utc> {
        let estimated = published + chrono::Duration::minutes(i64::from(delay_minutes));
        if estimated < self.next {
            self.next
        } else {
            estimated + self.interval
        }
    }
}

/// A grab of a held release that failed, as the queues answer it: 409 when
/// the release is gone or can't be fetched (or dry run mode planned it),
/// 503 when no client takes it.
pub(crate) fn grab_failure(error: GrabNowError) -> ApiError {
    match error {
        GrabNowError::Unavailable(message) => ApiError::Conflict(message),
        // Grabbed or dropped since the route found it: not a pending item.
        GrabNowError::NotHeld => ApiError::NotFound,
        GrabNowError::Grab(GrabError::Release(message) | GrabError::Gone(message)) => {
            ApiError::Conflict(format!("Getting release from indexer failed: {message}"))
        }
        GrabNowError::Grab(GrabError::Client(message)) => ApiError::Unavailable(message),
        GrabNowError::Grab(GrabError::Planned) => {
            ApiError::Conflict(GrabError::Planned.to_string())
        }
        GrabNowError::Grab(GrabError::Database(error)) | GrabNowError::Database(error) => {
            error.into()
        }
    }
}

/// The queues' bulk body: the queue ids.
#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct BulkRequest {
    pub(crate) ids: Vec<i32>,
}

impl BulkRequest {
    /// The JSON body, read as upstream's binder reads it.
    pub(crate) fn read(headers: &HeaderMap, body: &Bytes) -> Result<Self, ApiError> {
        crate::api::body::read_body(headers, body, "queue items")
    }
}

/// What a movie or music removal's query asks (Radarr's and Lidarr's
/// `RemoveAction` arguments); the shows' queue maps its `removalMethod`
/// and `blocklistMethod` onto it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Removal {
    pub(crate) remove_from_client: bool,
    pub(crate) blocklist: bool,
    pub(crate) skip_redownload: bool,
    pub(crate) change_category: bool,
}

impl Removal {
    /// The arguments; the client removes the download unless asked not to.
    pub(crate) fn from_query(query: &Query) -> Result<Self, ApiError> {
        Ok(Self {
            remove_from_client: query.bool("removeFromClient", true)?,
            blocklist: query.bool("blocklist", false)?,
            skip_redownload: query.bool("skipRedownload", false)?,
            change_category: query.bool("changeCategory", false)?,
        })
    }
}

/// How a removal's client step went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientStep {
    /// Dry run mode planned it instead (D178): nothing else happens, the
    /// download stays tracked, unblocklisted.
    Planned,
    /// The client removed the download or changed its category: the row
    /// stops being tracked once the rest is done.
    Done,
    /// Neither was asked: no client was reached.
    Skipped,
}

/// How [`client_step`] answers a client that can't be built from its
/// stored settings. The libraries differ here, each kept as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnbuiltClient {
    /// 400 with the error alone (the shows' queue).
    BadRequest,
    /// 503 naming the client, as when the client fails (the movies' and
    /// music's).
    Unavailable,
}

/// The client part of a tracked `Remove` (Sonarr's, Radarr's and
/// Lidarr's): with `removeFromClient` the client removes the download
/// (and its data), with `changeCategory` it gets the post-import
/// category. 400 when the download's client is gone, 503 when the client
/// fails; a client that can't be built is answered as `unbuilt` says.
pub(crate) async fn client_step(
    pool: &PgPool,
    row: &TrackedDownload,
    removal: Removal,
    library: Library,
    unbuilt: UnbuiltClient,
) -> Result<ClientStep, ApiError> {
    if !removal.remove_from_client && !removal.change_category {
        return Ok(ClientStep::Skipped);
    }
    let client = downloads::download_client(pool, row.download_client_id)
        .await?
        .ok_or_else(|| ApiError::BadRequest("The download's client no longer exists".to_owned()))?;
    if crate::dry_run::instead(
        pool,
        &crate::dry_run::Planned {
            library: Some(library),
            kind: if removal.remove_from_client {
                crate::dry_run::PlannedKind::RemoveDownload
            } else {
                crate::dry_run::PlannedKind::MarkImported
            },
            subject: &row.view.title,
            source: &client.definition.name,
            target: "",
        },
    )
    .await
    {
        return Ok(ClientStep::Planned);
    }
    let done = match connect(&client, library) {
        Ok(connection) if removal.remove_from_client => connection
            .remove(&row.view.download_id, RemoveData::Delete)
            .await
            .map_err(|error| error.to_string()),
        Ok(connection) => connection
            .mark_imported(&row.view.download_id)
            .await
            .map_err(|error| error.to_string()),
        Err(error) if unbuilt == UnbuiltClient::BadRequest => {
            return Err(ApiError::BadRequest(error.to_string()));
        }
        Err(error) => Err(error.to_string()),
    };
    done.map_err(|error| ApiError::Unavailable(format!("{}: {error}", client.definition.name)))?;
    Ok(ClientStep::Done)
}

/// An ignored download's `downloadIgnored` history data (upstream's
/// `HistoryService.Handle(DownloadIgnoredEvent)`), the keys in the order
/// the queues wrote them; a key without a value is left out. Each library
/// gives its own `download_client` (the shows' and movies' the client's
/// implementation, music's its name), `download_client_name` (music's
/// none) and `release_type` (the shows' only).
pub(crate) fn ignored_data(
    row: &TrackedDownload,
    download_client: Option<String>,
    download_client_name: Option<String>,
    release_group: Option<String>,
    release_type: Option<String>,
) -> serde_json::Value {
    let mut data = serde_json::Map::new();
    let mut put = |key: &str, value: Option<String>| {
        if let Some(value) = value {
            data.insert(key.to_owned(), serde_json::Value::String(value));
        }
    };
    put("downloadClient", download_client);
    put("downloadClientName", download_client_name);
    put("message", Some("Manually ignored".to_owned()));
    put("releaseGroup", release_group);
    put("size", Some(row.view.total_size.to_string()));
    put("indexer", row.indexer.clone());
    put("releaseType", release_type);
    serde_json::Value::Object(data)
}

/// Radarr's and Lidarr's queue page of `items`: past the last page, the
/// page `total / pageSize` (they divide whole numbers before the ceiling),
/// at least 1. Returns the paging as answered, with the page's items.
pub(crate) fn whole_page<T: Clone>(items: &[T], paging: Paging) -> (Paging, Vec<T>) {
    let total = i32::try_from(items.len()).unwrap_or(i32::MAX);
    let mut paging = paging;
    let mut on_page = paging.slice(items);
    if on_page.is_empty() && paging.page > 1 {
        paging.page = (total / paging.page_size).max(1);
        on_page = paging.slice(items);
    }
    (paging, on_page)
}
