//! Lidarr's `/api/v1/wanted/missing` and `/api/v1/wanted/cutoff` (D177):
//! albums missing tracks and albums below their profile's cutoff, paged,
//! with the album's own reads by id. Ported from Lidarr's
//! `MissingController` and `CutoffController` (GPLv3, Copyright Team
//! Lidarr).

use axum::Json;
use axum::extract::{Path, RawQuery, State};
use chrono::Utc;
use denkeeper_api::PagingResource;
use denkeeper_db::music::{self, AlbumSelection, WantedAlbum};
use serde_json::Value;

use crate::api::album_routes::{album_resource, album_with_artist};
use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::artist_routes::{ArtistContext, Covers, resource as artist_json};
use crate::api::query::Query;
use crate::music_search::music_search_commands::music_qualities_below_cutoff;

/// Lidarr's Wanted sort keys (case ignored), as its pages send them;
/// anything else is the release date.
const SORT_KEYS: [&str; 5] = [
    "artists.sortName",
    "albums.title",
    "albumType",
    "releaseDate",
    "albums.lastSearchTime",
];

/// Sorts `albums` by Lidarr's key, then by id so pages are stable.
fn sort_albums(albums: &mut [WantedAlbum], key: &str, ascending: bool) {
    albums.sort_by(|a, b| {
        let order = match key {
            "artists.sortName" => a.artist_sort_name.cmp(&b.artist_sort_name),
            "albums.title" => a.title.cmp(&b.title),
            "albumType" => a.album_type.cmp(&b.album_type),
            "albums.lastSearchTime" => a.last_search_time.cmp(&b.last_search_time),
            _ => a.release_date.cmp(&b.release_date),
        };
        let order = if ascending { order } else { order.reverse() };
        order.then(a.id.cmp(&b.id))
    });
}

/// A page of `albums` (all of them, before paging) as Lidarr's
/// `PagingResource` of album resources: by release date, newest first,
/// unless asked otherwise; with each album's artist when
/// `includeArtist` is set.
async fn page(
    api: &ApiState,
    query: &Query,
    mut albums: Vec<WantedAlbum>,
) -> Result<PagingResource<Value>, ApiError> {
    let page = query.int("page")?.unwrap_or(1).max(1);
    let page_size = query.int("pageSize")?.unwrap_or(10).max(1);
    let key = query
        .text("sortKey")
        .map(str::trim)
        .and_then(|key| SORT_KEYS.iter().find(|name| name.eq_ignore_ascii_case(key)))
        .copied()
        .unwrap_or("releaseDate");
    let ascending = query
        .text("sortDirection")
        .is_some_and(|direction| direction.trim().eq_ignore_ascii_case("ascending"));
    sort_albums(&mut albums, key, ascending);
    let total = albums.len();
    let size = usize::try_from(page_size).unwrap_or(10);
    let skip = usize::try_from(page - 1)
        .unwrap_or_default()
        .saturating_mul(size);
    let ids: Vec<i32> = albums
        .iter()
        .skip(skip)
        .take(size)
        .map(|album| album.id)
        .collect();
    let views = if ids.is_empty() {
        Vec::new()
    } else {
        music::album_views(
            &api.pool,
            &AlbumSelection {
                album_ids: Some(ids.clone()),
                ..AlbumSelection::default()
            },
        )
        .await?
    };
    let include_artist = query.bool("includeArtist", false)?;
    let (artists, context) = if include_artist {
        // The page's artists only (D181).
        let mut shown: Vec<i32> = views.iter().map(|view| view.artist_id).collect();
        shown.sort_unstable();
        shown.dedup();
        (
            music::artist_views_of(&api.pool, &shown).await?,
            Some(ArtistContext::load_for(api, &shown).await?),
        )
    } else {
        (Vec::new(), None)
    };
    let covers = Covers::of(api);
    let records = ids
        .iter()
        .filter_map(|id| views.iter().find(|view| view.id == *id))
        .map(|view| {
            let mut resource = album_resource(view, true, &covers);
            if let Some(context) = &context
                && let Some(artist) = artists.iter().find(|artist| artist.id == view.artist_id)
            {
                resource["artist"] = artist_json(artist, context);
            }
            resource
        })
        .collect();
    Ok(PagingResource {
        page,
        page_size,
        sort_key: Some(key.to_owned()),
        sort_direction: if ascending { "ascending" } else { "descending" }.to_owned(),
        total_records: i32::try_from(total).unwrap_or(i32::MAX),
        records,
    })
}

/// `GET /api/v1/wanted/missing`: released albums missing a track of
/// their monitored release; monitored ones of monitored artists unless
/// `monitored=false`.
pub async fn missing(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let monitored = query.bool("monitored", true)?;
    let albums =
        music::wanted_missing_albums(&api.pool, monitored, Utc::now().date_naive()).await?;
    Ok(Json(page(&api, &query, albums).await?))
}

/// `GET /api/v1/wanted/cutoff`: albums with a track file below their
/// artist's profile's cutoff; monitored as `missing`.
pub async fn cutoff(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let monitored = query.bool("monitored", true)?;
    let (profiles, qualities) = music_qualities_below_cutoff(&api.pool).await?;
    let albums = if profiles.is_empty() {
        Vec::new()
    } else {
        music::cutoff_unmet_albums(&api.pool, monitored, &profiles, &qualities).await?
    };
    Ok(Json(page(&api, &query, albums).await?))
}

/// `GET /api/v1/wanted/missing/{id}` and `/cutoff/{id}`: the album with
/// its artist, as `/api/v1/album/{id}`.
pub async fn album(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(album_with_artist(&api, id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn album(id: i32, sort_name: &str, released: Option<(i32, u32, u32)>) -> WantedAlbum {
        WantedAlbum {
            id,
            artist_id: 1,
            artist_sort_name: sort_name.to_owned(),
            title: format!("Album {id}"),
            album_type: "Album".to_owned(),
            release_date: released.and_then(|(y, m, d)| NaiveDate::from_ymd_opt(y, m, d)),
            last_search_time: None,
        }
    }

    #[test]
    fn albums_sort_by_lidarrs_keys_then_id() {
        let mut albums = vec![
            album(1, "B", Some((2001, 1, 1))),
            album(2, "A", Some((2005, 1, 1))),
            album(3, "A", Some((2001, 1, 1))),
        ];
        sort_albums(&mut albums, "releaseDate", false);
        let ids: Vec<i32> = albums.iter().map(|album| album.id).collect();
        assert_eq!(ids, [2, 1, 3], "newest first, ties by id");
        sort_albums(&mut albums, "artists.sortName", true);
        let ids: Vec<i32> = albums.iter().map(|album| album.id).collect();
        assert_eq!(ids, [2, 3, 1]);
    }
}
