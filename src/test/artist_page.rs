//! S6: full-database integration tests for the artist page payload.
//!
//! These drive the real [`crate::bridge::artist_page_data`] /
//! [`crate::bridge::page_data_on`] cores with fixture [`crate::db::Dbs`] (the
//! `src/test/common.rs` fixtures), so the artist orders, the backend section
//! spans and the downloaded/offline filtering are exercised end to end against
//! the production SQL instead of a fake catalog.

use super::common::*;
use crate::bridge::{PageData, artist_page_data, page_data_on};
use crate::model::{
    ArtistScope, ArtistView, PageDescriptor, PageKind, Row, RowKind, Section, SectionKind,
};

// ---------------------------------------------------------------------------
// View / assertion helpers
// ---------------------------------------------------------------------------

/// The `ArtistScope::Albums` view at one of [`crate::library::ARTIST_ALBUM_ORDERS`].
pub(crate) fn album_view(order: &str) -> ArtistView {
    let index = crate::library::ARTIST_ALBUM_ORDERS
        .iter()
        .position(|candidate| *candidate == order)
        .expect("artist album order");
    ArtistView::new(ArtistScope::Albums, index)
}

/// The `ArtistScope::Songs` view at one of [`crate::library::ARTIST_SONG_ORDERS`].
fn song_view(order: &str) -> ArtistView {
    let index = crate::library::ARTIST_SONG_ORDERS
        .iter()
        .position(|candidate| *candidate == order)
        .expect("artist song order");
    ArtistView::new(ArtistScope::Songs, index)
}

fn row_ids(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|row| row.id.as_str()).collect()
}

fn section_labels(sections: &[Section]) -> Vec<&str> {
    sections
        .iter()
        .map(|section| section.label.as_str())
        .collect()
}

fn section_pairs(sections: &[Section]) -> Vec<(&str, usize)> {
    sections
        .iter()
        .map(|section| (section.label.as_str(), section.count))
        .collect()
}

/// The alignment invariant `SectionIndex` relies on: positive counts,
/// contiguous `data_start`s from row zero and `sum(count) == rows`.
fn assert_sections_partition(sections: &[Section], rows: usize) {
    assert_eq!(
        sections.iter().map(|section| section.count).sum::<usize>(),
        rows,
        "section counts must cover every data row"
    );
    let mut start = 0usize;
    for section in sections {
        assert!(section.count > 0, "empty section {:?}", section.label);
        assert_eq!(
            section.data_start, start,
            "section {:?} is not contiguous",
            section.label
        );
        start += section.count;
    }
    assert_eq!(start, rows);
}

