use super::common::*;

static RADIO_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const MINI_LIBRARY: &str = "
    INSERT INTO artists (id, name, album_count) VALUES
        ('ra1', 'Radiohead', 1), ('ra2', 'Portishead', 1);
    INSERT INTO albums (id, artist_id, name, artist, year, genre, song_count) VALUES
        ('ral1', 'ra1', 'Kid A', 'Radiohead', 2000, 'Alternative Rock', 2),
        ('ral2', 'ra2', 'Dummy', 'Portishead', 1994, 'Trip Hop', 2);
    INSERT INTO songs
        (id, album_id, artist_id, title, artist, album, track, disc_number, year, genre, duration)
    VALUES
        ('rs1', 'ral1', 'ra1', 'Everything In Its Right Place', 'Radiohead', 'Kid A', 1, 1, 2000, 'Alternative Rock', 240),
        ('rs2', 'ral1', 'ra1', 'Idioteque', 'Radiohead', 'Kid A', 2, 1, 2000, 'Alternative Rock', 300),
        ('rs3', 'ral2', 'ra2', 'Mysterons', 'Portishead', 'Dummy', 1, 1, 1994, 'Trip Hop', 300),
        ('rs4', 'ral2', 'ra2', 'Sour Times', 'Portishead', 'Dummy', 2, 1, 1994, 'Trip Hop', 250);
";

async fn mini_dbs() -> Dbs {
    let dbs = isolated_dbs().await;
    sqlx::raw_sql(MINI_LIBRARY)
        .execute(&dbs.library)
        .await
        .unwrap();
    dbs
}

/// ARC-RS-1: radio is a local expansion now. Offline keeps the seed identity
/// and lists only downloaded songs instead of saying "needs a connection".
#[tokio::test]
async fn offline_page_keeps_seed_identity_and_lists_playable_rows() {
    let _offline = lock_offline_catalog().await;
    let _radio = RADIO_TEST_LOCK.lock().await;
    let dbs = mini_dbs().await;
    sqlx::query(
        "INSERT INTO download (song_id, state, requested_at, updated_at)
         VALUES ('rs3', 'done', 0, 0)",
    )
    .execute(&dbs.download)
    .await
    .unwrap();
    crate::offline::clear_cache();
    crate::radio::clear_cache();

    let (header, rows) = crate::radio::page(&dbs, "album", "ral1", true)
        .await
        .unwrap();
    assert_eq!(header.title, "Kid A");
    assert_eq!(header.subtitle, "Radio (offline) · Radiohead");
    assert_eq!(header.meta, "Similar songs · local");
    assert_eq!(
        rows.iter()
            .map(|row| row.song_id.as_str())
            .collect::<Vec<_>>(),
        vec!["rs3"],
        "offline radio must only list the downloaded row and keep the seed album out"
    );
    crate::offline::clear_cache();
    crate::radio::clear_cache();
}

/// A server-only row that never made it into the synced library cannot be
/// expanded locally; report it instead of silently using the network.
#[tokio::test]
async fn song_seed_missing_from_the_local_library_is_an_error() {
    let dbs = mini_dbs().await;
    let result = crate::radio::page(&dbs, "song", "server-only", true).await;
    assert!(
        result.is_err(),
        "a missing local seed must fail instead of falling back to HTTP"
    );
}

/// The local expansion must not touch the credentials/client path: radio rows
/// resolve with an empty credentials database (the old path always fetched a
/// `getSimilarSongs` client first).
#[tokio::test]
async fn local_radio_rows_do_not_need_credentials_or_network() {
    let _radio = RADIO_TEST_LOCK.lock().await;
    let dbs = mini_dbs().await;
    crate::radio::clear_cache();
    let first = crate::radio::radio_rows(&dbs, "album", "ral1")
        .await
        .unwrap();
    assert!(!first.is_empty());
    let second = crate::radio::radio_rows(&dbs, "album", "ral1")
        .await
        .unwrap();
    assert_eq!(
        first.iter().map(|song| song.id.clone()).collect::<Vec<_>>(),
        second
            .iter()
            .map(|song| song.id.clone())
            .collect::<Vec<_>>(),
        "the cached page order is reused"
    );
    crate::radio::clear_cache();
}

