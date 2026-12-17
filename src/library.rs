// Musika — a keyboard-driven music player.
// Copyright (C) 2026 rPlakama <rPlakama@proton.me>
//
// This program is free software; you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation; either version 2 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program; if not, see <https://www.gnu.org/licenses/>.

//! `library.db` — artists, albums and songs metadata.
//!
//! The tables are replaced wholesale on every real sync; deletions on the
//! server are therefore reflected locally without any diffing.

#![expect(
    dead_code,
    reason = "browse queries are prepared before the library UI lands"
)]

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use sqlx::FromRow;
use sqlx::sqlite::SqlitePool;

use crate::api::{AlbumID3, ArtistID3, Child};
use crate::model::{Section, SectionKind};
use crate::sections::{
    SectionBucket, SectionGrouping, UNKNOWN_ALBUM, UNKNOWN_ARTIST, UNKNOWN_TITLE, alpha_rank,
    nocase_ltrim, nocase_ltrim_key, recent_expr, recent_month_expr, sections_from_buckets, tier,
    year_expr,
};

mod info;
mod sync;

pub use info::*;
pub use sync::*;

/// A row shaped for the search index rebuild.
#[derive(Debug, Clone, FromRow)]
pub struct SongSearchRow {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration: Option<i32>,
    pub play_count: Option<i64>,
}

/// What an API refresh changed, so the derived caches can be invalidated.
#[derive(Debug, Default, Clone)]
pub struct SyncChanges {
    pub albums: Vec<String>,
    pub artists: Vec<String>,
    /// Song ids whose indexed metadata changed or appeared.
    pub songs: Vec<String>,
    /// Cover ids whose album art changed or appeared.
    pub covers: Vec<String>,
    /// Rows removed because the server no longer lists them.
    pub removed: usize,
}

impl SyncChanges {
    /// True when this pass actually changed anything (the UI reload gate).
    pub fn any(&self) -> bool {
        !self.albums.is_empty()
            || !self.artists.is_empty()
            || !self.songs.is_empty()
            || !self.covers.is_empty()
            || self.removed > 0
    }
}

#[derive(Debug, FromRow, PartialEq, Hash)]
struct AlbumSnapshot {
    id: String,
    artist_id: Option<String>,
    name: String,
    artist: Option<String>,
    year: Option<i32>,
    genre: Option<String>,
    song_count: i64,
    duration: i64,
    cover_art: Option<String>,
    created: Option<String>,
}

impl AlbumSnapshot {
    fn from_album(album: &AlbumID3) -> Self {
        Self {
            id: album.id.clone(),
            artist_id: album.artist_id.clone(),
            name: album.name.clone(),
            artist: album.artist.clone(),
            year: album.year,
            genre: album.genre.clone(),
            song_count: i64::from(album.song_count),
            duration: i64::from(album.duration),
            cover_art: album.cover_art.clone(),
            created: album.created.clone(),
        }
    }
}

#[derive(Debug, FromRow, PartialEq, Hash)]
struct ArtistSnapshot {
    id: String,
    name: String,
    album_count: i32,
    cover_art: Option<String>,
    image_url: Option<String>,
}

impl ArtistSnapshot {
    fn from_artist(artist: &ArtistID3) -> Self {
        Self {
            id: artist.id.clone(),
            name: artist.name.clone(),
            album_count: artist.album_count,
            cover_art: artist.cover_art.clone(),
            image_url: artist.artist_image_url.clone(),
        }
    }
}

#[derive(Debug, FromRow, PartialEq, Hash)]
struct SongSnapshot {
    id: String,
    album_id: Option<String>,
    artist_id: Option<String>,
    title: String,
    album: Option<String>,
    artist: Option<String>,
    track: Option<i32>,
    disc_number: Option<i32>,
    year: Option<i32>,
    genre: Option<String>,
    duration: Option<i32>,
    bit_rate: Option<i32>,
    suffix: Option<String>,
    size: Option<i64>,
    path: Option<String>,
    cover_art: Option<String>,
    created: Option<String>,
}

impl SongSnapshot {
    fn from_child(song: &Child) -> Self {
        Self {
            id: song.id.clone(),
            album_id: song.album_id.clone(),
            artist_id: song.artist_id.clone(),
            title: song.title.clone(),
            album: song.album.clone(),
            artist: song.artist.clone(),
            track: song.track,
            disc_number: song.disc_number,
            year: song.year,
            genre: song.genre.clone(),
            duration: song.duration,
            bit_rate: song.bit_rate,
            suffix: song.suffix.clone(),
            size: song.size,
            path: song.path.clone(),
            cover_art: song.cover_art.clone(),
            created: song.created.clone(),
        }
    }
}

