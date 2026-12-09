use super::common::*;
use crate::playlists::*;
use std::io::{Read, Write};

/// `create_local`/`add_to_playlist` resolve the process-wide data root. The two
/// folder-writing tests must not race each other's root.
static PLAYLIST_FOLDER_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn playlist_pool() -> SqlitePool {
    crate::test::memory_pool(None).await
}

/// What the fake playlist server saw and ended with.
struct PlaylistServerLog {
    requests: Vec<String>,
    ids: Vec<String>,
}

/// A loopback Subsonic stand-in for the playlist write paths. It serves the
/// current entry order and applies `updatePlaylist` removals/additions, so a
/// test can assert the final server order and inspect every request (N-03:
/// appends must add instead of removing/re-adding the whole playlist).
///
/// The thread serves `max_requests` connections, then returns the request log
/// and the order the server ended with.
fn spawn_playlist_server(
    initial_ids: &[&str],
    max_requests: usize,
) -> (String, std::thread::JoinHandle<PlaylistServerLog>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    listener.set_nonblocking(true).expect("nonblocking");
    let ids: Vec<String> = initial_ids.iter().map(|id| (*id).to_string()).collect();
    let handle = std::thread::spawn(move || {
        let mut ids = ids;
        let mut requests: Vec<String> = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while requests.len() < max_requests && std::time::Instant::now() < deadline {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
                Err(_) => break,
            };
            _ = socket.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let mut buffer = [0u8; 16384];
            let read = socket.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let target = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or_default()
                .to_string();
            let body = if target.contains("getPlaylist.view") {
                let entries = ids
                    .iter()
                    .map(|id| format!(r#"{{"id":"{id}","title":"{id}"}}"#))
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1","playlist":{{"entry":[{entries}]}}}}}}"#
                )
            } else if target.contains("getPlaylists.view") {
                format!(
                    r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1","playlists":{{"playlist":[{{"id":"pl1","name":"Mix","songCount":{},"duration":100}}]}}}}}}"#,
                    ids.len()
                )
            } else if target.contains("updatePlaylist.view") {
                apply_playlist_update(&mut ids, &target);
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1"}}"#.to_string()
            } else {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1"}}"#.to_string()
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).expect("head");
            socket.write_all(body.as_bytes()).expect("body");
            socket.flush().expect("flush");
            requests.push(request);
        }
        PlaylistServerLog { requests, ids }
    });
    (format!("http://{addr}"), handle)
}

/// Applies one `updatePlaylist` request to the server stand-in's order: remove
/// the listed indexes (the client sends the highest first) and append the add
/// ids, exactly like the Subsonic API.
fn apply_playlist_update(ids: &mut Vec<String>, target: &str) {
    let Some((_, query)) = target.split_once('?') else {
        return;
    };
    let mut removals: Vec<usize> = Vec::new();
    let mut adds: Vec<String> = Vec::new();
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match key {
            "songIndexToRemove" => removals.push(value.parse::<usize>().unwrap_or(usize::MAX)),
            "songIdToAdd" => adds.push(value.to_string()),
            _ => {}
        }
    }
    removals.sort_unstable();
    for index in removals.into_iter().rev() {
        if index < ids.len() {
            ids.remove(index);
        }
    }
    ids.extend(adds);
}

#[tokio::test]
async fn list_skips_empty_playlists() {
    let library = playlist_pool().await;
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, fetched_at) VALUES
             ('p0', 'subsonic', 'Empty', 0, 0),
             ('p1', 'subsonic', 'Mix', 2, 0)",
    )
    .execute(&playlist)
    .await
    .unwrap();

    let rows = list(&playlist_dbs(&library, &playlist)).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "p1");
    assert_eq!(rows[0].kind, crate::model::RowKind::Playlist);
    assert_eq!(rows[0].title, "Mix");
    assert_eq!(rows[0].subtitle, "Playlist · 2 songs");
}

#[tokio::test]
async fn scan_indexes_m3u_files() {
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO songs (id, title, artist, album, duration, path) VALUES
             ('s1', 'ATW', 'All Them Witches', 'ATW', 500, 'Music/a/atw.flac'),
             ('s2', 'Blue Lines', 'Massive Attack', NULL, 300, 'Music/m/blue.flac')",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);

    let dir = std::env::temp_dir().join(format!("musika-pl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("mix.m3u"),
        "#EXTM3U\n#EXTINF:500,All Them Witches - ATW\nsomewhere/atw.flac\n\
             #EXTINF:300,Massive Attack - Blue Lines\nother/blue.flac\n\
             #EXTINF:1,Ghost - Missing\nghost.flac\n",
    )
    .unwrap();
    let lists = scan_dir(&dbs, &dir).await.unwrap();
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0].title, "mix.m3u");
    assert_eq!(lists[0].subtitle, "M3U · 3 songs");

    let rows: Vec<(i64, Option<String>)> =
        sqlx::query_as("SELECT position, song_id FROM playlist_song ORDER BY position")
            .fetch_all(&playlist)
            .await
            .unwrap();
    assert_eq!(rows.len(), 3);
    // Basename fallback, then artist-title fallback, then unmatched kept.
    assert_eq!(rows[0].1.as_deref(), Some("s1"));
    assert_eq!(rows[1].1.as_deref(), Some("s2"));
    assert_eq!(rows[2].1, None);

    _ = std::fs::remove_dir_all(&dir);
}

/// An empty m3u folder must not read `library.db` at all: the segment is
/// often opened on a machine with no local playlists, and the old scan
/// loaded every song and built three normalized lookup maps first. The
/// library pool here has no schema, so a read would fail the scan.
#[tokio::test]
async fn an_empty_m3u_folder_does_not_read_the_library() {
    let library = playlist_pool().await;
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);

    let dir = std::env::temp_dir().join(format!("musika-pl-empty-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let rows = scan_dir(&dbs, &dir).await.expect("empty scan");
    assert!(rows.is_empty());

    _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parses_extinf_and_paths() {
    let text = "\u{feff}#EXTM3U\r\n# a comment\r\n#EXTINF:214,All Them Witches - ATW\r\nMusic/atw.flac\r\n\r\n#EXTINF:45,Some Title\r\n./rel/song.mp3\r\nplain.ogg\r\n";
    let entries = parse_m3u(text);
    assert_eq!(entries.len(), 3);

    assert_eq!(entries[0].path, "Music/atw.flac");
    assert_eq!(entries[0].artist.as_deref(), Some("All Them Witches"));
    assert_eq!(entries[0].title.as_deref(), Some("ATW"));
    assert_eq!(entries[0].duration, Some(214));

    assert_eq!(entries[1].path, "./rel/song.mp3");
    assert_eq!(entries[1].artist, None);
    assert_eq!(entries[1].title.as_deref(), Some("Some Title"));
    assert_eq!(entries[1].duration, Some(45));

    assert_eq!(entries[2].path, "plain.ogg");
    assert_eq!(entries[2].duration, None);
}

#[test]
fn matcher_falls_back_path_then_base_then_names() {
    let songs = vec![
        SongRef {
            id: "s1".into(),
            title: "ATW".into(),
            artist: Some("All Them Witches".into()),
            album: Some("ATW".into()),
            duration: Some(500),
            cover_art: None,
            path: Some("Music/All Them Witches/atw.flac".into()),
        },
        SongRef {
            id: "s2".into(),
            title: "Blue Lines".into(),
            artist: Some("Massive Attack".into()),
            album: None,
            duration: Some(300),
            cover_art: None,
            path: Some("Music/MA/blue.flac".into()),
        },
    ];
    let matcher = Matcher::new(&songs);
    let dir = Path::new("/playlists");

    // Exact server path.
    let entry = M3uEntry {
        path: "Music/All Them Witches/atw.flac".into(),
        artist: None,
        title: None,
        duration: None,
    };
    assert_eq!(matcher.resolve(&entry, dir), Some(0));

    // Basename fallback (different folder).
    let entry = M3uEntry {
        path: "/home/me/somewhere/blue.flac".into(),
        artist: None,
        title: None,
        duration: None,
    };
    assert_eq!(matcher.resolve(&entry, dir), Some(1));

    // Artist - Title fallback (nothing path-like matches).
    let entry = M3uEntry {
        path: "1-02 ATW.flac".into(),
        artist: Some("All Them Witches".into()),
        title: Some("ATW".into()),
        duration: None,
    };
    assert_eq!(matcher.resolve(&entry, dir), Some(0));

    // App-owned saved-radio entries resolve by song id.
    let saved = M3uEntry {
        path: "musika:song:s2".into(),
        artist: None,
        title: None,
        duration: None,
    };
    assert_eq!(matcher.resolve(&saved, dir), Some(1));

    // Unresolved stays unresolved.
    let entry = M3uEntry {
        path: "missing.flac".into(),
        artist: Some("Nobody".into()),
        title: Some("Nothing".into()),
        duration: None,
    };
    assert_eq!(matcher.resolve(&entry, dir), None);
}

#[tokio::test]
async fn saved_radio_writes_a_local_m3u_and_resolves_ids() {
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO songs (id, title, artist, album, duration, path) VALUES
             ('s1', 'First', 'Artist', 'Album', 100, 'Music/first.flac'),
             ('s2', 'Second', 'Artist', 'Album', 200, 'Music/second.flac')",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let rows = vec![
        crate::library::SongRow {
            id: "s1".into(),
            title: "First".into(),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            album_id: None,
            track: None,
            disc_number: None,
            duration: Some(100),
            suffix: None,
            cover_art: None,
            starred: None,
        },
        crate::library::SongRow {
            id: "s2".into(),
            title: "Second".into(),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            album_id: None,
            track: None,
            disc_number: None,
            duration: Some(200),
            suffix: None,
            cover_art: None,
            starred: None,
        },
        crate::library::SongRow {
            id: "missing".into(),
            title: "Server Only".into(),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            album_id: None,
            track: None,
            disc_number: None,
            duration: Some(300),
            suffix: None,
            cover_art: None,
            starred: None,
        },
    ];
    let dir = std::env::temp_dir().join(format!("musika-radio-save-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = crate::radio::write_radio_m3u(&dbs, &dir, "Saved Radio", &rows)
        .await
        .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("musika:song:missing"));
    let ids: Vec<Option<String>> =
        sqlx::query_scalar("SELECT song_id FROM playlist_song ORDER BY position")
            .fetch_all(&playlist)
            .await
            .unwrap();
    assert_eq!(ids, vec![Some("s1".into()), Some("s2".into()), None]);
    _ = std::fs::remove_dir_all(dir);
}

/// ARC-44: creating from a selection writes one named app-owned M3U, keeps
/// the selection order but drops older duplicates, overwrites an existing mix
/// of the same name, and leaves it visible in the index immediately.
#[tokio::test]
async fn create_local_writes_a_named_m3u_and_scans_it() {
    let _guard = PLAYLIST_FOLDER_LOCK.lock().await;
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO songs (id, title, artist, album, duration, path) VALUES
             ('s1', 'First', 'Artist', 'Album', 100, 'Music/first.flac'),
             ('s2', 'Second', 'Artist', 'Album', 200, 'Music/second.flac')",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);

    // `create_local` uses the active data root; point it at a disposable
    // folder so the test never touches the real playlist directory. No other
    // test resolves the m3u folder, so the process-wide root is safe here.
    let root = std::env::temp_dir().join(format!("musika-create-local-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    crate::db::set_data_root(root.clone());

    let ids = vec!["s2".to_string(), "s1".to_string(), "s2".to_string()];
    let first = create_local(&dbs, "Road Trip", &ids).await.unwrap();
    assert!(first.is_file());
    assert_eq!(first.parent().unwrap(), root.join("playlists"));

    // The same name overwrites the same mix instead of timestamping a copy.
    let second = create_local(&dbs, "Road Trip", &ids).await.unwrap();
    assert!(second.is_file());
    assert_eq!(second, first);
    assert_eq!(second.file_name().unwrap(), "Road Trip.m3u");

    let entries = parse_m3u(&std::fs::read_to_string(&first).unwrap());
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        vec!["Music/first.flac", "Music/second.flac"]
    );
    assert_eq!(entries[0].artist.as_deref(), Some("Artist"));
    assert_eq!(entries[0].title.as_deref(), Some("First"));

    let lists = list(&dbs).await.unwrap();
    assert_eq!(lists.len(), 1, "same-name save replaces the mix");
    assert!(lists.iter().any(|list| {
        list.id == "m3u:Road Trip.m3u"
            && list.title == "Road Trip.m3u"
            && list.subtitle == "M3U · 2 songs"
    }));

    let stored: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT song_id FROM playlist_song WHERE playlist_id = 'm3u:Road Trip.m3u'
         ORDER BY position",
    )
    .fetch_all(&playlist)
    .await
    .unwrap();
    assert_eq!(stored, vec![Some("s1".into()), Some("s2".into())]);

    _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn downloaded_scope_needs_a_downloaded_entry() {
    let _guard = lock_offline_catalog().await;
    crate::offline::clear_cache();
    let library = library_pool().await;
    let playlist = playlist_pool().await;
    let download = download_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let mut dbs = playlist_dbs(&library, &playlist);
    dbs.download = download.clone();

    for (id, title) in [("s1", "First"), ("s2", "Second")] {
        sqlx::query(
            "INSERT INTO songs (id, title, artist_id, album_id) VALUES (?1, ?2, 'a1', 'al1')",
        )
        .bind(id)
        .bind(title)
        .execute(&library)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, fetched_at) VALUES
             ('p1', 'subsonic', 'Downloaded Mix', 1, 0),
             ('p2', 'subsonic', 'Server Only', 1, 0)",
    )
    .execute(&playlist)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO playlist_song (playlist_id, position, song_id, title) VALUES
             ('p1', 0, 's1', 'First'),
             ('p2', 0, 's2', 'Second')",
    )
    .execute(&playlist)
    .await
    .unwrap();
    crate::download::set_state(&download, "s1", crate::download::DONE, None)
        .await
        .unwrap();

    let lists = list_filtered(&dbs, true).await.unwrap();
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0].id, "p1");
    // The unfiltered segment still shows both.
    assert_eq!(list(&dbs).await.unwrap().len(), 2);
}

