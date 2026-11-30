//! Radio playback and Radio Tool requests.

use super::*;

impl Bridge {
    pub fn quick_radio(&self, kind: String, id: String) {
        self.play_radio(kind, id, 0);
    }

    pub fn play_radio(&self, kind: String, id: String, start_index: usize) {
        let tx = self.tx.clone();
        let offline = self.offline();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            emit_queue_pair(
                &tx,
                crate::radio::tracks(&dbs, &kind, &id, start_index as i64, offline)
                    .await
                    .map(|(tracks, start)| (tracks, start as usize)),
                "Could not start radio",
            );
        });
    }

    /// Radio Tool: save the generated rows locally and post them as a
    /// Subsonic/Navidrome playlist. A local-only success is still reported.
    pub fn save_radio(&self, seed_kind: String, seed_id: String, name: String) {
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            match crate::radio::save_radio(&dbs, &seed_kind, &seed_id, &name).await {
                Ok(saved) => {
                    _ = tx.send(Event::RadioSaved {
                        name: saved.name,
                        offline: false,
                        remote_error: saved.remote_error,
                    });
                }
                Err(err) => {
                    _ = tx.send(Event::Error(format!("Could not save radio: {err:#}")));
                }
            }
        });
    }

    /// Radio Tool: download every generated row. Best-effort per song, like
    /// the artist-container download.
    pub fn download_radio(&self, seed_kind: String, seed_id: String) {
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let rows = match crate::radio::radio_rows(&dbs, &seed_kind, &seed_id).await {
                Ok(rows) => rows,
                Err(err) => {
                    _ = tx.send(Event::Error(format!("Could not load radio: {err:#}")));
                    return;
                }
            };
            if rows.is_empty() {
                _ = tx.send(Event::Error(
                    "This radio has no songs to download.".to_string(),
                ));
                return;
            }
            let songs: Vec<String> = rows.into_iter().map(|row| row.id).collect();
            let worker = dbs.clone();
            let mut failed = 0usize;
            let mut first_err: Option<String> = None;
            crate::fanout::for_each_windowed(
                &songs,
                crate::playback_settings::current().download_window(),
                move |song| {
                    let dbs = worker.clone();
                    async move { crate::media_actions::download_one(&dbs, &song).await }
                },
                |_song, result| {
                    if let Err(err) = result {
                        failed += 1;
                        if first_err.is_none() {
                            first_err = Some(format!("{err:#}"));
                        }
                    }
                },
            )
            .await;
            if let Some(first_err) = first_err {
                _ = tx.send(Event::Error(format!(
                    "{failed} radio track download(s) failed: {first_err}"
                )));
            }
            send_download_settled(&tx);
        });
    }

    /// Radio Tool: replace the queue with a shuffled copy of the generated
    /// rows.
    pub fn shuffle_radio(&self, seed_kind: String, seed_id: String) {
        let tx = self.tx.clone();
        let offline = self.offline();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            emit_queue(
                &tx,
                crate::radio::shuffled_tracks(&dbs, &seed_kind, &seed_id, offline).await,
                0,
                "Could not shuffle the radio",
            );
        });
    }

    /// Radio Tool: append the whole generated queue without replacing what is
    /// already playing.
    pub fn queue_add_radio(&self, seed_kind: String, seed_id: String) {
        let tx = self.tx.clone();
        let offline = self.offline();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let tracks = match crate::radio::tracks(&dbs, &seed_kind, &seed_id, 0, offline).await {
                Ok((tracks, _)) => tracks,
                Err(err) => {
                    _ = tx.send(Event::Error(format!(
                        "Could not add the radio to the queue: {err:#}"
                    )));
                    return;
                }
            };
            emit_append(&tx, Ok(tracks), "Could not add the radio to the queue");
        });
    }

    pub fn quick_go_album(&self, song_id: String) {
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let Ok(Some(song)) = crate::library::song(&dbs.library, &song_id).await else {
                return;
            };
            let Some(album_id) = song.album_id else {
                return;
            };
            _ = tx.send(Event::OpenPage {
                descriptor: crate::model::PageDescriptor::new(
                    crate::model::PageKind::Album,
                    album_id,
                ),
            });
        });
    }

    /// Search activation: open the album's artist page and reveal the album row.
    pub fn open_album_artist_reveal(&self, album_id: String) {
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let artist_id = crate::library::album_artist_id(&dbs.library, &album_id)
                .await
                .ok()
                .flatten();
            let (descriptor, row_kind) = match artist_id {
                Some(artist_id) => (
                    crate::model::PageDescriptor::new(crate::model::PageKind::Artist, artist_id),
                    crate::model::RowKind::Album,
                ),
                // No artist mapping: keep the album reachable.
                None => (
                    crate::model::PageDescriptor::new(
                        crate::model::PageKind::Album,
                        album_id.clone(),
                    ),
                    crate::model::RowKind::Album,
                ),
            };
            _ = tx.send(Event::OpenPageReveal {
                descriptor,
                row_kind,
                row_id: album_id,
            });
        });
    }
}

impl Bridge {
    /// `radio save --offline`: write only the app-owned local M3U.
    pub fn save_radio_local(&self, seed_kind: String, seed_id: String, name: String) {
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            match crate::radio::save_radio_local(&dbs, &seed_kind, &seed_id, &name).await {
                Ok(saved) => {
                    _ = tx.send(Event::RadioSaved {
                        name: saved.name,
                        offline: true,
                        remote_error: None,
                    });
                }
                Err(err) => {
                    _ = tx.send(Event::Error(format!("Could not save radio: {err:#}")));
                }
            }
        });
    }
}

impl Bridge {
    /// Resolve an album/song name through the search engine, then start radio.
    pub fn play_radio_query(&self, kind: String, query: String, start_index: usize) {
        let tx = self.tx.clone();
        let offline = self.offline();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let scope = if kind == "album" {
                crate::ipc_command::DownloadScope::Album
            } else {
                crate::ipc_command::DownloadScope::Track
            };
            let result = async {
                let id = crate::download_command::resolve_named_id(&dbs, scope, &query).await?;
                _ = tx.send(Event::OpenPage {
                    descriptor: crate::model::PageDescriptor::radio(kind.clone(), id.clone()),
                });
                crate::radio::tracks(&dbs, &kind, &id, start_index as i64, offline)
                    .await
                    .map(|(tracks, start)| (tracks, start as usize))
            }
            .await;
            emit_queue_pair(&tx, result, "Could not start radio");
        });
    }
}