/// A compact, order-free identity for an unchanged row. The sync diff only
/// needs "same or different", so the old catalog is held as `id -> hash`
/// instead of one full snapshot per row: a 100k-track library drops from
/// tens of MB of strings to a few MB of ids and hashes while the new rows
/// are inserted.
pub async fn set_song_starred(pool: &SqlitePool, id: &str, on: bool) -> Result<()> {
    sqlx::query("UPDATE songs SET starred = CASE WHEN ?1 THEN ?2 ELSE NULL END WHERE id = ?3")
        .bind(on)
        .bind(crate::consts::now_secs().to_string())
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// The album's favourite flag (the fullscreen keybar heart).
pub async fn album_starred(pool: &SqlitePool, id: &str) -> Result<bool> {
    let starred: Option<String> = sqlx::query_scalar("SELECT starred FROM albums WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .flatten();
    Ok(starred.is_some())
}

/// UI-60: the album's user rating (0..=5, 0 = unrated).
pub async fn album_rating(pool: &SqlitePool, id: &str) -> Result<i64> {
    let rating: Option<i64> = sqlx::query_scalar("SELECT rating FROM albums WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .flatten();
    Ok(rating.unwrap_or(0).clamp(0, 5))
}

/// Live starred/rating state for a search page's albums (ARC-SEARCH: the
/// in-memory index carries the sync-time snapshot, but a heart or rating
/// write must show on the very next keystroke).
pub async fn album_states(
    pool: &SqlitePool,
    ids: &[String],
) -> Result<HashMap<String, (bool, i64)>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut states = HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(crate::cache::IN_BATCH) {
        let mut builder = sqlx::QueryBuilder::new(
            "SELECT id, CASE WHEN starred IS NOT NULL THEN 1 ELSE 0 END AS starred, rating
             FROM albums WHERE id IN (",
        );
        crate::cache::push_in_list(&mut builder, chunk);
        let rows: Vec<(String, i64, i64)> = builder.build_query_as().fetch_all(pool).await?;
        states.extend(
            rows.into_iter()
                .map(|(id, starred, rating)| (id, (starred != 0, rating))),
        );
    }
    Ok(states)
}

/// UI-60: records the album rating locally; the optimistic write is
/// reconciled by the next sync (the server row carries `userRating`).
pub async fn set_album_rating(pool: &SqlitePool, id: &str, rating: u8) -> Result<()> {
    sqlx::query("UPDATE albums SET rating = ?1 WHERE id = ?2")
        .bind(i64::from(rating.min(5)))
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Album twin of [`artist_song_ids`] — the container's ledger set.
pub async fn album_song_ids(pool: &SqlitePool, album_id: &str) -> Result<Vec<String>> {
    let ids = sqlx::query_scalar("SELECT id FROM songs WHERE album_id = ?1")
        .bind(album_id)
        .fetch_all(pool)
        .await?;
    Ok(ids)
}

/// The current `coverArt` id of many albums in one query, for callers that
/// already hold `&str` ids (a queue snapshot), avoiding one `String` clone per
/// album.
pub async fn album_covers_refs(
    pool: &SqlitePool,
    album_ids: &[&str],
) -> Result<std::collections::HashMap<String, String>> {
    if album_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let mut covers = std::collections::HashMap::new();
    for chunk in album_ids.chunks(crate::cache::IN_BATCH) {
        let mut builder = sqlx::QueryBuilder::new(
            "SELECT id, cover_art FROM albums WHERE cover_art IS NOT NULL AND id IN (",
        );
        crate::cache::push_in_list(&mut builder, chunk);
        let rows: Vec<(String, String)> = builder.build_query_as().fetch_all(pool).await?;
        covers.extend(rows);
    }
    Ok(covers)
}

/// The tracklists of many albums in one query — the mark window's album
/// coverage read (never one roundtrip per album).
pub async fn album_song_ids_of(
    pool: &SqlitePool,
    album_ids: &[String],
) -> Result<std::collections::HashMap<String, Vec<String>>> {
    if album_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let mut grouped: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for chunk in album_ids.chunks(crate::cache::IN_BATCH) {
        let mut builder =
            sqlx::QueryBuilder::new("SELECT album_id, id FROM songs WHERE album_id IN (");
        crate::cache::push_in_list(&mut builder, chunk);
        let rows: Vec<(String, String)> = builder.build_query_as().fetch_all(pool).await?;
        for (album_id, song_id) in rows {
            grouped.entry(album_id).or_default().push(song_id);
        }
    }
    Ok(grouped)
}

/// Album twin of [`set_song_starred`].
pub async fn set_album_starred(pool: &SqlitePool, id: &str, on: bool) -> Result<()> {
    sqlx::query("UPDATE albums SET starred = CASE WHEN ?1 THEN ?2 ELSE NULL END WHERE id = ?3")
        .bind(on)
        .bind(crate::consts::now_secs().to_string())
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Records that a sync was attempted even when the server reported no changes.
#[derive(Debug, Clone, FromRow)]
pub struct LibraryStatus {
    pub artists: i64,
    pub albums: i64,
    pub songs: i64,
    pub last_sync: Option<String>,
}

/// Row counts plus the time of the last sync, for [`LibraryStatus`].
pub async fn status(pool: &SqlitePool) -> Result<LibraryStatus> {
    let status = sqlx::query_as::<_, LibraryStatus>(
        "SELECT (SELECT COUNT(*) FROM artists) AS artists,
                (SELECT COUNT(*) FROM albums) AS albums,
                (SELECT COUNT(*) FROM songs) AS songs,
                (SELECT value FROM meta WHERE key = 'last_sync') AS last_sync",
    )
    .fetch_one(pool)
    .await?;
    Ok(status)
}

/// Every song id in the library, for derived-cache backfills.
pub async fn song_ids(pool: &SqlitePool) -> Result<Vec<String>> {
    let ids = sqlx::query_scalar("SELECT id FROM songs")
        .fetch_all(pool)
        .await?;
    Ok(ids)
}

/// Which of `ids` still exist in `songs`, in 500-id chunks.
///
/// The purge paths use this instead of materializing every library song: a
/// 100k-song catalog answering a 5k-row cache check should cost 5k ids, not
/// 100k.
pub async fn existing_song_ids(
    pool: &SqlitePool,
    ids: &[&str],
) -> Result<std::collections::HashSet<String>> {
    let mut existing = std::collections::HashSet::with_capacity(ids.len());
    for chunk in ids.chunks(crate::cache::IN_BATCH) {
        let mut builder =
            sqlx::QueryBuilder::<sqlx::Sqlite>::new("SELECT id FROM songs WHERE id IN (");
        crate::cache::push_in_list(&mut builder, chunk);
        let found: Vec<String> = builder.build_query_scalar().fetch_all(pool).await?;
        existing.extend(found);
    }
    Ok(existing)
}

/// CACHE-9: from the downloaded song ids, the album id -> downloaded-track
/// count and artist id -> downloaded-album count. The offline mode lists (and
/// counts) only what is actually available. Chunked so a large download set
/// stays under SQLite's bind limit.
pub async fn downloaded_owners(
    pool: &SqlitePool,
    song_ids: &[String],
) -> Result<(HashMap<String, i64>, HashMap<String, i64>)> {
    use sqlx::QueryBuilder;

    let mut album_counts: HashMap<String, i64> = HashMap::new();
    let mut artist_albums: HashMap<String, HashSet<String>> = HashMap::new();

    for chunk in song_ids.chunks(crate::cache::IN_BATCH) {
        let mut query =
            QueryBuilder::new("SELECT album_id, artist_id, COUNT(*) FROM songs WHERE id IN (");
        crate::cache::push_in_list(&mut query, chunk);
        query.push(" GROUP BY album_id, artist_id");
        let rows: Vec<(Option<String>, Option<String>, i64)> =
            query.build_query_as().fetch_all(pool).await?;

        for (album_id, artist_id, count) in rows {
            if let Some(album_id) = album_id {
                *album_counts.entry(album_id.clone()).or_insert(0) += count;
                if let Some(artist_id) = artist_id {
                    artist_albums.entry(artist_id).or_default().insert(album_id);
                }
            } else if let Some(artist_id) = artist_id {
                // A downloaded song without an album still keeps its artist
                // listable (zero albums, one song).
                artist_albums.entry(artist_id).or_default();
            }
        }
    }

    let artist_counts = artist_albums
        .into_iter()
        .map(|(artist, albums)| (artist, albums.len() as i64))
        .collect();

    Ok((album_counts, artist_counts))
}

/// Artists and albums matching `query` by case-insensitive substring, for the
/// floating search (songs come from the FTS index in `search.db`).
pub async fn search_artists_albums(
    pool: &SqlitePool,
    query: &str,
    limit: i64,
) -> Result<(Vec<ArtistRow>, Vec<AlbumRow>)> {
    // Search is prose, not a pattern: ignore punctuation like the FTS side.
    let query = crate::search::clean_query(query);
    if query.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let escaped = query
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let like = format!("%{escaped}%");

    let artist_sql = format!(
        "{ARTIST_SELECT} WHERE {ARTIST_HAS_ALBUM}
         AND name LIKE ?1 ESCAPE '\\' ORDER BY name LIMIT ?2"
    );
    let album_sql = format!(
        "{ALBUM_SELECT} WHERE name LIKE ?1 ESCAPE '\\' OR artist LIKE ?1 ESCAPE '\\'{} LIMIT ?2",
        album_order("Artist", true)
    );
    let artists_fut = sqlx::query_as::<_, ArtistRow>(sqlx::AssertSqlSafe(artist_sql))
        .bind(&like)
        .bind(limit)
        .fetch_all(pool);
    let albums_fut = sqlx::query_as::<_, AlbumRow>(sqlx::AssertSqlSafe(album_sql))
        .bind(&like)
        .bind(limit)
        .fetch_all(pool);
    let (artists, albums) = tokio::try_join!(artists_fut, albums_fut)?;
    Ok((artists, albums))
}

/// Maps song ids to their `coverArt` id (album art when the song has none).
///
/// Ids are bound in [`crate::cache::IN_BATCH`] chunks: a queue snapshot or
/// search page can be large enough to exceed SQLite's bind limit in one
/// statement (N-06).
pub async fn song_cover_ids(
    pool: &SqlitePool,
    ids: &[String],
) -> Result<std::collections::HashMap<String, String>> {
    if ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }

    let mut covers = std::collections::HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(crate::cache::IN_BATCH) {
        let mut builder = sqlx::QueryBuilder::new(
            "SELECT s.id, COALESCE(al.cover_art, s.cover_art) AS cover_art
             FROM songs s LEFT JOIN albums al ON al.id = s.album_id
             WHERE s.id IN (",
        );
        crate::cache::push_in_list(&mut builder, chunk);

        let rows: Vec<(String, Option<String>)> = builder.build_query_as().fetch_all(pool).await?;
        covers.extend(
            rows.into_iter()
                .filter_map(|(id, cover_art)| cover_art.map(|cover_art| (id, cover_art))),
        );
    }
    Ok(covers)
}

/// Maps song ids to their album ids (ARC-I: the search hits' Go to Artist
/// jump needs the album the search index does not carry). Chunked like
/// [`song_cover_ids`].
pub async fn song_album_ids(
    pool: &SqlitePool,
    ids: &[String],
) -> Result<std::collections::HashMap<String, String>> {
    if ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }

    let mut albums = std::collections::HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(crate::cache::IN_BATCH) {
        let mut builder = sqlx::QueryBuilder::new("SELECT id, album_id FROM songs WHERE id IN (");
        crate::cache::push_in_list(&mut builder, chunk);

        let rows: Vec<(String, Option<String>)> = builder.build_query_as().fetch_all(pool).await?;
        albums.extend(
            rows.into_iter()
                .filter_map(|(id, album_id)| album_id.map(|album_id| (id, album_id))),
        );
    }
    Ok(albums)
}

/// The subset of `ids` the server marks as favourites (UI-56): the search
/// index carries no `starred`, so the search payload joins it back in from
/// the library. Chunked like [`song_cover_ids`].
pub async fn song_starred_ids(
    pool: &SqlitePool,
    ids: &[String],
) -> Result<std::collections::HashSet<String>> {
    if ids.is_empty() {
        return Ok(std::collections::HashSet::new());
    }

    let mut starred = std::collections::HashSet::with_capacity(ids.len());
    for chunk in ids.chunks(crate::cache::IN_BATCH) {
        let mut builder =
            sqlx::QueryBuilder::new("SELECT id FROM songs WHERE starred IS NOT NULL AND id IN (");
        crate::cache::push_in_list(&mut builder, chunk);

        let rows: Vec<String> = builder.build_query_scalar().fetch_all(pool).await?;
        starred.extend(rows);
    }
    Ok(starred)
}

/// Every `coverArt` id referenced by the library, used to drive the cover
/// cache and to know which cached images became stale.
///
/// Only album- and artist-level art is cached: songs inherit their album's
/// cover, which keeps the cache bounded (per-song ids exploded it).
/// Every non-empty artist portrait URL, used by the post-sync background
/// cache pass.
pub async fn artist_image_urls(pool: &SqlitePool) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as::<_, (String, String)>(
        "SELECT id, image_url FROM artists
         WHERE image_url IS NOT NULL AND image_url != ''",
    )
    .fetch_all(pool)
    .await?)
}

pub async fn referenced_cover_ids(pool: &SqlitePool) -> Result<std::collections::BTreeSet<String>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT cover_art FROM artists WHERE cover_art IS NOT NULL
         UNION SELECT cover_art FROM albums WHERE cover_art IS NOT NULL",
    )
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

/// A row for the central album list.
#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct AlbumRow {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub year: Option<i32>,
    pub song_count: i64,
    pub duration: i64,
    pub cover_art: Option<String>,
    /// Server `starred` timestamp; `Some` = favourited (UI-56).
    pub starred: Option<String>,
    /// UI-60: user rating 0..=5 (0 = unrated).
    pub rating: i64,
}

