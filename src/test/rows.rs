use super::common::*;

#[tokio::test]
async fn counts_and_windows_an_ordered_surface() {
    let library = library_pool().await;
    let media = media_pool().await;
    sqlx::query("INSERT INTO artists (id, name, album_count, cover_art, starred) VALUES ('ar1', 'Artist', 1, '', NULL)")
            .execute(&library).await.unwrap();
    sqlx::query("INSERT INTO albums (id, artist_id, name, artist, year, song_count, duration, cover_art) VALUES ('al1', 'ar1', 'Album', 'Artist', 2026, 1, 120, '')")
            .execute(&library).await.unwrap();
    sqlx::query("INSERT INTO songs (id, title, artist, album, album_id, track, duration, suffix, starred, cover_art) VALUES ('s1', 'Song', 'Artist', 'Album', 'al1', 1, 120, 'flac', NULL, '')")
            .execute(&library).await.unwrap();
    let dbs = dbs_with_media(&library, &media);
    let surface = crate::rows::count_and_sections(&dbs, "albums", "", "Artist", false)
        .await
        .unwrap();
    assert_eq!(surface.total, 1);
    assert_eq!(
        surface
            .sections
            .iter()
            .map(|section| (section.label.as_str(), section.data_start, section.count))
            .collect::<Vec<_>>(),
        [("A", 0, 1)]
    );
    let rows = crate::rows::window(&dbs, "albums", "", "Artist", 0, 10, false)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.id, "al1");
    assert_eq!(row.kind, crate::model::RowKind::Album);
    assert_eq!(row.title, "Album");
    assert_eq!(row.subtitle, "Artist · 2026");
    assert_eq!(row.meta, "1 tracks");
    assert_eq!(row.album_id, "al1");
}

#[tokio::test]
async fn downloaded_order_filters_every_scope_before_windowing() {
    let _guard = lock_offline_catalog().await;
    crate::offline::clear_cache();
    let library = library_pool().await;
    let media = media_pool().await;
    let download = download_pool().await;
    for (id, name) in [("ar1", "Alpha"), ("ar2", "Beta")] {
        sqlx::query("INSERT INTO artists (id, name, album_count) VALUES (?1, ?2, 1)")
            .bind(id)
            .bind(name)
            .execute(&library)
            .await
            .unwrap();
    }
    for (id, artist_id, name, artist) in [
        ("al1", "ar1", "First", "Alpha"),
        ("al2", "ar2", "Second", "Beta"),
        ("al3", "ar2", "Third", "Beta"),
    ] {
        sqlx::query(
            "INSERT INTO albums (id, artist_id, name, artist, year, song_count, duration)
             VALUES (?1, ?2, ?3, ?4, 2026, 1, 120)",
        )
        .bind(id)
        .bind(artist_id)
        .bind(name)
        .bind(artist)
        .execute(&library)
        .await
        .unwrap();
    }
    for (id, artist, artist_id, album, album_id, track) in [
        ("s1", "Alpha", "ar1", "First", "al1", 1),
        ("s2", "Beta", "ar2", "Second", "al2", 1),
        ("s3", "Beta", "ar2", "Third", "al3", 1),
        ("s4", "Beta", "ar2", "Second", "al2", 2),
    ] {
        sqlx::query(
            "INSERT INTO songs (id, title, artist, artist_id, album, album_id, track, duration)
             VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6, 60)",
        )
        .bind(id)
        .bind(artist)
        .bind(artist_id)
        .bind(album)
        .bind(album_id)
        .bind(track)
        .execute(&library)
        .await
        .unwrap();
    }
    // Two finished downloads (s1, s3); s4 is queued, s2 untouched.
    for id in ["s1", "s3"] {
        crate::download::set_state(&download, id, crate::download::DONE, None)
            .await
            .unwrap();
    }
    crate::download::mark_queued(&download, "s4", None)
        .await
        .unwrap();

    let dbs = dbs_with_download(&library, &media, &download);
    assert_eq!(
        crate::rows::count_and_sections(&dbs, "songs", "", "Downloaded", false)
            .await
            .unwrap()
            .total,
        2
    );
    assert_eq!(
        crate::rows::count_and_sections(&dbs, "albums", "", "Downloaded", false)
            .await
            .unwrap()
            .total,
        2
    );
    assert_eq!(
        crate::rows::count_and_sections(&dbs, "artists", "", "Downloaded", false)
            .await
            .unwrap()
            .total,
        2
    );

    let song_ids = |rows: Vec<crate::model::Row>| -> Vec<String> {
        rows.into_iter().map(|row| row.song_id).collect()
    };
    // Filtering happens before paging: a one-row window at offset 1 still
    // returns the second download, not an empty tail full of holes.
    assert_eq!(
        song_ids(
            crate::rows::window(&dbs, "songs", "", "Downloaded", 1, 1, false)
                .await
                .unwrap()
        ),
        ["s3"]
    );
    let album_ids = |rows: Vec<crate::model::Row>| -> Vec<String> {
        rows.into_iter().map(|row| row.item.id).collect()
    };
    assert_eq!(
        album_ids(
            crate::rows::window(&dbs, "albums", "", "Downloaded", 0, 10, false)
                .await
                .unwrap()
        ),
        ["al1", "al3"]
    );

    // Without the filter the full library is still served.
    assert_eq!(
        crate::rows::count_and_sections(&dbs, "songs", "", "Artist", false)
            .await
            .unwrap()
            .total,
        4
    );
}