#[tokio::test]
async fn create_rejects_empty_names_and_empty_song_lists() {
    let library = playlist_pool().await;
    let playlist = playlist_pool().await;
    let dbs = playlist_dbs(&library, &playlist);

    assert!(create_local(&dbs, "", &["s1".into()]).await.is_err());
    assert!(create_local(&dbs, "   ", &["s1".into()]).await.is_err());
    assert!(create_local(&dbs, "Mix", &[]).await.is_err());
    assert!(create_local(&dbs, "Mix", &["  ".into()]).await.is_err());

    // Validation happens before the session lookup, so no credentials and no
    // server are needed here.
    assert!(create_remote(&dbs, "", &["s1".into()]).await.is_err());
    assert!(create_remote(&dbs, "Mix", &[]).await.is_err());
}

/// The text helper keeps duplicates/order and decorates only ids the local
/// library knows; unknown (or path-less) ids use the app-owned id convention.
#[tokio::test]
async fn m3u_text_keeps_order_duplicates_and_id_fallbacks() {
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO songs (id, title, artist, duration, path) VALUES
             ('s1', 'First', 'Artist', 100, '/music/first.flac'),
             ('s2', 'Second', NULL, 200, NULL)",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    let dbs = playlist_dbs(&library, &playlist);

    let ids = ["s1", "missing", "s1", "s2"].map(String::from).to_vec();
    let text = m3u_text(&dbs, &ids).await.unwrap();
    assert!(text.starts_with("#EXTM3U\n"));

    let entries = parse_m3u(&text);
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        vec![
            "/music/first.flac",
            "musika:song:missing",
            "/music/first.flac",
            "musika:song:s2"
        ]
    );
    assert_eq!(entries[0].artist.as_deref(), Some("Artist"));
    assert_eq!(entries[0].duration, Some(100));
    // Unknown ids stay plain path lines (no fabricated EXTINF).
    assert_eq!(entries[1].duration, None);
    assert_eq!(entries[1].artist, None);
    // A known id without a filesystem path still keeps its cheap metadata.
    assert_eq!(entries[3].title.as_deref(), Some("Second"));
    assert_eq!(entries[3].duration, Some(200));
}

/// The remote half posts the ordered ids, then refreshes `getPlaylists` into
/// the local index — the same lazy-identity model as a normal sync.
#[tokio::test]
async fn create_remote_posts_songs_then_refreshes_the_list() {
    use std::io::{Read, Write};

    let credentials = playlist_pool().await;
    sqlx::migrate!("./migrations")
        .run(&credentials)
        .await
        .unwrap();
    // Keep the credential round-trip on the pinned test key instead of the
    // config directory.
    crate::crypto::use_test_key();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let mut requests: Vec<String> = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while requests.len() < 2 && Instant::now() < deadline {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            _ = socket.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buffer = [0u8; 8192];
            let read = socket.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();

            let body = if request.starts_with("GET /rest/getPlaylists.view") {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1","playlists":{"playlist":[{"id":"pl1","name":"Mix","songCount":2,"duration":300}]}}}"#
            } else {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1"}}"#
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).expect("head");
            socket.write_all(body.as_bytes()).expect("body");
            socket.flush().expect("flush");
            requests.push(request);
        }
        requests
    });

    let server_url = format!("http://{addr}");
    crate::sqlite::save_credentials(&credentials, "alice", "secret", &server_url, "navidrome")
        .await
        .unwrap();

    let library = playlist_pool().await;
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = dbs_with_credentials(&credentials, &library, &playlist);

    let ids = vec!["s1".to_string(), "s2".to_string()];
    create_remote(&dbs, "Mix", &ids).await.unwrap();

    let requests = server.join().expect("server thread");
    assert_eq!(requests.len(), 2, "create + list refresh: {requests:?}");
    let create = requests
        .iter()
        .find(|request| request.contains("createPlaylist.view"))
        .expect("createPlaylist request");
    assert!(create.starts_with("GET "));
    assert!(create.contains("name=Mix"));
    let first = create.find("songId=s1").expect("first song");
    let second = create.find("songId=s2").expect("second song");
    assert!(first < second, "song ids keep selection order: {create}");
    assert!(
        requests
            .iter()
            .any(|request| request.contains("getPlaylists.view")),
        "the cached list is refreshed: {requests:?}"
    );

    let name: String = sqlx::query_scalar("SELECT name FROM playlist WHERE id = 'pl1'")
        .fetch_one(&playlist)
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT song_count FROM playlist WHERE id = 'pl1'")
        .fetch_one(&playlist)
        .await
        .unwrap();
    assert_eq!(name, "Mix");
    assert_eq!(count, 2);
}

/// `playlist add` resolves free-form targets (artist/song names) and appends
/// their songs to the existing named M3U, preserving target order while
/// collapsing duplicates (the newest occurrence wins).
#[tokio::test]
async fn add_to_playlist_appends_resolved_targets() {
    let _guard = PLAYLIST_FOLDER_LOCK.lock().await;
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Artist', 1);
         INSERT INTO albums (id, artist_id, name, artist, song_count)
             VALUES ('al1', 'ar1', 'Album', 'Artist', 2);
         INSERT INTO songs
             (id, album_id, artist_id, title, artist, album, track, disc_number, duration, path)
         VALUES
             ('s1', 'al1', 'ar1', 'First', 'Artist', 'Album', 1, 1, 100, 'Music/first.flac'),
             ('s2', 'al1', 'ar1', 'Second', 'Artist', 'Album', 2, 1, 200, 'Music/second.flac');",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let root = std::env::temp_dir().join(format!("musika-add-playlist-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    crate::db::set_data_root(root.clone());

    let path = create_local(&dbs, "Rated R Mix", &["s1".into()])
        .await
        .unwrap();
    let name = add_to_playlist(
        &dbs,
        &["Artist".into(), "Second".into()],
        "Rated R Mix",
        None,
    )
    .await
    .unwrap();
    assert_eq!(name, "Rated R Mix");
    let entries = parse_m3u(&std::fs::read_to_string(&path).unwrap());
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        vec!["Music/first.flac", "Music/second.flac"]
    );

    // The special `current` target uses the supplied playing song id.
    let name = add_to_playlist(&dbs, &["current".into()], "Rated R Mix", Some("s2"))
        .await
        .unwrap();
    assert_eq!(name, "Rated R Mix");
    let entries = parse_m3u(&std::fs::read_to_string(&path).unwrap());
    assert_eq!(entries.last().unwrap().path, "Music/second.flac");
    assert_eq!(entries.len(), 2, "adding an existing song moves it");

    _ = std::fs::remove_dir_all(root);
}

/// `playlist rm` mirrors add: targets resolve the same way and matching M3U
/// entries are dropped, including the special `current` target.
#[tokio::test]
async fn remove_from_playlist_drops_matching_m3u_entries() {
    let _guard = PLAYLIST_FOLDER_LOCK.lock().await;
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Artist', 1);
         INSERT INTO albums (id, artist_id, name, artist, song_count)
             VALUES ('al1', 'ar1', 'Album', 'Artist', 2);
         INSERT INTO songs
             (id, album_id, artist_id, title, artist, album, track, disc_number, duration, path)
         VALUES
             ('s1', 'al1', 'ar1', 'First', 'Artist', 'Album', 1, 1, 100, 'Music/first.flac'),
             ('s2', 'al1', 'ar1', 'Second', 'Artist', 'Album', 2, 1, 200, 'Music/second.flac');",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let root = std::env::temp_dir().join(format!("musika-rm-playlist-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    crate::db::set_data_root(root.clone());

    let path = create_local(&dbs, "Rated R Mix", &["s1".into()])
        .await
        .unwrap();
    add_to_playlist(&dbs, &["Second".into()], "Rated R Mix", None)
        .await
        .unwrap();
    let paths = |text: &str| {
        parse_m3u(text)
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        paths(&std::fs::read_to_string(&path).unwrap()),
        vec!["Music/first.flac", "Music/second.flac"]
    );

    let name = remove_from_playlist(&dbs, &["First".into()], "Rated R Mix", None)
        .await
        .unwrap();
    assert_eq!(name, "Rated R Mix");
    assert_eq!(
        paths(&std::fs::read_to_string(&path).unwrap()),
        vec!["Music/second.flac"]
    );

    // `current` mirrors add's special target.
    remove_from_playlist(&dbs, &["current".into()], "Rated R Mix", Some("s2"))
        .await
        .unwrap();
    assert!(parse_m3u(&std::fs::read_to_string(&path).unwrap()).is_empty());
    // Nothing matches any more: the command reports it instead of rewriting.
    assert!(
        remove_from_playlist(&dbs, &["Second".into()], "Rated R Mix", None)
            .await
            .is_err()
    );
    let count: (i64,) = sqlx::query_as(
        "SELECT song_count FROM playlist WHERE name IN ('Rated R Mix', 'Rated R Mix.m3u')",
    )
    .fetch_one(&playlist)
    .await
    .unwrap();
    assert_eq!(count.0, 0, "the rescan must reflect the emptied file");

    _ = std::fs::remove_dir_all(root);
}