/// A row for an album's song list.
#[derive(Debug, Clone, FromRow, serde::Serialize, serde::Deserialize)]
pub struct SongRow {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub track: Option<i32>,
    /// Provider disc number; `None`/`0` mean the untagged first disc.
    pub disc_number: Option<i32>,
    pub duration: Option<i32>,
    /// Provider file suffix (`flac`, `mp3`, …); feeds the album page's
    /// format label.
    pub suffix: Option<String>,
    pub cover_art: Option<String>,
    /// Server `starred` timestamp; `Some` = favourited (UI-56).
    pub starred: Option<String>,
}

impl SongRow {
    /// The shared identity projection. The DB row only knows the cover id, so
    /// the cover URL fields are filled by the playback/presentation builder
    /// that resolves them.
    pub fn item_meta(&self) -> crate::model::ItemMeta {
        crate::model::ItemMeta {
            id: self.id.clone(),
            title: self.title.clone(),
            album_id: self.album_id.clone().unwrap_or_default(),
            cover_url: String::new(),
            cover_remote: String::new(),
        }
    }
}

/// A row for the artist list.
#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct ArtistRow {
    pub id: String,
    pub name: String,
    pub album_count: i64,
    pub cover_art: Option<String>,
    /// Provider artist portrait (`/share/img/...`), cached separately from
    /// `cover_art` in the covers store.
    pub image_url: Option<String>,
    /// Server `starred` timestamp; the payload ORs the local `artist_user`
    /// overlay on top (UI-56).
    pub starred: Option<String>,
}

/// The filter ordering shared by every scope: unlike the other labels this
/// one selects rows rather than only sorting them, so `Shift-H`/`Shift-L`
/// leaves the list showing local downloads exclusively. The row layer applies
/// the downloaded catalog to albums, songs and artists alike.
pub const DOWNLOADED_ORDER: &str = "Downloaded";

/// Orderings offered by the album list and the song list (`Shift-H`/
/// `Shift-L`). The labels map to the Subsonic `getAlbumList2` types they
/// approximate: Artist = alphabeticalByArtist, Name = alphabeticalByName,
/// Year = byYear, Recent = newest (the provider's `created` timestamp).
pub const ORDERS: [&str; 5] = ["Artist", "Name", "Year", "Recent", DOWNLOADED_ORDER];

/// Orderings offered by the artist list (`Shift-H`/`Shift-L`): alphabetical,
/// most albums first, or the downloaded subset.
pub const ARTIST_ORDERS: [&str; 3] = ["Name", "Albums", DOWNLOADED_ORDER];

/// Orderings offered by the playlist list: alphabetical, or only playlists
/// that contain at least one downloaded song.
pub const PLAYLIST_ORDERS: [&str; 2] = ["Name", DOWNLOADED_ORDER];

/// Orderings offered by the artist page's album scope (`Shift-H`/`Shift-L`).
/// The default is the discography order: newest year first, `Unknown Year`
/// last. `Downloaded` both filters the rows (the downloaded album subset) and
/// orders them alphabetically.
pub const ARTIST_ALBUM_ORDERS: [&str; 4] = ["Year", "Name", "Recent", DOWNLOADED_ORDER];

/// Orderings offered by the artist page's song scope: album-major first
/// (preserving the album/disc/track grouping the run sections are cut from),
/// then the rest of the library song vocabulary with the album as the
/// intra-bucket tiebreaker. `Downloaded` is the filtered album-major view.
pub const ARTIST_SONG_ORDERS: [&str; 5] = ["Album", "Name", "Year", "Recent", DOWNLOADED_ORDER];

/// The order vocabulary of one library scope — the single source the UI's
/// order labels/cycling and the bridge payloads clamp against.
pub fn orders_for_scope(scope: crate::model::Scope) -> &'static [&'static str] {
    match scope {
        crate::model::Scope::Albums | crate::model::Scope::Songs => &ORDERS,
        crate::model::Scope::Artists => &ARTIST_ORDERS,
        crate::model::Scope::Playlists => &PLAYLIST_ORDERS,
    }
}

/// The order vocabulary of one artist sub-scope — the single source the wire
/// [`crate::model::ArtistView`] clamps and cycles against.
pub fn orders_for_artist_scope(scope: crate::model::ArtistScope) -> &'static [&'static str] {
    match scope {
        crate::model::ArtistScope::Albums => &ARTIST_ALBUM_ORDERS,
        crate::model::ArtistScope::Songs => &ARTIST_SONG_ORDERS,
    }
}

/// True when `order` is the downloaded-only filter ordering.
pub fn is_downloaded_order(order: &str) -> bool {
    order == DOWNLOADED_ORDER
}