/// N-08: filtered album/artist rows describe the downloaded catalog, not the
/// full server counts (an album with 1 downloaded track out of 5 says
/// "1 tracks"; an artist with 1 downloaded album out of 2 says "1 album").
#[tokio::test]
async fn downloaded_order_rows_report_downloaded_counts() {
    let _guard = lock_offline_catalog().await;
    crate::offline::clear_cache();
    let library = library_pool().await;
    let media = media_pool().await;
    let download = download_pool().await;
    sqlx::query("INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Alpha', 2)")
        .execute(&library)
        .await
        .unwrap();
    for (id, name) in [("al1", "First"), ("al2", "Second")] {
        sqlx::query(
            "INSERT INTO albums (id, artist_id, name, artist, year, song_count, duration)
             VALUES (?1, 'ar1', ?2, 'Alpha', 2026, 5, 900)",
        )
        .bind(id)
        .bind(name)
        .execute(&library)
        .await
        .unwrap();
    }
    for (id, album_id, track) in [("s1", "al1", 1), ("s2", "al2", 1)] {
        sqlx::query(
            "INSERT INTO songs (id, title, artist, artist_id, album, album_id, track, duration)
             VALUES (?1, ?1, 'Alpha', 'ar1', 'First', ?2, ?3, 60)",
        )
        .bind(id)
        .bind(album_id)
        .bind(track)
        .execute(&library)
        .await
        .unwrap();
    }
    crate::download::set_state(&download, "s1", crate::download::DONE, None)
        .await
        .unwrap();
    crate::download::mark_queued(&download, "s2", None)
        .await
        .unwrap();

    let dbs = dbs_with_download(&library, &media, &download);
    assert_eq!(
        crate::rows::count_and_sections(&dbs, "albums", "", "Downloaded", false)
            .await
            .unwrap()
            .total,
        1
    );
    let albums = crate::rows::window(&dbs, "albums", "", "Downloaded", 0, 10, false)
        .await
        .unwrap();
    assert_eq!(albums.len(), 1);
    assert_eq!(
        albums[0].meta, "1 tracks",
        "the downloaded track count, not the album's 5 server tracks"
    );

    let artists = crate::rows::window(&dbs, "artists", "", "Downloaded", 0, 10, false)
        .await
        .unwrap();
    assert_eq!(artists.len(), 1);
    assert_eq!(
        artists[0].meta, "1 album",
        "the downloaded album count, not the artist's 2 server albums"
    );

    // The album count/window also honour the artist-name scope in SQL.
    assert_eq!(
        crate::rows::count_and_sections(&dbs, "albums", "Alpha", "Downloaded", false)
            .await
            .unwrap()
            .total,
        1
    );
    assert_eq!(
        crate::rows::window(&dbs, "albums", "Beta", "Downloaded", 0, 10, false)
            .await
            .unwrap()
            .len(),
        0
    );

    let songs = crate::rows::window(&dbs, "songs", "", "Downloaded", 0, 10, false)
        .await
        .unwrap();
    assert_eq!(
        songs
            .iter()
            .map(|row| row.song_id.as_str())
            .collect::<Vec<_>>(),
        ["s1"]
    );
}