/// A playlist page whose cached entries disagree with the list's song_count
/// must refetch the ordered entries from the server; otherwise additions made
/// elsewhere show a header count different from the row list (the 1-vs-3 bug).
#[tokio::test]
async fn page_json_refreshes_a_stale_subsonic_cache() {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    let credentials = playlist_pool().await;
    sqlx::migrate!("./migrations")
        .run(&credentials)
        .await
        .unwrap();
    crate::crypto::use_test_key();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let mut requests: Vec<String> = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while requests.is_empty() && Instant::now() < deadline {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            _ = socket.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buffer = [0u8; 8192];
            let read = socket.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let body = r#"{"subsonic-response":{"status":"ok","version":"1.16.1","playlist":{"entry":[{"id":"s1","title":"Too Much","artist":"Sufjan Stevens","album":"The Age Of Adz","duration":406},{"id":"s2","title":"The Waxen Pith","artist":"Aphex Twin","album":"...I Care Because You Do","duration":290},{"id":"s3","title":"Mr. Blue Sky","artist":"Electric Light Orchestra","album":"Out Of The Blue","duration":304}]}}}"#;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).expect("head");
            socket.write_all(body.as_bytes()).expect("body");
            socket.flush().expect("flush");
            requests.push(request);
        }
        requests
    });

    let server_url = format!("http://{addr}");
    crate::sqlite::save_credentials(&credentials, "alice", "secret", &server_url, "navidrome")
        .await
        .unwrap();

    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Artist', 1);
         INSERT INTO albums (id, artist_id, name, artist, song_count)
             VALUES ('al1', 'ar1', 'Album', 'Artist', 3);
         INSERT INTO songs
             (id, album_id, artist_id, title, artist, album, track, disc_number, duration, path)
         VALUES
             ('s1', 'al1', 'ar1', 'Too Much', 'Sufjan Stevens', 'The Age Of Adz', 1, 1, 406, 'Music/a.flac'),
             ('s2', 'al1', 'ar1', 'The Waxen Pith', 'Aphex Twin', '...I Care Because You Do', 2, 1, 290, 'Music/b.flac'),
             ('s3', 'al1', 'ar1', 'Mr. Blue Sky', 'Electric Light Orchestra', 'Out Of The Blue', 3, 1, 304, 'Music/c.flac');",
    )
    .execute(&library)
    .await
    .unwrap();
    // `page` resolves cover URLs through the covers pool (aliased to the
    // library pool in tests): give it the empty table it expects.
    sqlx::raw_sql(
        "CREATE TABLE covers (
             id TEXT PRIMARY KEY, file TEXT NOT NULL, hash TEXT, content_type TEXT,
             size INTEGER, etag TEXT, last_modified TEXT, fetched_at TEXT NOT NULL);",
    )
    .execute(&library)
    .await
    .unwrap();

    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, duration, fetched_at)
         VALUES ('pl1', 'subsonic', 'Too Much', 3, 1000, 0)",
    )
    .execute(&playlist)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO playlist_song (playlist_id, position, song_id, title)
         VALUES ('pl1', 0, 's1', 'Stale entry')",
    )
    .execute(&playlist)
    .await
    .unwrap();

    let dbs = dbs_with_credentials(&credentials, &library, &playlist);
    let (header, rows) = page(&dbs, "pl1", false).await.unwrap();
    assert_eq!(header.title, "Too Much");
    assert_eq!(rows.len(), 3, "the page must show every server entry");
    assert_eq!(rows[0].title, "Too Much");
    assert_eq!(rows[2].title, "Mr. Blue Sky");
    assert!(
        rows.iter().all(|row| row.title != "Stale entry"),
        "the stale cache row must be replaced"
    );
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM playlist_song WHERE playlist_id = 'pl1'")
            .fetch_one(&playlist)
            .await
            .unwrap();
    assert_eq!(count, 3);

    let requests = server.join().expect("server thread");
    assert!(
        requests
            .iter()
            .any(|request| request.contains("getPlaylist.view")),
        "the stale page refetches getPlaylist: {requests:?}"
    );
}

/// A successful server add must reload the ordered `playlist_song` rows (not
/// just the list count) so an already-open page cannot keep showing the old
/// entries. N-03: adding a song that is already on the server removes only the
/// copies of that id and appends it again — never a remove-all/re-add pass.
#[tokio::test]
async fn add_to_playlist_refreshes_the_server_entries() {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    let credentials = playlist_pool().await;
    sqlx::migrate!("./migrations")
        .run(&credentials)
        .await
        .unwrap();
    crate::crypto::use_test_key();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let mut requests: Vec<String> = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while requests.len() < 5 && Instant::now() < deadline {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            _ = socket.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buffer = [0u8; 8192];
            let read = socket.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let body = if request.contains("getPlaylist.view") {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1","playlist":{"entry":[{"id":"s1","title":"First","artist":"Artist"},{"id":"s2","title":"Second","artist":"Artist"}]}}}"#
            } else if request.contains("getPlaylists.view") {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1","playlists":{"playlist":[{"id":"pl1","name":"Mix","songCount":2,"duration":500}]}}}"#
            } else {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1"}}"#
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).expect("head");
            socket.write_all(body.as_bytes()).expect("body");
            socket.flush().expect("flush");
            requests.push(request);
        }
        requests
    });

    let server_url = format!("http://{addr}");
    crate::sqlite::save_credentials(&credentials, "alice", "secret", &server_url, "navidrome")
        .await
        .unwrap();

    let library = playlist_pool().await;
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, duration, fetched_at)
         VALUES ('pl1', 'subsonic', 'Mix', 1, 100, 0)",
    )
    .execute(&playlist)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO playlist_song (playlist_id, position, song_id, title)
         VALUES ('pl1', 0, 's1', 'Old only')",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let dbs = dbs_with_credentials(&credentials, &library, &playlist);

    add_to_playlist(&dbs, &["current".into()], "Mix", Some("s2"))
        .await
        .unwrap();

    let rows: Vec<(i64, Option<String>, String)> = sqlx::query_as(
        "SELECT position, song_id, title FROM playlist_song WHERE playlist_id = 'pl1' ORDER BY position",
    )
    .fetch_all(&playlist)
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![
            (0, Some("s1".to_string()), "First".to_string()),
            (1, Some("s2".to_string()), "Second".to_string()),
        ],
        "the cached entries are reloaded after the update"
    );
    let count: i64 = sqlx::query_scalar("SELECT song_count FROM playlist WHERE id = 'pl1'")
        .fetch_one(&playlist)
        .await
        .unwrap();
    assert_eq!(count, 2, "the list count is refreshed too");

    let requests = server.join().expect("server thread");
    assert!(
        requests
            .iter()
            .any(|request| request.contains("updatePlaylist.view")),
        "updatePlaylist is posted: {requests:?}"
    );
    assert!(
        requests
            .iter()
            .any(|request| request.contains("getPlaylist.view")),
        "entries are reloaded: {requests:?}"
    );
    assert!(
        requests
            .iter()
            .any(|request| request.contains("getPlaylists.view")),
        "the list is refreshed: {requests:?}"
    );
    let updates: Vec<&String> = requests
        .iter()
        .filter(|request| request.contains("updatePlaylist.view"))
        .collect();
    assert_eq!(updates.len(), 2, "one removal + one add: {requests:?}");
    assert_eq!(
        updates[0].matches("songIndexToRemove=").count(),
        1,
        "only the existing copy is removed: {updates:?}"
    );
    assert!(updates[0].contains("songIndexToRemove=1"), "{updates:?}");
    assert!(updates[1].contains("songIdToAdd=s2"), "{updates:?}");
}

/// N-03: appending a new song must reach the server as an add-only edit;
/// appending a song already in the playlist removes just that entry and
/// re-appends it (the "add moves the song to the tail" rule) without touching
/// the rest of the playlist.
#[tokio::test]
async fn append_to_a_server_playlist_adds_without_rewriting_the_rest() {
    let credentials = playlist_pool().await;
    sqlx::migrate!("./migrations")
        .run(&credentials)
        .await
        .unwrap();
    crate::crypto::use_test_key();

    // add s3 (new): getPlaylist, add, getPlaylist, getPlaylists = 4 requests.
    // add s1 (existing at index 0): getPlaylist, remove, add, getPlaylist,
    // getPlaylists = 5 more.
    let (server_url, server) = spawn_playlist_server(&["s1", "s2"], 9);
    crate::sqlite::save_credentials(&credentials, "alice", "secret", &server_url, "navidrome")
        .await
        .unwrap();

    let library = playlist_pool().await;
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, duration, fetched_at)
         VALUES ('pl1', 'subsonic', 'Mix', 2, 200, 0)",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let dbs = dbs_with_credentials(&credentials, &library, &playlist);

    add_to_playlist(&dbs, &["current".into()], "Mix", Some("s3"))
        .await
        .unwrap();
    add_to_playlist(&dbs, &["current".into()], "Mix", Some("s1"))
        .await
        .unwrap();

    let rows: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT song_id FROM playlist_song WHERE playlist_id = 'pl1' ORDER BY position",
    )
    .fetch_all(&playlist)
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![
            Some("s2".to_string()),
            Some("s3".to_string()),
            Some("s1".to_string())
        ],
        "the cached order follows the server: s1 moved to the tail"
    );
    let count: i64 = sqlx::query_scalar("SELECT song_count FROM playlist WHERE id = 'pl1'")
        .fetch_one(&playlist)
        .await
        .unwrap();
    assert_eq!(count, 3);

    let log = server.join().expect("server thread");
    let requests = log.requests;
    let updates: Vec<&String> = requests
        .iter()
        .filter(|request| request.contains("updatePlaylist.view"))
        .collect();
    assert_eq!(
        updates.len(),
        3,
        "one add, one remove, one add: {requests:?}"
    );
    assert!(
        updates[0].contains("songIdToAdd=s3"),
        "a new song is appended: {updates:?}"
    );
    assert!(
        !updates[0].contains("songIndexToRemove="),
        "a pure append removes nothing: {updates:?}"
    );
    assert_eq!(
        updates[1].matches("songIndexToRemove=").count(),
        1,
        "only the moved copy is removed: {updates:?}"
    );
    assert!(updates[1].contains("songIndexToRemove=0"), "{updates:?}");
    assert!(!updates[1].contains("songIdToAdd="), "{updates:?}");
    assert!(
        updates[2].contains("songIdToAdd=s1"),
        "the moved song is appended: {updates:?}"
    );
    assert_eq!(
        log.ids,
        vec!["s2".to_string(), "s3".to_string(), "s1".to_string()],
        "the server order matches the cached rows"
    );
}

