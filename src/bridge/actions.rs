//! Quick action requests (favourite/rating/download/queue/shuffle).

use super::*;

use anyhow::Context as _;

use crate::model::{Row, RowKind};

impl Bridge {
    pub fn quick_favorite(&self, kind: String, id: String, on: bool) {
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let Some(row_kind) =
                RowKind::from_api_kind(&kind).filter(|kind| *kind != RowKind::Playlist)
            else {
                _ = tx.send(Event::Error(format!(
                    "Could not update the favourite: unknown favourite kind: {kind}"
                )));
                return;
            };
            quick_favorite_ids(&dbs, &tx, row_kind, std::slice::from_ref(&id), on).await;
        });
    }

    pub fn quick_rate(&self, kind: String, id: String, level: u8) {
        let level = level.min(5);
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let Some(row_kind) =
                RowKind::from_api_kind(&kind).filter(|kind| *kind != RowKind::Playlist)
            else {
                _ = tx.send(Event::Error(format!(
                    "Could not rate: unknown rating kind: {kind}"
                )));
                return;
            };
            let result = async {
                let client = crate::session::client(&dbs).await?;
                client.set_rating(&id, level).await?;
                match row_kind {
                    RowKind::Artist => {
                        crate::artist_user::set_rating(&dbs.artist_user, &id, level).await
                    }
                    RowKind::Album => {
                        crate::library::set_album_rating(&dbs.library, &id, level).await
                    }
                    RowKind::Song | RowKind::Playlist => Ok(()),
                }
            }
            .await;
            if let Err(err) = result {
                _ = tx.send(Event::Error(format!("Could not rate: {err:#}")));
                return;
            }
            _ = tx.send(Event::RowsPatched {
                kind: row_kind,
                id,
                starred: None,
                rating: Some(level),
            });
        });
    }

    pub fn quick_download(&self, kind: String, id: String, on: bool) {
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            // One settle for this row: the shared item body only emits the
            // optimistic start and the media/ledger work.
            let _settled = DownloadSettledGuard::new(tx.clone());
            if let Err(err) = quick_download_item(&dbs, &tx, &kind, &id, on).await {
                _ = tx.send(Event::Error(format!("{err:#}")));
            }
        });
    }

    pub fn quick_queue_add(&self, kind: String, id: String) {
        let tx = self.tx.clone();
        let offline = self.offline();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let queued = match RowKind::from_api_kind(&kind) {
                Some(RowKind::Playlist) => crate::queue::playlist_tracks(&dbs, &id, offline, 0)
                    .await
                    .map(|(tracks, _)| tracks),
                Some(row_kind) => {
                    crate::queue::quick_tracks(&dbs, row_kind.api_kind(), &id, offline).await
                }
                // Unknown kinds keep the pre-parse behaviour: the queue
                // helper rejects them with its own message.
                None => crate::queue::quick_tracks(&dbs, &kind, &id, offline).await,
            };
            emit_append(&tx, queued, "Could not add to queue");
        });
    }

    /// VI-8a: resolve the row clipboard and insert it at `at` in the live
    /// queue (paste below/above the queue cursor).
    pub fn paste_queue(&self, kind: String, ids: Vec<String>, at: usize) {
        let tx = self.tx.clone();
        let offline = self.offline();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            match crate::queue::quick_tracks_many(&dbs, &kind, &ids, offline).await {
                Ok(tracks) if tracks.is_empty() => {
                    _ = tx.send(Event::Error(
                        "Could not paste: no tracks matched the row clipboard".to_string(),
                    ));
                }
                Ok(tracks) => {
                    _ = tx.send(Event::QueuePaste { tracks, at });
                }
                Err(err) => {
                    _ = tx.send(Event::Error(format!("Could not paste: {err:#}")));
                }
            }
        });
    }

    pub fn quick_go_artist(&self, album_id: String) {
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let Ok(Some(artist_id)) =
                crate::library::album_artist_id(&dbs.library, &album_id).await
            else {
                return;
            };
            _ = tx.send(Event::OpenPage {
                descriptor: crate::model::PageDescriptor::new(
                    crate::model::PageKind::Artist,
                    artist_id,
                ),
            });
        });
    }

    pub fn quick_play_playlist(&self, id: String, start: usize) {
        let tx = self.tx.clone();
        let offline = self.offline();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            emit_queue_pair(
                &tx,
                crate::queue::playlist_tracks(&dbs, &id, offline, start as i64)
                    .await
                    .map(|(tracks, start)| (tracks, start as usize)),
                "Could not play the playlist",
            );
        });
    }

    /// Replace the queue with one shuffled artist pass.
    pub fn shuffle_album(&self, album_id: String) {
        let tx = self.tx.clone();
        let offline = self.offline();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            emit_queue(
                &tx,
                crate::queue::album_shuffle_tracks(&dbs, &album_id, offline).await,
                0,
                "Could not shuffle the album",
            );
        });
    }

    pub fn shuffle_artist(&self, artist_id: String) {
        let tx = self.tx.clone();
        let offline = self.offline();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            emit_queue(
                &tx,
                crate::queue::artist_shuffle_tracks(&dbs, &artist_id, offline).await,
                0,
                "Could not shuffle the artist",
            );
        });
    }
}