/// Cycles one of the order lists by `delta`; shared so lists never drift.
pub(crate) fn cycle_in(orders: &[&'static str], current: &str, delta: i64) -> &'static str {
    let index = orders
        .iter()
        .position(|order| *order == current)
        .unwrap_or(0) as i64;
    let next = (index + delta).rem_euclid(orders.len() as i64) as usize;
    orders[next]
}

/// Cycles one of the order lists by `delta`, skipping the `Downloaded` filter
/// entry when the current surface has no downloaded rows. Unknown values snap
/// to the first order like [`cycle_in`].
pub fn cycle_in_available(
    orders: &[&'static str],
    current: &str,
    delta: i64,
    downloaded_available: bool,
) -> &'static str {
    let index = orders
        .iter()
        .position(|order| *order == current)
        .unwrap_or(0) as i64;
    let len = orders.len() as i64;
    let mut next = index;
    for _ in 0..orders.len() {
        next = (next + delta).rem_euclid(len);
        let candidate = orders[next as usize];
        if downloaded_available || !is_downloaded_order(candidate) {
            return candidate;
        }
    }
    orders[0]
}

/// The order a surface falls back to when an active `Downloaded` filter no
/// longer has any rows: the entry immediately before it (or the first order
/// for a vocabulary that starts with `Downloaded`).
pub fn fallback_order_index(orders: &[&'static str]) -> usize {
    let Some(downloaded) = orders.iter().position(|order| is_downloaded_order(order)) else {
        return 0;
    };
    downloaded.saturating_sub(1)
}

/// Cycles an album/song order label by `delta`, skipping `Downloaded` when
/// `downloaded_available` is false.
pub fn cycle_order_available(
    current: &str,
    delta: i64,
    downloaded_available: bool,
) -> &'static str {
    cycle_in_available(&ORDERS, current, delta, downloaded_available)
}

/// Cycles an artist order label by `delta`, skipping `Downloaded` when
/// `downloaded_available` is false.
pub fn cycle_artist_order_available(
    current: &str,
    delta: i64,
    downloaded_available: bool,
) -> &'static str {
    cycle_in_available(&ARTIST_ORDERS, current, delta, downloaded_available)
}

/// Cycles a playlist order label by `delta`, skipping `Downloaded` when
/// `downloaded_available` is false.
pub fn cycle_playlist_order_available(
    current: &str,
    delta: i64,
    downloaded_available: bool,
) -> &'static str {
    cycle_in_available(&PLAYLIST_ORDERS, current, delta, downloaded_available)
}

/// Cycles an album/song order label by `delta` (albums and songs share it).
pub fn cycle_order(current: &str, delta: i64) -> &'static str {
    cycle_in(&ORDERS, current, delta)
}

/// Cycles an artist order label by `delta` ([`ARTIST_ORDERS`]).
pub fn cycle_artist_order(current: &str, delta: i64) -> &'static str {
    cycle_in(&ARTIST_ORDERS, current, delta)
}

/// Cycles a playlist order label by `delta` ([`PLAYLIST_ORDERS`]).
pub fn cycle_playlist_order(current: &str, delta: i64) -> &'static str {
    cycle_in(&PLAYLIST_ORDERS, current, delta)
}