/// The row-clipboard backend: append resolved ids to a local M3U without ever
/// duplicating a song, then delete exact positions.
#[tokio::test]
async fn add_song_ids_and_remove_positions_edit_a_local_m3u() {
    let _guard = PLAYLIST_FOLDER_LOCK.lock().await;
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Artist', 1);
         INSERT INTO albums (id, artist_id, name, artist, song_count)
             VALUES ('al1', 'ar1', 'Album', 'Artist', 2);
         INSERT INTO songs
             (id, album_id, artist_id, title, artist, album, track, disc_number, duration, path)
         VALUES
             ('s1', 'al1', 'ar1', 'First', 'Artist', 'Album', 1, 1, 100, 'Music/first.flac'),
             ('s2', 'al1', 'ar1', 'Second', 'Artist', 'Album', 2, 1, 200, 'Music/second.flac');",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let root = std::env::temp_dir().join(format!("musika-clip-edit-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    crate::db::set_data_root(root.clone());

    let path = create_local(&dbs, "Clip Mix", &["s1".into()])
        .await
        .unwrap();
    let name = add_song_ids_to_playlist(&dbs, "Clip Mix", &["s2".into(), "s1".into()])
        .await
        .unwrap();
    assert_eq!(name, "Clip Mix");
    let paths = |text: &str| {
        parse_m3u(text)
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<_>>()
    };
    // Adding s1 again moves it to the end instead of keeping a second copy.
    assert_eq!(
        paths(&std::fs::read_to_string(&path).unwrap()),
        vec!["Music/second.flac", "Music/first.flac"]
    );

    // Re-adding the last entry keeps a single copy.
    add_song_ids_to_playlist(&dbs, "Clip Mix", &["s1".into()])
        .await
        .unwrap();
    assert_eq!(
        paths(&std::fs::read_to_string(&path).unwrap()),
        vec!["Music/second.flac", "Music/first.flac"]
    );

    // Delete the first row only.
    let name = remove_playlist_positions(&dbs, "Clip Mix", &[0])
        .await
        .unwrap();
    assert_eq!(name, "Clip Mix");
    assert_eq!(
        paths(&std::fs::read_to_string(&path).unwrap()),
        vec!["Music/first.flac"]
    );
    assert!(
        remove_playlist_positions(&dbs, "Clip Mix", &[9])
            .await
            .is_err()
    );

    _ = std::fs::remove_dir_all(root);
}

/// `playlist add selected;` hands the UI selection to the backend as one row
/// kind plus ids: songs append as-is and album rows expand to their tracks,
/// in selection order, without ever duplicating an entry.
#[tokio::test]
async fn add_selection_expands_songs_and_albums() {
    let _guard = PLAYLIST_FOLDER_LOCK.lock().await;
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Artist', 1);
         INSERT INTO albums (id, artist_id, name, artist, song_count)
             VALUES ('al1', 'ar1', 'Album', 'Artist', 2);
         INSERT INTO songs
             (id, album_id, artist_id, title, artist, album, track, disc_number, duration, path)
         VALUES
             ('s1', 'al1', 'ar1', 'First', 'Artist', 'Album', 1, 1, 100, 'Music/first.flac'),
             ('s2', 'al1', 'ar1', 'Second', 'Artist', 'Album', 2, 1, 200, 'Music/second.flac');",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let root = std::env::temp_dir().join(format!("musika-selection-add-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    crate::db::set_data_root(root.clone());

    let path = create_local(&dbs, "Sel Mix", &["s1".into()]).await.unwrap();
    let paths = |text: &str| {
        parse_m3u(text)
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<_>>()
    };

    // A song selection appends in selection order; re-adding s1 moves it.
    let (name, rows) =
        add_selection_to_playlist(&dbs, "song", &["s2".into(), "s1".into()], "Sel Mix")
            .await
            .unwrap();
    assert_eq!((name.as_str(), rows), ("Sel Mix", 2));
    assert_eq!(
        paths(&std::fs::read_to_string(&path).unwrap()),
        vec!["Music/second.flac", "Music/first.flac"]
    );

    // An album selection expands to every track of the album.
    let (name, rows) = add_selection_to_playlist(&dbs, "album", &["al1".into()], "Sel Mix")
        .await
        .unwrap();
    assert_eq!((name.as_str(), rows), ("Sel Mix", 2));
    assert_eq!(
        paths(&std::fs::read_to_string(&path).unwrap()),
        vec!["Music/first.flac", "Music/second.flac"]
    );

    // An empty selection, an unknown row kind and an unknown playlist all
    // report an error instead of rewriting the file.
    assert!(
        add_selection_to_playlist(&dbs, "song", &[], "Sel Mix")
            .await
            .is_err()
    );
    assert!(
        add_selection_to_playlist(&dbs, "bogus", &["s1".into()], "Sel Mix")
            .await
            .is_err()
    );
    assert!(
        add_selection_to_playlist(&dbs, "song", &["s1".into()], "Missing")
            .await
            .is_err()
    );

    _ = std::fs::remove_dir_all(root);
}

/// Server `d d` maps cached positions to song ids and removes them, then
/// reloads the ordered entries and the list count.
#[tokio::test]
async fn remove_playlist_positions_updates_a_server_playlist() {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    let credentials = playlist_pool().await;
    sqlx::migrate!("./migrations")
        .run(&credentials)
        .await
        .unwrap();
    crate::crypto::use_test_key();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let mut requests: Vec<String> = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut playlist_hits = 0;
        while requests.len() < 4 && Instant::now() < deadline {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            _ = socket.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buffer = [0u8; 8192];
            let read = socket.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let body = if request.contains("getPlaylist.view") {
                let entry = if playlist_hits == 0 {
                    r#"[{"id":"s1","title":"First","artist":"Artist"},{"id":"s2","title":"Second","artist":"Artist"},{"id":"s3","title":"Third","artist":"Artist"}]"#
                } else {
                    r#"[{"id":"s1","title":"First","artist":"Artist"},{"id":"s3","title":"Third","artist":"Artist"}]"#
                };
                playlist_hits += 1;
                // First fetch is the raw pre-edit order; the later one is the
                // reloaded post-edit order.
                format!(
                    r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1","playlist":{{"entry":{entry}}}}}}}"#
                )
            } else if request.contains("getPlaylists.view") {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1","playlists":{"playlist":[{"id":"pl1","name":"Mix","songCount":2,"duration":300}]}}}"#.to_string()
            } else {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1"}}"#.to_string()
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).expect("head");
            socket.write_all(body.as_bytes()).expect("body");
            socket.flush().expect("flush");
            requests.push(request);
        }
        requests
    });

    let server_url = format!("http://{addr}");
    crate::sqlite::save_credentials(&credentials, "alice", "secret", &server_url, "navidrome")
        .await
        .unwrap();

    let library = playlist_pool().await;
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, duration, fetched_at)
         VALUES ('pl1', 'subsonic', 'Mix', 3, 1000, 0)",
    )
    .execute(&playlist)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO playlist_song (playlist_id, position, song_id, title) VALUES
             ('pl1', 0, 's1', 'First'),
             ('pl1', 1, 's2', 'Second'),
             ('pl1', 2, 's3', 'Third')",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let dbs = dbs_with_credentials(&credentials, &library, &playlist);

    let name = remove_playlist_positions(&dbs, "pl1", &[1]).await.unwrap();
    assert_eq!(name, "Mix");

    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT position, title FROM playlist_song WHERE playlist_id = 'pl1' ORDER BY position",
    )
    .fetch_all(&playlist)
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![(0, "First".to_string()), (1, "Third".to_string())],
        "the cache is reloaded from the server"
    );
    let count: i64 = sqlx::query_scalar("SELECT song_count FROM playlist WHERE id = 'pl1'")
        .fetch_one(&playlist)
        .await
        .unwrap();
    assert_eq!(count, 2);

    let requests = server.join().expect("server thread");
    let remove = requests
        .iter()
        .find(|request| request.contains("updatePlaylist.view"))
        .expect("updatePlaylist request");
    assert!(remove.contains("songIndexToRemove=1"), "{remove}");
    assert!(
        requests
            .iter()
            .any(|request| request.contains("getPlaylist.view"))
    );
    assert!(
        requests
            .iter()
            .any(|request| request.contains("getPlaylists.view"))
    );
}

/// Playlist-page paste/reorder backend on a local M3U: inserting an existing
/// song moves it, and moves preserve order after each rescan.
#[tokio::test]
async fn insert_and_move_local_playlist_entries() {
    let _guard = PLAYLIST_FOLDER_LOCK.lock().await;
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Artist', 1);
         INSERT INTO albums (id, artist_id, name, artist, song_count)
             VALUES ('al1', 'ar1', 'Album', 'Artist', 2);
         INSERT INTO songs
             (id, album_id, artist_id, title, artist, album, track, disc_number, duration, path)
         VALUES
             ('s1', 'al1', 'ar1', 'First', 'Artist', 'Album', 1, 1, 100, 'Music/first.flac'),
             ('s2', 'al1', 'ar1', 'Second', 'Artist', 'Album', 2, 1, 200, 'Music/second.flac');",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let root = std::env::temp_dir().join(format!("musika-movepl-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    crate::db::set_data_root(root.clone());

    let path = create_local(&dbs, "Move Mix", &["s1".into(), "s2".into()])
        .await
        .unwrap();
    let paths = |text: &str| {
        parse_m3u(text)
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<_>>()
    };
    insert_song_ids_at(&dbs, "Move Mix", 1, &["s1".into()])
        .await
        .unwrap();
    // s1 already exists, so the insert moves it instead of duplicating it.
    assert_eq!(
        paths(&std::fs::read_to_string(&path).unwrap()),
        vec!["Music/second.flac", "Music/first.flac"]
    );

    move_playlist_entry(&dbs, "Move Mix", 0, 1).await.unwrap();
    assert_eq!(
        paths(&std::fs::read_to_string(&path).unwrap()),
        vec!["Music/first.flac", "Music/second.flac"]
    );
    assert!(move_playlist_entry(&dbs, "Move Mix", 0, 9).await.is_err());
    assert!(insert_song_ids_at(&dbs, "Move Mix", 0, &[]).await.is_err());

    // A visual block moves as one bundle, preserving internal order.
    move_playlist_block(&dbs, "Move Mix", 0, 1, 1)
        .await
        .unwrap();
    assert_eq!(
        paths(&std::fs::read_to_string(&path).unwrap()),
        vec!["Music/second.flac", "Music/first.flac"]
    );
    assert!(
        move_playlist_block(&dbs, "Move Mix", 0, 1, -1)
            .await
            .is_err(),
        "top boundary is a no-op"
    );

    _ = std::fs::remove_dir_all(root);
}