impl Bridge {
    /// Named shuffle target: resolve via search, then reuse the id path.
    pub fn shuffle_album_query(&self, query: String) {
        let tx = self.tx.clone();
        let offline = self.offline();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let result = async {
                let id = crate::download_command::resolve_named_id(
                    &dbs,
                    crate::ipc_command::DownloadScope::Album,
                    &query,
                )
                .await?;
                crate::queue::album_shuffle_tracks(&dbs, &id, offline).await
            }
            .await;
            emit_queue(&tx, result, 0, "Could not shuffle the album");
        });
    }

    /// Named shuffle target: resolve via search, then reuse the id path.
    pub fn shuffle_artist_query(&self, query: String) {
        let tx = self.tx.clone();
        let offline = self.offline();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let result = async {
                let id = crate::download_command::resolve_named_id(
                    &dbs,
                    crate::ipc_command::DownloadScope::Artist,
                    &query,
                )
                .await?;
                crate::queue::artist_shuffle_tracks(&dbs, &id, offline).await
            }
            .await;
            emit_queue(&tx, result, 0, "Could not shuffle the artist");
        });
    }
}

// ---------------------------------------------------------------------------
// AltArm Segment 4: whole-section bulk actions (`quick_selection_range`).
//
// The UI can paint a library section larger than its live row window. A bulk
// quick action over such a section cannot resolve every id UI-side, so the
// exact `(scope, order, start, count)` span of the section travels to the core:
// the same window reader that paints the library resolves the rows here and the
// verb is applied to all of them (still one batched request per verb).
// ---------------------------------------------------------------------------

/// The item kind a library scope paints. Playlists are always loaded whole into
/// the UI window (and their order comes from the playlist database, not the row
/// window reader), so they never reach the range reader.
///
/// The mapping names the canonical [`crate::model::ItemKind`] and reuses
/// [`RowKind::from_item_kind`] so the row vocabulary stays single-sourced.
pub(crate) fn scope_row_kind(scope: crate::model::Scope) -> Option<RowKind> {
    use crate::model::{ItemKind, Scope};
    let item_kind = match scope {
        Scope::Albums => ItemKind::Album,
        Scope::Songs => ItemKind::Song,
        Scope::Artists => ItemKind::Artist,
        Scope::Playlists => return None,
    };
    RowKind::from_item_kind(item_kind)
}