/// Applies `delta` to `current`, treating empty as the first order.
pub fn effective_order(orders: &[&'static str], current: &str, delta: i64) -> &'static str {
    let current = if current.is_empty() {
        orders[0]
    } else {
        current
    };
    cycle_in(orders, current, delta)
}

/// Albums for the central list, optionally filtered by artist name, ordered
/// by one of [`ORDERS`]. Kept as static SQL (no interpolation) so the
/// allowlist is enforced at the type level.
pub async fn albums(pool: &SqlitePool, artist: Option<&str>, order: &str) -> Result<Vec<AlbumRow>> {
    albums_limited(pool, artist, order, 0).await
}

/// One random non-empty album id from the local catalog (tray `random`).
pub async fn random_album_id(pool: &SqlitePool) -> Result<Option<String>> {
    let id: Option<String> =
        sqlx::query_scalar("SELECT id FROM albums WHERE song_count > 0 ORDER BY random() LIMIT 1")
            .fetch_optional(pool)
            .await?;
    Ok(id)
}

/// The first `limit` albums of [`albums`]; `limit <= 0` means all.
pub async fn albums_limited(
    pool: &SqlitePool,
    artist: Option<&str>,
    order: &str,
    limit: i64,
) -> Result<Vec<AlbumRow>> {
    let filter = if artist.is_some() {
        " WHERE artist = ?1"
    } else {
        ""
    };
    let limit_sql = if limit > 0 { " LIMIT ?" } else { "" };
    let sql = format!(
        "{ALBUM_SELECT}{filter}{}{limit_sql}",
        album_order(order, true)
    );

    let rows = match artist {
        Some(artist) => {
            let mut query = sqlx::query_as::<_, AlbumRow>(sqlx::AssertSqlSafe(sql)).bind(artist);
            if limit > 0 {
                query = query.bind(limit);
            }
            query.fetch_all(pool).await?
        }
        None => {
            let mut query = sqlx::query_as::<_, AlbumRow>(sqlx::AssertSqlSafe(sql));
            if limit > 0 {
                query = query.bind(limit);
            }
            query.fetch_all(pool).await?
        }
    };
    Ok(rows)
}

/// Number of albums, optionally scoped to an artist name.
pub async fn album_count(pool: &SqlitePool, artist: Option<&str>) -> Result<usize> {
    let count: i64 = match artist {
        Some(artist) => {
            sqlx::query_scalar("SELECT COUNT(*) FROM albums WHERE artist = ?1")
                .bind(artist)
                .fetch_one(pool)
                .await?
        }
        None => {
            sqlx::query_scalar("SELECT COUNT(*) FROM albums")
                .fetch_one(pool)
                .await?
        }
    };
    Ok(count.max(0) as usize)
}

/// A window of albums in list order (the virtual list model).
pub async fn albums_range(
    pool: &SqlitePool,
    artist: Option<&str>,
    order: &str,
    offset: i64,
    limit: i64,
) -> Result<Vec<AlbumRow>> {
    let filter = if artist.is_some() {
        " WHERE artist = ?1"
    } else {
        ""
    };
    let limit_offset = if artist.is_some() {
        " LIMIT ?2 OFFSET ?3"
    } else {
        " LIMIT ?1 OFFSET ?2"
    };
    let sql = format!(
        "{ALBUM_SELECT}{filter}{}{limit_offset}",
        album_order(order, true)
    );
    let mut query = sqlx::query_as::<_, AlbumRow>(sqlx::AssertSqlSafe(sql));
    if let Some(artist) = artist {
        query = query.bind(artist);
    }
    Ok(query
        .bind(limit.max(0))
        .bind(offset.max(0))
        .fetch_all(pool)
        .await?)
}

/// Albums of one artist by id (ArtistEntry grid), ordered by one of
/// [`ARTIST_ALBUM_ORDERS`]. Static SQL, like [`albums`].
pub async fn artist_albums(
    pool: &SqlitePool,
    artist_id: &str,
    order: &str,
) -> Result<Vec<AlbumRow>> {
    let sql = format!(
        "{ALBUM_SELECT} WHERE artist_id = ?1{}",
        album_order(order, false)
    );
    let rows = sqlx::query_as::<_, AlbumRow>(sqlx::AssertSqlSafe(sql))
        .bind(artist_id)
        .fetch_all(pool)
        .await?;
    Ok(rows)
}

/// All artists, ordered by one of [`ARTIST_ORDERS`].
pub async fn artists(pool: &SqlitePool, order: &str) -> Result<Vec<ArtistRow>> {
    artists_limited(pool, order, 0).await
}

/// The first `limit` artists of [`artists`]; `limit <= 0` means all.
pub async fn artists_limited(pool: &SqlitePool, order: &str, limit: i64) -> Result<Vec<ArtistRow>> {
    let limit_sql = if limit > 0 { " LIMIT ?" } else { "" };
    let sql = format!(
        "{ARTIST_SELECT} WHERE {ARTIST_HAS_ALBUM}{}{limit_sql}",
        artist_order(order)
    );
    let mut query = sqlx::query_as::<_, ArtistRow>(sqlx::AssertSqlSafe(sql));
    if limit > 0 {
        query = query.bind(limit);
    }
    let rows = query.fetch_all(pool).await?;
    Ok(rows)
}

/// Number of artists that own at least one album.
pub async fn artist_count(pool: &SqlitePool) -> Result<usize> {
    let sql = format!("SELECT COUNT(*) FROM artists WHERE {ARTIST_HAS_ALBUM}");
    let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await?;
    Ok(count.max(0) as usize)
}

/// A window of artists in list order (the virtual list model).
pub async fn artists_range(
    pool: &SqlitePool,
    order: &str,
    offset: i64,
    limit: i64,
) -> Result<Vec<ArtistRow>> {
    let sql = format!(
        "{ARTIST_SELECT} WHERE {ARTIST_HAS_ALBUM}{}
         LIMIT ?1 OFFSET ?2",
        artist_order(order)
    );
    Ok(sqlx::query_as::<_, ArtistRow>(sqlx::AssertSqlSafe(sql))
        .bind(limit.max(0))
        .bind(offset.max(0))
        .fetch_all(pool)
        .await?)
}

const ALBUM_SELECT: &str =
    "SELECT id, name AS title, artist, year, song_count, duration, cover_art, starred, rating
     FROM albums";

const ARTIST_SELECT: &str =
    "SELECT id, name, album_count, cover_art, image_url, starred FROM artists";

/// The listable-artist predicate: the artist list is driven by real album
/// rows, not by the provider's `album_count` snapshot.
pub(crate) const ARTIST_HAS_ALBUM: &str =
    "EXISTS (SELECT 1 FROM albums WHERE albums.artist_id = artists.id)";

/// True when the artist list is ordered by album count (`Artists → Albums`).
pub(crate) fn is_albums_order(order: &str) -> bool {
    order == "Albums"
}

/// The `ORDER BY` clause for the album list, normalized so the section
/// buckets are contiguous: the `#` / `A..Z` / `Unknown` ranks and the
/// case-insensitive name key come from [`crate::sections`], the same
/// expressions the section `GROUP BY` counts.
///
/// `by_artist` picks the tiebreaker for the orderings that only reorder rows
/// (`Downloaded`): the library album list groups those by artist, while the
/// artist page already shows one artist and groups them by album name. Every
/// explicit order (`Name`, `Year`, `Recent`) is identical on both surfaces,
/// so the artist page honours its own order vocabulary.
fn album_order(order: &str, by_artist: bool) -> String {
    let name = nocase_ltrim("name");
    match order {
        "Name" => format!(" ORDER BY {}, {name}", alpha_rank("name")),
        "Year" => format!(" ORDER BY {} DESC, {name}", year_expr("year")),
        // The month bucket is the GROUP BY key; leading with it keeps each
        // month's rows contiguous even when a provider timestamp carries a
        // non-UTC offset (strftime normalizes to UTC, raw text does not).
        "Recent" => format!(
            " ORDER BY {} DESC, {} DESC, {name}",
            recent_month_expr("created"),
            recent_expr("created")
        ),
        _ if by_artist => format!(
            " ORDER BY {}, {}, {name}",
            alpha_rank("artist"),
            nocase_ltrim("artist")
        ),
        // One artist's albums (and any unlisted label): alphabetical by title.
        _ => format!(" ORDER BY {}, {name}", alpha_rank("name")),
    }
}

/// The `ORDER BY` clause for the artist list, shared by the first page
/// (`artists_limited`) and the virtual-list windows (`artists_range`).
fn artist_order(order: &str) -> String {
    if is_albums_order(order) {
        format!(" ORDER BY album_count DESC, {}", nocase_ltrim("name"))
    } else {
        format!(" ORDER BY {}, {}", alpha_rank("name"), nocase_ltrim("name"))
    }
}

const SONG_SELECT: &str =
    "SELECT s.id, s.title, s.artist, s.album, s.album_id, s.track, s.disc_number,
            s.duration, s.suffix, s.starred,
            COALESCE(al.cover_art, s.cover_art) AS cover_art";

/// The FROM/JOIN clause [`SONG_SELECT`]'s columns need, shared by every song
/// query and the artist-scoped section reads so both count the same rows.
const SONG_FROM: &str = " FROM songs s LEFT JOIN albums al ON al.id = s.album_id";

fn song_order(order: &str) -> String {
    let title = nocase_ltrim("s.title");
    let artist = nocase_ltrim("s.artist");
    let album = nocase_ltrim("s.album");
    // The shared effective-disc normalization keeps SQL and the page
    // projection on the same value, preserving page/queue index parity.
    let effective_disc = crate::sections::effective_disc_sql("s.disc_number");
    match order {
        "Name" => format!(
            " ORDER BY {}, {title}, {artist}, {album}",
            alpha_rank("s.title")
        ),
        "Year" => format!(" ORDER BY {} DESC, {title}, {artist}", year_expr("s.year")),
        "Recent" => format!(
            " ORDER BY {} DESC, {} DESC, {title}, {artist}",
            recent_month_expr("s.created"),
            recent_expr("s.created")
        ),
        _ => format!(
            " ORDER BY {}, {artist}, {album}, {effective_disc}, s.track, {title}",
            alpha_rank("s.artist")
        ),
    }
}

/// The `ORDER BY` clause for one artist's songs ([`ARTIST_SONG_ORDERS`]):
/// `Album` (the default) and `Downloaded` stay album-major so the album-run
/// sections and the disc/track grouping line up; the other labels reuse the
/// shared list normalizations with the album as the intra-bucket tiebreaker.
///
/// The album-major arm ties the album title to the album id: two albums of the
/// same artist may share a case-insensitive title, and without that identity
/// tiebreaker their rows interleave by disc/track, so
/// [`song_sections_by_album`] would paint one section per interleaved run
/// instead of one per album.
fn artist_song_order(order: &str) -> String {
    let title = nocase_ltrim("s.title");
    let album = nocase_ltrim("al.name");
    let effective_disc = crate::sections::effective_disc_sql("s.disc_number");
    match order {
        "Name" => format!(
            " ORDER BY {}, {title}, {album}, {effective_disc}, s.track",
            alpha_rank("s.title")
        ),
        "Year" => format!(
            " ORDER BY {} DESC, {album}, {effective_disc}, s.track, {title}",
            year_expr("s.year")
        ),
        "Recent" => format!(
            " ORDER BY {} DESC, {} DESC, {album}, {effective_disc}, s.track, {title}",
            recent_month_expr("s.created"),
            recent_expr("s.created")
        ),
        // `Album` (default) and the filtered `Downloaded` view. NULL album ids
        // sort first in SQLite and stay one contiguous `Unknown Album` run.
        _ => format!(" ORDER BY {album}, s.album_id, {effective_disc}, s.track, {title}"),
    }
}

/// Every song, ordered by one of [`ORDERS`]. Covers come from the album.
pub async fn all_songs(pool: &SqlitePool, order: &str) -> Result<Vec<SongRow>> {
    let sql = format!("{SONG_SELECT}{SONG_FROM}{}", song_order(order));
    let rows = sqlx::query_as::<_, SongRow>(sqlx::AssertSqlSafe(sql))
        .fetch_all(pool)
        .await?;
    Ok(rows)
}

/// Size of the library, without materializing it.
pub async fn song_count(pool: &SqlitePool) -> Result<usize> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM songs")
        .fetch_one(pool)
        .await?;
    Ok(count.max(0) as usize)
}

/// 0-based position of a song in [`all_songs`] order, without materializing
/// the library (same ORDER BY, evaluated by SQLite's ROW_NUMBER).
pub async fn song_ordinal(pool: &SqlitePool, id: &str, order: &str) -> Result<Option<usize>> {
    let sql = format!(
        "SELECT rn - 1 FROM (
             SELECT s.id, ROW_NUMBER() OVER ({}) AS rn
             FROM songs s
         ) WHERE id = ?1",
        song_order(order)
    );
    let ordinal: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(ordinal.map(|value| value.max(0) as usize))
}