/// Server insert-at-position rebuilds the order through updatePlaylist
/// (remove every cached id, then add the new ordered list) and reloads.
#[tokio::test]
async fn insert_song_ids_at_rebuilds_a_server_playlist_order() {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    let credentials = playlist_pool().await;
    sqlx::migrate!("./migrations")
        .run(&credentials)
        .await
        .unwrap();
    crate::crypto::use_test_key();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let mut requests: Vec<String> = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while requests.len() < 5 && Instant::now() < deadline {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            _ = socket.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buffer = [0u8; 8192];
            let read = socket.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let body = if request.contains("getPlaylist.view") {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1","playlist":{"entry":[{"id":"s1","title":"First"},{"id":"s3","title":"Third"},{"id":"s2","title":"Second"}]}}}"#
            } else if request.contains("getPlaylists.view") {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1","playlists":{"playlist":[{"id":"pl1","name":"Mix","songCount":3,"duration":600}]}}}"#
            } else {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1"}}"#
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).expect("head");
            socket.write_all(body.as_bytes()).expect("body");
            socket.flush().expect("flush");
            requests.push(request);
        }
        requests
    });

    let server_url = format!("http://{addr}");
    crate::sqlite::save_credentials(&credentials, "alice", "secret", &server_url, "navidrome")
        .await
        .unwrap();

    let library = playlist_pool().await;
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, duration, fetched_at)
         VALUES ('pl1', 'subsonic', 'Mix', 2, 300, 0)",
    )
    .execute(&playlist)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO playlist_song (playlist_id, position, song_id, title) VALUES
             ('pl1', 0, 's1', 'First'),
             ('pl1', 1, 's2', 'Second')",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let dbs = dbs_with_credentials(&credentials, &library, &playlist);

    insert_song_ids_at(&dbs, "pl1", 1, &["s3".into()])
        .await
        .unwrap();

    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT position, title FROM playlist_song WHERE playlist_id = 'pl1' ORDER BY position",
    )
    .fetch_all(&playlist)
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![
            (0, "First".to_string()),
            (1, "Third".to_string()),
            (2, "Second".to_string())
        ]
    );

    let requests = server.join().expect("server thread");
    let updates: Vec<&String> = requests
        .iter()
        .filter(|request| request.contains("updatePlaylist.view"))
        .collect();
    assert_eq!(updates.len(), 2, "remove + add: {requests:?}");
    assert!(updates[0].contains("songIndexToRemove=0"), "{updates:?}");
    assert!(updates[0].contains("songIndexToRemove=1"), "{updates:?}");
    assert!(updates[0].contains("songIndexToRemove=2"), "{updates:?}");
    let added = updates[1];
    let s1 = added.find("songIdToAdd=s1").expect("s1 add");
    let s3 = added.find("songIdToAdd=s3").expect("s3 add");
    let s2 = added.find("songIdToAdd=s2").expect("s2 add");
    assert!(s1 < s3 && s3 < s2, "new order: {added}");
    assert!(
        requests
            .iter()
            .any(|request| request.contains("getPlaylist.view"))
    );
}

/// `playlist rm <name>` deletes a local M3U file and purges its row.
#[tokio::test]
async fn delete_playlist_removes_a_local_file_and_its_row() {
    let _guard = PLAYLIST_FOLDER_LOCK.lock().await;
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let root = std::env::temp_dir().join(format!("musika-delpl-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    crate::db::set_data_root(root.clone());

    let path = create_local(&dbs, "Delete Me", &["s1".into()])
        .await
        .unwrap();
    assert!(path.exists());
    let (id, name) = delete_playlist(&dbs, "Delete Me").await.unwrap();
    assert_eq!(name, "Delete Me");
    assert!(!id.is_empty());
    assert!(!path.exists(), "the M3U file is removed");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM playlist")
        .fetch_one(&playlist)
        .await
        .unwrap();
    assert_eq!(count, 0, "the scanned playlist row is gone");
    assert!(delete_playlist(&dbs, "Delete Me").await.is_err());

    _ = std::fs::remove_dir_all(root);
}

/// Server playlist deletion calls deletePlaylist and refreshes the list.
#[tokio::test]
async fn delete_playlist_removes_a_server_playlist() {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    let credentials = playlist_pool().await;
    sqlx::migrate!("./migrations")
        .run(&credentials)
        .await
        .unwrap();
    crate::crypto::use_test_key();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let mut requests: Vec<String> = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while requests.len() < 2 && Instant::now() < deadline {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            _ = socket.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buffer = [0u8; 8192];
            let read = socket.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let body = if request.contains("getPlaylists.view") {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1","playlists":{"playlist":[]}}}"#
            } else {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1"}}"#
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).expect("head");
            socket.write_all(body.as_bytes()).expect("body");
            socket.flush().expect("flush");
            requests.push(request);
        }
        requests
    });

    let server_url = format!("http://{addr}");
    crate::sqlite::save_credentials(&credentials, "alice", "secret", &server_url, "navidrome")
        .await
        .unwrap();

    let library = playlist_pool().await;
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, fetched_at)
         VALUES ('pl1', 'subsonic', 'Gone', 2, 0)",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let dbs = dbs_with_credentials(&credentials, &library, &playlist);

    let (id, name) = delete_playlist(&dbs, "pl1").await.unwrap();
    assert_eq!((id.as_str(), name.as_str()), ("pl1", "Gone"));
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM playlist")
        .fetch_one(&playlist)
        .await
        .unwrap();
    assert_eq!(count, 0, "the refreshed list purges the deleted playlist");

    let requests = server.join().expect("server thread");
    assert!(
        requests
            .iter()
            .any(|request| request.contains("deletePlaylist.view")),
        "{requests:?}"
    );
    assert!(
        requests
            .iter()
            .any(|request| request.contains("getPlaylists.view")),
        "{requests:?}"
    );
}

/// `playlist add queue;` saves the queue through the resolved-id append path:
/// order follows the queue, blank ids are ignored, duplicates collapse (the
/// same rule every other `playlist add` target gets), and an empty queue is an
/// error instead of a no-op rewrite.
#[tokio::test]
async fn add_queue_appends_in_order_and_collapses_duplicates() {
    let _guard = PLAYLIST_FOLDER_LOCK.lock().await;
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Artist', 1);
         INSERT INTO albums (id, artist_id, name, artist, song_count)
             VALUES ('al1', 'ar1', 'Album', 'Artist', 2);
         INSERT INTO songs
             (id, album_id, artist_id, title, artist, album, track, disc_number, duration, path)
         VALUES
             ('s1', 'al1', 'ar1', 'First', 'Artist', 'Album', 1, 1, 100, 'Music/first.flac'),
             ('s2', 'al1', 'ar1', 'Second', 'Artist', 'Album', 2, 1, 200, 'Music/second.flac');",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let root = std::env::temp_dir().join(format!("musika-queue-save-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    crate::db::set_data_root(root.clone());

    let path = create_local(&dbs, "Queue Mix", &["s1".into()])
        .await
        .unwrap();
    let paths = |text: &str| {
        parse_m3u(text)
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<_>>()
    };

    // Queue [s2, s1, s2] collapses to [s1, s2] (duplicates keep their last
    // position, like every other target) and the blank id is ignored.
    let (name, rows) = add_queue_to_playlist(
        &dbs,
        "Queue Mix",
        &["s2".into(), "s1".into(), "s2".into(), String::new()],
    )
    .await
    .unwrap();
    assert_eq!((name.as_str(), rows), ("Queue Mix", 2));
    assert_eq!(
        paths(&std::fs::read_to_string(&path).unwrap()),
        vec!["Music/first.flac", "Music/second.flac"]
    );

    // Saving the same queue again does not duplicate the playlist rows.
    let (_, rows) = add_queue_to_playlist(&dbs, "Queue Mix", &["s1".into(), "s2".into()])
        .await
        .unwrap();
    assert_eq!(rows, 2);
    assert_eq!(
        paths(&std::fs::read_to_string(&path).unwrap()),
        vec!["Music/first.flac", "Music/second.flac"]
    );

    // An empty queue and an unknown destination are reported, not written.
    assert!(add_queue_to_playlist(&dbs, "Queue Mix", &[]).await.is_err());
    assert!(
        add_queue_to_playlist(&dbs, "Queue Mix", &[String::new(), "  ".into()])
            .await
            .is_err()
    );
    assert!(
        add_queue_to_playlist(&dbs, "Missing", &["s1".into()])
            .await
            .is_err()
    );
    assert_eq!(
        paths(&std::fs::read_to_string(&path).unwrap()),
        vec!["Music/first.flac", "Music/second.flac"],
        "failed saves must not rewrite the playlist"
    );

    _ = std::fs::remove_dir_all(root);
}

/// A scan never rewrites the user's `.m3u` (N-15). Duplicate entries are
/// deduplicated for the stored rows only (first occurrence wins, unresolved
/// path lines deduplicated by normalized path) and the file keeps whatever the
/// user wrote; an explicit playlist edit is what cleans it.
#[tokio::test]
async fn scan_dedupes_rows_without_rewriting_the_user_file() {
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO songs (id, title, artist, album, duration, path) VALUES
             ('s1', 'First', 'Artist', 'Album', 100, 'Music/first.flac'),
             ('s2', 'Second', 'Artist', 'Album', 200, 'Music/second.flac')",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);

    let dir = std::env::temp_dir().join(format!("musika-m3u-dedup-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mix.m3u");
    let user_text = "#EXTM3U\n\
         #EXTINF:100,Artist - First\nMusic/first.flac\n\
         #EXTINF:200,Artist - Second\nMusic/second.flac\n\
         musika:song:s1\n\
         #EXTINF:100,Artist - First\n/elsewhere/first.flac\n\
         ghost.flac\n\
         ./ghost.flac\n";
    std::fs::write(&path, user_text).unwrap();

    let lists = scan_dir(&dbs, &dir).await.unwrap();
    assert_eq!(lists.len(), 1);
    assert_eq!(
        lists[0].subtitle, "M3U · 3 songs",
        "duplicates must not be counted"
    );

    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        user_text,
        "a scan is read-only: it must not rewrite the user's playlist file"
    );

    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT position, song_id FROM playlist_song
         WHERE playlist_id = 'm3u:mix.m3u' ORDER BY position",
    )
    .fetch_all(&playlist)
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![
            (0, Some("s1".to_string())),
            (1, Some("s2".to_string())),
            (2, None),
        ]
    );
    let (count, duration): (i64, i64) =
        sqlx::query_as("SELECT song_count, duration FROM playlist WHERE id = 'm3u:mix.m3u'")
            .fetch_one(&playlist)
            .await
            .unwrap();
    assert_eq!((count, duration), (3, 300));

    _ = std::fs::remove_dir_all(&dir);
}