/// Online pages use the same local expansion (no server call) and still keep
/// the seed's identity and row count bounded.
#[tokio::test]
async fn online_page_uses_the_local_expansion() {
    let _radio = RADIO_TEST_LOCK.lock().await;
    let dbs = mini_dbs().await;
    crate::radio::clear_cache();
    let (header, rows) = crate::radio::page(&dbs, "album", "ral1", false)
        .await
        .unwrap();
    assert_eq!(header.title, "Kid A");
    assert_eq!(header.subtitle, "Radio · Radiohead");
    assert_eq!(header.meta, "Similar songs · local");
    assert!(!rows.is_empty());
    crate::radio::clear_cache();
}

/// The queue builder applies the same offline filter as the page, so the
/// clicked row index maps to the same queue position. No HTTP is involved:
/// the stream URL is pure construction from the stored credentials.
#[tokio::test]
async fn offline_queue_matches_the_page_filter() {
    let _offline = lock_offline_catalog().await;
    let _radio = RADIO_TEST_LOCK.lock().await;
    let dbs = mini_dbs().await;
    for song in ["rs3", "rs4"] {
        sqlx::query(
            "INSERT INTO download (song_id, state, requested_at, updated_at)
             VALUES (?1, 'done', 0, 0)",
        )
        .bind(song)
        .execute(&dbs.download)
        .await
        .unwrap();
    }
    crate::sqlite::save_credentials(
        &dbs.credentials,
        "alice",
        "secret",
        "http://127.0.0.1:9",
        "navidrome",
    )
    .await
    .unwrap();
    crate::offline::clear_cache();
    crate::radio::clear_cache();

    let (tracks, start) = crate::radio::tracks(&dbs, "album", "ral1", 0, true)
        .await
        .unwrap();
    assert!(!tracks.is_empty());
    assert!(start < tracks.len() as i64);
    assert!(
        tracks
            .iter()
            .all(|track| track.url.starts_with("http://127.0.0.1:9/")),
        "offline radio rows resolve without any network call"
    );
    crate::offline::clear_cache();
    crate::radio::clear_cache();
}

/// N-08: the shuffle action must report "no playable songs" when the offline
/// filter leaves nothing, instead of returning a silent empty queue (the old
/// code checked emptiness before applying the filter).
#[tokio::test]
async fn offline_shuffle_without_downloads_is_an_error() {
    let _offline = lock_offline_catalog().await;
    let _radio = RADIO_TEST_LOCK.lock().await;
    let dbs = mini_dbs().await;
    crate::offline::clear_cache();
    crate::radio::clear_cache();
    let result = crate::radio::shuffled_tracks(&dbs, "album", "ral1", true).await;
    assert!(
        result.is_err(),
        "an offline radio with no downloaded rows has nothing to shuffle"
    );
    crate::offline::clear_cache();
    crate::radio::clear_cache();
}

/// N-08: an offline expansion with no downloaded candidates stays empty but
/// keeps the seed identity (it must not fall back to server-only rows).
#[tokio::test]
async fn offline_page_without_downloads_keeps_the_seed_identity() {
    let _offline = lock_offline_catalog().await;
    let _radio = RADIO_TEST_LOCK.lock().await;
    let dbs = mini_dbs().await;
    crate::offline::clear_cache();
    crate::radio::clear_cache();
    let (header, rows) = crate::radio::page(&dbs, "album", "ral1", true)
        .await
        .unwrap();
    assert_eq!(header.title, "Kid A");
    assert_eq!(header.subtitle, "Radio (offline) · Radiohead");
    assert!(rows.is_empty());
    crate::offline::clear_cache();
    crate::radio::clear_cache();
}