#[tokio::test]
async fn library_availability_mirrors_each_filtered_scope() {
    let library = library_pool().await;
    let media = media_pool().await;
    let download = download_pool().await;
    sqlx::query("INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Alpha', 1)")
        .execute(&library)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO albums (id, artist_id, name, artist, year, song_count, duration)
         VALUES ('al1', 'ar1', 'First', 'Alpha', 2026, 1, 60)",
    )
    .execute(&library)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO songs
             (id, title, artist, artist_id, album, album_id, track, duration)
         VALUES ('s1', 'Song', 'Alpha', 'ar1', 'First', 'al1', 1, 60)",
    )
    .execute(&library)
    .await
    .unwrap();
    let dbs = dbs_with_download(&library, &media, &download);

    // Empty ledger: no scope has a row under its Downloaded filter.
    let empty = crate::rows::library_availability(&dbs).await.unwrap();
    assert_eq!(
        empty,
        crate::model::LibraryAvailability {
            albums: false,
            songs: false,
            artists: false,
            playlists: false,
        }
    );

    // A queued download is not a finished download.
    crate::download::mark_queued(&download, "s1", None)
        .await
        .unwrap();
    assert_eq!(
        crate::rows::library_availability(&dbs).await.unwrap(),
        empty
    );

    crate::download::set_state(&download, "s1", crate::download::DONE, None)
        .await
        .unwrap();
    assert_eq!(
        crate::rows::library_availability(&dbs).await.unwrap(),
        crate::model::LibraryAvailability {
            albums: true,
            songs: true,
            artists: true,
            playlists: false,
        }
    );

    // Playlists must be listed (song_count > 0) and contain a downloaded song.
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, fetched_at)
         VALUES ('p-empty', 'm3u', 'Empty', 0, 0)",
    )
    .execute(&library)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO playlist_song (playlist_id, position, song_id, title)
         VALUES ('p-empty', 0, 's1', 'Song')",
    )
    .execute(&library)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, fetched_at)
         VALUES ('p1', 'm3u', 'Mix', 1, 0)",
    )
    .execute(&library)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO playlist_song (playlist_id, position, song_id, title)
         VALUES ('p1', 0, 's-other', 'Other')",
    )
    .execute(&library)
    .await
    .unwrap();
    assert!(
        !crate::rows::library_availability(&dbs)
            .await
            .unwrap()
            .playlists,
        "a listed playlist with no downloaded entry is not available"
    );
    sqlx::query(
        "INSERT INTO playlist_song (playlist_id, position, song_id, title)
         VALUES ('p1', 1, 's1', 'Song')",
    )
    .execute(&library)
    .await
    .unwrap();
    assert!(
        crate::rows::library_availability(&dbs)
            .await
            .unwrap()
            .playlists
    );
}