/// A page whose cached rows hold a duplicate must dedupe the payload, fix the
/// cached rows and counts, and never show duplicate rows even when the server
/// cannot be reached (offline defense in depth).
#[tokio::test]
async fn page_hides_and_persists_deduplicated_cached_rows() {
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Artist', 1);
         INSERT INTO albums (id, artist_id, name, artist, song_count)
             VALUES ('al1', 'ar1', 'Album', 'Artist', 3);
         INSERT INTO songs
             (id, album_id, artist_id, title, artist, album, track, disc_number, duration, path)
         VALUES
             ('s1', 'al1', 'ar1', 'First', 'Artist', 'Album', 1, 1, 100, 'Music/a.flac'),
             ('s2', 'al1', 'ar1', 'Second', 'Artist', 'Album', 2, 1, 200, 'Music/b.flac'),
             ('s3', 'al1', 'ar1', 'Third', 'Artist', 'Album', 3, 1, 300, 'Music/c.flac');",
    )
    .execute(&library)
    .await
    .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE covers (
             id TEXT PRIMARY KEY, file TEXT NOT NULL, hash TEXT, content_type TEXT,
             size INTEGER, etag TEXT, last_modified TEXT, fetched_at TEXT NOT NULL);",
    )
    .execute(&library)
    .await
    .unwrap();

    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, duration, fetched_at)
         VALUES ('pl1', 'subsonic', 'Stale Mix', 4, 1000, 0)",
    )
    .execute(&playlist)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO playlist_song (playlist_id, position, song_id, title, duration) VALUES
             ('pl1', 0, 's1', 'First', 100),
             ('pl1', 1, 's2', 'Second', 200),
             ('pl1', 2, 's1', 'First', 100),
             ('pl1', 3, 's3', 'Third', 300)",
    )
    .execute(&playlist)
    .await
    .unwrap();

    // No credentials: the stale refetch cannot run, so the page only has the
    // cache to work with.
    let dbs = playlist_dbs(&library, &playlist);

    let (header, rows) = page(&dbs, "pl1", false).await.unwrap();
    assert_eq!(header.subtitle, "Playlist · 3 songs");
    let ids: Vec<&str> = rows.iter().map(|row| row.item.id.as_str()).collect();
    assert_eq!(ids, vec!["s1", "s2", "s3"], "keep first, drop later copies");

    let cached: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT position, song_id FROM playlist_song WHERE playlist_id = 'pl1' ORDER BY position",
    )
    .fetch_all(&playlist)
    .await
    .unwrap();
    assert_eq!(
        cached,
        vec![
            (0, Some("s1".to_string())),
            (1, Some("s2".to_string())),
            (2, Some("s3".to_string())),
        ],
        "the cached rows are persisted deduplicated"
    );
    let (count, duration): (i64, i64) =
        sqlx::query_as("SELECT song_count, duration FROM playlist WHERE id = 'pl1'")
            .fetch_one(&playlist)
            .await
            .unwrap();
    assert_eq!((count, duration), (3, 600));

    // The next load sees a consistent page: no repeat dedupe/refetch needed.
    let (header, rows) = page(&dbs, "pl1", false).await.unwrap();
    assert_eq!(header.subtitle, "Playlist · 3 songs");
    assert_eq!(rows.len(), 3);
}

/// A stale M3U file that an external editor left with duplicates cannot get
/// them written back by a move, an insert or a position delete: each write
/// path cleans the file before it writes.
#[tokio::test]
async fn local_move_insert_and_delete_clean_stale_duplicates() {
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO songs (id, title, artist, album, duration, path) VALUES
             ('s1', 'First', 'Artist', 'Album', 100, 'Music/first.flac'),
             ('s2', 'Second', 'Artist', 'Album', 200, 'Music/second.flac'),
             ('s3', 'Third', 'Artist', 'Album', 300, 'Music/third.flac')",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);

    let dir = std::env::temp_dir().join(format!("musika-m3u-stale-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mix.m3u");
    std::fs::write(&path, "#EXTM3U\nMusic/first.flac\nMusic/second.flac\n").unwrap();
    scan_dir(&dbs, &dir).await.unwrap();

    let paths = |text: &str| {
        parse_m3u(text)
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<_>>()
    };
    let written = || paths(&std::fs::read_to_string(&path).unwrap());

    // External edit after the scan: the file has a duplicate the cache missed.
    std::fs::write(
        &path,
        "#EXTM3U\nMusic/first.flac\nMusic/second.flac\nMusic/first.flac\n",
    )
    .unwrap();
    move_playlist_entry(&dbs, "mix.m3u", 0, 1).await.unwrap();
    assert_eq!(
        written(),
        vec!["Music/second.flac", "Music/first.flac"],
        "the move works on the deduplicated order and writes no duplicate"
    );

    // A paste at a position cleans the same stale duplicate.
    std::fs::write(
        &path,
        "#EXTM3U\nMusic/first.flac\nMusic/second.flac\nMusic/first.flac\n",
    )
    .unwrap();
    insert_song_ids_at(&dbs, "mix.m3u", 0, &["s3".into()])
        .await
        .unwrap();
    assert_eq!(
        written(),
        vec!["Music/third.flac", "Music/first.flac", "Music/second.flac"]
    );

    let rows: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT song_id FROM playlist_song WHERE playlist_id = 'm3u:mix.m3u' ORDER BY position",
    )
    .fetch_all(&playlist)
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![
            Some("s3".to_string()),
            Some("s1".to_string()),
            Some("s2".to_string())
        ]
    );

    // Deleting by position also removes a stale duplicate outside the deleted
    // row, so the rescan index matches the file.
    std::fs::write(
        &path,
        "#EXTM3U\nMusic/first.flac\nMusic/second.flac\nMusic/first.flac\n",
    )
    .unwrap();
    remove_playlist_positions(&dbs, "mix.m3u", &[0])
        .await
        .unwrap();
    assert_eq!(written(), vec!["Music/second.flac"]);

    _ = std::fs::remove_dir_all(&dir);
}

/// N-03: opening a page with duplicate server entries may rewrite the cached
/// rows, but it must never write the server copy. The explicit
/// `dedupe_playlist` action then removes only the later duplicate indexes
/// (never a remove-all/re-add pass), and a second run is a no-op.
#[tokio::test]
async fn page_read_does_not_clean_server_duplicates_and_explicit_dedupe_is_minimal() {
    let credentials = playlist_pool().await;
    sqlx::migrate!("./migrations")
        .run(&credentials)
        .await
        .unwrap();
    crate::crypto::use_test_key();

    let (server_url, server) = spawn_playlist_server(&["s1", "s2", "s1", "s3"], 6);
    crate::sqlite::save_credentials(&credentials, "alice", "secret", &server_url, "navidrome")
        .await
        .unwrap();

    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO artists (id, name, album_count) VALUES ('ar1', 'Artist', 1);
         INSERT INTO albums (id, artist_id, name, artist, song_count)
             VALUES ('al1', 'ar1', 'Album', 'Artist', 3);
         INSERT INTO songs
             (id, album_id, artist_id, title, artist, album, track, disc_number, duration, path)
         VALUES
             ('s1', 'al1', 'ar1', 'First', 'Artist', 'Album', 1, 1, 100, 'Music/a.flac'),
             ('s2', 'al1', 'ar1', 'Second', 'Artist', 'Album', 2, 1, 200, 'Music/b.flac'),
             ('s3', 'al1', 'ar1', 'Third', 'Artist', 'Album', 3, 1, 300, 'Music/c.flac');",
    )
    .execute(&library)
    .await
    .unwrap();

    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, duration, fetched_at)
         VALUES ('pl1', 'subsonic', 'Mix', 4, 1000, 0)",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let dbs = dbs_with_credentials(&credentials, &library, &playlist);

    // The page sees the duplicate server order and stores the deduplicated
    // rows, but the first request is a plain read.
    let (header, rows) = page(&dbs, "pl1", false).await.unwrap();
    assert_eq!(header.subtitle, "Playlist · 3 songs");
    let ids: Vec<&str> = rows.iter().map(|row| row.item.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["s1", "s2", "s3"],
        "keep first, drop the later copy"
    );

    let cached: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT position, song_id FROM playlist_song WHERE playlist_id = 'pl1' ORDER BY position",
    )
    .fetch_all(&playlist)
    .await
    .unwrap();
    assert_eq!(
        cached,
        vec![
            (0, Some("s1".to_string())),
            (1, Some("s2".to_string())),
            (2, Some("s3".to_string())),
        ]
    );

    // Explicit user action: one removal (raw index 2), no add.
    let removed = dedupe_playlist(&dbs, "pl1").await.unwrap();
    assert_eq!(removed, 1, "only the later duplicate copy is removed");
    assert_eq!(
        dedupe_playlist(&dbs, "pl1").await.unwrap(),
        0,
        "the cleaned server has no duplicates left"
    );

    let requests = server.join().expect("server thread").requests;
    assert!(
        requests[0].contains("getPlaylist.view"),
        "the page only reads the playlist: {requests:?}"
    );
    assert!(
        requests[1].contains("getPlaylist.view"),
        "the explicit dedupe fetches the raw order: {requests:?}"
    );
    let updates: Vec<&String> = requests
        .iter()
        .filter(|request| request.contains("updatePlaylist.view"))
        .collect();
    assert_eq!(updates.len(), 1, "one minimal removal pass: {requests:?}");
    assert_eq!(
        updates[0].matches("songIndexToRemove=").count(),
        1,
        "not a remove-all pass: {updates:?}"
    );
    assert!(updates[0].contains("songIndexToRemove=2"), "{updates:?}");
    assert!(
        !updates[0].contains("songIdToAdd="),
        "dedupe removes entries, it never re-adds them: {updates:?}"
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.contains("songIdToAdd="))
            .count(),
        0,
        "no request in the page/dedupe flow re-adds songs: {requests:?}"
    );
    assert!(
        !requests[0].contains("updatePlaylist.view"),
        "the page request itself must not write the server copy: {requests:?}"
    );
    assert!(
        requests
            .iter()
            .any(|request| request.contains("getPlaylists.view")),
        "the list counts are refreshed: {requests:?}"
    );
}

/// A move fetches the raw server order first, so a stale cached duplicate
/// cannot leak into the remove/re-add rebuild.
#[tokio::test]
async fn server_move_with_a_duplicated_cache_writes_no_duplicates() {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    let credentials = playlist_pool().await;
    sqlx::migrate!("./migrations")
        .run(&credentials)
        .await
        .unwrap();
    crate::crypto::use_test_key();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let mut requests: Vec<String> = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut playlist_hits = 0;
        while requests.len() < 5 && Instant::now() < deadline {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            _ = socket.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buffer = [0u8; 8192];
            let read = socket.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let body = if request.contains("getPlaylist.view") {
                let entry = if playlist_hits == 0 {
                    r#"[{"id":"s2","title":"Second"},{"id":"s1","title":"First"},{"id":"s3","title":"Third"}]"#
                } else {
                    r#"[{"id":"s1","title":"First"},{"id":"s2","title":"Second"},{"id":"s3","title":"Third"}]"#
                };
                playlist_hits += 1;
                format!(
                    r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1","playlist":{{"entry":{entry}}}}}}}"#
                )
            } else if request.contains("getPlaylists.view") {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1","playlists":{"playlist":[{"id":"pl1","name":"Mix","songCount":3,"duration":500}]}}}"#.to_string()
            } else {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1"}}"#.to_string()
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).expect("head");
            socket.write_all(body.as_bytes()).expect("body");
            socket.flush().expect("flush");
            requests.push(request);
        }
        requests
    });

    let server_url = format!("http://{addr}");
    crate::sqlite::save_credentials(&credentials, "alice", "secret", &server_url, "navidrome")
        .await
        .unwrap();

    let library = playlist_pool().await;
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, duration, fetched_at)
         VALUES ('pl1', 'subsonic', 'Mix', 4, 700, 0)",
    )
    .execute(&playlist)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO playlist_song (playlist_id, position, song_id, title) VALUES
             ('pl1', 0, 's1', 'First'),
             ('pl1', 1, 's2', 'Second'),
             ('pl1', 2, 's1', 'First'),
             ('pl1', 3, 's3', 'Third')",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let dbs = dbs_with_credentials(&credentials, &library, &playlist);

    move_playlist_entry(&dbs, "pl1", 0, 1).await.unwrap();

    let cached: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT song_id FROM playlist_song WHERE playlist_id = 'pl1' ORDER BY position",
    )
    .fetch_all(&playlist)
    .await
    .unwrap();
    assert_eq!(
        cached,
        vec![
            Some("s1".to_string()),
            Some("s2".to_string()),
            Some("s3".to_string())
        ],
        "the fresh server order drove the move"
    );
    let count: i64 = sqlx::query_scalar("SELECT song_count FROM playlist WHERE id = 'pl1'")
        .fetch_one(&playlist)
        .await
        .unwrap();
    assert_eq!(count, 3);

    let requests = server.join().expect("server thread");
    let add = requests
        .iter()
        .find(|request| request.contains("songIdToAdd="))
        .expect("add request");
    assert_eq!(
        add.matches("songIdToAdd=s1").count(),
        1,
        "a stale duplicate is never written back: {add}"
    );
    let first = add.find("songIdToAdd=s1").expect("s1 add");
    let second = add.find("songIdToAdd=s2").expect("s2 add");
    let third = add.find("songIdToAdd=s3").expect("s3 add");
    assert!(first < second && second < third, "moved order: {add}");
    let remove = requests
        .iter()
        .find(|request| request.contains("songIndexToRemove="))
        .expect("index removal");
    assert_eq!(remove.matches("songIndexToRemove=").count(), 3, "{remove}");
}

