//! `POST /api/v5/seasonpass` (upstream's v5 `SeasonPassController`; D115):
//! series' and seasons' monitored flags and a monitoring choice applied
//! to many series at once (the index's Update Monitoring).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use chrono::Local;
use denkeeper_api::{SeasonPassRequest, parse_monitor};
use denkeeper_db::library::{self, SeasonChoice};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;

/// Answers 204. Every series changes in one transaction; an unknown series id
/// changes nothing and is a 404 (upstream fails on it too). Without
/// `monitoringOptions` episodes keep their flags; `monitor` missing in
/// it is upstream's `unknown` (its older rules).
pub async fn update(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let request: SeasonPassRequest = read_body(&headers, &body, "season pass")?;
    let monitor = match &request.monitoring_options {
        None => None,
        Some(options) => Some(match options.monitor.as_deref() {
            None => library::MonitorType::Unknown,
            Some(text) => parse_monitor(text).ok_or_else(|| {
                ApiError::BadRequest(format!("Invalid monitoringOptions.monitor: {text}"))
            })?,
        }),
    };
    let today = Local::now().date_naive();
    let mut transaction = api.pool.begin().await?;
    for series in &request.series {
        let seasons: Vec<SeasonChoice> = series
            .seasons
            .iter()
            .map(|season| SeasonChoice {
                season_number: season.season_number,
                monitored: season.monitored,
            })
            .collect();
        let found = library::apply_season_pass(
            &mut transaction,
            series.id,
            series.monitored,
            &seasons,
            monitor,
            today,
        )
        .await?;
        if !found {
            return Err(ApiError::NotFound);
        }
    }
    transaction.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
