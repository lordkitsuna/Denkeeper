//! The Music page's Albums view (D198, 23f): the library's albums that
//! have track files, as cards, filtered, searched and paged in the
//! database.

use chrono::NaiveDate;
use sqlx::PgPool;

/// Which albums the Albums view's filter keeps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AlbumOrigin {
    #[default]
    All,
    /// Albums from MusicBrainz.
    MusicBrainz,
    /// Local albums (D198), made from their files' tags.
    Local,
}

impl AlbumOrigin {
    /// `albums.local` as the filter wants it; `None` for both.
    fn local(self) -> Option<bool> {
        match self {
            Self::All => None,
            Self::MusicBrainz => Some(false),
            Self::Local => Some(true),
        }
    }
}

/// Which page of albums [`album_cards`] reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumCardQuery {
    pub origin: AlbumOrigin,
    /// Kept when the album's title or its artist's name contains it,
    /// letter case aside; empty keeps every album.
    pub search: String,
    /// From 1; past the last page reads the last.
    pub page: i64,
    /// Albums a page; at least 1.
    pub page_size: i64,
}

impl Default for AlbumCardQuery {
    fn default() -> Self {
        Self {
            origin: AlbumOrigin::All,
            search: String::new(),
            page: 1,
            page_size: 50,
        }
    }
}

/// An album with track files, as its card shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumCard {
    pub id: i32,
    pub foreign_album_id: String,
    pub title: String,
    pub release_date: Option<NaiveDate>,
    /// API v1's `MediaCover`s, `[{coverType, remoteUrl}]`.
    pub images: serde_json::Value,
    pub local: bool,
    pub artist_name: String,
    pub foreign_artist_id: String,
    /// The monitored release's tracks, and those of them with a file.
    pub track_count: i64,
    pub track_file_count: i64,
}

/// A page of [`AlbumCard`]s.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumCards {
    pub cards: Vec<AlbumCard>,
    /// Every album the filter and search keep.
    pub total: i64,
    /// The page read: the one asked for, within the pages there are.
    pub page: i64,
}

/// The library artists' albums with at least one track file, kept by
/// `query`'s origin and search, by artist sort name, then release date
/// (undated last), then title; one page of them.
///
/// # Errors
/// The database's.
pub async fn album_cards(pool: &PgPool, query: &AlbumCardQuery) -> Result<AlbumCards, sqlx::Error> {
    let local = query.origin.local();
    let search = query.search.trim();
    let total = sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "count!"
        FROM albums al
        JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        JOIN artist_metadata m ON m.id = al.artist_metadata_id
        WHERE EXISTS (SELECT 1 FROM track_files f WHERE f.album_id = al.id)
          AND ($1::bool IS NULL OR al.local = $1)
          AND ($2::text = '' OR strpos(lower(al.title), lower($2)) > 0
               OR strpos(lower(m.name), lower($2)) > 0)
        "#,
        local,
        search,
    )
    .fetch_one(pool)
    .await?;
    let size = query.page_size.max(1);
    let pages = ((total + size - 1) / size).max(1);
    let page = query.page.clamp(1, pages);
    let cards = sqlx::query_as!(
        AlbumCard,
        r#"
        SELECT al.id, al.foreign_album_id, al.title, al.release_date, al.images, al.local,
               m.name AS artist_name, m.foreign_artist_id,
               stats.total AS "track_count!", stats.with_files AS "track_file_count!"
        FROM albums al
        JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        JOIN artist_metadata m ON m.id = al.artist_metadata_id
        CROSS JOIN LATERAL (
            SELECT count(t.id) AS total, count(t.track_file_id) AS with_files
            FROM album_releases r
            JOIN tracks t ON t.album_release_id = r.id
            WHERE r.album_id = al.id AND r.monitored
        ) stats
        WHERE EXISTS (SELECT 1 FROM track_files f WHERE f.album_id = al.id)
          AND ($1::bool IS NULL OR al.local = $1)
          AND ($2::text = '' OR strpos(lower(al.title), lower($2)) > 0
               OR strpos(lower(m.name), lower($2)) > 0)
        ORDER BY lower(a.sort_name), a.id, al.release_date, lower(al.title), al.id
        LIMIT $3 OFFSET $4
        "#,
        local,
        search,
        size,
        (page - 1) * size,
    )
    .fetch_all(pool)
    .await?;
    Ok(AlbumCards { cards, total, page })
}
