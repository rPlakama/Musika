//! End-to-end download-profile tests for `media_actions::download_one_as`.
//!
//! The download path writes through the process-wide media directory
//! (`MUSIKA_MEDIA_DIR`), so the real test runs in an isolated child process
//! with that variable pointed at a temp dir and a loopback server scripted for
//! the three requests of the scenario.

use super::common::*;

const CHILD_ENV: &str = "MUSIKA_TEST_DOWNLOAD_FORMAT_CHILD";
const SERVER_ENV: &str = "MUSIKA_TEST_DOWNLOAD_FORMAT_SERVER";
const CHILD_TEST: &str =
    "test::media_actions::download_one_fetches_the_configured_profile_and_upgrades_in_place";

const MP3_BYTES: &[u8] = b"fake-mp3-encode";
const FLAC_BYTES: &[u8] = b"fake-flac-original";

/// Scripted loopback Subsonic server for the download scenario.
///
/// Request 1: `/rest/stream` with `format=mp3` (MP3 320 download).
/// Request 2: `/rest/download` (Original download).
/// Request 3: `/rest/stream` with `format=opus`; answers a Subsonic error
/// envelope so the upgrade failure path is exercised.
fn spawn_download_server() -> (String, std::thread::JoinHandle<Vec<String>>) {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
    let address = listener.local_addr().expect("loopback address");
    listener
        .set_nonblocking(true)
        .expect("non-blocking listener");
    let base = format!("http://{address}");

    let handle = std::thread::spawn(move || {
        let mut requests = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(60);
        while requests.len() < 3 {
            if Instant::now() >= deadline {
                break;
            }
            let mut socket = match listener.accept() {
                Ok((socket, _)) => socket,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(_) => break,
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("read timeout");
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            while !buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                match socket.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => buffer.extend_from_slice(&chunk[..read]),
                }
            }
            let request = String::from_utf8_lossy(&buffer).to_string();

            let (content_type, body) = if request.contains("/rest/stream.view")
                && request.contains("format=opus")
            {
                (
                    "application/json",
                    br#"{"subsonic-response":{"status":"failed","error":{"code":44,"message":"Invalid API key"}}}"#
                        .as_slice(),
                )
            } else if request.contains("/rest/stream.view") && request.contains("format=mp3") {
                ("audio/mpeg", MP3_BYTES)
            } else if request.contains("/rest/download.view") {
                ("audio/flac", FLAC_BYTES)
            } else {
                (
                    "application/json",
                    br#"{"subsonic-response":{"status":"ok"}}"#.as_slice(),
                )
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).expect("response head");
            socket.write_all(body).expect("response body");
            _ = socket.flush();
            requests.push(request);
        }
        requests
    });

    (base, handle)
}

#[tokio::test]
async fn download_one_fetches_the_configured_profile_and_upgrades_in_place() {
    if std::env::var_os(CHILD_ENV).is_some() {
        child_download_scenario().await;
        return;
    }

    let media_dir = std::env::temp_dir().join(format!(
        "musika-download-format-{}-{}",
        std::process::id(),
        crate::consts::now_nanos()
    ));
    _ = std::fs::remove_dir_all(&media_dir);
    std::fs::create_dir_all(&media_dir).expect("media dir");
    let config_dir = std::env::temp_dir().join(format!(
        "musika-download-format-cfg-{}-{}",
        std::process::id(),
        crate::consts::now_nanos()
    ));
    std::fs::create_dir_all(&config_dir).expect("config dir");

    let (base, server) = spawn_download_server();
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .env("MUSIKA_MEDIA_DIR", &media_dir)
        .env("XDG_CONFIG_HOME", &config_dir)
        .env(CHILD_ENV, "1")
        .env(SERVER_ENV, &base)
        .args(["--exact", CHILD_TEST, "--nocapture"])
        .output()
        .expect("child test process");
    let requests = server.join().expect("loopback server");

    _ = std::fs::remove_dir_all(&media_dir);
    _ = std::fs::remove_dir_all(&config_dir);

    assert!(
        output.status.success(),
        "child download scenario failed\nstdout:\n{}\nstderr:\n{}\nrequests:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        requests.join("\n---\n"),
    );
    assert_eq!(requests.len(), 3, "{requests:?}");
    assert!(
        requests[0].contains("format=mp3") && requests[0].contains("maxBitRate=320"),
        "first fetch is MP3 320: {}",
        requests[0]
    );
    assert!(
        requests[1].starts_with("GET /rest/download.view"),
        "second fetch is the original file: {}",
        requests[1]
    );
    assert!(
        requests[2].contains("format=opus") && requests[2].contains("maxBitRate=256"),
        "third fetch asks for Opus 256: {}",
        requests[2]
    );
}