/// Resolve the exact rows a windowed library surface paints for
/// `start..start+count` in `order`, with the same ORDER BY and
/// offline/downloaded filter as [`crate::rows::window`] uses for the painted
/// library.
///
/// Exposed to the unit tests so the window/order matching can be asserted
/// against a migrated fixture without a live session.
pub(crate) async fn resolve_selection_rows(
    dbs: &crate::db::Dbs,
    scope: crate::model::Scope,
    order: usize,
    start: usize,
    count: usize,
    offline: bool,
) -> anyhow::Result<Vec<Row>> {
    if scope_row_kind(scope).is_none() {
        anyhow::bail!(
            "a bulk quick action cannot target the playlist scope: playlists are fully loaded in the UI"
        );
    }
    if count == 0 {
        anyhow::bail!("a bulk quick action needs at least one row");
    }
    crate::rows::window(
        dbs,
        scope.key(),
        "",
        &order_name(scope, order),
        start,
        count,
        offline,
    )
    .await
}

/// Ids per `star`/`unstar` request.
///
/// This is an HTTP batch bound, not a SQLite one: every id becomes a repeated
/// `id=` / `albumId=` / `artistId=` query parameter, so a whole-section range
/// keeps each request well under common server/proxy request-line limits.
/// [`crate::cache::IN_BATCH`] is sized for SQLite bind counts and is too large
/// for a URL.
const FAVORITE_BATCH_IDS: usize = 50;

/// Star/unstar a batch of rows: one server call per [`FAVORITE_BATCH_IDS`]
/// chunk, then one local setter and one [`Event::RowsPatched`] per id. Shared
/// by the single-row quick action and the whole-section range dispatch so both
/// paths write the server, the local row cache and the UI overlay identically.
///
/// The local phase only records the chunks the server accepted: a failure in a
/// later chunk stops the requests but still patches every already-applied id,
/// so a partial range can never leave applied stars unrecorded. The failed
/// chunk gets no local write.
pub(crate) async fn quick_favorite_ids(
    dbs: &crate::db::Dbs,
    tx: &UnboundedSender<Event>,
    kind: RowKind,
    ids: &[String],
    on: bool,
) {
    let client = match crate::session::client(dbs).await {
        Ok(client) => client,
        Err(err) => {
            _ = tx.send(Event::Error(format!(
                "Could not update the favourite: {err:#}"
            )));
            return;
        }
    };
    let mut applied: Vec<&String> = Vec::new();
    let mut server_err = None;
    for chunk in ids.chunks(FAVORITE_BATCH_IDS) {
        let chunk_ids: Vec<&str> = chunk.iter().map(String::as_str).collect();
        let result = match (kind, on) {
            (RowKind::Song, true) => client.star(&chunk_ids, &[], &[]).await,
            (RowKind::Album, true) => client.star(&[], &chunk_ids, &[]).await,
            (RowKind::Artist, true) => client.star(&[], &[], &chunk_ids).await,
            (RowKind::Song, false) => client.unstar(&chunk_ids, &[], &[]).await,
            (RowKind::Album, false) => client.unstar(&[], &chunk_ids, &[]).await,
            (RowKind::Artist, false) => client.unstar(&[], &[], &chunk_ids).await,
            (RowKind::Playlist, _) => Err(anyhow::anyhow!("playlists cannot be favourited")),
        };
        match result {
            Ok(()) => applied.extend(chunk.iter()),
            Err(err) => {
                server_err = Some(err);
                break;
            }
        }
    }
    let mut local_err = None;
    for id in applied {
        let local = match kind {
            RowKind::Song => crate::library::set_song_starred(&dbs.library, id, on).await,
            RowKind::Album => crate::library::set_album_starred(&dbs.library, id, on).await,
            RowKind::Artist => crate::artist_user::set_starred(&dbs.artist_user, id, on).await,
            // Rejected by the server phase above; the arm stays explicit so the
            // local and server halves can never disagree about the kinds.
            RowKind::Playlist => Ok(()),
        };
        match local {
            Ok(()) => {
                _ = tx.send(Event::RowsPatched {
                    kind,
                    id: id.clone(),
                    starred: Some(on),
                    rating: None,
                });
            }
            Err(err) => {
                local_err.get_or_insert(err);
            }
        }
    }
    if let Some(err) = server_err {
        _ = tx.send(Event::Error(format!(
            "Could not update the favourite: {err:#}"
        )));
    }
    if let Some(err) = local_err {
        _ = tx.send(Event::Error(format!(
            "Could not save the favourite: {err:#}"
        )));
    }
}