#[tokio::test]
async fn page_prefers_entry_collage_over_a_low_res_provider_cover() {
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE covers (
             id TEXT PRIMARY KEY, file TEXT NOT NULL, hash TEXT, content_type TEXT,
             size INTEGER, etag TEXT, last_modified TEXT, fetched_at TEXT NOT NULL);
         INSERT INTO albums (id, artist_id, name, artist, song_count)
             VALUES ('al1', NULL, 'Album', 'Artist', 2);
         INSERT INTO songs (id, album_id, title, artist, album, duration, cover_art)
             VALUES ('s1', 'al1', 'One', 'Artist', 'Album', 10, 'dc-1'),
                    ('s2', 'al1', 'Two', 'Artist', 'Album', 20, 'dc-1');",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO playlist (id, source, name, song_count, duration, cover_art, fetched_at)
             VALUES ('pl1', 'subsonic', 'Mix', 2, 30, 'pl-cover', 0);
         INSERT INTO playlist_song (playlist_id, position, song_id, title, cover_art)
             VALUES ('pl1', 0, 's1', 'One', 'dc-1'),
                    ('pl1', 1, 's2', 'Two', 'dc-1');",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let (header, rows) = page(&dbs, "pl1", false).await.unwrap();
    assert_eq!(header.collage.len(), 1, "one unique album entry");
    assert_eq!(header.collage_art, vec!["dc-1".to_string()]);
    assert_eq!(header.cover_art, "dc-1");
    assert_eq!(rows.len(), 2);
}

#[tokio::test]
async fn page_fallback_collage_does_not_depend_on_cover_cache_warming() {
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE covers (
             id TEXT PRIMARY KEY, file TEXT NOT NULL, hash TEXT, content_type TEXT,
             size INTEGER, etag TEXT, last_modified TEXT, fetched_at TEXT NOT NULL);
         INSERT INTO albums (id, artist_id, name, artist, song_count)
             VALUES ('al1', NULL, 'A', 'Artist', 2), ('al2', NULL, 'B', 'Artist', 1);
         INSERT INTO songs (id, album_id, title, artist, album, duration, cover_art)
             VALUES ('s1', 'al1', 'One', 'Artist', 'A', 10, 'dc-1'),
                    ('s2', 'al1', 'Two', 'Artist', 'A', 20, 'dc-1'),
                    ('s3', 'al2', 'Three', 'Artist', 'B', 30, 'dc-2');",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO playlist (id, source, name, song_count, duration, fetched_at)
             VALUES ('pl1', 'subsonic', 'Mix', 3, 60, 0);
         INSERT INTO playlist_song (playlist_id, position, song_id, title, cover_art)
             VALUES ('pl1', 0, 's1', 'One', 'dc-1'),
                    ('pl1', 1, 's2', 'Two', 'dc-1'),
                    ('pl1', 2, 's3', 'Three', 'dc-2');",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let (first, _) = page(&dbs, "pl1", false).await.unwrap();
    let (second, _) = page(&dbs, "pl1", false).await.unwrap();
    assert_eq!(first.collage.len(), 2, "one pane per unique album");
    assert_eq!(
        first.collage_art,
        vec!["dc-1".to_string(), "dc-2".to_string()]
    );
    assert_eq!(first.collage, second.collage);
    assert_eq!(first.collage_remote, second.collage_remote);
}

#[tokio::test]
async fn page_uses_provider_cover_only_when_no_entry_cover_exists() {
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE covers (
             id TEXT PRIMARY KEY, file TEXT NOT NULL, hash TEXT, content_type TEXT,
             size INTEGER, etag TEXT, last_modified TEXT, fetched_at TEXT NOT NULL);",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO playlist (id, source, name, song_count, cover_art, fetched_at)
             VALUES ('pl1', 'subsonic', 'Mix', 1, 'pl-cover', 0);
         INSERT INTO playlist_song (playlist_id, position, song_id, title, cover_art)
             VALUES ('pl1', 0, 'missing', 'One', NULL);",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let (header, rows) = page(&dbs, "pl1", false).await.unwrap();
    assert_eq!(header.collage, vec![String::new()]);
    assert_eq!(header.collage_art, vec!["pl-cover".to_string()]);
    assert_eq!(header.cover_art, "pl-cover");
    assert_eq!(rows.len(), 1);
}

#[tokio::test]
async fn referenced_cover_ids_include_playlist_and_entry_art() {
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO playlist (id, source, name, song_count, cover_art, fetched_at)
             VALUES ('pl1', 'subsonic', 'Mix', 1, 'pl-cover', 0);
         INSERT INTO playlist_song (playlist_id, position, song_id, title, cover_art)
             VALUES ('pl1', 0, 's1', 'One', 'dc-1');",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let ids = referenced_cover_ids(&playlist).await.unwrap();
    assert!(ids.contains("pl-cover"));
    assert!(ids.contains("dc-1"));
}

#[test]
fn playlist_rows_fall_back_to_a_resolvable_library_cover() {
    let entry = "entry-cover".to_string();
    let library = "library-cover".to_string();
    let covers = std::collections::HashMap::from([(
        library.clone(),
        "file:///covers/library.jpg".to_string(),
    )]);
    let remotes = std::collections::HashMap::from([(
        "remote-cover".to_string(),
        "https://server/getCoverArt?id=remote".to_string(),
    )]);

    // A stale entry id must not blank out the warmed library art.
    assert_eq!(
        playlist_row_cover(Some(&entry), Some(&library), &covers, &remotes),
        Some(&library)
    );
    // The entry cover wins when it is locally cached...
    assert_eq!(
        playlist_row_cover(
            Some(&entry),
            Some(&library),
            &std::collections::HashMap::from([(
                entry.clone(),
                "file:///covers/entry.jpg".to_string(),
            )]),
            &remotes,
        ),
        Some(&entry)
    );
    // ...or has a provider fallback.
    assert_eq!(
        playlist_row_cover(
            Some(&"remote-cover".to_string()),
            Some(&library),
            &covers,
            &remotes,
        ),
        Some(&"remote-cover".to_string())
    );
    // Nothing resolvable preserves the entry preference.
    assert_eq!(
        playlist_row_cover(
            Some(&entry),
            Some(&library),
            &std::collections::HashMap::new(),
            &std::collections::HashMap::new(),
        ),
        Some(&entry)
    );
    assert_eq!(playlist_row_cover(None, None, &covers, &remotes), None);
}

/// A long server playlist is rewritten in bounded `updatePlaylist` batches:
/// one remove/add pair is not allowed to grow the query string past proxy
/// limits, and the add order survives the chunks.
#[tokio::test]
async fn server_edits_batch_a_long_playlist() {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    let credentials = playlist_pool().await;
    sqlx::migrate!("./migrations")
        .run(&credentials)
        .await
        .unwrap();
    crate::crypto::use_test_key();

    let entries: Vec<String> = (0..130)
        .map(|index| format!(r#"{{"id":"s{index:03}","title":"T{index:03}"}}"#))
        .collect();
    let playlist_body = format!(
        r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1","playlist":{{"entry":[{}]}}}}}}"#,
        entries.join(",")
    );
    let list_body = r#"{"subsonic-response":{"status":"ok","version":"1.16.1","playlists":{"playlist":[{"id":"pl1","name":"Long","songCount":130}]}}}"#;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let mut requests: Vec<String> = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while requests.len() < 9 && Instant::now() < deadline {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            _ = socket.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buffer = [0u8; 16384];
            let read = socket.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let body = if request.contains("getPlaylist.view") {
                playlist_body.as_str()
            } else if request.contains("getPlaylists.view") {
                list_body
            } else {
                r#"{"subsonic-response":{"status":"ok","version":"1.16.1"}}"#
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).expect("head");
            socket.write_all(body.as_bytes()).expect("body");
            socket.flush().expect("flush");
            requests.push(request);
        }
        requests
    });

    let server_url = format!("http://{addr}");
    crate::sqlite::save_credentials(&credentials, "alice", "secret", &server_url, "navidrome")
        .await
        .unwrap();

    let library = playlist_pool().await;
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO playlist (id, source, name, song_count, duration, fetched_at)
         VALUES ('pl1', 'subsonic', 'Long', 130, 1, 0)",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let mut tx = playlist.begin().await.unwrap();
    for index in 0..130 {
        sqlx::query(
            "INSERT INTO playlist_song (playlist_id, position, song_id, title)
             VALUES ('pl1', ?1, ?2, ?3)",
        )
        .bind(index)
        .bind(format!("s{index:03}"))
        .bind(format!("T{index:03}"))
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    let dbs = dbs_with_credentials(&credentials, &library, &playlist);

    insert_song_ids_at(&dbs, "pl1", 1, &["s999".to_string()])
        .await
        .unwrap();

    let requests = server.join().expect("server thread");
    let updates: Vec<&String> = requests
        .iter()
        .filter(|request| request.contains("updatePlaylist.view"))
        .collect();
    let removes: Vec<&&String> = updates
        .iter()
        .filter(|request| request.contains("songIndexToRemove="))
        .collect();
    let adds: Vec<&&String> = updates
        .iter()
        .filter(|request| request.contains("songIdToAdd="))
        .collect();
    assert_eq!((removes.len(), adds.len()), (3, 3), "{updates:?}");
    assert!(removes[0].contains("songIndexToRemove=129"), "{removes:?}");
    assert!(
        removes
            .last()
            .is_some_and(|request| request.contains("songIndexToRemove=0")),
        "{removes:?}"
    );
    for request in &removes {
        assert_le_batch(request);
    }
    for request in &adds {
        assert_le_batch(request);
    }

    let added: Vec<&str> = adds
        .iter()
        .flat_map(|request| request.split("songIdToAdd=").skip(1))
        .map(|tail| {
            tail.split(|ch: char| ch == '&' || ch.is_whitespace())
                .next()
                .unwrap_or_default()
        })
        .collect();
    assert_eq!(added.len(), 131);
    assert_eq!(&added[..3], ["s000", "s999", "s001"]);
    assert_eq!(added.last().copied(), Some("s129"));
}