fn assert_section_kinds(sections: &[Section], kind: SectionKind, context: &str) {
    for section in sections {
        assert_eq!(
            section.kind, kind,
            "{context}: section {:?} kind",
            section.label
        );
    }
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// Four albums across years/letters/months, an empty artist and a foreign
/// album (the artist page must show only its own rows).
async fn seed_albums(pool: &SqlitePool) {
    for (id, name, album_count) in [
        ("ar1", "Radiohead", 4),
        ("ar2", "Other", 1),
        ("ar-empty", "Nobody", 0),
    ] {
        sqlx::query("INSERT INTO artists (id, name, album_count) VALUES (?1, ?2, ?3)")
            .bind(id)
            .bind(name)
            .bind(album_count)
            .execute(pool)
            .await
            .unwrap();
    }
    // (id, artist_id, title, year, created, song_count)
    for (id, artist_id, title, year, created, song_count) in [
        (
            "al-name",
            "ar1",
            "Amnesiac",
            Some(2001),
            Some("2024-05-01T00:00:00Z"),
            3,
        ),
        (
            "al-kid",
            "ar1",
            "Kid A",
            Some(2000),
            Some("2026-01-15T00:00:00Z"),
            5,
        ),
        ("al-hash", "ar1", "10 Steps", Some(0), Some(""), 1),
        (
            "al-untitled",
            "ar1",
            "",
            None,
            Some("2026-01-20T00:00:00Z"),
            2,
        ),
        (
            "al-other",
            "ar2",
            "The Bends",
            Some(1995),
            Some("1995-01-01T00:00:00Z"),
            12,
        ),
    ] {
        sqlx::query(
            "INSERT INTO albums (id, artist_id, name, artist, year, song_count, created)
             VALUES (?1, ?2, ?3, 'Radiohead', ?4, ?5, ?6)",
        )
        .bind(id)
        .bind(artist_id)
        .bind(title)
        .bind(year)
        .bind(song_count)
        .bind(created)
        .execute(pool)
        .await
        .unwrap();
    }
}

/// The downloaded songs of the album fixture: one in `al-kid` (whose server
/// `song_count` is 5) and one in `al-untitled` (server count 2), so the
/// filtered grid can prove `Row.meta` reports downloaded tracks (N-08).
async fn seed_album_download_songs(pool: &SqlitePool) {
    for (id, album_id, album, track) in [
        ("s-kid", "al-kid", "Kid A", 1),
        ("s-unt", "al-untitled", "", 1),
    ] {
        sqlx::query(
            "INSERT INTO songs (id, album_id, artist_id, title, artist, album, track, duration)
             VALUES (?1, ?2, 'ar1', ?1, 'Radiohead', ?3, ?4, 60)",
        )
        .bind(id)
        .bind(album_id)
        .bind(album)
        .bind(track)
        .execute(pool)
        .await
        .unwrap();
    }
}

/// Six songs by `ar1` across three albums plus another artist's song.
async fn seed_songs(pool: &SqlitePool) {
    for (id, name, album_count) in [
        ("ar1", "Radiohead", 3),
        ("ar2", "Other", 1),
        ("ar-empty", "Nobody", 0),
    ] {
        sqlx::query("INSERT INTO artists (id, name, album_count) VALUES (?1, ?2, ?3)")
            .bind(id)
            .bind(name)
            .bind(album_count)
            .execute(pool)
            .await
            .unwrap();
    }
    for (id, artist_id, name) in [
        ("al-empty", "ar1", ""),
        ("al-alpha", "ar1", "Alpha Album"),
        ("al-beta", "ar1", "Beta Album"),
        ("al-foreign", "ar2", "Foreign"),
    ] {
        sqlx::query(
            "INSERT INTO albums (id, artist_id, name, artist) VALUES (?1, ?2, ?3, 'Radiohead')",
        )
        .bind(id)
        .bind(artist_id)
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
    }
    // (id, album_id, album text, disc, track, title, year, created)
    for (id, album_id, album, disc, track, title, year, created) in [
        (
            "s-zulu",
            "al-empty",
            None,
            None,
            1,
            "Zulu",
            Some(2026),
            Some("2026-01-20T00:00:00Z"),
        ),
        (
            "s-beta",
            "al-alpha",
            Some("Alpha Album"),
            Some(1),
            1,
            "Beta",
            Some(2001),
            Some("2024-05-01T00:00:00Z"),
        ),
        (
            "s-gamma",
            "al-alpha",
            Some("Alpha Album"),
            Some(2),
            1,
            "Gamma",
            Some(2000),
            Some("2026-01-15T00:00:00Z"),
        ),
        (
            "s-alpha",
            "al-beta",
            Some("Beta Album"),
            None,
            1,
            "alpha",
            None,
            Some(""),
        ),
        (
            "s-epsilon",
            "al-beta",
            Some("Beta Album"),
            Some(1),
            1,
            "Charlie",
            Some(2025),
            Some("2024-05-09T00:00:00Z"),
        ),
        (
            "s-delta",
            "al-beta",
            Some("Beta Album"),
            Some(0),
            2,
            "Delta",
            Some(0),
            None,
        ),
        (
            "s-foreign",
            "al-foreign",
            Some("Foreign"),
            Some(1),
            1,
            "Foreign Song",
            Some(2026),
            Some("2026-02-01T00:00:00Z"),
        ),
    ] {
        sqlx::query(
            "INSERT INTO songs
                 (id, album_id, artist_id, title, artist, album, disc_number, track, year, created)
             VALUES (?1, ?2, 'ar1', ?3, 'Radiohead', ?4, ?5, ?6, ?7, ?8)",
        )
        .bind(id)
        .bind(album_id)
        .bind(title)
        .bind(album)
        .bind(disc)
        .bind(track)
        .bind(year)
        .bind(created)
        .execute(pool)
        .await
        .unwrap();
    }
}

/// A migrated in-memory database set holding exactly one artist with one album
/// (the 1-album `Year` -> `Name` projection rebuild case). Shared with
/// `src/ui/tests.rs`, which drives `PageState::install_payload` with the real
/// payloads.
pub(crate) async fn one_album_artist_dbs() -> crate::db::Dbs {
    let pool = library_pool().await;
    let media = media_pool().await;
    sqlx::query("INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Radiohead', 1)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO albums (id, artist_id, name, artist, year, song_count, created)
         VALUES ('al-kid', 'ar1', 'Kid A', 'Radiohead', 2000, 5, '2026-01-15T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    dbs_with_media(&pool, &media)
}

/// One library pool plus an empty media pool for the artist page payload,
/// which reads the download ledger for its availability snapshot.
async fn page_dbs(library: &SqlitePool) -> crate::db::Dbs {
    let media = media_pool().await;
    dbs_with_media(library, &media)
}

/// Seeds the download ledger with finished downloads (the same path the
/// offline catalog reads: `download.state = 'done'`).
async fn seed_downloads(download: &SqlitePool, ids: &[&str]) {
    for id in ids {
        crate::download::set_state(download, id, crate::download::DONE, None)
            .await
            .unwrap();
    }
}

// ---------------------------------------------------------------------------
// Header/rows/sections carry the artist view
// ---------------------------------------------------------------------------

/// `Event::Page`'s payload carries the resolved artist view and the backend
/// spans the UI installs on top of the rows; a bare artist page normalizes to
/// the default `Albums`/`Year` view through both entry points.
#[tokio::test]
async fn bridge_artist_page_carries_sections_and_artist_view() {
    let library = library_pool().await;
    seed_albums(&library).await;
    let dbs = page_dbs(&library).await;
    let descriptor = PageDescriptor::new(PageKind::Artist, "ar1");

    let data: PageData = artist_page_data(&dbs, &descriptor, ArtistView::default(), false)
        .await
        .expect("artist page payload");
    assert_eq!(
        data.artist_view,
        Some(ArtistView::default()),
        "the payload reports the view it was built with"
    );
    assert_eq!(data.header.title, "Radiohead");
    assert_eq!(data.header.subtitle, crate::bridge::albums_label(4));
    assert_eq!(
        row_ids(&data.rows),
        ["al-name", "al-kid", "al-untitled", "al-hash"]
    );
    assert!(data.rows.iter().all(|row| row.kind == RowKind::Album));
    assert_eq!(
        section_pairs(&data.sections),
        [("2001", 1), ("2000", 1), ("Unknown Year", 2)]
    );
    assert_sections_partition(&data.sections, data.rows.len());

    // The general page entry point resolves the same default for an artist
    // descriptor and ships byte-identical data.
    let by_view = page_data_on(&dbs, &descriptor, None, false)
        .await
        .expect("artist page payload via the generic entry point");
    assert_eq!(by_view.artist_view, Some(ArtistView::default()));
    assert_eq!(by_view.header, data.header);
    assert_eq!(by_view.rows, data.rows);
    assert_eq!(by_view.sections, data.sections);
}

// ---------------------------------------------------------------------------
// Order matrices
// ---------------------------------------------------------------------------

/// Every unfiltered `ArtistScope::Albums` order: row order, bucket labels,
/// section kinds and the section/row alignment invariant.
#[tokio::test]
async fn artist_album_orders_paint_rows_and_aligned_sections() {
    let library = library_pool().await;
    seed_albums(&library).await;
    let dbs = page_dbs(&library).await;
    let descriptor = PageDescriptor::new(PageKind::Artist, "ar1");

    for (order, expected_rows, expected_sections, kind) in [
        (
            "Year",
            vec!["al-name", "al-kid", "al-untitled", "al-hash"],
            vec![("2001", 1), ("2000", 1), ("Unknown Year", 2)],
            SectionKind::Year,
        ),
        (
            "Name",
            vec!["al-hash", "al-name", "al-kid", "al-untitled"],
            vec![("#", 1), ("A", 1), ("K", 1), ("Unknown Album", 1)],
            SectionKind::Letter,
        ),
        (
            "Recent",
            vec!["al-untitled", "al-kid", "al-name", "al-hash"],
            vec![("January 2026", 2), ("May 2024", 1), ("Unknown Date", 1)],
            SectionKind::Date,
        ),
    ] {
        let view = album_view(order);
        assert_eq!(view.order_label(), order);
        let data = artist_page_data(&dbs, &descriptor, view, false)
            .await
            .expect("artist album payload");
        assert_eq!(data.artist_view, Some(view), "{order} view");
        assert_eq!(row_ids(&data.rows), expected_rows, "{order} row order");
        assert!(
            data.rows.iter().all(|row| row.kind == RowKind::Album),
            "{order} paints album rows"
        );
        assert_eq!(
            section_pairs(&data.sections),
            expected_sections,
            "{order} sections"
        );
        assert_section_kinds(&data.sections, kind, order);
        assert_sections_partition(&data.sections, data.rows.len());
        assert_eq!(
            data.header.subtitle,
            crate::bridge::albums_label(4),
            "{order} keeps the artist album count"
        );
    }
}

/// Every unfiltered `ArtistScope::Songs` order: row order, bucket labels,
/// section kinds and the section/row alignment invariant.
#[tokio::test]
async fn artist_song_orders_paint_rows_and_aligned_sections() {
    let library = library_pool().await;
    seed_songs(&library).await;
    let dbs = page_dbs(&library).await;
    let descriptor = PageDescriptor::new(PageKind::Artist, "ar1");

    for (order, expected_rows, expected_sections, kind) in [
        (
            "Album",
            vec![
                "s-zulu",
                "s-beta",
                "s-gamma",
                "s-alpha",
                "s-epsilon",
                "s-delta",
            ],
            vec![("Unknown Album", 1), ("Alpha Album", 2), ("Beta Album", 3)],
            SectionKind::Letter,
        ),
        (
            "Name",
            vec![
                "s-alpha",
                "s-beta",
                "s-epsilon",
                "s-delta",
                "s-gamma",
                "s-zulu",
            ],
            vec![("A", 1), ("B", 1), ("C", 1), ("D", 1), ("G", 1), ("Z", 1)],
            SectionKind::Letter,
        ),
        (
            "Year",
            vec![
                "s-zulu",
                "s-epsilon",
                "s-beta",
                "s-gamma",
                "s-alpha",
                "s-delta",
            ],
            vec![
                ("2026", 1),
                ("2025", 1),
                ("2001", 1),
                ("2000", 1),
                ("Unknown Year", 2),
            ],
            SectionKind::Year,
        ),
        (
            "Recent",
            vec![
                "s-zulu",
                "s-gamma",
                "s-epsilon",
                "s-beta",
                "s-alpha",
                "s-delta",
            ],
            vec![("January 2026", 2), ("May 2024", 2), ("Unknown Date", 2)],
            SectionKind::Date,
        ),
    ] {
        let view = song_view(order);
        assert_eq!(view.order_label(), order);
        let data = artist_page_data(&dbs, &descriptor, view, false)
            .await
            .expect("artist song payload");
        assert_eq!(data.artist_view, Some(view), "{order} view");
        assert_eq!(row_ids(&data.rows), expected_rows, "{order} row order");
        assert!(
            data.rows.iter().all(|row| row.kind == RowKind::Song),
            "{order} paints song rows"
        );
        assert_eq!(
            section_pairs(&data.sections),
            expected_sections,
            "{order} sections"
        );
        assert_section_kinds(&data.sections, kind, order);
        assert_sections_partition(&data.sections, data.rows.len());
        assert_eq!(data.header.subtitle, "6 songs", "{order} song count");
    }
}

// ---------------------------------------------------------------------------
// Downloaded order + offline mode
// ---------------------------------------------------------------------------

/// The album scope's `Downloaded` order (and any order while offline) keeps
/// only the downloaded rows, reports downloaded track counts in `Row.meta`,
/// reflects the filtered count in the hero subtitle and partitions the
/// filtered rows with the right buckets.
#[tokio::test]
async fn artist_album_downloaded_and_offline_filter_counts_and_sections() {
    let _guard = lock_offline_catalog().await;
    let library = library_pool().await;
    seed_albums(&library).await;
    seed_album_download_songs(&library).await;
    let media = media_pool().await;
    let download = download_pool().await;
    seed_downloads(&download, &["s-kid", "s-unt"]).await;
    crate::offline::clear_cache();
    let dbs = dbs_with_download(&library, &media, &download);
    let descriptor = PageDescriptor::new(PageKind::Artist, "ar1");

    // Downloaded: alphabetical filtered subset.
    let view = album_view(crate::library::DOWNLOADED_ORDER);
    let data = artist_page_data(&dbs, &descriptor, view, false)
        .await
        .expect("downloaded artist album payload");
    assert_eq!(data.artist_view, Some(view));
    assert_eq!(row_ids(&data.rows), ["al-kid", "al-untitled"]);
    assert_eq!(
        section_pairs(&data.sections),
        [("K", 1), ("Unknown Album", 1)]
    );
    assert_section_kinds(&data.sections, SectionKind::Letter, "Downloaded");
    assert_sections_partition(&data.sections, data.rows.len());
    assert_eq!(
        data.header.subtitle,
        crate::bridge::albums_label(2),
        "the filtered view reports the shown albums"
    );
    let meta = |id: &str| {
        data.rows
            .iter()
            .find(|row| row.id == id)
            .map(|row| row.meta.as_str())
            .expect("filtered album row")
    };
    // N-08: downloaded track counts, not the server's full album sizes.
    assert_eq!(meta("al-kid"), "1 tracks", "only 1 of al-kid's 5 tracks");
    assert_eq!(meta("al-untitled"), "1 tracks");
    let kid = data
        .rows
        .iter()
        .find(|row| row.id == "al-kid")
        .expect("Kid A row");
    assert_eq!(kid.subtitle, "Radiohead · 2000");

    // Offline keeps the active order and only filters: `Year` over the same
    // downloaded subset stays year-descending.
    let view = album_view("Year");
    let data = artist_page_data(&dbs, &descriptor, view, true)
        .await
        .expect("offline artist album payload");
    assert_eq!(data.artist_view, Some(view));
    assert_eq!(row_ids(&data.rows), ["al-kid", "al-untitled"]);
    assert_eq!(
        section_pairs(&data.sections),
        [("2000", 1), ("Unknown Year", 1)]
    );
    assert_section_kinds(&data.sections, SectionKind::Year, "offline Year");
    assert_sections_partition(&data.sections, data.rows.len());
    assert_eq!(data.header.subtitle, crate::bridge::albums_label(2));
}

/// The song scope's `Downloaded` order filters to the downloaded songs and
/// keeps the album-major runs; offline mode re-buckets the same retained
/// subset under the active order.
#[tokio::test]
async fn artist_song_downloaded_and_offline_filter_runs_and_sections() {
    let _guard = lock_offline_catalog().await;
    let library = library_pool().await;
    seed_songs(&library).await;
    let media = media_pool().await;
    let download = download_pool().await;
    seed_downloads(&download, &["s-alpha", "s-beta", "s-gamma"]).await;
    crate::offline::clear_cache();
    let dbs = dbs_with_download(&library, &media, &download);
    let descriptor = PageDescriptor::new(PageKind::Artist, "ar1");

    // Downloaded: the album-major runs of the retained songs.
    let view = song_view(crate::library::DOWNLOADED_ORDER);
    let data = artist_page_data(&dbs, &descriptor, view, false)
        .await
        .expect("downloaded artist song payload");
    assert_eq!(data.artist_view, Some(view));
    assert_eq!(row_ids(&data.rows), ["s-beta", "s-gamma", "s-alpha"]);
    assert_eq!(
        section_pairs(&data.sections),
        [("Alpha Album", 2), ("Beta Album", 1)]
    );
    assert_section_kinds(&data.sections, SectionKind::Letter, "Downloaded");
    assert_sections_partition(&data.sections, data.rows.len());
    assert_eq!(data.header.subtitle, "3 songs");

    // Offline keeps the active `Name` order over the same retained subset.
    let view = song_view("Name");
    let data = artist_page_data(&dbs, &descriptor, view, true)
        .await
        .expect("offline artist song payload");
    assert_eq!(data.artist_view, Some(view));
    assert_eq!(row_ids(&data.rows), ["s-alpha", "s-beta", "s-gamma"]);
    assert_eq!(
        section_pairs(&data.sections),
        [("A", 1), ("B", 1), ("G", 1)]
    );
    assert_section_kinds(&data.sections, SectionKind::Letter, "offline Name");
    assert_sections_partition(&data.sections, data.rows.len());
    assert_eq!(data.header.subtitle, "3 songs");
}

/// A downloaded filter with no matching rows paints no rows and no headers,
/// but the payload still carries the active view so the UI's filter strip can
/// keep offering the Shift keys (edge case 5 in the plan).
#[tokio::test]
async fn artist_empty_downloaded_subset_keeps_the_view() {
    let _guard = lock_offline_catalog().await;
    let library = library_pool().await;
    seed_albums(&library).await;
    let media = media_pool().await;
    let download = download_pool().await;
    // No `done` rows: the filter is empty.
    crate::offline::clear_cache();
    let dbs = dbs_with_download(&library, &media, &download);
    let descriptor = PageDescriptor::new(PageKind::Artist, "ar1");

    for view in [
        album_view(crate::library::DOWNLOADED_ORDER),
        song_view(crate::library::DOWNLOADED_ORDER),
    ] {
        let data = artist_page_data(&dbs, &descriptor, view, false)
            .await
            .expect("empty downloaded payload");
        assert!(data.rows.is_empty(), "{view:?} rows");
        assert!(data.sections.is_empty(), "{view:?} sections");
        assert_eq!(
            data.artist_view,
            Some(view),
            "{view:?} still reports the view so Shift can leave it"
        );
        assert_eq!(data.header.title, "Radiohead");
        let expected = match view.scope {
            ArtistScope::Albums => crate::bridge::albums_label(0),
            ArtistScope::Songs => "0 songs".to_string(),
        };
        assert_eq!(data.header.subtitle, expected, "{view:?} filtered count");
    }
}

// ---------------------------------------------------------------------------
// Non-artist pages / 1-album order switch
// ---------------------------------------------------------------------------

/// Non-artist page payloads keep their pre-R2 shape: no artist view and no
/// backend sections (the album page's `Disc N` headers are built UI-side), even
/// when a caller hands an artist view to the generic entry point.
#[tokio::test]
async fn artist_page_payload_reports_artist_availability() {
    let library = library_pool().await;
    seed_albums(&library).await;
    let media = media_pool().await;
    let download = download_pool().await;
    let dbs = dbs_with_download(&library, &media, &download);
    let descriptor = PageDescriptor::new(PageKind::Artist, "ar1");
    let none = crate::model::ArtistAvailability {
        albums: false,
        songs: false,
    };

    let data = artist_page_data(&dbs, &descriptor, ArtistView::default(), false)
        .await
        .expect("artist page payload with empty ledger");
    assert_eq!(data.artist_availability, none);

    seed_album_download_songs(&library).await;
    seed_downloads(&download, &["s-kid"]).await;
    let data = artist_page_data(&dbs, &descriptor, ArtistView::default(), false)
        .await
        .expect("artist page payload with a downloaded song");
    assert_eq!(
        data.artist_availability,
        crate::model::ArtistAvailability {
            albums: true,
            songs: true,
        }
    );

    let other = PageDescriptor::new(PageKind::Artist, "ar2");
    let other_data = artist_page_data(&dbs, &other, ArtistView::default(), false)
        .await
        .expect("other artist page payload");
    assert_eq!(other_data.artist_availability, none);

    // Non-artist pages keep the all-available default (omitted on the wire).
    let album = PageDescriptor::new(PageKind::Album, "al-kid");
    let payload = page_data_on(&dbs, &album, None, false)
        .await
        .expect("album page payload");
    assert_eq!(
        payload.artist_availability,
        crate::model::ArtistAvailability::ALL
    );
}

#[tokio::test]
async fn non_artist_page_payload_keeps_no_artist_view_or_sections() {
    let library = library_pool().await;
    seed_songs(&library).await;
    let dbs = page_dbs(&library).await;
    let album = PageDescriptor::new(PageKind::Album, "al-alpha");

    let payload = page_data_on(&dbs, &album, None, false)
        .await
        .expect("album page payload");
    assert_eq!(payload.header.title, "Alpha Album");
    assert!(payload.rows.iter().all(|row| row.kind == RowKind::Song));
    assert_eq!(payload.artist_view, None);
    assert!(
        payload.sections.is_empty(),
        "the album page's Disc headers are built UI-side"
    );

    // The generic entry point drops an artist view handed to a non-artist page.
    let payload = page_data_on(
        &dbs,
        &album,
        Some(ArtistView::new(ArtistScope::Songs, 2)),
        false,
    )
    .await
    .expect("album page payload with a stray artist view");
    assert_eq!(payload.artist_view, None);
    assert!(payload.sections.is_empty());
}

/// A 1-album artist: `Year` and `Name` ship the same single row with different
/// backend sections. The payload identity (`artist_view` + `sections`) is what
/// makes `PageState::install_payload` rebuild the projection even though the
/// rows are unchanged (the state-level regression test drives the real
/// payloads in `src/ui/tests.rs`).
#[tokio::test]
async fn one_album_artist_year_and_name_ship_same_row_with_new_sections() {
    let dbs = one_album_artist_dbs().await;
    let descriptor = PageDescriptor::new(PageKind::Artist, "ar1");

    let year = artist_page_data(&dbs, &descriptor, album_view("Year"), false)
        .await
        .expect("Year payload");
    let name = artist_page_data(&dbs, &descriptor, album_view("Name"), false)
        .await
        .expect("Name payload");
    assert_eq!(year.rows, name.rows, "the single album row is identical");
    assert_eq!(row_ids(&year.rows), ["al-kid"]);
    assert_eq!(year.artist_view, Some(album_view("Year")));
    assert_eq!(name.artist_view, Some(album_view("Name")));
    assert_ne!(
        year.sections, name.sections,
        "the same row carries a different bucket per order"
    );
    assert_eq!(section_pairs(&year.sections), [("2000", 1)]);
    assert_eq!(section_labels(&year.sections), ["2000"]);
    assert_eq!(section_pairs(&name.sections), [("K", 1)]);
    assert_eq!(section_labels(&name.sections), ["K"]);
    assert_sections_partition(&year.sections, year.rows.len());
    assert_sections_partition(&name.sections, name.rows.len());
}