#[tokio::test]
async fn song_radio_places_seed_track_above_similar_songs() {
    let _radio = RADIO_TEST_LOCK.lock().await;
    let dbs = mini_dbs().await;
    crate::sqlite::save_credentials(
        &dbs.credentials,
        "alice",
        "secret",
        "http://127.0.0.1:9",
        "navidrome",
    )
    .await
    .unwrap();
    crate::radio::clear_cache();

    let (header, rows) = crate::radio::page(&dbs, "song", "rs1", false)
        .await
        .unwrap();
    assert_eq!(header.title, "Everything In Its Right Place");
    assert_eq!(header.subtitle, "Radio · Radiohead");

    let row_ids: Vec<&str> = rows.iter().map(|row| row.song_id.as_str()).collect();
    assert_eq!(
        row_ids.first().copied(),
        Some("rs1"),
        "the seed song must lead its radio page: {row_ids:?}"
    );
    assert!(
        !row_ids.contains(&"rs2"),
        "seed-album siblings stay excluded from the mix: {row_ids:?}"
    );
    assert!(
        row_ids.contains(&"rs3") && row_ids.contains(&"rs4"),
        "similar songs follow the seed track: {row_ids:?}"
    );
    let unique: std::collections::HashSet<&str> = row_ids.iter().copied().collect();
    assert_eq!(unique.len(), row_ids.len(), "no duplicate songs");

    let (tracks, start) = crate::radio::tracks(&dbs, "song", "rs1", 0, false)
        .await
        .unwrap();
    assert_eq!(start, 0);
    let track_ids: Vec<&str> = tracks.iter().map(|track| track.id.as_str()).collect();
    assert_eq!(track_ids, row_ids);

    let cached_rows = crate::radio::radio_rows(&dbs, "song", "rs1").await.unwrap();
    let cached_ids: Vec<&str> = cached_rows.iter().map(|song| song.id.as_str()).collect();
    assert_eq!(cached_ids, row_ids);

    crate::radio::clear_cache();
}

#[tokio::test]
async fn offline_song_radio_places_downloaded_seed_track_first() {
    let _offline = lock_offline_catalog().await;
    let _radio = RADIO_TEST_LOCK.lock().await;
    let dbs = mini_dbs().await;
    for song in ["rs1", "rs3"] {
        sqlx::query(
            "INSERT INTO download (song_id, state, requested_at, updated_at)
             VALUES (?1, 'done', 0, 0)",
        )
        .bind(song)
        .execute(&dbs.download)
        .await
        .unwrap();
    }
    crate::sqlite::save_credentials(
        &dbs.credentials,
        "alice",
        "secret",
        "http://127.0.0.1:9",
        "navidrome",
    )
    .await
    .unwrap();
    crate::offline::clear_cache();
    crate::radio::clear_cache();

    let (_header, rows) = crate::radio::page(&dbs, "song", "rs1", true).await.unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row.song_id.as_str())
            .collect::<Vec<_>>(),
        vec!["rs1", "rs3"]
    );

    let (tracks, start) = crate::radio::tracks(&dbs, "song", "rs1", 0, true)
        .await
        .unwrap();
    assert_eq!(start, 0);
    assert_eq!(
        tracks
            .iter()
            .map(|track| track.id.as_str())
            .collect::<Vec<_>>(),
        vec!["rs1", "rs3"]
    );

    crate::offline::clear_cache();
    crate::radio::clear_cache();
}

#[tokio::test]
async fn offline_song_radio_omits_undownloaded_seed_track() {
    let _offline = lock_offline_catalog().await;
    let _radio = RADIO_TEST_LOCK.lock().await;
    let dbs = mini_dbs().await;
    sqlx::query(
        "INSERT INTO download (song_id, state, requested_at, updated_at)
         VALUES ('rs3', 'done', 0, 0)",
    )
    .execute(&dbs.download)
    .await
    .unwrap();
    crate::offline::clear_cache();
    crate::radio::clear_cache();

    let (_header, rows) = crate::radio::page(&dbs, "song", "rs1", true).await.unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row.song_id.as_str())
            .collect::<Vec<_>>(),
        vec!["rs3"]
    );

    crate::offline::clear_cache();
    crate::radio::clear_cache();
}