/// Child half: real download path against the loopback server.
async fn child_download_scenario() {
    use crate::playback_settings::DownloadFormat;

    crate::crypto::use_test_key();
    let base = std::env::var(SERVER_ENV).expect("server url");

    let library = crate::test::memory_pool(sqlx::migrate!("./migrations_library")).await;
    let media = crate::test::memory_pool(sqlx::migrate!("./migrations_media")).await;
    let dbs = dbs_with_media(&library, &media);
    crate::sqlite::save_credentials(&dbs.credentials, "alice", "secret", &base, "navidrome")
        .await
        .expect("seed credentials");
    sqlx::raw_sql(
        "INSERT INTO songs (id, title, suffix, size, bit_rate)
         VALUES ('dlfmt', 'Format Song', 'flac', 4321, 900);",
    )
    .execute(&dbs.library)
    .await
    .expect("seed song");

    let state_of = || {
        let dbs = dbs.clone();
        async move {
            let row: (String, String, String) =
                sqlx::query_as("SELECT quality, file, kind FROM media WHERE song_id = 'dlfmt'")
                    .fetch_one(&dbs.media)
                    .await
                    .expect("media row");
            let ledger: String =
                sqlx::query_scalar("SELECT state FROM download WHERE song_id = 'dlfmt'")
                    .fetch_one(&dbs.download)
                    .await
                    .expect("ledger row");
            (row, ledger)
        }
    };

    // 1. MP3 320: stream endpoint, `.mp3`, requested-quality key.
    assert_eq!(
        crate::media_actions::download_one_as(&dbs, "dlfmt", DownloadFormat::Mp3320)
            .await
            .expect("mp3 download"),
        crate::download::DONE
    );
    let (mp3_row, ledger) = state_of().await;
    assert_eq!(mp3_row.0, "download:mp3:320");
    assert_eq!(mp3_row.2, crate::media::KIND_PERMANENT);
    assert!(mp3_row.1.ends_with(".mp3"), "{mp3_row:?}");
    assert_eq!(ledger, crate::download::DONE);
    let mp3_path = crate::db::media_dir().expect("media dir").join(&mp3_row.1);
    assert_eq!(std::fs::read(&mp3_path).expect("mp3 blob"), MP3_BYTES);

    // 2. Original: `/download`, source suffix `.flac`, old `.mp3` removed.
    assert_eq!(
        crate::media_actions::download_one_as(&dbs, "dlfmt", DownloadFormat::Original)
            .await
            .expect("original download"),
        crate::download::DONE
    );
    let (flac_row, ledger) = state_of().await;
    assert_eq!(flac_row.0, "original");
    assert!(flac_row.1.ends_with(".flac"), "{flac_row:?}");
    assert_eq!(ledger, crate::download::DONE);
    let flac_path = crate::db::media_dir().expect("media dir").join(&flac_row.1);
    assert_eq!(std::fs::read(&flac_path).expect("flac blob"), FLAC_BYTES);
    assert!(
        !mp3_path.exists(),
        "the replaced profile's blob must be removed"
    );

    // A repeated request at the same profile is a cache hit: no network.
    assert_eq!(
        crate::media_actions::download_one_as(&dbs, "dlfmt", DownloadFormat::Original)
            .await
            .expect("matching profile"),
        crate::download::DONE
    );

    // 3. A failed upgrade keeps the old copy and its `done` ledger state.
    let err = crate::media_actions::download_one_as(&dbs, "dlfmt", DownloadFormat::Opus256)
        .await
        .expect_err("the opus request is scripted to fail");
    assert!(err.to_string().contains("Invalid API key"), "{err:#}");
    let (kept_row, ledger) = state_of().await;
    assert_eq!(kept_row, flac_row, "the previous blob row is untouched");
    assert_eq!(ledger, crate::download::DONE, "the old copy stays playable");
}