/// One page of the [`all_songs`] order, covers resolved from the album like
/// the full list.
pub async fn songs_range(
    pool: &SqlitePool,
    offset: i64,
    limit: i64,
    order: &str,
) -> Result<Vec<SongRow>> {
    let sql = format!(
        "{SONG_SELECT}{SONG_FROM}{} LIMIT ?1 OFFSET ?2",
        song_order(order)
    );
    let rows = sqlx::query_as::<_, SongRow>(sqlx::AssertSqlSafe(sql))
        .bind(limit.max(0))
        .bind(offset.max(0))
        .fetch_all(pool)
        .await?;
    Ok(rows)
}

/// A single song by id.
pub async fn song(pool: &SqlitePool, id: &str) -> Result<Option<SongRow>> {
    let sql = format!("{SONG_SELECT}{SONG_FROM} WHERE s.id = ?1");
    let row = sqlx::query_as::<_, SongRow>(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

/// Exact song lookup by artist/title (case-insensitive), for clipboard paste.
/// `artist = None` matches any artist.
pub async fn find_song_id(
    pool: &SqlitePool,
    artist: Option<&str>,
    title: &str,
) -> Result<Option<String>> {
    let row: Option<Option<String>> = sqlx::query_scalar(
        "SELECT id FROM songs
         WHERE lower(title) = lower(?1)
           AND (?2 = '' OR lower(COALESCE(artist, '')) = lower(?2))
         LIMIT 1",
    )
    .bind(title)
    .bind(artist.unwrap_or(""))
    .fetch_optional(pool)
    .await?;
    Ok(row.flatten())
}

/// A single album by id.
pub async fn album(pool: &SqlitePool, id: &str) -> Result<Option<AlbumRow>> {
    let sql = format!("{ALBUM_SELECT} WHERE id = ?1");
    let row = sqlx::query_as::<_, AlbumRow>(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

/// The owning artist id of an album (ARC-43 "Go to Artist"); list payloads
/// never need it, so [`AlbumRow`] omits the column.
pub async fn album_artist_id(pool: &SqlitePool, album_id: &str) -> Result<Option<String>> {
    let row: Option<Option<String>> =
        sqlx::query_scalar("SELECT artist_id FROM albums WHERE id = ?1")
            .bind(album_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.flatten())
}

/// A single artist by id.
pub async fn artist(pool: &SqlitePool, id: &str) -> Result<Option<ArtistRow>> {
    let sql = format!("{ARTIST_SELECT} WHERE id = ?1");
    let row = sqlx::query_as::<_, ArtistRow>(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

/// Songs for an explicit id list, returned in exactly that order and with
/// unknown ids dropped — the P-6 S3 queue snapshot restore path. Unknown ids
/// are stale rows from a resynced server, not an error.
pub async fn songs_by_ids(pool: &SqlitePool, ids: &[String]) -> Result<Vec<SongRow>> {
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    songs_by_ids_refs(pool, &refs).await
}

/// Borrowed twin of [`songs_by_ids`] (queue refresh against a COW snapshot):
/// binding `&str` ids directly avoids a `String` clone per track.
///
/// The returned list mirrors `ids` element-for-element, so a queue that
/// contains the same track twice keeps both entries (N-06) — the lookup map
/// is only read, never drained. The `IN (...)` binds are chunked so a long
/// queue cannot exceed SQLite's parameter limit.
pub async fn songs_by_ids_refs(pool: &SqlitePool, ids: &[&str]) -> Result<Vec<SongRow>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut by_id: std::collections::HashMap<String, SongRow> =
        std::collections::HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(crate::cache::IN_BATCH) {
        let mut builder =
            sqlx::QueryBuilder::new(format!("{SONG_SELECT}{SONG_FROM} WHERE s.id IN ("));
        crate::cache::push_in_list(&mut builder, chunk);

        let rows: Vec<SongRow> = builder.build_query_as().fetch_all(pool).await?;
        by_id.extend(rows.into_iter().map(|row| (row.id.clone(), row)));
    }
    Ok(ids
        .iter()
        .filter_map(|id| by_id.get(*id).cloned())
        .collect())
}

/// Songs of one album, in disc/track order. Covers come from the album.
pub async fn album_songs(pool: &SqlitePool, album_id: &str) -> Result<Vec<SongRow>> {
    let effective_disc = crate::sections::effective_disc_sql("s.disc_number");
    let sql = format!(
        "{SONG_SELECT}{SONG_FROM} WHERE s.album_id = ?1 ORDER BY {effective_disc}, s.track, s.title"
    );
    let rows = sqlx::query_as::<_, SongRow>(sqlx::AssertSqlSafe(sql))
        .bind(album_id)
        .fetch_all(pool)
        .await?;
    Ok(rows)
}

/// Every song of an artist's albums (ARC-I "Add to Queue" on an artist hit),
/// album-major then disc/track order — [`ARTIST_SONG_ORDERS`]'s default.
pub async fn artist_songs(pool: &SqlitePool, artist_id: &str) -> Result<Vec<SongRow>> {
    artist_songs_ordered(pool, artist_id, ARTIST_SONG_ORDERS[0]).await
}

/// Every song of an artist's albums in one of [`ARTIST_SONG_ORDERS`]; the
/// `Album` (default) and `Downloaded` labels both preserve the album-major
/// sequence [`artist_songs`] returns.
pub async fn artist_songs_ordered(
    pool: &SqlitePool,
    artist_id: &str,
    order: &str,
) -> Result<Vec<SongRow>> {
    let sql = format!(
        "{SONG_SELECT}{SONG_FROM} WHERE al.artist_id = ?1{}",
        artist_song_order(order)
    );
    let rows = sqlx::query_as::<_, SongRow>(sqlx::AssertSqlSafe(sql))
        .bind(artist_id)
        .fetch_all(pool)
        .await?;
    Ok(rows)
}

/// `(size, suffix, bit_rate)` for the media fingerprint (CACHE-1/8).
pub async fn song_file_info(
    pool: &SqlitePool,
    id: &str,
) -> Result<Option<(Option<i64>, Option<String>, Option<i64>)>> {
    let row = sqlx::query_as("SELECT size, suffix, bit_rate FROM songs WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

/// The artist's album ids (paint order) — the artist batch reuses the album
/// download per entry, so this is its loop's source.
pub async fn artist_album_ids(pool: &SqlitePool, artist_id: &str) -> Result<Vec<String>> {
    let ids = sqlx::query_scalar("SELECT id FROM albums WHERE artist_id = ?1 ORDER BY name")
        .bind(artist_id)
        .fetch_all(pool)
        .await?;
    Ok(ids)
}

/// Every song id of one artist (CACHE-5 rule materialization).
pub async fn artist_song_ids(pool: &SqlitePool, artist_id: &str) -> Result<Vec<String>> {
    let ids = sqlx::query_scalar("SELECT id FROM songs WHERE artist_id = ?1")
        .bind(artist_id)
        .fetch_all(pool)
        .await?;
    Ok(ids)
}

/// `(artist_id, album_id)` per song id — the scope inputs for the CACHE-5
/// coverage check (empty map for an empty `ids` list). Chunked like
/// [`song_cover_ids`].
pub async fn song_scopes(
    pool: &SqlitePool,
    ids: &[String],
) -> Result<std::collections::HashMap<String, (Option<String>, Option<String>)>> {
    if ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let mut scopes = std::collections::HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(crate::cache::IN_BATCH) {
        let mut builder =
            sqlx::QueryBuilder::new("SELECT id, artist_id, album_id FROM songs WHERE id IN (");
        crate::cache::push_in_list(&mut builder, chunk);
        let rows: Vec<(String, Option<String>, Option<String>)> =
            builder.build_query_as().fetch_all(pool).await?;
        scopes.extend(
            rows.into_iter()
                .map(|(id, artist, album)| (id, (artist, album))),
        );
    }
    Ok(scopes)
}

// ---------------------------------------------------------------------------
// Section projections (GeneralMarkings: non-selectable library headers)
// ---------------------------------------------------------------------------

/// The grouped-read row shape: the two TEXT bucket keys [`SectionGrouping`]
/// projects plus the row count.
type GroupKeys = (Option<String>, String, i64);

/// The row set one grouped section read covers.
enum SectionFilter<'a> {
    /// The whole table.
    All,
    /// The whole table narrowed by one predicate (with an optional bind).
    Where {
        condition: &'static str,
        bind: Option<&'a str>,
    },
    /// A downloaded-id subset (chunked by [`crate::cache::IN_BATCH`]),
    /// optionally narrowed by one more predicate.
    Ids {
        ids: &'a [&'a str],
        condition: Option<&'static str>,
        bind: Option<&'a str>,
    },
}

/// The alphabetical bucket supplier of an album list order.
fn album_section_grouping(order: &str) -> SectionGrouping {
    match order {
        "Name" => SectionGrouping::Letter {
            column: "name",
            unknown: UNKNOWN_ALBUM,
        },
        "Year" => SectionGrouping::Year { column: "year" },
        "Recent" => SectionGrouping::Recent { column: "created" },
        _ => SectionGrouping::Letter {
            column: "artist",
            unknown: UNKNOWN_ARTIST,
        },
    }
}

/// The bucket supplier of the artist page's album scope: `Year` and `Recent`
/// use the shared time buckets; the remaining orders (including the
/// `Downloaded` filter) are alphabetical over the album title, because the
/// page already shows one artist.
fn artist_album_section_grouping(order: &str) -> SectionGrouping {
    match order {
        "Year" => SectionGrouping::Year { column: "year" },
        "Recent" => SectionGrouping::Recent { column: "created" },
        _ => SectionGrouping::Letter {
            column: "name",
            unknown: UNKNOWN_ALBUM,
        },
    }
}

/// The alphabetical bucket supplier of a song list order.
fn song_section_grouping(order: &str) -> SectionGrouping {
    match order {
        "Name" => SectionGrouping::Letter {
            column: "s.title",
            unknown: UNKNOWN_TITLE,
        },
        "Year" => SectionGrouping::Year { column: "s.year" },
        "Recent" => SectionGrouping::Recent {
            column: "s.created",
        },
        _ => SectionGrouping::Letter {
            column: "s.artist",
            unknown: UNKNOWN_ARTIST,
        },
    }
}

/// The alphabetical bucket supplier of an artist list order.
fn artist_section_grouping(order: &str) -> SectionGrouping {
    if is_albums_order(order) {
        SectionGrouping::Tier {
            column: "album_count",
        }
    } else {
        SectionGrouping::Letter {
            column: "name",
            unknown: UNKNOWN_ARTIST,
        }
    }
}

/// Sum grouped rows into one bucket map. Chunked reads call this per chunk so
/// a bucket split across chunks merges back into one section.
fn accumulate_section_buckets(
    buckets: &mut std::collections::BTreeMap<SectionBucket, usize>,
    grouping: SectionGrouping,
    rows: Vec<GroupKeys>,
) {
    for (key, letter, count) in rows {
        let bucket = grouping.bucket(key.as_deref(), &letter);
        *buckets.entry(bucket).or_insert(0) += count.max(0) as usize;
    }
}

/// The one grouped section read every library list goes through: the same
/// `GROUP BY` normalization for the whole table and for the chunked
/// downloaded-id subset, merged into a single bucket map.
async fn section_buckets(
    pool: &SqlitePool,
    from: &str,
    grouping: SectionGrouping,
    filter: SectionFilter<'_>,
) -> Result<std::collections::BTreeMap<SectionBucket, usize>> {
    let projection = grouping.projection();
    let mut buckets = std::collections::BTreeMap::new();
    match filter {
        SectionFilter::All => {
            let sql = format!("SELECT {projection}, COUNT(*) {from} GROUP BY {projection}");
            let rows: Vec<GroupKeys> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
                .fetch_all(pool)
                .await?;
            accumulate_section_buckets(&mut buckets, grouping, rows);
        }
        SectionFilter::Where { condition, bind } => {
            let sql = format!(
                "SELECT {projection}, COUNT(*) {from} WHERE {condition} GROUP BY {projection}"
            );
            let mut query = sqlx::query_as::<_, GroupKeys>(sqlx::AssertSqlSafe(sql));
            if let Some(value) = bind {
                query = query.bind(value);
            }
            accumulate_section_buckets(&mut buckets, grouping, query.fetch_all(pool).await?);
        }
        SectionFilter::Ids {
            ids,
            condition,
            bind,
        } => {
            for chunk in ids.chunks(crate::cache::IN_BATCH) {
                let mut builder = sqlx::QueryBuilder::new(format!(
                    "SELECT {projection}, COUNT(*) {from} WHERE id IN ("
                ));
                crate::cache::push_in_list(&mut builder, chunk);
                if let Some(condition) = condition {
                    builder.push(" AND ");
                    builder.push(condition);
                }
                builder.push(format!(" GROUP BY {projection}"));
                let mut query = builder.build_query_as::<GroupKeys>();
                if let Some(value) = bind {
                    query = query.bind(value);
                }
                accumulate_section_buckets(&mut buckets, grouping, query.fetch_all(pool).await?);
            }
        }
    }
    Ok(buckets)
}

/// Group one list and paint its sections; the shared tail of every builder.
async fn sections_of(
    pool: &SqlitePool,
    from: &str,
    grouping: SectionGrouping,
    filter: SectionFilter<'_>,
) -> Result<Vec<Section>> {
    let buckets = section_buckets(pool, from, grouping, filter).await?;
    Ok(sections_from_buckets(buckets, grouping.letter_unknown()))
}

/// Sections of the album list, optionally scoped to one artist name.
pub async fn album_sections(
    pool: &SqlitePool,
    order: &str,
    artist: Option<&str>,
) -> Result<Vec<Section>> {
    let grouping = album_section_grouping(order);
    let filter = match artist {
        Some(artist) => SectionFilter::Where {
            condition: "artist = ?",
            bind: Some(artist),
        },
        None => SectionFilter::All,
    };
    sections_of(pool, " FROM albums", grouping, filter).await
}

/// Sections of the downloaded album subset, optionally scoped to one artist.
pub async fn album_sections_filtered(
    pool: &SqlitePool,
    order: &str,
    ids: &[&str],
    artist: Option<&str>,
) -> Result<Vec<Section>> {
    let grouping = album_section_grouping(order);
    sections_of(
        pool,
        " FROM albums",
        grouping,
        SectionFilter::Ids {
            ids,
            condition: artist.is_some().then_some("artist = ?"),
            bind: artist,
        },
    )
    .await
}

/// Sections of one artist's albums (the ArtistEntry grid) in one of
/// [`ARTIST_ALBUM_ORDERS`]. `Downloaded` is a filter as well as an order, so
/// that view uses [`artist_albums_sections_filtered`] with the downloaded
/// album id slice — this builder covers the three unfiltered orders.
pub async fn artist_albums_sections(
    pool: &SqlitePool,
    artist_id: &str,
    order: &str,
) -> Result<Vec<Section>> {
    sections_of(
        pool,
        " FROM albums",
        artist_album_section_grouping(order),
        SectionFilter::Where {
            condition: "artist_id = ?",
            bind: Some(artist_id),
        },
    )
    .await
}

/// Sections of the downloaded subset of one artist's albums: pass the
/// downloaded album ids of this artist (the same slice the row query is
/// filtered with) so the headers span exactly the painted rows.
pub async fn artist_albums_sections_filtered(
    pool: &SqlitePool,
    artist_id: &str,
    order: &str,
    ids: &[&str],
) -> Result<Vec<Section>> {
    sections_of(
        pool,
        " FROM albums",
        artist_album_section_grouping(order),
        SectionFilter::Ids {
            ids,
            condition: Some("artist_id = ?"),
            bind: Some(artist_id),
        },
    )
    .await
}

/// Sections of the full song list.
pub async fn song_sections(pool: &SqlitePool, order: &str) -> Result<Vec<Section>> {
    sections_of(
        pool,
        " FROM songs s",
        song_section_grouping(order),
        SectionFilter::All,
    )
    .await
}

/// Sections of the downloaded song subset.
pub async fn song_sections_filtered(
    pool: &SqlitePool,
    order: &str,
    ids: &[&str],
) -> Result<Vec<Section>> {
    sections_of(
        pool,
        " FROM songs s",
        song_section_grouping(order),
        SectionFilter::Ids {
            ids,
            condition: None,
            bind: None,
        },
    )
    .await
}

/// One section per contiguous album run of an already album-major ordered
/// song list: the artist page's `Album`/`Downloaded` orders paint sections
/// that follow the list itself (the label is the row album, `Unknown Album`
/// when untagged) instead of re-grouping it through a SQL bucket.
///
/// Contiguity holds by construction: every section starts where the previous
/// ended, so `sum(section.count) == songs.len()` and the UI can map a data row
/// back to its header. An album whose rows are interleaved with a same-titled
/// album (the order key is the album title) yields one section per run.
///
/// Two albums of the same artist may share a title, so two runs may paint the
/// same label; the UI keys its fold memory and fold animation by label (plan
/// §1.3), so folding one of them also folds the other. Keeping the labels as
/// the plan specifies is preferred over inventing a disambiguated label the
/// header would have to display.
pub fn song_sections_by_album(songs: &[SongRow]) -> Vec<Section> {
    fn album_id_of(song: &SongRow) -> Option<&str> {
        song.album_id.as_deref().filter(|id| !id.is_empty())
    }
    let mut sections = Vec::new();
    let mut start = 0usize;
    while start < songs.len() {
        let album_id = album_id_of(&songs[start]);
        let label = songs[start]
            .album
            .as_deref()
            .map(str::trim)
            .filter(|album| !album.is_empty())
            .map_or_else(|| UNKNOWN_ALBUM.to_string(), str::to_string);
        let count = songs[start..]
            .iter()
            .take_while(|song| album_id_of(song) == album_id)
            .count();
        sections.push(Section {
            label,
            kind: SectionKind::Letter,
            data_start: start,
            count,
        });
        start += count;
    }
    sections
}

/// Sections of one artist's songs in one of [`ARTIST_SONG_ORDERS`]: `Name`,
/// `Year` and `Recent` use the shared grouped read, while the album-major
/// orders (`Album` and the filtered `Downloaded` view) paint one section per
/// album run of the ordered list.
pub async fn artist_songs_sections(
    pool: &SqlitePool,
    artist_id: &str,
    order: &str,
) -> Result<Vec<Section>> {
    match order {
        "Name" | "Year" | "Recent" => {
            sections_of(
                pool,
                SONG_FROM,
                song_section_grouping(order),
                SectionFilter::Where {
                    condition: "al.artist_id = ?",
                    bind: Some(artist_id),
                },
            )
            .await
        }
        _ => {
            let songs = artist_songs_ordered(pool, artist_id, order).await?;
            Ok(song_sections_by_album(&songs))
        }
    }
}

/// Sections of the downloaded subset of one artist's songs: pass the
/// downloaded song ids retained from the ordered row query. The grouped
/// orders count the subset with the same artist filter as the rows; the
/// album-major orders rebuild their runs from the filtered list.
pub async fn artist_songs_sections_filtered(
    pool: &SqlitePool,
    artist_id: &str,
    order: &str,
    ids: &[&str],
) -> Result<Vec<Section>> {
    match order {
        "Name" | "Year" | "Recent" => {
            sections_of(
                pool,
                " FROM songs s",
                song_section_grouping(order),
                // `al.artist_id` scoping without the join (the `Ids` predicate
                // binds the bare songs `id`): same row set the row query's
                // album join selects.
                SectionFilter::Ids {
                    ids,
                    condition: Some("album_id IN (SELECT id FROM albums WHERE artist_id = ?)"),
                    bind: Some(artist_id),
                },
            )
            .await
        }
        _ => {
            let keep: HashSet<&str> = ids.iter().copied().collect();
            let mut songs = artist_songs_ordered(pool, artist_id, order).await?;
            songs.retain(|song| keep.contains(song.id.as_str()));
            Ok(song_sections_by_album(&songs))
        }
    }
}

/// Sections of the full artist list.
pub async fn artist_sections(pool: &SqlitePool, order: &str) -> Result<Vec<Section>> {
    sections_of(
        pool,
        " FROM artists",
        artist_section_grouping(order),
        SectionFilter::Where {
            condition: ARTIST_HAS_ALBUM,
            bind: None,
        },
    )
    .await
}

/// Sections of the downloaded artist subset.
pub async fn artist_sections_filtered(
    pool: &SqlitePool,
    order: &str,
    ids: &[&str],
) -> Result<Vec<Section>> {
    sections_of(
        pool,
        " FROM artists",
        artist_section_grouping(order),
        SectionFilter::Ids {
            ids,
            condition: Some(ARTIST_HAS_ALBUM),
            bind: None,
        },
    )
    .await
}

/// The downloaded `Artists → Albums` list: artists with at least one downloaded
/// album, sorted by downloaded album count (descending) then by the shared
/// case-insensitive name key. This is the materialized list the offline count
/// sections and the virtual-list window both slice, so they cannot disagree
/// (the server's `album_count` order would put the headers on the wrong rows).
pub async fn artists_for_albums_filtered(
    pool: &SqlitePool,
    downloaded_counts: &HashMap<String, i64>,
) -> Result<Vec<ArtistRow>> {
    let ids: Vec<&str> = downloaded_counts
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(id, _)| id.as_str())
        .collect();
    let mut artists = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(crate::cache::IN_BATCH) {
        let mut builder = sqlx::QueryBuilder::new(format!("{ARTIST_SELECT} WHERE id IN ("));
        crate::cache::push_in_list(&mut builder, chunk);
        builder.push(" AND ");
        builder.push(ARTIST_HAS_ALBUM);
        artists.extend(
            builder
                .build_query_as::<ArtistRow>()
                .fetch_all(pool)
                .await?,
        );
    }
    artists.sort_by_cached_key(|artist| {
        (
            std::cmp::Reverse(downloaded_counts.get(&artist.id).copied().unwrap_or(0)),
            nocase_ltrim_key(&artist.name),
        )
    });
    Ok(artists)
}

/// The album-count tier sections of the materialized offline artists list.
pub fn artist_album_sections(
    artists: &[ArtistRow],
    downloaded_counts: &HashMap<String, i64>,
) -> Vec<Section> {
    let mut buckets: std::collections::BTreeMap<SectionBucket, usize> =
        std::collections::BTreeMap::new();
    for artist in artists {
        let count = downloaded_counts.get(&artist.id).copied().unwrap_or(0);
        *buckets.entry(SectionBucket::Tier(tier(count))).or_insert(0) += 1;
    }
    sections_from_buckets(buckets, "")
}