fn assert_le_batch(request: &str) {
    for key in ["songIndexToRemove=", "songIdToAdd="] {
        let count = request.matches(key).count();
        assert!(count <= 64, "{key} batch has {count} ids: {request}");
    }
}

/// Search rows carry the same playlist artwork as the Playlists scope. The
/// provider URL is the fallback while the local thumb is cold; resolving it
/// also queues the on-demand cover cache write.
#[tokio::test]
async fn search_rows_include_playlist_cover_fallbacks() {
    let credentials = playlist_pool().await;
    sqlx::migrate!("./migrations")
        .run(&credentials)
        .await
        .unwrap();
    crate::crypto::use_test_key();
    crate::sqlite::save_credentials(
        &credentials,
        "alice",
        "secret",
        "http://server.test",
        "navidrome",
    )
    .await
    .unwrap();
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE covers (
             id TEXT PRIMARY KEY, file TEXT NOT NULL, hash TEXT, content_type TEXT,
             size INTEGER, etag TEXT, last_modified TEXT, fetched_at TEXT NOT NULL);",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO playlist (id, source, name, cover_art, song_count, duration, fetched_at)
             VALUES ('pl1', 'subsonic', 'Mix', 'pl-cover', 2, 200, 0);",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let dbs = dbs_with_credentials(&credentials, &library, &playlist);

    let hits = search_rows(&dbs, "mix", 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].name, "Mix");
    assert!(
        hits[0].cover.contains("getCoverArt"),
        "provider fallback: {}",
        hits[0].cover
    );
    assert!(
        hits[0].cover_remote.contains("getCoverArt"),
        "provider fallback: {}",
        hits[0].cover_remote
    );
    assert!(
        hits[0].cover_remote.contains("id=pl-cover"),
        "playlist cover id: {}",
        hits[0].cover_remote
    );
}

/// N-03: the server cleanup addresses exactly the later duplicate copies,
/// keep-first — the other entries keep their positions.
#[test]
fn duplicate_entry_indexes_are_minimal_and_keep_the_first_copy() {
    let raw = ["s1", "s2", "s1", "s3", "s1", "s2"]
        .map(String::from)
        .to_vec();
    assert_eq!(
        duplicate_entry_indexes(&raw),
        vec![2, 4, 5],
        "only the later copies are removed"
    );
    assert!(duplicate_entry_indexes(&["s1".into(), "s2".into()]).is_empty());
    assert!(duplicate_entry_indexes(&[]).is_empty());
}

/// N-15: LIKE wildcards in a search query match themselves; only the SQL
/// pattern wrapping adds `%`.
#[test]
fn like_contains_escapes_wildcards() {
    assert_eq!(like_contains("mix"), "%mix%");
    assert_eq!(like_contains("  mix  "), "%mix%");
    assert_eq!(like_contains("100%"), "%100\\%%");
    assert_eq!(like_contains("a_b"), "%a\\_b%");
    // A backslash in the query is escaped too, so the pattern stays valid.
    assert_eq!(like_contains("a\\b"), "%a\\\\b%");
}

/// The escaped pattern is what `search_rows` binds, so a playlist named
/// `100%` only matches a literal percent sign and `_` is not "any character".
#[tokio::test]
async fn search_rows_treats_like_wildcards_as_literals() {
    let library = playlist_pool().await;
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO playlist (id, source, name, song_count, fetched_at) VALUES
             ('p1', 'subsonic', '100% Pure', 1, 0),
             ('p2', 'subsonic', '100x Pure', 1, 0),
             ('p3', 'subsonic', 'under_score', 1, 0),
             ('p4', 'subsonic', 'underXscore', 1, 0);",
    )
    .execute(&playlist)
    .await
    .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let names =
        |hits: Vec<PlaylistHit>| -> Vec<String> { hits.into_iter().map(|hit| hit.name).collect() };

    assert_eq!(
        names(search_rows(&dbs, "100%", 10).await.unwrap()),
        vec!["100% Pure".to_string()],
        "the percent sign is literal, not a wildcard"
    );
    assert_eq!(
        names(search_rows(&dbs, "under_", 10).await.unwrap()),
        vec!["under_score".to_string()],
        "the underscore is literal, not 'any character'"
    );
    assert_eq!(
        names(search_rows(&dbs, "%", 10).await.unwrap()),
        vec!["100% Pure".to_string()]
    );
}

/// N-21: the sanitizer is many-to-one, so names that both map to `A-B` must
/// get distinct file names while a plain name keeps its readable file name and
/// re-saving the same name still targets the same file.
#[test]
fn m3u_filenames_do_not_collide_after_sanitizing() {
    assert_eq!(m3u_filename("Road Trip"), "Road Trip.m3u");
    assert_eq!(m3u_filename("Road Trip"), m3u_filename("Road Trip"));

    let slash = m3u_filename("A/B");
    let colon = m3u_filename("A:B");
    assert_ne!(
        slash, colon,
        "colliding slugs must not overwrite each other"
    );
    assert!(slash.starts_with("A-B-"), "{slash}");
    assert!(colon.starts_with("A-B-"), "{colon}");
    assert!(slash.ends_with(".m3u"), "{slash}");
    assert_eq!(m3u_filename("A/B"), slash, "the file name is stable");
    // An all-unsafe name still gets a deterministic, unique file.
    let dots = m3u_filename("...");
    assert!(dots.starts_with("Playlist-"), "{dots}");
    assert_ne!(dots, m3u_filename("///"));
}

/// End to end for N-21: creating playlists whose names sanitize alike leaves
/// both files (and both playlist rows) intact instead of overwriting one.
#[tokio::test]
async fn colliding_playlist_names_write_separate_files() {
    let _guard = PLAYLIST_FOLDER_LOCK.lock().await;
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO songs (id, title, artist, album, duration, path) VALUES
             ('s1', 'First', 'Artist', 'Album', 100, 'Music/first.flac'),
             ('s2', 'Second', 'Artist', 'Album', 200, 'Music/second.flac')",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let root = std::env::temp_dir().join(format!("musika-name-collision-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    crate::db::set_data_root(root.clone());

    let slash = create_local(&dbs, "A/B", &["s1".into()]).await.unwrap();
    let colon = create_local(&dbs, "A:B", &["s2".into()]).await.unwrap();
    assert_ne!(slash, colon, "the two playlists must own separate files");
    assert!(slash.is_file() && colon.is_file());
    let first = std::fs::read_to_string(&slash).unwrap();
    let second = std::fs::read_to_string(&colon).unwrap();
    assert!(first.contains("Music/first.flac"), "{first}");
    assert!(!first.contains("Music/second.flac"), "{first}");
    assert!(second.contains("Music/second.flac"), "{second}");

    // Re-saving the first name targets (and overwrites) its own file again.
    let again = create_local(&dbs, "A/B", &["s1".into()]).await.unwrap();
    assert_eq!(again, slash);
    let lists = list(&dbs).await.unwrap();
    assert_eq!(lists.len(), 2, "both playlists stay listed");

    _ = std::fs::remove_dir_all(root);
}

/// N-15: playlist writes go through temp+rename, so the directory never keeps
/// a temp file behind and an overwrite replaces the body in one step.
#[tokio::test]
async fn playlist_writes_are_atomic_and_leave_no_temp_files() {
    let dir = std::env::temp_dir().join(format!("musika-m3u-atomic-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mix.m3u");
    let entries = parse_m3u("#EXTM3U\n#EXTINF:100,Artist - First\nMusic/first.flac\n");

    write_m3u_entries(&path, &entries).await.unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("#EXTM3U\n"));
    assert!(text.contains("Music/first.flac"), "{text}");
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(
        names,
        vec!["mix.m3u".to_string()],
        "the temp file is renamed away, never left in the folder"
    );

    write_m3u_entries(&path, &[]).await.unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "#EXTM3U\n");

    _ = std::fs::remove_dir_all(&dir);
}

/// N-15: `remove_local_m3u` matches app-owned `musika:song:<id>` lines by id
/// even when the song is not in the local library (a server-only track saved
/// from a radio), which path/name resolution alone cannot see.
#[tokio::test]
async fn remove_local_m3u_drops_app_owned_song_ids() {
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);

    let dir = std::env::temp_dir().join(format!("musika-musika-song-rm-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mix.m3u");
    std::fs::write(
        &path,
        "#EXTM3U\nmusika:song:server-only\nMusic/unknown.flac\n",
    )
    .unwrap();

    remove_local_m3u(&dbs, &path, &["server-only".into()], "mix.m3u")
        .await
        .unwrap();
    let paths: Vec<String> = parse_m3u(&std::fs::read_to_string(&path).unwrap())
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    assert_eq!(paths, vec!["Music/unknown.flac".to_string()]);
    // A second removal finds nothing and reports it instead of rewriting.
    assert!(
        remove_local_m3u(&dbs, &path, &["server-only".into()], "mix.m3u")
            .await
            .is_err()
    );

    _ = std::fs::remove_dir_all(&dir);
}

/// N-03: the local half of the explicit dedupe action rewrites a duplicated
/// M3U keep-first, and only when the user asks for it.
#[tokio::test]
async fn dedupe_playlist_cleans_a_duplicated_local_m3u_on_request() {
    let library = playlist_pool().await;
    sqlx::migrate!("./migrations_library")
        .run(&library)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO songs (id, title, artist, album, duration, path) VALUES
             ('s1', 'First', 'Artist', 'Album', 100, 'Music/first.flac'),
             ('s2', 'Second', 'Artist', 'Album', 200, 'Music/second.flac')",
    )
    .execute(&library)
    .await
    .unwrap();
    let playlist = playlist_pool().await;
    sqlx::migrate!("./migrations_playlist")
        .run(&playlist)
        .await
        .unwrap();
    let dbs = playlist_dbs(&library, &playlist);
    let dir = std::env::temp_dir().join(format!("musika-m3u-explicit-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mix.m3u");
    let user_text = "#EXTM3U\nMusic/first.flac\nMusic/second.flac\nMusic/first.flac\n";
    std::fs::write(&path, user_text).unwrap();
    scan_dir(&dbs, &dir).await.unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), user_text);

    assert_eq!(dedupe_playlist(&dbs, "mix.m3u").await.unwrap(), 1);
    let paths: Vec<String> = parse_m3u(&std::fs::read_to_string(&path).unwrap())
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    assert_eq!(
        paths,
        vec![
            "Music/first.flac".to_string(),
            "Music/second.flac".to_string()
        ]
    );
    assert_eq!(dedupe_playlist(&dbs, "mix.m3u").await.unwrap(), 0);

    _ = std::fs::remove_dir_all(&dir);
}