/// The user-facing error for a range whose resolved window does not cover the
/// requested section span, or `None` when every row resolved.
///
/// The window reader returns the intersection of the span with the live
/// catalog, so a short (or empty) reply means the library changed while the
/// menu was open. Dispatching that subset would silently under-apply the bulk
/// action, so the range path refuses it instead.
fn short_range_error(resolved: usize, count: usize) -> Option<&'static str> {
    (resolved != count).then_some(
        "Could not apply the action: the section changed while the menu was open; try again",
    )
}

/// One row's download/removal work, shared by the single-row quick action and
/// the whole-section range dispatch: emits the optimistic `DownloadStarted`
/// marker and performs the media/ledger work, returning the first error.
///
/// The caller owns the [`DownloadSettledGuard`]: a range wraps its whole
/// fan-out in one guard, so a large section settles once instead of once per
/// row.
pub(crate) async fn quick_download_item(
    dbs: &crate::db::Dbs,
    tx: &UnboundedSender<Event>,
    kind: &str,
    id: &str,
    on: bool,
) -> anyhow::Result<()> {
    _ = tx.send(Event::DownloadStarted {
        kind: kind.to_string(),
        id: id.to_string(),
        on,
    });
    let row_kind = RowKind::from_api_kind(kind);
    if !on {
        let result = if row_kind == Some(RowKind::Album) {
            crate::media_actions::album_container_off(dbs, id).await;
            let songs = crate::library::album_song_ids(&dbs.library, id)
                .await
                .unwrap_or_default();
            let mut first_err = None;
            for song in &songs {
                if let Err(err) = crate::download::unmark(&dbs.download, song).await
                    && first_err.is_none()
                {
                    first_err = Some(err);
                }
            }
            if !songs.is_empty()
                && let Err(err) = crate::media::remove_songs_media(&dbs.media, &songs).await
                && first_err.is_none()
            {
                first_err = Some(err);
            }
            match first_err {
                Some(err) => Err(err),
                None => Ok(()),
            }
        } else if row_kind == Some(RowKind::Song) {
            let unmark = crate::download::unmark(&dbs.download, id).await;
            let media =
                crate::media::remove_songs_media(&dbs.media, std::slice::from_ref(&id.to_string()))
                    .await;
            match (unmark, media) {
                (Err(err), _) | (_, Err(err)) => Err(err),
                _ => Ok(()),
            }
        } else {
            Ok(())
        };
        return result.context("Could not remove download");
    }
    let songs = if row_kind == Some(RowKind::Song) {
        vec![id.to_string()]
    } else if row_kind == Some(RowKind::Album) {
        crate::library::album_song_ids_of(&dbs.library, std::slice::from_ref(&id.to_string()))
            .await
            .ok()
            .and_then(|mut map| map.remove(id))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    if songs.is_empty() {
        return Err(anyhow::anyhow!("No songs to download for this item"));
    }
    if row_kind == Some(RowKind::Song) {
        crate::media_actions::download_one(dbs, id)
            .await
            .context("Download failed")?;
        return Ok(());
    }
    let rule_id = if row_kind == Some(RowKind::Album) {
        crate::media::set_rule(&dbs.media, "album", id).await.ok()
    } else {
        None
    };
    let worker = dbs.clone();
    let rule = rule_id.clone();
    let mut failed = 0usize;
    let mut first_err: Option<String> = None;
    crate::fanout::for_each_windowed(
        &songs,
        crate::playback_settings::current().download_window(),
        move |song| {
            let dbs = worker.clone();
            let rule = rule.clone();
            async move {
                if let Some(rule_id) = rule.as_deref() {
                    _ = crate::download::mark_queued(&dbs.download, &song, Some(rule_id)).await;
                }
                crate::media_actions::download_one(&dbs, &song).await
            }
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
    match first_err {
        Some(first_err) => Err(anyhow::anyhow!(
            "{failed} track download(s) failed: {first_err}"
        )),
        None => Ok(()),
    }
}

/// Download half of a whole-section range action: the shared per-row body,
/// fanned out with the configured download window so a huge section never
/// spawns unbounded work, and one aggregate error summary at most.
async fn quick_download_range(
    dbs: &crate::db::Dbs,
    tx: &UnboundedSender<Event>,
    kind: RowKind,
    ids: &[String],
    on: bool,
) {
    let _settled = DownloadSettledGuard::new(tx.clone());
    let kind_label = kind.api_kind();
    let worker = dbs.clone();
    let sender = tx.clone();
    let mut failed = 0usize;
    let mut first_err: Option<String> = None;
    crate::fanout::for_each_windowed(
        ids,
        crate::playback_settings::current().download_window(),
        move |id| {
            let dbs = worker.clone();
            let tx = sender.clone();
            async move { quick_download_item(&dbs, &tx, kind_label, &id, on).await }
        },
        |_id, result| {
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
            "{failed} item download(s) failed: {first_err}"
        )));
    }
}

/// Core half of a whole-section bulk quick action: the rows were resolved from
/// the live paint order, now apply the verb to every one of them.
async fn dispatch_selection_range(
    dbs: &crate::db::Dbs,
    tx: &UnboundedSender<Event>,
    kind: RowKind,
    rows: &[Row],
    verb: BulkQuickVerb,
    offline: bool,
) {
    let ids: Vec<String> = rows.iter().map(|row| row.item.id.clone()).collect();
    if ids.is_empty() {
        return;
    }
    match verb {
        BulkQuickVerb::AddToQueue => {
            let queued = crate::queue::quick_tracks_many(dbs, kind.api_kind(), &ids, offline).await;
            match queued {
                Ok(tracks) => {
                    // A single append reply must never carry an unbounded queue
                    // body: reuse the bounded queue chunk size, first chunk
                    // through the shared emit helper.
                    for chunk in tracks.chunks(crate::ipc_protocol::QUEUE_CHUNK_ROWS) {
                        emit_append(tx, Ok(chunk.to_vec()), "Could not add to queue");
                    }
                }
                Err(err) => {
                    _ = tx.send(Event::Error(format!("Could not add to queue: {err:#}")));
                }
            }
        }
        BulkQuickVerb::Favorite { on } => quick_favorite_ids(dbs, tx, kind, &ids, on).await,
        BulkQuickVerb::Download { on } => match kind {
            // Artist downloads run through the single-row `download_artist`
            // container policy, which this segment's write scope cannot share
            // as a free helper; the UI keeps artist ranges on its per-id path
            // (see its bulk-verb conversion), so reject defensively instead of
            // silently expanding a discography with the wrong policy.
            RowKind::Artist => {
                _ = tx.send(Event::Error(
                    "Could not download the selection: download artists individually".to_string(),
                ));
            }
            RowKind::Song | RowKind::Album => {
                quick_download_range(dbs, tx, kind, &ids, on).await;
            }
            // Rejected when the rows were resolved; the arm stays explicit so
            // every row kind states whether it has a download path.
            RowKind::Playlist => {}
        },
    }
}

impl Bridge {
    /// Apply one quick action to every row of a whole library section
    /// (`start..start+count` in `order`). The core resolves the exact ids from
    /// the same order/filter the library paints, so a virtualized section the
    /// UI never loaded completely still gets every row (AltArm Segment 4).
    pub fn quick_selection_range(
        &self,
        scope: crate::model::Scope,
        order: usize,
        start: usize,
        count: usize,
        verb: BulkQuickVerb,
    ) {
        let tx = self.tx.clone();
        let offline = self.offline();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let rows = match resolve_selection_rows(&dbs, scope, order, start, count, offline).await
            {
                Ok(rows) => rows,
                Err(err) => {
                    _ = tx.send(Event::Error(format!(
                        "Could not resolve the selected section: {err:#}"
                    )));
                    return;
                }
            };
            if let Some(message) = short_range_error(rows.len(), count) {
                // W2: silently dispatching a subset would apply the verb to
                // fewer rows than the section the menu named.
                _ = tx.send(Event::Error(message.to_string()));
                return;
            }
            let Some(kind) = scope_row_kind(scope) else {
                return;
            };
            dispatch_selection_range(&dbs, &tx, kind, &rows, verb, offline).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr as _;

    use super::*;

    /// A migrated in-memory `library.db` (the artists/albums/songs the window
    /// readers paint). Mirrors the fixture style of `src/bridge/page.rs`.
    async fn library_pool() -> sqlx::SqlitePool {
        let options = sqlx::sqlite::SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("memory database url");
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory pool");
        sqlx::migrate!("./migrations_library")
            .run(&pool)
            .await
            .expect("library migrations");
        pool
    }

    /// Every [`crate::db::Dbs`] surface on one migrated library pool. The
    /// fixtures carry no cover ids, so the cover maps stay empty and never
    /// touch the media schema.
    fn dbs_on(pool: &sqlx::SqlitePool) -> crate::db::Dbs {
        crate::db::Dbs {
            credentials: pool.clone(),
            library: pool.clone(),
            sync: pool.clone(),
            search: pool.clone(),
            covers: pool.clone(),
            media: pool.clone(),
            lyrics: pool.clone(),
            colors: pool.clone(),
            status: pool.clone(),
            artist_user: pool.clone(),
            download: pool.clone(),
            playlist: pool.clone(),
        }
    }

    /// Four artists, albums and songs whose names sort the same way (Alpha,
    /// Aurora, Bravo, Charlie), so the painted order of every scope is
    /// predictable. Every artist owns an album so the artist list (which only
    /// lists artists that have albums) shows all four.
    async fn seed(pool: &sqlx::SqlitePool) {
        for (id, name, album_id) in [
            ("ar1", "Alpha", "al1"),
            ("ar2", "Aurora", "al2"),
            ("ar3", "Bravo", "al3"),
            ("ar4", "Charlie", "al4"),
        ] {
            sqlx::query("INSERT INTO artists (id, name, album_count) VALUES (?1, ?2, 1)")
                .bind(id)
                .bind(name)
                .execute(pool)
                .await
                .expect("insert artist");
            sqlx::query(
                "INSERT INTO albums (id, artist_id, name, artist, song_count)
                 VALUES (?1, ?2, ?3, ?4, 1)",
            )
            .bind(album_id)
            .bind(id)
            .bind(format!("{name} Album"))
            .bind(name)
            .execute(pool)
            .await
            .expect("insert album");
        }
        for (id, title, track) in [
            ("s1", "Alpha Song", 1),
            ("s2", "Aurora Song", 2),
            ("s3", "Bravo Song", 3),
            ("s4", "Charlie Song", 4),
        ] {
            sqlx::query(
                "INSERT INTO songs (id, album_id, artist_id, title, album, artist, track, duration)
                 VALUES (?1, 'al1', 'ar1', ?2, 'Alpha Album', 'Alpha', ?3, 180)",
            )
            .bind(id)
            .bind(title)
            .bind(track)
            .execute(pool)
            .await
            .expect("insert song");
        }
    }

    fn row_ids(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|row| row.id.as_str()).collect()
    }

    fn row_kinds(rows: &[Row]) -> Vec<RowKind> {
        rows.iter().map(|row| row.kind).collect()
    }

    /// The range reader resolves exactly the painted window for every windowed
    /// library scope (same ORDER BY as the row window).
    #[tokio::test]
    async fn resolve_selection_rows_reads_the_painted_window_for_each_scope() {
        let pool = library_pool().await;
        seed(&pool).await;
        let dbs = dbs_on(&pool);

        // Albums → Name (order index 1) is alphabetical by title.
        let albums = resolve_selection_rows(&dbs, crate::model::Scope::Albums, 1, 1, 2, false)
            .await
            .expect("album window");
        assert_eq!(row_ids(&albums), vec!["al2", "al3"]);
        assert_eq!(row_kinds(&albums), vec![RowKind::Album; 2]);

        // Songs → Name (order index 1) is alphabetical by title.
        let songs = resolve_selection_rows(&dbs, crate::model::Scope::Songs, 1, 2, 2, false)
            .await
            .expect("song window");
        assert_eq!(row_ids(&songs), vec!["s3", "s4"]);
        assert_eq!(row_kinds(&songs), vec![RowKind::Song; 2]);

        // Artists → Name (order index 0) is alphabetical by name.
        let artists = resolve_selection_rows(&dbs, crate::model::Scope::Artists, 0, 1, 2, false)
            .await
            .expect("artist window");
        assert_eq!(row_ids(&artists), vec!["ar2", "ar3"]);
        assert_eq!(row_kinds(&artists), vec![RowKind::Artist; 2]);
    }

    /// A whole-section request resolves every row of its painted section span,
    /// which is what lets the range path cover rows the UI never loaded.
    #[tokio::test]
    async fn resolve_selection_rows_covers_a_whole_painted_section() {
        let pool = library_pool().await;
        seed(&pool).await;
        let dbs = dbs_on(&pool);
        let order = 1; // Name
        let painted =
            resolve_selection_rows(&dbs, crate::model::Scope::Albums, order, 0, 16, false)
                .await
                .expect("full album window");
        let surface = crate::rows::count_and_sections(&dbs, "albums", "", "Name", false)
            .await
            .expect("album sections");
        assert_eq!(surface.total, painted.len());
        assert_eq!(
            surface
                .sections
                .iter()
                .map(|section| (section.label.as_str(), section.count))
                .collect::<Vec<_>>(),
            vec![("A", 2), ("B", 1), ("C", 1)],
        );
        let mut start = 0usize;
        for section in &surface.sections {
            let rows = resolve_selection_rows(
                &dbs,
                crate::model::Scope::Albums,
                order,
                section.data_start,
                section.count,
                false,
            )
            .await
            .expect("section window");
            assert_eq!(
                row_ids(&rows),
                row_ids(&painted[start..start + section.count]),
                "section {:?} must resolve its own painted span",
                section.label
            );
            start += section.count;
        }
        assert_eq!(start, painted.len());
    }

    /// Playlists are fully loaded in the UI, so a server-side range would be a
    /// second, divergent reader for them; the resolver rejects the scope
    /// instead. An empty range is rejected before the reader runs.
    #[tokio::test]
    async fn resolve_selection_rows_rejects_playlists_and_empty_ranges() {
        let pool = library_pool().await;
        seed(&pool).await;
        let dbs = dbs_on(&pool);

        let playlists =
            resolve_selection_rows(&dbs, crate::model::Scope::Playlists, 0, 0, 4, false)
                .await
                .expect_err("playlists must never be range-resolved");
        assert!(
            format!("{playlists:#}").contains("playlist"),
            "unexpected rejection: {playlists:#}"
        );

        assert!(
            resolve_selection_rows(&dbs, crate::model::Scope::Albums, 1, 0, 0, false)
                .await
                .is_err(),
            "an empty range is invalid"
        );

        // The window reader itself reports a past-the-end window as empty; the
        // range dispatch (not the reader) turns that into the "section changed"
        // error below, so the resolver stays a pure reader.
        let empty = resolve_selection_rows(&dbs, crate::model::Scope::Albums, 1, 10, 4, false)
            .await
            .expect("past-the-end window");
        assert!(empty.is_empty());
        assert!(
            short_range_error(empty.len(), 4).is_some(),
            "the range path must refuse a short resolved span"
        );
    }

    /// W2: a whole section must resolve to exactly its painted span; a short
    /// reply is reported instead of applying the verb to a subset.
    #[test]
    fn a_resolved_window_shorter_than_the_section_is_an_error() {
        assert_eq!(short_range_error(7, 7), None);
        for (resolved, count) in [(6, 7), (0, 7), (0, 2_000)] {
            let message = short_range_error(resolved, count).expect("short range must fail");
            assert!(
                message.contains("section changed"),
                "unexpected message: {message}"
            );
        }
    }
}
