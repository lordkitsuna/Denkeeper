//! [`update_scene_numbering`]: upstream's `XemService` handling a series
//! update: XEM's mappings become the series' scene ordering (D77).

use std::collections::BTreeSet;

use denkeeper_db::library::{
    self, ExternalProvider, NewOrdering, OrderingProvider, OrderingSeason, SceneSource, SceneTitle,
};
use denkeeper_db::sqlx::{self, Connection, PgPool};

use super::scene_numbers::scene_entries;
use super::xem_client::XemClient;

/// What an update did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SceneUpdate {
    /// XEM has nothing for the series (or it has no TVDB id).
    NotMapped,
    /// XEM couldn't be reached; what was there stays.
    Unavailable,
    /// The scene ordering now has this many entries.
    Updated(usize),
    /// XEM no longer maps the series: its scene ordering is gone.
    Cleared,
    /// XEM's mappings name none of the episodes: the scene ordering
    /// there was stays.
    Kept,
}

const KIND: &str = "scene";
const REFERENCE: &str = "xem";

/// Reads XEM's mappings for the series and rebuilds its scene ordering
/// from TMDB's aired order (standing in for TVDB's, which XEM numbers).
/// Upstream only maps series in official order; here every series has
/// TMDB's aired order, whatever its display ordering.
///
/// # Errors
/// The database's; XEM's are logged and reported as `Unavailable`.
pub async fn update_scene_numbering(
    pool: &PgPool,
    xem: &XemClient,
    series_id: i32,
) -> Result<SceneUpdate, sqlx::Error> {
    let Some(series) = library::get_series(pool, series_id).await? else {
        return Ok(SceneUpdate::NotMapped);
    };
    let tvdb_id = library::series_external_id(pool, series_id, ExternalProvider::Tvdb)
        .await?
        .and_then(|id| id.parse::<i32>().ok())
        .filter(|id| *id > 0);
    let Some(tvdb_id) = tvdb_id else {
        return if series.use_scene_numbering {
            clear(pool, series_id).await
        } else {
            Ok(SceneUpdate::NotMapped)
        };
    };
    // XEM's scene names, mapped numbering or not (D79); unreachable, the
    // titles there stay.
    if let Some(names) = xem.names().await {
        let titles: Vec<SceneTitle> = names
            .get(&tvdb_id)
            .map(|names| {
                names
                    .iter()
                    .map(|name| SceneTitle {
                        title: name.title.clone(),
                        scene_season_number: name.season,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut connection = pool.acquire().await?;
        library::replace_scene_titles(&mut connection, series_id, &titles).await?;
    }
    let mapped = xem.mapped_series().await;
    if mapped.is_empty() {
        tracing::debug!("scene numbering is not available");
        return Ok(SceneUpdate::Unavailable);
    }
    if !mapped.contains(&tvdb_id) && !series.use_scene_numbering {
        return Ok(SceneUpdate::NotMapped);
    }
    let mappings = match xem.mappings(tvdb_id).await {
        Ok(mappings) => mappings,
        Err(error) => {
            tracing::warn!(series_id, %error, "scene numbering not updated");
            return Ok(SceneUpdate::Unavailable);
        }
    };
    if mappings.is_empty() && !series.use_scene_numbering {
        return Ok(SceneUpdate::NotMapped);
    }

    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let orderings = library::orderings_of(&mut transaction, series_id).await?;
    let Some(official) = orderings.iter().find(|ordering| {
        ordering.provider == OrderingProvider::Tmdb && ordering.kind == "official"
    }) else {
        return Ok(SceneUpdate::NotMapped);
    };
    let numbers = library::ordering_numbers(&mut *transaction, official.id).await?;
    let entries = scene_entries(&numbers, &mappings);
    // Mappings that land on no episode (TMDB's aired order short of
    // TVDB's, or numbered otherwise) say nothing new: the numbers stored
    // stay, where upstream resets them. Our own guard.
    let stored = orderings
        .iter()
        .any(|ordering| ordering.provider == OrderingProvider::Scene && ordering.kind == KIND);
    if stored
        && !mappings.is_empty()
        && !entries
            .iter()
            .any(|entry| entry.source == SceneSource::Mapped)
    {
        tracing::warn!(
            series_id,
            mappings = mappings.len(),
            "no XEM mapping matches an episode: scene numbering kept as it was"
        );
        return Ok(SceneUpdate::Kept);
    }
    if entries.is_empty() {
        drop(transaction);
        return clear(pool, series_id).await;
    }
    let ordering_id = library::upsert_ordering(
        &mut transaction,
        series_id,
        &NewOrdering {
            provider: OrderingProvider::Scene,
            kind: KIND.to_owned(),
            provider_ref: Some(REFERENCE.to_owned()),
            name: "Scene (XEM)".to_owned(),
        },
    )
    .await?;
    library::replace_scene_entries(&mut transaction, ordering_id, &entries).await?;
    let seasons: BTreeSet<i32> = entries
        .iter()
        .map(|entry| entry.number.season_number)
        .collect();
    let seasons: Vec<OrderingSeason> = seasons
        .into_iter()
        .map(|season_number| OrderingSeason {
            season_number,
            title: None,
            images: Vec::new(),
        })
        .collect();
    library::sync_ordering_seasons(&mut transaction, ordering_id, &seasons, None).await?;
    library::set_use_scene_numbering(&mut *transaction, series_id, true).await?;
    transaction.commit().await?;
    tracing::debug!(series_id, entries = entries.len(), "XEM mapping updated");
    Ok(SceneUpdate::Updated(entries.len()))
}

/// Removes the scene ordering, giving the display back to TMDB's aired
/// order if it was the display one.
async fn clear(pool: &PgPool, series_id: i32) -> Result<SceneUpdate, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let orderings = library::orderings_of(&mut transaction, series_id).await?;
    let scene = orderings
        .iter()
        .find(|ordering| ordering.provider == OrderingProvider::Scene && ordering.kind == KIND);
    if let Some(scene) = scene {
        if scene.is_display
            && let Some(official) = orderings.iter().find(|ordering| {
                ordering.provider == OrderingProvider::Tmdb && ordering.kind == "official"
            })
        {
            library::set_display_ordering(&mut transaction, series_id, official.id).await?;
        }
        library::delete_ordering(&mut transaction, scene.id).await?;
    }
    library::set_use_scene_numbering(&mut *transaction, series_id, false).await?;
    transaction.commit().await?;
    Ok(SceneUpdate::Cleared)
}