#[tokio::test]
async fn library_availability_requires_catalog_rows_for_downloads() {
    let library = library_pool().await;
    let media = media_pool().await;
    let download = download_pool().await;
    let dbs = dbs_with_download(&library, &media, &download);
    crate::download::set_state(&download, "s1", crate::download::DONE, None)
        .await
        .unwrap();

    // A done ledger entry for a song absent from the catalog is not a row.
    assert_eq!(
        crate::rows::library_availability(&dbs).await.unwrap(),
        crate::model::LibraryAvailability {
            albums: false,
            songs: false,
            artists: false,
            playlists: false,
        }
    );

    // The song exists, but its album/artist have no catalog rows yet.
    sqlx::query("INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Alpha', 1)")
        .execute(&library)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO songs (id, title, artist, artist_id, album, album_id, track, duration)
         VALUES ('s1', 'Song', 'Alpha', 'ar1', 'First', 'al1', 1, 60)",
    )
    .execute(&library)
    .await
    .unwrap();
    let song_only = crate::rows::library_availability(&dbs).await.unwrap();
    assert!(song_only.songs);
    assert!(!song_only.albums);
    assert!(!song_only.artists, "the artist owns no album row");

    // Adding the album makes both albums and artists listable.
    sqlx::query(
        "INSERT INTO albums (id, artist_id, name, artist, year, song_count, duration)
         VALUES ('al1', 'ar1', 'First', 'Alpha', 2026, 1, 60)",
    )
    .execute(&library)
    .await
    .unwrap();
    let full = crate::rows::library_availability(&dbs).await.unwrap();
    assert!(full.albums);
    assert!(full.songs);
    assert!(full.artists);

    // Removing the album drops albums/artists while the song remains.
    sqlx::query("DELETE FROM albums WHERE id = 'al1'")
        .execute(&library)
        .await
        .unwrap();
    let without_album = crate::rows::library_availability(&dbs).await.unwrap();
    assert!(without_album.songs);
    assert!(!without_album.albums);
    assert!(!without_album.artists);
}

#[tokio::test]
async fn artist_availability_follows_the_artist_page_join() {
    let library = library_pool().await;
    let media = media_pool().await;
    let download = download_pool().await;
    for (id, name) in [("ar1", "Alpha"), ("ar2", "Beta")] {
        sqlx::query("INSERT INTO artists (id, name, album_count) VALUES (?1, ?2, 1)")
            .bind(id)
            .bind(name)
            .execute(&library)
            .await
            .unwrap();
    }
    for (id, artist_id, name) in [("al1", "ar1", "First"), ("al2", "ar2", "Second")] {
        sqlx::query(
            "INSERT INTO albums (id, artist_id, name, artist, year, song_count, duration)
             VALUES (?1, ?2, ?3, 'Artist', 2026, 1, 60)",
        )
        .bind(id)
        .bind(artist_id)
        .bind(name)
        .execute(&library)
        .await
        .unwrap();
    }
    for (id, album_id, title) in [("s1", "al1", "Song One"), ("s2", "al2", "Song Two")] {
        sqlx::query(
            "INSERT INTO songs (id, title, artist, artist_id, album, album_id, track, duration)
             VALUES (?1, ?2, 'Artist', 'ar1', 'Album', ?3, 1, 60)",
        )
        .bind(id)
        .bind(title)
        .bind(album_id)
        .execute(&library)
        .await
        .unwrap();
    }
    let dbs = dbs_with_download(&library, &media, &download);
    let none = crate::model::ArtistAvailability {
        albums: false,
        songs: false,
    };

    assert_eq!(
        crate::rows::artist_availability(&dbs, "ar1").await.unwrap(),
        none
    );
    crate::download::mark_queued(&download, "s1", None)
        .await
        .unwrap();
    assert_eq!(
        crate::rows::artist_availability(&dbs, "ar1").await.unwrap(),
        none,
        "queued downloads do not populate the artist page filter"
    );

    crate::download::set_state(&download, "s1", crate::download::DONE, None)
        .await
        .unwrap();
    assert_eq!(
        crate::rows::artist_availability(&dbs, "ar1").await.unwrap(),
        crate::model::ArtistAvailability {
            albums: true,
            songs: true,
        }
    );
    assert_eq!(
        crate::rows::artist_availability(&dbs, "ar2").await.unwrap(),
        none,
        "another artist's downloaded song must not enable this page"
    );
    assert_eq!(
        crate::rows::artist_availability(&dbs, "missing")
            .await
            .unwrap(),
        none
    );
    crate::download::set_state(&download, "s2", crate::download::DONE, None)
        .await
        .unwrap();
    assert_eq!(
        crate::rows::artist_availability(&dbs, "ar2").await.unwrap(),
        crate::model::ArtistAvailability {
            albums: true,
            songs: true,
        }
    );
}
