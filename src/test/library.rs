use super::common::*;
use crate::library::*;
use crate::model::Section;

#[tokio::test]
async fn replace_round_trips_artists_albums_and_songs() {
    let pool = library_pool().await;
    let artist = ArtistID3 {
        id: "ar1".into(),
        name: "Radiohead".into(),
        cover_art: Some("cov1".into()),
        artist_image_url: Some("https://img/ar1".into()),
        album_count: 1,
        starred: Some("2026-01-02T03:04:05Z".into()),
    };
    let album = AlbumID3 {
        id: "al1".into(),
        artist_id: Some("ar1".into()),
        name: "Kid A".into(),
        artist: Some("Radiohead".into()),
        song_count: 1,
        created: Some("2020-10-02T00:00:00Z".into()),
        ..AlbumID3::default()
    };
    let song = Child {
        id: "s1".into(),
        album_id: Some("al1".into()),
        artist_id: Some("ar1".into()),
        title: "Everything in Its Right Place".into(),
        track: Some(1),
        created: Some("2020-10-02T00:00:00Z".into()),
        ..Child::default()
    };

    // Regression: the artists INSERT once listed `starred` twice (7
    // columns for 6 values), failing every sync with SQLite error
    // "6 values for 7 columns".
    replace(&pool, &[artist], &[album], &[song], 42)
        .await
        .unwrap();

    let (name, image, starred): (String, Option<String>, Option<String>) =
        sqlx::query_as("SELECT name, image_url, starred FROM artists WHERE id = 'ar1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(name, "Radiohead");
    assert_eq!(image.as_deref(), Some("https://img/ar1"));
    assert_eq!(starred.as_deref(), Some("2026-01-02T03:04:05Z"));

    let songs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM songs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(songs, 1);
    let (album_created, song_created): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT (SELECT created FROM albums WHERE id = 'al1'),
                        (SELECT created FROM songs WHERE id = 's1')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(album_created.as_deref(), Some("2020-10-02T00:00:00Z"));
    assert_eq!(song_created.as_deref(), Some("2020-10-02T00:00:00Z"));
    assert_eq!(last_modified(&pool).await.unwrap(), 42);
}

#[tokio::test]
async fn replace_reports_changed_albums_artists_and_covers() {
    let pool = library_pool().await;
    let album = |cover: &str| AlbumID3 {
        id: "al1".into(),
        name: "Kid A".into(),
        cover_art: Some(cover.into()),
        ..AlbumID3::default()
    };
    let artist = |name: &str| ArtistID3 {
        id: "ar1".into(),
        name: name.into(),
        ..ArtistID3::default()
    };

    let first = replace(&pool, &[artist("Radiohead")], &[album("cov-a")], &[], 1)
        .await
        .unwrap();
    assert_eq!(first.albums, vec!["al1".to_string()]);
    assert_eq!(first.artists, vec!["ar1".to_string()]);
    assert_eq!(first.covers, vec!["cov-a".to_string()]);

    let unchanged = replace(&pool, &[artist("Radiohead")], &[album("cov-a")], &[], 2)
        .await
        .unwrap();
    assert!(unchanged.albums.is_empty());
    assert!(unchanged.artists.is_empty());
    assert!(unchanged.covers.is_empty());

    let changed = replace(&pool, &[artist("Radiohead")], &[album("cov-b")], &[], 3)
        .await
        .unwrap();
    assert_eq!(changed.albums, vec!["al1".to_string()]);
    assert_eq!(changed.covers, vec!["cov-b".to_string()]);

    let renamed = replace(&pool, &[artist("Radio Head")], &[album("cov-b")], &[], 4)
        .await
        .unwrap();
    assert!(renamed.albums.is_empty());
    assert_eq!(renamed.artists, vec!["ar1".to_string()]);
    assert!(renamed.covers.is_empty());
}

#[tokio::test]
async fn replace_reports_changed_songs() {
    let pool = library_pool().await;
    let song = |title: &str| Child {
        id: "s1".into(),
        album_id: Some("al1".into()),
        title: title.into(),
        duration: Some(30),
        ..Child::default()
    };

    let first = replace(&pool, &[], &[], &[song("Everything")], 1)
        .await
        .unwrap();
    assert_eq!(first.songs, vec!["s1".to_string()]);

    let unchanged = replace(&pool, &[], &[], &[song("Everything")], 2)
        .await
        .unwrap();
    assert!(unchanged.songs.is_empty());

    let retitled = replace(&pool, &[], &[], &[song("Everything in Its Right Place")], 3)
        .await
        .unwrap();
    assert_eq!(retitled.songs, vec!["s1".to_string()]);
}

#[tokio::test]
async fn album_rating_round_trips_and_syncs_the_user_rating() {
    let pool = library_pool().await;
    let album = AlbumID3 {
        id: "al1".into(),
        name: "Kid A".into(),
        user_rating: Some(4),
        ..AlbumID3::default()
    };
    replace(&pool, &[], &[album], &[], 1).await.unwrap();
    assert_eq!(album_rating(&pool, "al1").await.unwrap(), 4);

    set_album_rating(&pool, "al1", 2).await.unwrap();
    assert_eq!(album_rating(&pool, "al1").await.unwrap(), 2);
    assert_eq!(album_rating(&pool, "missing").await.unwrap(), 0);
}

#[tokio::test]
async fn finds_songs_by_artist_and_title_case_insensitively() {
    let pool = library_pool().await;
    sqlx::query("INSERT INTO songs (id, title, artist) VALUES ('s1', 'Weird Fishes', 'Radiohead')")
        .execute(&pool)
        .await
        .unwrap();

    let by_both = find_song_id(&pool, Some("radiohead"), "WEIRD fishes")
        .await
        .unwrap();
    assert_eq!(by_both.as_deref(), Some("s1"));

    // No artist in the pasted text: title-only match.
    let by_title = find_song_id(&pool, None, "Weird Fishes").await.unwrap();
    assert_eq!(by_title.as_deref(), Some("s1"));

    // Wrong artist must not match.
    assert!(
        find_song_id(&pool, Some("Muse"), "Weird Fishes")
            .await
            .unwrap()
            .is_none()
    );
}

#[test]
fn order_cycles_both_ways() {
    assert_eq!(cycle_order("Artist", 1), "Name");
    assert_eq!(cycle_order("Name", 1), "Year");
    assert_eq!(cycle_order("Year", 1), "Recent");
    assert_eq!(cycle_order("Recent", 1), DOWNLOADED_ORDER);
    assert_eq!(cycle_order(DOWNLOADED_ORDER, 1), "Artist");
    assert_eq!(cycle_order("Artist", -1), DOWNLOADED_ORDER);
    assert_eq!(cycle_order(DOWNLOADED_ORDER, -1), "Recent");
    assert_eq!(cycle_order("Recent", -1), "Year");
    assert_eq!(cycle_order("Year", -1), "Name");
    // Unknown values snap back to the first order.
    assert_eq!(cycle_order("", 1), "Name");
}

#[test]
fn artist_order_cycles_both_ways() {
    assert_eq!(cycle_artist_order("Name", 1), "Albums");
    assert_eq!(cycle_artist_order("Albums", 1), DOWNLOADED_ORDER);
    assert_eq!(cycle_artist_order(DOWNLOADED_ORDER, 1), "Name");
    assert_eq!(cycle_artist_order("Name", -1), DOWNLOADED_ORDER);
    assert_eq!(cycle_artist_order("", 1), "Albums");
}

#[test]
fn playlist_order_cycles_both_ways() {
    assert_eq!(cycle_playlist_order("Name", 1), DOWNLOADED_ORDER);
    assert_eq!(cycle_playlist_order(DOWNLOADED_ORDER, 1), "Name");
    assert_eq!(cycle_playlist_order("Name", -1), DOWNLOADED_ORDER);
}

#[test]
fn order_cycling_skips_downloaded_when_the_scope_has_no_downloads() {
    // Album/song vocabulary: Artist, Name, Year, Recent, Downloaded.
    assert_eq!(cycle_order_available("Recent", 1, false), "Artist");
    assert_eq!(cycle_order_available("Artist", -1, false), "Recent");
    assert_eq!(cycle_order_available("Year", 1, true), "Recent");
    assert_eq!(cycle_order_available("Recent", 1, true), DOWNLOADED_ORDER);
    assert_eq!(cycle_order_available("Year", 1, false), "Recent");
    // Stepping off an unavailable Downloaded still lands on a non-downloaded
    // order in both directions.
    assert_eq!(cycle_order_available(DOWNLOADED_ORDER, 1, false), "Artist");
    assert_eq!(cycle_order_available(DOWNLOADED_ORDER, -1, false), "Recent");

    // Artist vocabulary: Name, Albums, Downloaded.
    assert_eq!(cycle_artist_order_available("Albums", 1, false), "Name");
    assert_eq!(cycle_artist_order_available("Name", -1, false), "Albums");
    assert_eq!(
        cycle_artist_order_available("Albums", 1, true),
        DOWNLOADED_ORDER
    );

    // Playlist vocabulary has only Name and Downloaded; skipping Downloaded
    // keeps the current order in both directions.
    assert_eq!(cycle_playlist_order_available("Name", 1, false), "Name");
    assert_eq!(cycle_playlist_order_available("Name", -1, false), "Name");
    assert_eq!(
        cycle_playlist_order_available("Name", 1, true),
        DOWNLOADED_ORDER
    );
}

#[test]
fn availability_helpers_match_each_order_vocabulary() {
    use crate::model::Scope;
    assert_eq!(orders_for_scope(Scope::Albums), &ORDERS[..]);
    assert_eq!(orders_for_scope(Scope::Songs), &ORDERS[..]);
    assert_eq!(orders_for_scope(Scope::Artists), &ARTIST_ORDERS[..]);
    assert_eq!(orders_for_scope(Scope::Playlists), &PLAYLIST_ORDERS[..]);
    assert_eq!(fallback_order_index(&ORDERS), 3);
    assert_eq!(fallback_order_index(&ARTIST_ORDERS), 1);
    assert_eq!(fallback_order_index(&PLAYLIST_ORDERS), 0);
    assert_eq!(fallback_order_index(&ARTIST_ALBUM_ORDERS), 2);
    assert_eq!(fallback_order_index(&ARTIST_SONG_ORDERS), 3);
    assert_eq!(fallback_order_index(&["Name"]), 0);
}

#[tokio::test]
async fn artist_orders_switch_between_name_and_album_count() {
    let pool = library_pool().await;
    for (id, name, count) in [
        ("a0", "Empty", 0),
        ("a1", "Zed", 3),
        ("a2", "Alpha", 1),
        ("a3", "Beta", 5),
    ] {
        sqlx::query("INSERT INTO artists (id, name, album_count) VALUES (?1, ?2, ?3)")
            .bind(id)
            .bind(name)
            .bind(count)
            .execute(&pool)
            .await
            .unwrap();
    }
    // The list is driven by real album rows, not the provider's
    // album_count snapshot.
    for (album, artist) in [("al1", "a1"), ("al2", "a2"), ("al3", "a3")] {
        sqlx::query("INSERT INTO albums (id, artist_id, name) VALUES (?1, ?2, ?3)")
            .bind(album)
            .bind(artist)
            .bind(artist)
            .execute(&pool)
            .await
            .unwrap();
    }
    let by_name: Vec<String> = artists(&pool, "Name")
        .await
        .unwrap()
        .iter()
        .map(|artist| artist.name.clone())
        .collect();
    assert_eq!(by_name, ["Alpha", "Beta", "Zed"]);
    let by_albums: Vec<String> = artists(&pool, "Albums")
        .await
        .unwrap()
        .iter()
        .map(|artist| artist.name.clone())
        .collect();
    assert_eq!(by_albums, ["Beta", "Zed", "Alpha"]);

    let (found, _) = search_artists_albums(&pool, "Empty", 10).await.unwrap();
    assert!(found.is_empty(), "empty artists must not be searchable");
}

#[tokio::test]
async fn artist_albums_follow_the_id_not_the_name() {
    let pool = library_pool().await;
    for (id, name) in [("a1", "Radiohead"), ("a2", "Radiohead"), ("a3", "Muse")] {
        sqlx::query("INSERT INTO artists (id, name) VALUES (?1, ?2)")
            .bind(id)
            .bind(name)
            .execute(&pool)
            .await
            .unwrap();
    }
    for (id, artist_id, name, year) in [
        ("al1", "a1", "Kid A", 2000),
        ("al2", "a1", "OK Computer", 1997),
        ("al3", "a2", "Kid A", 2000),
        ("al4", "a3", "Origin of Symmetry", 2001),
    ] {
        sqlx::query(
            "INSERT INTO albums (id, artist_id, name, artist, year)
                 VALUES (?1, ?2, ?3, 'same-name', ?4)",
        )
        .bind(id)
        .bind(artist_id)
        .bind(name)
        .bind(year)
        .execute(&pool)
        .await
        .unwrap();
    }

    // Same display name, different id: the id decides.
    let ids = |albums: Vec<AlbumRow>| -> Vec<String> {
        albums.into_iter().map(|album| album.id).collect()
    };
    assert_eq!(
        ids(artist_albums(&pool, "a1", "Year").await.unwrap()),
        vec!["al1", "al2"]
    );
    assert_eq!(
        ids(artist_albums(&pool, "a2", "Year").await.unwrap()),
        vec!["al3"]
    );
    assert_eq!(
        ids(artist_albums(&pool, "a1", "Name").await.unwrap()),
        vec!["al1", "al2"]
    );
    assert!(
        artist_albums(&pool, "missing", "Name")
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn recent_orders_follow_created_then_name() {
    let pool = library_pool().await;
    for (id, name, created) in [
        ("al-old", "Old", "2020-01-01T00:00:00Z"),
        ("al-new", "New", "2023-01-01T00:00:00Z"),
        ("al-tie", "Alpha", "2023-01-01T00:00:00Z"),
    ] {
        sqlx::query("INSERT INTO albums (id, name, created) VALUES (?1, ?2, ?3)")
            .bind(id)
            .bind(name)
            .bind(created)
            .execute(&pool)
            .await
            .unwrap();
    }
    let album_ids: Vec<String> = albums(&pool, None, "Recent")
        .await
        .unwrap()
        .into_iter()
        .map(|album| album.id)
        .collect();
    assert_eq!(album_ids, ["al-tie", "al-new", "al-old"]);

    for (id, title, created) in [
        ("s-old", "Old", "2020-01-01T00:00:00Z"),
        ("s-new", "New", "2023-01-01T00:00:00Z"),
        ("s-tie", "Alpha", "2023-01-01T00:00:00Z"),
    ] {
        sqlx::query("INSERT INTO songs (id, title, created) VALUES (?1, ?2, ?3)")
            .bind(id)
            .bind(title)
            .bind(created)
            .execute(&pool)
            .await
            .unwrap();
    }
    let song_ids: Vec<String> = all_songs(&pool, "Recent")
        .await
        .unwrap()
        .into_iter()
        .map(|song| song.id)
        .collect();
    assert_eq!(song_ids, ["s-tie", "s-new", "s-old"]);
}

#[tokio::test]
async fn song_pages_follow_all_songs_order_without_materializing_it() {
    let pool = library_pool().await;
    for (id, artist, album, disc, track, title) in [
        (
            "s1",
            "Radiohead",
            "Kid A",
            1,
            1,
            "Everything In Its Right Place",
        ),
        ("s2", "Radiohead", "Kid A", 1, 2, "Kid A"),
        ("s3", "Muse", "Absolution", 1, 1, "Intro"),
        ("s4", "Muse", "Absolution", 1, 2, "Apocalypse Please"),
        ("s5", "Aurora", "All My Demons", 1, 1, "Runaway"),
    ] {
        sqlx::query(
            "INSERT INTO songs (id, artist, album, disc_number, track, title)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(id)
        .bind(artist)
        .bind(album)
        .bind(disc)
        .bind(track)
        .bind(title)
        .execute(&pool)
        .await
        .unwrap();
    }

    let all = all_songs(&pool, "Artist").await.unwrap();
    assert_eq!(song_count(&pool).await.unwrap(), all.len());
    for (index, song) in all.iter().enumerate() {
        assert_eq!(
            song_ordinal(&pool, &song.id, "Artist").await.unwrap(),
            Some(index)
        );
    }
    assert_eq!(
        song_ordinal(&pool, "missing", "Artist").await.unwrap(),
        None
    );

    // Pages line up with the same order, whatever the offset.
    let page = songs_range(&pool, 1, 2, "Artist").await.unwrap();
    let ids: Vec<&str> = page.iter().map(|song| song.id.as_str()).collect();
    assert_eq!(ids, vec![all[1].id.as_str(), all[2].id.as_str()]);
    assert!(
        songs_range(&pool, 10, 5, "Artist")
            .await
            .unwrap()
            .is_empty()
    );

    // A different label is the same machinery over another ORDER BY.
    let by_name = songs_range(&pool, 0, 2, "Name").await.unwrap();
    let ids: Vec<&str> = by_name.iter().map(|song| song.id.as_str()).collect();
    assert_eq!(ids, vec!["s4", "s1"]);
    assert_eq!(song_ordinal(&pool, "s4", "Name").await.unwrap(), Some(0));
}

#[tokio::test]
async fn artist_info_round_trips_and_purges_with_the_artist() {
    let pool = library_pool().await;
    sqlx::query("INSERT INTO artists (id, name) VALUES ('a1', 'Pixies')")
        .execute(&pool)
        .await
        .unwrap();

    assert!(artist_info(&pool, "a1").await.unwrap().is_none());

    upsert_artist_info(&pool, "a1", "Boston band.", "https://last.fm/pixies")
        .await
        .unwrap();
    let row = artist_info(&pool, "a1").await.unwrap().unwrap();
    assert_eq!(row.biography, "Boston band.");
    assert_eq!(row.url, "https://last.fm/pixies");
    assert!(!row.fetched_at.is_empty());

    // A refetch replaces the row, never duplicates it.
    upsert_artist_info(&pool, "a1", "Updated bio.", "")
        .await
        .unwrap();
    let row = artist_info(&pool, "a1").await.unwrap().unwrap();
    assert_eq!(row.biography, "Updated bio.");
    assert_eq!(row.url, "");

    // Invalidating the biography keeps the row (it also owns the similar-
    // artist graph, N-06) but marks the text stale for the next page open.
    invalidate_artist_info(&pool, &["a1".to_string()])
        .await
        .unwrap();
    let row = artist_info(&pool, "a1").await.unwrap().unwrap();
    assert!(row.biography.is_empty());
    assert!(row.url.is_empty());
    assert!(row.fetched_at.is_empty());

    // The artist left the library: the cached biography goes with it.
    upsert_artist_info(&pool, "a1", "Stale bio.", "")
        .await
        .unwrap();
    sqlx::query("DELETE FROM artists WHERE id = 'a1'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(purge_stale_artist_info(&pool).await.unwrap(), 1);
    assert!(artist_info(&pool, "a1").await.unwrap().is_none());
}

#[tokio::test]
async fn similar_artist_graph_round_trips_and_stays_with_the_biography() {
    let pool = library_pool().await;
    sqlx::query("INSERT INTO artists (id, name) VALUES ('a1', 'Pixies')")
        .execute(&pool)
        .await
        .unwrap();

    let similar = vec![
        SimilarArtist {
            id: "a2".to_string(),
            name: "The Breeders".to_string(),
        },
        SimilarArtist {
            id: "a3".to_string(),
            name: "Throwing Muses".to_string(),
        },
    ];
    upsert_artist_similar(&pool, "a1", &similar).await.unwrap();
    let row = artist_info(&pool, "a1").await.unwrap().unwrap();
    assert_eq!(similar_artists(&row), similar);

    // A biography refetch keeps the graph: separate writers share one row.
    upsert_artist_info(&pool, "a1", "Boston band.", "")
        .await
        .unwrap();
    let row = artist_info(&pool, "a1").await.unwrap().unwrap();
    assert_eq!(row.biography, "Boston band.");
    assert_eq!(similar_artists(&row), similar);

    // A graph refresh keeps the biography.
    upsert_artist_similar(&pool, "a1", &similar[..1])
        .await
        .unwrap();
    let row = artist_info(&pool, "a1").await.unwrap().unwrap();
    assert_eq!(row.biography, "Boston band.");
    assert_eq!(similar_artists(&row), similar[..1].to_vec());

    // Malformed cached JSON degrades to "no graph" instead of failing radio.
    sqlx::query("UPDATE artist_info SET similar = 'not json' WHERE artist_id = 'a1'")
        .execute(&pool)
        .await
        .unwrap();
    let row = artist_info(&pool, "a1").await.unwrap().unwrap();
    assert!(similar_artists(&row).is_empty());

    // N-06: an artist metadata change clears the cached biography but keeps
    // the graph — the similar-artist list has its own TTL, and wiping it here
    // would make radio refetch it on every sync.
    upsert_artist_similar(&pool, "a1", &similar).await.unwrap();
    invalidate_artist_info(&pool, &["a1".to_string()])
        .await
        .unwrap();
    let row = artist_info(&pool, "a1").await.unwrap().expect("row kept");
    assert!(row.biography.is_empty());
    assert_eq!(similar_artists(&row), similar);
}

/// N-06: `upsert_artist_similar` writes a graph-only row whose biography
/// `fetched_at` is empty; the provider-TTL invalidation must not delete it.
/// A stale biography is dropped, but the graph stored beside it survives.
#[tokio::test]
async fn artist_similar_survives_sync() {
    let pool = library_pool().await;
    sqlx::query("INSERT INTO artists (id, name) VALUES ('a1', 'Pixies')")
        .execute(&pool)
        .await
        .unwrap();
    let similar = vec![
        crate::library::SimilarArtist {
            id: "a2".to_string(),
            name: "The Breeders".to_string(),
        },
        crate::library::SimilarArtist {
            id: "a3".to_string(),
            name: "Throwing Muses".to_string(),
        },
    ];
    upsert_artist_similar(&pool, "a1", &similar).await.unwrap();

    // A sync whose provider timestamp is newer than every cached row: the
    // graph-only row's empty fetched_at used to cast to 0 and be deleted.
    let before = crate::consts::now_secs() + 3_600;
    let cleared = invalidate_artist_info_before(&pool, before).await.unwrap();
    assert_eq!(cleared, 0, "a graph-only row has no biography to age out");
    let row = artist_info(&pool, "a1")
        .await
        .unwrap()
        .expect("similar graph survives the sync");
    assert_eq!(similar_artists(&row), similar);
    assert!(row.fetched_at.is_empty());

    // A genuinely stale biography is invalidated; the graph beside it stays.
    sqlx::query("UPDATE artist_info SET fetched_at = '1' WHERE artist_id = 'a1'")
        .execute(&pool)
        .await
        .unwrap();
    let cleared = invalidate_artist_info_before(&pool, before).await.unwrap();
    assert_eq!(cleared, 1);
    let row = artist_info(&pool, "a1").await.unwrap().unwrap();
    assert!(row.biography.is_empty());
    assert!(row.fetched_at.is_empty());
    assert_eq!(similar_artists(&row), similar);
}

/// N-06: the queue snapshot restore path reads ids from a `HashMap`, so a
/// track queued twice must come back twice — the old `remove`-draining map
/// silently dropped every repeat.
#[tokio::test]
async fn songs_by_ids_refs_preserves_duplicates() {
    let pool = library_pool().await;
    for (id, title) in [("s1", "One"), ("s2", "Two")] {
        sqlx::query("INSERT INTO songs (id, title) VALUES (?1, ?2)")
            .bind(id)
            .bind(title)
            .execute(&pool)
            .await
            .unwrap();
    }
    let ids = ["s1", "s2", "s1", "missing", "s2"];
    let songs = songs_by_ids_refs(&pool, &ids).await.unwrap();
    let got: Vec<&str> = songs.iter().map(|song| song.id.as_str()).collect();
    assert_eq!(got, ["s1", "s2", "s1", "s2"]);
    // Every entry carries the full row, not a placeholder for the repeats.
    assert_eq!(songs[0].title, "One");
    assert_eq!(songs[2].title, "One");
    assert_eq!(songs[1].title, songs[3].title);
    assert!(songs_by_ids_refs(&pool, &[]).await.unwrap().is_empty());
}

/// N-06: the id lookups bind `cache::IN_BATCH` chunks, so a set larger than
/// one chunk still resolves every row (a single `IN (...)` used to hit
/// SQLite's bound-parameter limit).
#[tokio::test]
async fn id_lookups_chunk_past_the_bind_limit() {
    let pool = library_pool().await;
    let count = crate::cache::IN_BATCH * 2 + 17;
    let seed = format!(
        "INSERT INTO albums (id, name) VALUES ('al', 'Album');
         INSERT INTO songs (id, title, album_id, artist_id, cover_art, starred)
             SELECT printf('s%05d', x), 'Track ' || x, 'al', 'ar',
                    printf('cov%05d', x),
                    CASE WHEN x % 2 = 0 THEN '2026-01-01T00:00:00Z' END
             FROM (WITH RECURSIVE c(x) AS (
                       VALUES(0) UNION ALL SELECT x + 1 FROM c WHERE x + 1 < {count}
                   ) SELECT x FROM c);"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(seed))
        .execute(&pool)
        .await
        .unwrap();

    let ids: Vec<String> = (0..count).map(|i| format!("s{i:05}")).collect();
    let covers = song_cover_ids(&pool, &ids).await.unwrap();
    assert_eq!(covers.len(), count);
    assert_eq!(covers.get("s00000").map(String::as_str), Some("cov00000"));
    assert_eq!(song_album_ids(&pool, &ids).await.unwrap().len(), count);
    assert_eq!(
        song_starred_ids(&pool, &ids).await.unwrap().len(),
        count.div_ceil(2)
    );
    assert_eq!(song_scopes(&pool, &ids).await.unwrap().len(), count);

    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let ordered = songs_by_ids_refs(&pool, &refs).await.unwrap();
    assert_eq!(ordered.len(), count);
    assert_eq!(ordered[0].id, "s00000");
    assert_eq!(ordered[count - 1].id, format!("s{:05}", count - 1));
}

#[tokio::test]
async fn artist_song_ids_and_file_info_feed_the_downloader() {
    let pool = library_pool().await;
    sqlx::query(
        "INSERT INTO songs (id, title, artist_id, size, suffix, bit_rate)
             VALUES ('s1', 'A', 'a1', 123, 'mp3', 320)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO songs (id, title, artist_id) VALUES ('s2', 'B', 'a1')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO songs (id, title, artist_id) VALUES ('s3', 'C', 'a2')")
        .execute(&pool)
        .await
        .unwrap();

    let mut ids = artist_song_ids(&pool, "a1").await.unwrap();
    ids.sort();
    assert_eq!(ids, vec!["s1", "s2"]);

    assert_eq!(
        song_file_info(&pool, "s1").await.unwrap(),
        Some((Some(123), Some("mp3".to_string()), Some(320)))
    );
    assert_eq!(
        song_file_info(&pool, "s2").await.unwrap(),
        Some((None, None, None))
    );
    assert!(song_file_info(&pool, "missing").await.unwrap().is_none());
}

#[tokio::test]
async fn downloaded_owners_count_only_the_selected_ids() {
    let pool = library_pool().await;
    for (id, album, artist) in [
        ("s1", "al1", "ar1"),
        ("s2", "al1", "ar1"),
        ("s3", "al2", "ar1"),
        ("s4", "al3", "ar2"),
    ] {
        sqlx::query("INSERT INTO songs (id, title, album_id, artist_id) VALUES (?1, ?1, ?2, ?3)")
            .bind(id)
            .bind(album)
            .bind(artist)
            .execute(&pool)
            .await
            .unwrap();
    }

    let ids = vec!["s1".to_string(), "s3".to_string()];
    let (albums, artists) = downloaded_owners(&pool, &ids).await.unwrap();
    assert_eq!(albums.get("al1"), Some(&1));
    assert_eq!(albums.get("al2"), Some(&1));
    assert_eq!(albums.get("al3"), None);
    // ar1 owns two downloaded albums; ar2 owns none.
    assert_eq!(artists.get("ar1"), Some(&2));
    assert_eq!(artists.get("ar2"), None);

    // An empty selection is an empty catalog, not an error.
    let (albums, artists) = downloaded_owners(&pool, &[]).await.unwrap();
    assert!(albums.is_empty());
    assert!(artists.is_empty());
}

/// The album page's format label reads the provider suffix; the shared
/// row select must carry it.
#[tokio::test]
async fn album_songs_normalize_untagged_discs_and_keep_disc_number() {
    let pool = library_pool().await;
    // NULL / 0 are the untagged first disc; 1 is tagged Disc 1. Both must
    // share a contiguous run before Disc 2, matching the page projection.
    for (id, disc, track, title) in [
        ("null", None, 1, "Null"),
        ("zero", Some(0), 2, "Zero"),
        ("one-a", Some(1), 1, "One A"),
        ("one-b", Some(1), 2, "One B"),
        ("two", Some(2), 1, "Two"),
        ("negative", Some(-1), 3, "Negative"),
    ] {
        sqlx::query(
            "INSERT INTO songs (id, album_id, disc_number, track, title)
             VALUES (?1, 'al-mixed', ?2, ?3, ?4)",
        )
        .bind(id)
        .bind(disc)
        .bind(track)
        .bind(title)
        .execute(&pool)
        .await
        .unwrap();
    }
    let songs = album_songs(&pool, "al-mixed").await.unwrap();
    let ids: Vec<&str> = songs.iter().map(|song| song.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["null", "one-a", "one-b", "zero", "negative", "two"]
    );
    assert_eq!(
        songs
            .iter()
            .map(|song| song.disc_number)
            .collect::<Vec<_>>(),
        vec![None, Some(1), Some(1), Some(0), Some(-1), Some(2)]
    );
}

#[tokio::test]
async fn album_songs_carry_the_file_suffix() {
    let pool = library_pool().await;
    sqlx::query(
        "INSERT INTO songs (id, album_id, title, suffix, duration)
             VALUES ('s1', 'al1', 'Track', 'flac', 200)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let songs = album_songs(&pool, "al1").await.unwrap();
    assert_eq!(songs.len(), 1);
    assert_eq!(songs[0].suffix.as_deref(), Some("flac"));
}

/// Memory probe: the purge owner check at 100k library songs with a 5k-row
/// cache — full catalog materialization vs `existing_song_ids`.
///
/// `cargo test test::library::bench_existing_song_ids -- --ignored --nocapture`
#[test]
#[ignore = "memory probe, run explicitly"]
fn bench_existing_song_ids() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("probe runtime");
    let pool = rt.block_on(library_pool());
    rt.block_on(async {
        sqlx::raw_sql(
            "INSERT INTO songs (id, title, artist, album, duration, play_count)
                 SELECT printf('s%06d', x), 'Track ' || x, 'Artist', 'Album', 180, 0
                 FROM (WITH RECURSIVE c(x) AS (
                           VALUES(1) UNION ALL SELECT x + 1 FROM c WHERE x < 100000
                       ) SELECT x FROM c);",
        )
        .execute(&pool)
        .await
        .expect("seed songs");
    });

    let derived: Vec<String> = (0..5_000).map(|i| format!("s{:06}", i * 20 + 1)).collect();
    let refs: Vec<&str> = derived.iter().map(String::as_str).collect();

    let (_, full_peak) = crate::test_alloc::measure(|| {
        rt.block_on(async {
            let ids = song_ids(&pool).await.expect("all ids");
            let owners: std::collections::HashSet<String> = ids.into_iter().collect();
            owners.len()
        })
    });
    let (found, derived_peak) = crate::test_alloc::measure(|| {
        rt.block_on(existing_song_ids(&pool, &refs))
            .expect("existing ids")
    });

    eprintln!(
        "owner-set lookup (100k songs, 5k cache): derived-only {} KiB | full catalog {} KiB",
        derived_peak / 1024,
        full_peak / 1024,
    );
    assert_eq!(found.len(), 5_000);
    assert!(
        derived_peak < full_peak,
        "the derived-only lookup must not load the whole catalog"
    );
}

#[tokio::test]
async fn random_album_id_skips_empty_albums() {
    let pool = library_pool().await;
    sqlx::raw_sql(
        "INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Artist', 2);
         INSERT INTO albums (id, artist_id, name, artist, song_count) VALUES
             ('empty', 'ar1', 'Empty', 'Artist', 0),
             ('full', 'ar1', 'Full', 'Artist', 3);",
    )
    .execute(&pool)
    .await
    .unwrap();
    for _ in 0..8 {
        assert_eq!(
            random_album_id(&pool).await.unwrap().as_deref(),
            Some("full")
        );
    }

    sqlx::query("DELETE FROM albums")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(random_album_id(&pool).await.unwrap(), None);
}

#[tokio::test]
async fn artist_rows_expose_the_provider_image_url() {
    let pool = library_pool().await;
    sqlx::query(
        "INSERT INTO artists (id, name, album_count, image_url)
         VALUES ('ar-image', 'Portrait', 1, 'https://img.example/ar-image')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO albums (id, artist_id, name, artist, song_count)
         VALUES ('al-image', 'ar-image', 'Album', 'Portrait', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let row = crate::library::artist(&pool, "ar-image")
        .await
        .unwrap()
        .expect("artist row");
    assert_eq!(
        row.image_url.as_deref(),
        Some("https://img.example/ar-image")
    );
}

// ---------------------------------------------------------------------------
// ArtistEntry (R2): artist sub-scope orderings and their section projections
// ---------------------------------------------------------------------------

/// Section spans must partition the painted rows exactly: contiguous
/// `data_start`, positive counts and `sum(count) == rows`.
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

fn section_pairs(sections: &[Section]) -> Vec<(&str, usize)> {
    sections
        .iter()
        .map(|section| (section.label.as_str(), section.count))
        .collect()
}

fn album_row_ids(albums: &[AlbumRow]) -> Vec<String> {
    albums.iter().map(|album| album.id.clone()).collect()
}

fn song_row_ids(songs: &[SongRow]) -> Vec<String> {
    songs.iter().map(|song| song.id.clone()).collect()
}

/// The letter section an album title belongs to (`#` / `A..Z` / `Unknown`),
/// mirroring [`crate::sections::letter_bucket`] + the painted label.
fn album_letter_label(title: &str) -> String {
    let crate::sections::SectionBucket::Letter { rank, key } =
        crate::sections::letter_bucket(title)
    else {
        panic!("letter_bucket only builds Letter buckets");
    };
    match rank {
        0 => "#".to_string(),
        1 => key,
        _ => crate::sections::UNKNOWN_ALBUM.to_string(),
    }
}

/// §0.1 + §2.1: the artist page's four album orders each align with their
/// section projection — `Year` descending with `Unknown Year` last, `Name` and
/// `Downloaded` alphabetical, `Recent` newest month first with `Unknown Date`
/// last. `Downloaded` must not fall back to the old `ORDER BY year, name`.
#[tokio::test]
async fn artist_album_orders_and_sections_align() {
    let pool = library_pool().await;
    for (id, artist_id, name, year, created) in [
        (
            "al-name",
            "ar1",
            "Amnesiac",
            Some(2001),
            Some("2024-05-01T00:00:00Z"),
        ),
        (
            "al-kid",
            "ar1",
            "Kid A",
            Some(2000),
            Some("2026-01-15T00:00:00Z"),
        ),
        ("al-hash", "ar1", "10 Steps", Some(0), Some("")),
        ("al-untitled", "ar1", "", None, Some("2026-01-20T00:00:00Z")),
        (
            "al-other",
            "ar2",
            "The Bends",
            Some(1995),
            Some("1995-01-01T00:00:00Z"),
        ),
    ] {
        sqlx::query(
            "INSERT INTO albums (id, artist_id, name, artist, year, created)
             VALUES (?1, ?2, ?3, 'Radiohead', ?4, ?5)",
        )
        .bind(id)
        .bind(artist_id)
        .bind(name)
        .bind(year)
        .bind(created)
        .execute(&pool)
        .await
        .unwrap();
    }

    // Year: descending, Unknown Year last (unknown years tie-break by title).
    let by_year = artist_albums(&pool, "ar1", "Year").await.unwrap();
    assert_eq!(
        album_row_ids(&by_year),
        ["al-name", "al-kid", "al-untitled", "al-hash"],
        "Year must descend and the unknown-year albums sort by title last"
    );
    let sections = artist_albums_sections(&pool, "ar1", "Year").await.unwrap();
    assert_sections_partition(&sections, by_year.len());
    assert_eq!(
        section_pairs(&sections),
        [("2001", 1), ("2000", 1), ("Unknown Year", 2)]
    );
    let mut start = 0;
    for section in &sections {
        for album in &by_year[start..start + section.count] {
            let expected = album
                .year
                .filter(|year| *year > 0)
                .map_or_else(|| "Unknown Year".to_string(), |year| year.to_string());
            assert_eq!(
                section.label, expected,
                "album {:?} sits in the wrong Year section",
                album.title
            );
        }
        start += section.count;
    }

    // Name: `#` before A..Z before Unknown Album.
    let by_name = artist_albums(&pool, "ar1", "Name").await.unwrap();
    assert_eq!(
        album_row_ids(&by_name),
        ["al-hash", "al-name", "al-kid", "al-untitled"]
    );
    let sections = artist_albums_sections(&pool, "ar1", "Name").await.unwrap();
    assert_sections_partition(&sections, by_name.len());
    assert_eq!(
        section_pairs(&sections),
        [("#", 1), ("A", 1), ("K", 1), ("Unknown Album", 1)]
    );
    let mut start = 0;
    for section in &sections {
        for album in &by_name[start..start + section.count] {
            assert_eq!(
                section.label,
                album_letter_label(&album.title),
                "album {:?} sits in the wrong Name section",
                album.title
            );
        }
        start += section.count;
    }

    // Recent: newest month first, Unknown Date last.
    let by_recent = artist_albums(&pool, "ar1", "Recent").await.unwrap();
    assert_eq!(
        album_row_ids(&by_recent),
        ["al-untitled", "al-kid", "al-name", "al-hash"]
    );
    let sections = artist_albums_sections(&pool, "ar1", "Recent")
        .await
        .unwrap();
    assert_sections_partition(&sections, by_recent.len());
    assert_eq!(
        section_pairs(&sections),
        [("January 2026", 2), ("May 2024", 1), ("Unknown Date", 1)]
    );

    // Downloaded is a filter, not a separate sort: the artist page orders its
    // own albums alphabetically by title (unlike the library's Downloaded list,
    // which groups rows by artist because it shows every artist).
    let by_downloaded = artist_albums(&pool, "ar1", DOWNLOADED_ORDER).await.unwrap();
    assert_eq!(
        album_row_ids(&by_downloaded),
        album_row_ids(&by_name),
        "the artist page's Downloaded order is alphabetical by title"
    );

    // The downloaded id slice filters both the headers and the rows they span.
    let subset = ["al-kid", "al-untitled"];
    let subset_rows: Vec<AlbumRow> = by_downloaded
        .iter()
        .filter(|album| subset.contains(&album.id.as_str()))
        .cloned()
        .collect();
    assert_eq!(album_row_ids(&subset_rows), ["al-kid", "al-untitled"]);
    let sections = artist_albums_sections_filtered(&pool, "ar1", DOWNLOADED_ORDER, &subset)
        .await
        .unwrap();
    assert_sections_partition(&sections, subset_rows.len());
    assert_eq!(section_pairs(&sections), [("K", 1), ("Unknown Album", 1)]);
    // Offline mode keeps the active order: the same subset grouped by year.
    let sections = artist_albums_sections_filtered(&pool, "ar1", "Year", &subset)
        .await
        .unwrap();
    assert_sections_partition(&sections, 2);
    assert_eq!(section_pairs(&sections), [("2000", 1), ("Unknown Year", 1)]);

    // The id slice is intersected with the artist: another artist's album or
    // an empty downloaded subset paints no headers (and keeps no rows).
    assert!(
        artist_albums_sections_filtered(&pool, "ar1", DOWNLOADED_ORDER, &["al-other"])
            .await
            .unwrap()
            .is_empty()
    );
    let no_downloads: [&str; 0] = [];
    let no_rows: Vec<AlbumRow> = by_downloaded
        .iter()
        .filter(|album| no_downloads.contains(&album.id.as_str()))
        .cloned()
        .collect();
    assert!(no_rows.is_empty());
    assert!(
        artist_albums_sections_filtered(&pool, "ar1", DOWNLOADED_ORDER, &no_downloads)
            .await
            .unwrap()
            .is_empty()
    );

    // Every unfiltered order keeps the partition invariant.
    for order in ["Year", "Name", "Recent"] {
        let rows = artist_albums(&pool, "ar1", order).await.unwrap();
        let sections = artist_albums_sections(&pool, "ar1", order).await.unwrap();
        assert_sections_partition(&sections, rows.len());
    }
}

/// R2 §2.1: the artist page's five song orders — album-major `Album`/`Downloaded`
/// (with the shared effective-disc normalization), `Name`, `Year` and
/// `Recent` — and the matching section projections (album runs vs buckets).
#[tokio::test]
async fn artist_song_orders_and_sections_align() {
    let pool = library_pool().await;
    for (id, artist_id, name) in [
        ("al-empty", "ar1", ""),
        ("al-alpha", "ar1", "Alpha Album"),
        ("al-beta", "ar1", "Beta Album"),
        ("al-foreign", "ar2", "Foreign"),
    ] {
        sqlx::query("INSERT INTO albums (id, artist_id, name) VALUES (?1, ?2, ?3)")
            .bind(id)
            .bind(artist_id)
            .bind(name)
            .execute(&pool)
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
        .execute(&pool)
        .await
        .unwrap();
    }

    // Album (default): al.name, effective disc, track, title. The effective
    // disc folds NULL/0/1 together, so `s-epsilon` (Disc 1) precedes
    // `s-delta` (disc 0) — a raw disc number would put `s-delta` first.
    let by_album = artist_songs_ordered(&pool, "ar1", "Album").await.unwrap();
    assert_eq!(
        song_row_ids(&by_album),
        [
            "s-zulu",
            "s-beta",
            "s-gamma",
            "s-alpha",
            "s-epsilon",
            "s-delta"
        ]
    );
    assert_eq!(
        song_row_ids(&artist_songs(&pool, "ar1").await.unwrap()),
        song_row_ids(&by_album),
        "the 2-arg artist_songs stays the album-major default"
    );
    let sections = artist_songs_sections(&pool, "ar1", "Album").await.unwrap();
    assert_sections_partition(&sections, by_album.len());
    assert_eq!(
        section_pairs(&sections),
        [("Unknown Album", 1), ("Alpha Album", 2), ("Beta Album", 3)]
    );
    let mut start = 0;
    for section in &sections {
        for song in &by_album[start..start + section.count] {
            let expected = song
                .album
                .as_deref()
                .map(str::trim)
                .filter(|album| !album.is_empty())
                .unwrap_or(crate::sections::UNKNOWN_ALBUM);
            assert_eq!(
                section.label, expected,
                "song {:?} sits under the wrong album header",
                song.title
            );
        }
        start += section.count;
    }

    // Name: alphabetical by title, `s.artist`-free because the page is one
    // artist already.
    let by_name = artist_songs_ordered(&pool, "ar1", "Name").await.unwrap();
    assert_eq!(
        song_row_ids(&by_name),
        [
            "s-alpha",
            "s-beta",
            "s-epsilon",
            "s-delta",
            "s-gamma",
            "s-zulu"
        ]
    );
    let sections = artist_songs_sections(&pool, "ar1", "Name").await.unwrap();
    assert_sections_partition(&sections, by_name.len());
    assert_eq!(
        section_pairs(&sections),
        [("A", 1), ("B", 1), ("C", 1), ("D", 1), ("G", 1), ("Z", 1)]
    );

    // Year: descending, Unknown Year last.
    let by_year = artist_songs_ordered(&pool, "ar1", "Year").await.unwrap();
    assert_eq!(
        song_row_ids(&by_year),
        [
            "s-zulu",
            "s-epsilon",
            "s-beta",
            "s-gamma",
            "s-alpha",
            "s-delta"
        ]
    );
    let sections = artist_songs_sections(&pool, "ar1", "Year").await.unwrap();
    assert_sections_partition(&sections, by_year.len());
    assert_eq!(
        section_pairs(&sections),
        [
            ("2026", 1),
            ("2025", 1),
            ("2001", 1),
            ("2000", 1),
            ("Unknown Year", 2)
        ]
    );

    // Recent: newest month first (`created`), Unknown Date last.
    let by_recent = artist_songs_ordered(&pool, "ar1", "Recent").await.unwrap();
    assert_eq!(
        song_row_ids(&by_recent),
        [
            "s-zulu",
            "s-gamma",
            "s-epsilon",
            "s-beta",
            "s-alpha",
            "s-delta"
        ]
    );
    let sections = artist_songs_sections(&pool, "ar1", "Recent").await.unwrap();
    assert_sections_partition(&sections, by_recent.len());
    assert_eq!(
        section_pairs(&sections),
        [("January 2026", 2), ("May 2024", 2), ("Unknown Date", 2)]
    );

    // Downloaded: album-major exactly like `Album`, and filtered by the
    // downloaded id slice (the artist page retains the rows in memory).
    assert_eq!(
        song_row_ids(
            &artist_songs_ordered(&pool, "ar1", DOWNLOADED_ORDER)
                .await
                .unwrap()
        ),
        song_row_ids(&by_album)
    );
    let subset = ["s-beta", "s-gamma", "s-alpha"];
    let mut subset_rows = artist_songs_ordered(&pool, "ar1", DOWNLOADED_ORDER)
        .await
        .unwrap();
    subset_rows.retain(|song| subset.contains(&song.id.as_str()));
    assert_eq!(song_row_ids(&subset_rows), ["s-beta", "s-gamma", "s-alpha"]);
    let sections = artist_songs_sections_filtered(&pool, "ar1", DOWNLOADED_ORDER, &subset)
        .await
        .unwrap();
    assert_sections_partition(&sections, subset_rows.len());
    assert_eq!(
        section_pairs(&sections),
        [("Alpha Album", 2), ("Beta Album", 1)]
    );

    // The grouped orders filter the same subset through SQL.
    let mut subset_by_name = artist_songs_ordered(&pool, "ar1", "Name").await.unwrap();
    subset_by_name.retain(|song| subset.contains(&song.id.as_str()));
    assert_eq!(
        song_row_ids(&subset_by_name),
        ["s-alpha", "s-beta", "s-gamma"]
    );
    let sections = artist_songs_sections_filtered(&pool, "ar1", "Name", &subset)
        .await
        .unwrap();
    assert_sections_partition(&sections, subset_by_name.len());
    assert_eq!(section_pairs(&sections), [("A", 1), ("B", 1), ("G", 1)]);
    // Offline mode keeps the active order: the same subset grouped by year
    // and by month.
    let mut subset_by_year = artist_songs_ordered(&pool, "ar1", "Year").await.unwrap();
    subset_by_year.retain(|song| subset.contains(&song.id.as_str()));
    let sections = artist_songs_sections_filtered(&pool, "ar1", "Year", &subset)
        .await
        .unwrap();
    assert_sections_partition(&sections, subset_by_year.len());
    assert_eq!(
        section_pairs(&sections),
        [("2001", 1), ("2000", 1), ("Unknown Year", 1)]
    );
    let mut subset_by_recent = artist_songs_ordered(&pool, "ar1", "Recent").await.unwrap();
    subset_by_recent.retain(|song| subset.contains(&song.id.as_str()));
    let sections = artist_songs_sections_filtered(&pool, "ar1", "Recent", &subset)
        .await
        .unwrap();
    assert_sections_partition(&sections, subset_by_recent.len());
    assert_eq!(
        section_pairs(&sections),
        [("January 2026", 1), ("May 2024", 1), ("Unknown Date", 1)]
    );

    // An empty downloaded subset has no rows and paints no headers in any
    // order, and the id slice is intersected with the artist (another
    // artist's song drops out).
    let no_downloads: [&str; 0] = [];
    let mut no_rows = artist_songs_ordered(&pool, "ar1", DOWNLOADED_ORDER)
        .await
        .unwrap();
    no_rows.retain(|song| no_downloads.contains(&song.id.as_str()));
    assert!(no_rows.is_empty());
    for order in ARTIST_SONG_ORDERS {
        assert!(
            artist_songs_sections_filtered(&pool, "ar1", order, &no_downloads)
                .await
                .unwrap()
                .is_empty(),
            "{order}: an empty downloaded subset has no sections"
        );
    }
    // The grouped filtered orders apply the same artist intersection: another
    // artist's song id is not a downloaded song of this artist, so the buckets
    // stay empty for every grouped order.
    for order in ["Name", "Year", "Recent"] {
        assert!(
            artist_songs_sections_filtered(&pool, "ar1", order, &["s-foreign"])
                .await
                .unwrap()
                .is_empty(),
            "{order}: another artist's song id must not paint a header"
        );
    }

    // Artist id scoping: the other artist only sees its own song.
    let foreign = artist_songs_ordered(&pool, "ar2", "Album").await.unwrap();
    assert_eq!(song_row_ids(&foreign), ["s-foreign"]);
    let sections = artist_songs_sections(&pool, "ar2", "Album").await.unwrap();
    assert_sections_partition(&sections, foreign.len());
    assert_eq!(section_pairs(&sections), [("Foreign", 1)]);
}

/// B1 regression: two albums of one artist with the same case-insensitive
/// title must still be album-major. Without the `s.album_id` identity
/// tiebreaker their rows interleave by disc/track and the album-run sections
/// split into one section per interleaved run (with duplicate labels) instead
/// of one section per album.
#[tokio::test]
async fn artist_album_major_order_keeps_same_titled_albums_contiguous() {
    let pool = library_pool().await;
    for (id, artist_id) in [("al-gh-a", "ar1"), ("al-gh-b", "ar1")] {
        sqlx::query("INSERT INTO albums (id, artist_id, name) VALUES (?1, ?2, 'Greatest Hits')")
            .bind(id)
            .bind(artist_id)
            .execute(&pool)
            .await
            .unwrap();
    }
    // (id, album_id, disc, track, title). Both albums have a track 1, so a
    // title-only album ordering would interleave A1, B1, A2, B2.
    for (id, album_id, disc, track, title) in [
        ("s-a1", "al-gh-a", Some(1), 1, "First A"),
        ("s-a2", "al-gh-a", Some(1), 2, "Second A"),
        ("s-b1", "al-gh-b", None, 1, "First B"),
        ("s-b2", "al-gh-b", Some(2), 1, "Third B"),
    ] {
        sqlx::query(
            "INSERT INTO songs
                 (id, album_id, artist_id, title, artist, album, disc_number, track)
             VALUES (?1, ?2, 'ar1', ?3, 'Radiohead', 'Greatest Hits', ?4, ?5)",
        )
        .bind(id)
        .bind(album_id)
        .bind(title)
        .bind(disc)
        .bind(track)
        .execute(&pool)
        .await
        .unwrap();
    }

    // Each album is one contiguous run (`al-gh-a` sorts before `al-gh-b`).
    let ordered = artist_songs_ordered(&pool, "ar1", "Album").await.unwrap();
    assert_eq!(
        song_row_ids(&ordered),
        ["s-a1", "s-a2", "s-b1", "s-b2"],
        "the album-major order must group each album's rows together"
    );
    assert_eq!(
        ordered
            .iter()
            .map(|song| song.album_id.as_deref())
            .collect::<Vec<_>>(),
        [
            Some("al-gh-a"),
            Some("al-gh-a"),
            Some("al-gh-b"),
            Some("al-gh-b")
        ]
    );

    // The painted projection: exactly two album runs with the shared label,
    // contiguous data spans and a total that covers every row.
    let sections = artist_songs_sections(&pool, "ar1", "Album").await.unwrap();
    assert_sections_partition(&sections, ordered.len());
    assert_eq!(
        section_pairs(&sections),
        [("Greatest Hits", 2), ("Greatest Hits", 2)]
    );
    assert_eq!(sections[0].data_start, 0);
    assert_eq!(sections[1].data_start, 2);
    // The run builder over the materialized rows is the same projection the
    // `Downloaded` path uses after filtering.
    assert_eq!(song_sections_by_album(&ordered), sections);

    // `Downloaded` shares the album-major arm: the same two runs survive the
    // id slice (filter the ordered rows like the bridge does).
    let downloaded = ["s-a1", "s-b2"];
    let mut filtered = artist_songs_ordered(&pool, "ar1", DOWNLOADED_ORDER)
        .await
        .unwrap();
    filtered.retain(|song| downloaded.contains(&song.id.as_str()));
    let sections = artist_songs_sections_filtered(&pool, "ar1", DOWNLOADED_ORDER, &downloaded)
        .await
        .unwrap();
    assert_sections_partition(&sections, filtered.len());
    assert_eq!(
        section_pairs(&sections),
        [("Greatest Hits", 1), ("Greatest Hits", 1)]
    );
}

/// The album-run section builder: contiguous runs, `Unknown Album` for
/// untagged rows, one section per run when a title collides across albums.
#[test]
fn song_sections_by_album_groups_contiguous_runs() {
    fn row(id: &str, album_id: Option<&str>, album: Option<&str>) -> SongRow {
        SongRow {
            id: id.to_string(),
            title: id.to_string(),
            artist: None,
            album: album.map(str::to_string),
            album_id: album_id.map(str::to_string),
            track: None,
            disc_number: None,
            duration: None,
            suffix: None,
            cover_art: None,
            starred: None,
        }
    }

    assert!(song_sections_by_album(&[]).is_empty());

    let songs = vec![
        row("s1", Some("al1"), Some("First")),
        row("s2", Some("al1"), Some("First")),
        row("s3", None, None),
        row("s4", Some("al2"), Some("Second")),
        // A same-titled album later in the order starts its own run: the run
        // builder may only emit contiguous spans.
        row("s5", Some("al3"), Some("First")),
    ];
    let sections = song_sections_by_album(&songs);
    assert_sections_partition(&sections, songs.len());
    assert_eq!(
        section_pairs(&sections),
        [
            ("First", 2),
            ("Unknown Album", 1),
            ("Second", 1),
            ("First", 1)
        ]
    );
    assert!(
        sections
            .iter()
            .all(|section| section.kind == crate::model::SectionKind::Letter)
    );

    // An untagged-but-texted album label is trimmed; whitespace means unknown.
    let songs = vec![
        row("s1", Some("al1"), Some("  ")),
        row("s2", Some("al2"), Some(" Spaced ")),
    ];
    let sections = song_sections_by_album(&songs);
    assert_sections_partition(&sections, songs.len());
    assert_eq!(
        section_pairs(&sections),
        [("Unknown Album", 1), ("Spaced", 1)]
    );
}

/// N-08: the artist page's downloaded album grid reports the downloaded track
/// count through the shared offline filter, not the server's full album size.
#[tokio::test]
async fn offline_filter_album_count_reports_downloaded_tracks() {
    let _guard = lock_offline_catalog().await;
    crate::offline::clear_cache();
    let library = library_pool().await;
    let media = media_pool().await;
    let download = download_pool().await;
    for (id, album_id) in [("s1", "al1"), ("s2", "al1"), ("s3", "al2")] {
        sqlx::query("INSERT INTO songs (id, title, album_id) VALUES (?1, ?1, ?2)")
            .bind(id)
            .bind(album_id)
            .execute(&library)
            .await
            .unwrap();
    }
    for id in ["s1", "s2"] {
        crate::download::set_state(&download, id, crate::download::DONE, None)
            .await
            .unwrap();
    }
    let dbs = dbs_with_download(&library, &media, &download);
    let filter = crate::offline::load(&dbs, true)
        .await
        .unwrap()
        .expect("offline filter");
    assert_eq!(filter.album_count("al1"), Some(2));
    assert_eq!(filter.album_count("al2"), None);
    assert_eq!(filter.album_count("missing"), None);
    assert!(filter.contains_album("al1"));
    assert!(!filter.contains_album("al2"));
}
