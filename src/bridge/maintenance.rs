//! Sync, wipe and container-maintenance requests.

use std::sync::PoisonError;

use tokio::sync::watch;

use super::*;

/// One queued library sync.
///
/// The daemon serialises runs: a request while one is live is folded into the
/// next pass, and a pass interrupted by an offline transition keeps its mode.
/// `generation` invalidates a pass that was running when the account changed,
/// so an old result can neither be re-queued nor announced.
#[derive(Debug, Default)]
struct SyncQueueState {
    running: bool,
    pending: Option<SyncMode>,
    generation: u64,
}

#[derive(Debug)]
pub(crate) struct SyncQueue {
    state: Mutex<SyncQueueState>,
    cancel_tx: watch::Sender<u64>,
}

impl SyncQueue {
    pub(crate) fn new() -> Self {
        let (cancel_tx, _) = watch::channel(0);
        Self {
            state: Mutex::new(SyncQueueState::default()),
            cancel_tx,
        }
    }

    /// Records `mode`. Returns `true` when the caller must spawn
    /// [`drive_syncs`] to own the queue.
    pub(crate) fn request(&self, mode: SyncMode) -> bool {
        let mut state = self.lock();
        state.pending = Some(merge_modes(state.pending, mode));
        if state.running {
            false
        } else {
            state.running = true;
            true
        }
    }

    /// Claims the next pass. When none is pending, releases the supervisor
    /// slot in the same lock so a concurrent request is never stranded.
    pub(crate) fn next(&self) -> Option<(SyncMode, u64)> {
        let mut state = self.lock();
        match state.pending.take() {
            Some(mode) => Some((mode, state.generation)),
            None => {
                state.running = false;
                None
            }
        }
    }

    /// Puts an interrupted pass back. The supervisor slot stays held, so the
    /// same driver resumes it once the server is reachable again.
    fn requeue(&self, mode: SyncMode, generation: u64) {
        let mut state = self.lock();
        if state.generation == generation {
            state.pending = Some(merge_modes(state.pending, mode));
        }
    }

    /// Drops queued work and invalidates a live pass (account switch/logout).
    /// The cancellation watch aborts the run immediately; its result is discarded.
    pub(crate) fn clear(&self) {
        let generation = {
            let mut state = self.lock();
            state.pending = None;
            state.generation = state.generation.wrapping_add(1);
            state.generation
        };
        _ = self.cancel_tx.send(generation);
    }

    /// Ends the supervisor after a terminal failure or a lost session watch.
    /// The slot, queue and generation move under one lock so a request racing
    /// the failure either starts a fresh driver or is left for `next`.
    pub(crate) fn finish(&self) {
        let generation = {
            let mut state = self.lock();
            state.pending = None;
            state.running = false;
            state.generation = state.generation.wrapping_add(1);
            state.generation
        };
        _ = self.cancel_tx.send(generation);
    }

    /// Whether `generation` still belongs to the current account/session.
    fn is_current(&self, generation: u64) -> bool {
        self.lock().generation == generation
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SyncQueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn mode_rank(mode: SyncMode) -> u8 {
    match mode {
        SyncMode::Incremental => 0,
        SyncMode::All => 1,
        SyncMode::Repair => 2,
    }
}

/// A request never downgrades a pass that is already queued: an automatic
/// incremental ping must not replace a user's `sync all` or `sync repair`.
fn merge_modes(pending: Option<SyncMode>, mode: SyncMode) -> SyncMode {
    match pending {
        Some(pending) if mode_rank(pending) >= mode_rank(mode) => pending,
        _ => mode,
    }
}

impl Bridge {
    /// Run an incremental, deep, or clean-rebuild library sync.
    ///
    /// The request is queued rather than spawned directly. The driver pauses
    /// a live pass when the session goes offline and replays the same mode
    /// when it returns; a ping-triggered pass is always incremental.
    pub fn sync(&self, mode: SyncMode) {
        if !crate::session::online() {
            _ = self.tx.send(Event::SyncPaused);
        }
        if !self.sync.request(mode) {
            return;
        }
        let queue = Arc::clone(&self.sync);
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let online = crate::session::watch_online();
            let run_tx = tx.clone();
            drive_syncs(queue, tx, online, move |mode| {
                run_sync_once(run_tx.clone(), mode)
            })
            .await;
        });
    }
}

/// Runs queued syncs until the queue drains.
///
/// `online` is the session's connectivity feed. A transition to offline drops
/// the live pass (which aborts its fetch tasks and rolls back an in-flight
/// transaction) and parks the mode; the next online transition claims it
/// again. A failure while the feed still reports online is a real error and
/// is surfaced once.
pub(crate) async fn drive_syncs<F, Fut>(
    queue: Arc<SyncQueue>,
    tx: UnboundedSender<Event>,
    mut online: watch::Receiver<bool>,
    run: F,
) where
    F: Fn(SyncMode) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = anyhow::Result<()>> + Send + 'static,
{
    loop {
        if !*online.borrow() {
            // The pass is parked, not failed. The UI stops its spinner and
            // resumes when the first progress event follows reconnect.
            _ = tx.send(Event::SyncPaused);
        }
        if !wait_until_online(&mut online).await {
            queue.finish();
            break;
        }
        let Some((mode, generation)) = queue.next() else {
            break;
        };
        let mut cancel_rx = queue.cancel_tx.subscribe();
        let result = tokio::select! {
            result = run(mode) => Some(result),
            _ = online.wait_for(|online| !*online) => {
                // Dropping the run future cancels its network fetches; an
                // in-flight SQLite transaction rolls back on drop. Nothing
                // partial is committed, so the whole pass is replayed.
                queue.requeue(mode, generation);
                continue;
            }
            _ = cancel_rx.wait_for(|&current| current != generation) => None,
        };
        let Some(result) = result else {
            continue;
        };
        if !queue.is_current(generation) {
            // The session changed under the pass; discard its result instead
            // of announcing a sync for the previous account.
            continue;
        }
        match result {
            Ok(()) => {
                _ = tx.send(Event::LibrarySynced);
            }
            Err(error) => {
                if let Some(dbs) = crate::app::dbs() {
                    crate::db::shrink_memory(&dbs.sync).await;
                    crate::db::shrink_memory(&dbs.library).await;
                }
                crate::linux::malloc_trim();
                if !*online.borrow() {
                    queue.requeue(mode, generation);
                    continue;
                }
                _ = tx.send(Event::Error(error.to_string()));
                queue.finish();
                break;
            }
        }
    }
}

async fn wait_until_online(online: &mut watch::Receiver<bool>) -> bool {
    if *online.borrow() {
        return true;
    }
    online.wait_for(|online| *online).await.is_ok()
}

async fn run_sync_once(tx: UnboundedSender<Event>, mode: SyncMode) -> anyhow::Result<()> {
    let Some(dbs) = crate::app::dbs() else {
        return Err(anyhow::anyhow!("Sync needs a live session."));
    };
    let Ok(client) = crate::session::client(&dbs).await else {
        return Err(anyhow::anyhow!("Sync needs a live session."));
    };
    let client = Arc::new(client);
    if mode == SyncMode::Repair {
        _ = tx.send(Event::SyncProgress {
            message: "Repairing library…".to_string(),
            done: 0,
            total: 100,
        });
        if let Err(err) = crate::db::wipe_library(&dbs).await {
            return Err(anyhow::anyhow!("Library repair failed: {err:#}"));
        }
    }
    let deep = mode != SyncMode::Incremental;
    let progress_tx = tx.clone();
    let report = crate::index::sync_library(&dbs, client.clone(), deep, |progress| {
        _ = progress_tx.send(Event::SyncProgress {
            message: progress.message,
            done: progress.done,
            total: progress.total,
        });
    })
    .await
    .map_err(|err| anyhow::anyhow!("Library sync failed: {err:#}"))?;
    // `mode` only says what the caller asked for. The first/periodic pass can
    // be internally deep while still being `Incremental` (the automatic
    // startup/login sync), and that pass must warm playlist/entry art just as
    // a manual deep pass does. A shallow increment stays cover-light.
    if report.wants_cover_pass() {
        _ = tx.send(Event::SyncProgress {
            message: "Refreshing covers…".to_string(),
            done: 90,
            total: 100,
        });
        crate::index::cache_covers(&dbs, &client, &report.forced_covers).await;
    }
    // A sync holds large JSON bodies and cover buffers transiently; return
    // the freed pages now instead of keeping the high-water mark resident
    // for the daemon's whole lifetime.
    crate::db::shrink_memory(&dbs.sync).await;
    crate::db::shrink_memory(&dbs.library).await;
    crate::db::shrink_memory(&dbs.media).await;
    crate::linux::malloc_trim();
    Ok(())
}

impl Bridge {
    /// Wipe a maintenance scope. Library/index/cover scopes are independent.
    pub fn wipe(&self, scope: String) {
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let result = match scope.as_str() {
                "library" => crate::db::wipe_library(&dbs).await,
                "indexes" => crate::db::wipe_indexes(&dbs).await,
                "covers" => crate::db::wipe_covers(&dbs).await,
                "lyrics" => crate::db::wipe_lyrics(&dbs).await,
                "album" => crate::media_actions::wipe_albums(&dbs).await,
                other => Err(anyhow::anyhow!("unknown wipe scope: {other}")),
            };
            match result {
                Ok(()) => {
                    _ = tx.send(Event::Wiped { scope });
                }
                Err(err) => {
                    _ = tx.send(Event::Error(format!("Wipe failed: {err:#}")));
                }
            }
            crate::db::shrink_memory(&dbs.library).await;
            crate::db::shrink_memory(&dbs.media).await;
            crate::linux::malloc_trim();
        });
    }

    /// Download coverage + favourite/rating for an Album or Artist page.
    pub fn request_container_state(&self, kind: crate::model::PageKind, id: String) {
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let (cached, starred, rating) = match kind {
                crate::model::PageKind::Album => {
                    let cached =
                        crate::download::window_state(&dbs, &[], std::slice::from_ref(&id))
                            .await
                            .map(|marks| marks.albums_done.iter().any(|album| album == &id))
                            .unwrap_or(false);
                    let state =
                        crate::library::album_states(&dbs.library, std::slice::from_ref(&id))
                            .await
                            .ok()
                            .and_then(|states| states.get(&id).copied())
                            .unwrap_or((false, 0));
                    (cached, state.0, state.1.clamp(0, 5) as u8)
                }
                crate::model::PageKind::Artist => {
                    let albums = crate::library::artist_album_ids(&dbs.library, &id)
                        .await
                        .unwrap_or_default();
                    let cached = if albums.is_empty() {
                        false
                    } else {
                        crate::download::window_state(&dbs, &[], &albums)
                            .await
                            .map(|marks| marks.albums_done.len() == albums.len())
                            .unwrap_or(false)
                    };
                    let user = crate::artist_user::get(&dbs.artist_user, &id)
                        .await
                        .ok()
                        .flatten();
                    let (starred, rating) = user
                        .map(|user| (user.starred, user.rating.clamp(0, 5) as u8))
                        .unwrap_or((false, 0));
                    (cached, starred, rating)
                }
                crate::model::PageKind::Playlist | crate::model::PageKind::Radio => {
                    (false, false, 0)
                }
            };
            _ = tx.send(Event::PageContainerState {
                kind,
                id,
                cached,
                starred,
                rating,
            });
        });
    }

    /// Download or remove the whole artist container.
    pub fn download_artist(&self, artist_id: String, on: bool) {
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            _ = tx.send(Event::DownloadStarted {
                kind: "artist".to_string(),
                id: artist_id.clone(),
                on,
            });
            let _settled = DownloadSettledGuard::new(tx.clone());
            let ids = crate::library::artist_song_ids(&dbs.library, &artist_id)
                .await
                .unwrap_or_default();
            if ids.is_empty() {
                _ = tx.send(Event::Error(
                    "This artist has no songs to download.".to_string(),
                ));
                return;
            }
            if on {
                let worker = dbs.clone();
                let mut failed = 0usize;
                let mut first_err: Option<String> = None;
                crate::fanout::for_each_windowed(
                    &ids,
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
                        "{failed} track download(s) failed: {first_err}"
                    )));
                }
            } else {
                if let Ok(albums) = crate::library::artist_album_ids(&dbs.library, &artist_id).await
                {
                    for album_id in &albums {
                        crate::media_actions::album_container_off(&dbs, album_id).await;
                    }
                }
                for song in &ids {
                    _ = crate::download::unmark(&dbs.download, song).await;
                }
                if let Err(err) = crate::media::remove_songs_media(&dbs.media, &ids).await {
                    _ = tx.send(Event::Error(format!(
                        "Could not remove the artist media: {err:#}"
                    )));
                }
            }
        });
    }

    pub fn set_offline(&self, offline: bool) {
        let _ = crate::session::set_online(!offline);
    }

    pub(crate) fn offline(&self) -> bool {
        !crate::session::online()
    }

    /// UI request: retarget the output stream (or follow the default).
    pub fn set_output_device(&self, device: Option<String>, follow_default: bool) {
        self.send_playback(crate::daemon::playback::PlaybackInput::SetOutputDevice {
            device,
            follow_default,
        });
    }

    /// UI request: enumerate the available audio output devices.
    pub fn request_output_devices(&self) {
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let result = tokio::task::spawn_blocking(crate::player::list_output_devices)
                .await
                .unwrap_or_else(|error| Err(format!("output discovery task: {error}")));
            match result {
                Ok(devices) => {
                    _ = tx.send(Event::OutputDevices { devices });
                }
                Err(error) => {
                    _ = tx.send(Event::Error(format!("Could not list outputs: {error}")));
                }
            }
        });
    }

    /// UI request: change one stream-quality/cache field.
    pub fn set_stream_change(&self, change: crate::playback_settings::StreamChange) {
        self.send_playback(crate::daemon::playback::PlaybackInput::ApplyStreamChange(
            change,
        ));
    }

    /// UI request: change the profile used by offline downloads. The playback
    /// service persists it; the daemon notices the settings transition and
    /// reconciles existing downloads against the new profile.
    pub fn set_download_format(&self, format: crate::playback_settings::DownloadFormat) {
        self.send_playback(crate::daemon::playback::PlaybackInput::SetDownloadFormat(
            format,
        ));
    }

    /// UI request: change how many download fetches may run at once. The
    /// playback service persists the value; the next bulk pass reads it from
    /// the process-wide settings snapshot.
    pub fn set_download_concurrency(&self, value: u32) {
        self.send_playback(crate::daemon::playback::PlaybackInput::SetDownloadConcurrency(value));
    }

    /// Configure the offline download directory: validate that it exists and is
    /// writable, transfer any existing config-tier downloads into it, persist
    /// the setting, and broadcast the new Linux-formatted display path.
    pub fn set_download_path(&self, raw_path: String) {
        use std::sync::atomic::{AtomicBool, Ordering};

        static RELOCATE_INFLIGHT: AtomicBool = AtomicBool::new(false);
        struct RelocateGuard;
        impl Drop for RelocateGuard {
            fn drop(&mut self) {
                RELOCATE_INFLIGHT.store(false, Ordering::Release);
            }
        }

        if RELOCATE_INFLIGHT.swap(true, Ordering::AcqRel) {
            self.error("A download path change is already in progress.");
            return;
        }
        let tx = self.tx.clone();
        let playback_tx = self.playback.get().cloned();
        crate::app::runtime().spawn(async move {
            let _guard = RelocateGuard;
            let Some(dbs) = crate::app::dbs() else {
                _ = tx.send(Event::Error("Databases are not initialised.".to_string()));
                return;
            };
            if crate::media_actions::has_ongoing_downloads() {
                _ = tx.send(Event::Error(
                    "Wait for active downloads to finish before changing the download path."
                        .to_string(),
                ));
                return;
            }
            let raw_for_validate = raw_path.clone();
            let new_dir = match tokio::task::spawn_blocking(move || {
                crate::media::validate_download_dir(&raw_for_validate)
            })
            .await
            {
                Ok(Ok(dir)) => dir,
                Ok(Err(err)) => {
                    _ = tx.send(Event::Error(format!("{err:#}")));
                    return;
                }
                Err(err) => {
                    _ = tx.send(Event::Error(format!(
                        "Download path validation failed: {err}"
                    )));
                    return;
                }
            };
            let old_dir = match crate::db::media_dir() {
                Ok(dir) => dir,
                Err(err) => {
                    _ = tx.send(Event::Error(format!(
                        "Could not resolve current download path: {err:#}"
                    )));
                    return;
                }
            };
            let moved = match crate::media::relocate_downloads(&dbs.media, &old_dir, &new_dir).await
            {
                Ok(moved) => moved,
                Err(err) => {
                    _ = tx.send(Event::Error(format!(
                        "Could not transfer downloads: {err:#}"
                    )));
                    return;
                }
            };
            let default_dir = crate::db::default_media_dir()
                .ok()
                .map(|dir| std::fs::canonicalize(&dir).unwrap_or(dir));
            let stored = if default_dir.as_deref() == Some(new_dir.as_path()) {
                None
            } else {
                Some(new_dir.to_string_lossy().into_owned())
            };
            let mut next_settings = crate::playback_settings::current();
            next_settings.download_path = stored.clone();
            crate::playback_settings::install(&next_settings);
            if let Err(err) = crate::playback_settings::save(&dbs.status, &next_settings).await {
                eprintln!("download path: failed to persist setting: {err:#}");
            }
            if let Some(playback) = playback_tx {
                let _ = playback.send(crate::daemon::playback::PlaybackInput::SetDownloadPath(
                    stored,
                ));
            }
            let display = crate::db::format_linux_path(&new_dir);
            _ = tx.send(Event::DownloadPath {
                path: display,
                moved: Some(moved),
            });
        });
    }

    pub fn set_color_contrast(&self, contrast: f64) {
        self.send_playback(crate::daemon::playback::PlaybackInput::SetColorContrast(
            contrast,
        ));
    }

    pub fn set_color_saturation(&self, saturation: f64) {
        self.send_playback(crate::daemon::playback::PlaybackInput::SetColorSaturation(
            saturation,
        ));
    }

    /// UI request: arm/cancel the sleep timer.
    pub fn set_sleep_timer(&self, minutes: Option<u64>) {
        self.send_playback(crate::daemon::playback::PlaybackInput::SetSleepTimer(
            minutes,
        ));
    }

    /// UI request: enable/disable scrobbling.
    pub fn set_scrobble(&self, enabled: bool) {
        self.send_playback(crate::daemon::playback::PlaybackInput::SetScrobble(enabled));
    }

    /// UI request: cycle the EQ profile through OFF.
    pub fn cycle_eq(&self) {
        self.send_playback(crate::daemon::playback::PlaybackInput::CycleEq);
    }

    /// UI request: load & translate a named Equalizer APO profile (`None` = OFF).
    pub fn set_eq(&self, profile: Option<String>) {
        self.send_playback(crate::daemon::playback::PlaybackInput::SetEq(profile));
    }

    pub fn eq_changed(&self, name: Option<String>) {
        _ = self.tx.send(Event::EqChanged(name));
    }

    pub fn settings_changed(&self, settings: crate::playback_settings::PlaybackSettings) {
        _ = self.tx.send(Event::Settings(Box::new(settings)));
    }

    /// UI request: change exclusive/bit-perfect output mode.
    pub fn set_output_mode(&self, exclusive: Option<bool>, bit_perfect: Option<bool>) {
        self.send_playback(crate::daemon::playback::PlaybackInput::SetOutputMode {
            exclusive,
            bit_perfect,
        });
    }

    /// UI request: select the backend/ALSA device.
    pub fn set_output_backend(
        &self,
        backend: Option<crate::playback_settings::OutputBackend>,
        device: Option<String>,
    ) {
        self.send_playback(crate::daemon::playback::PlaybackInput::SetOutputBackend {
            backend,
            device,
        });
    }

    pub(crate) fn is_offline(&self) -> bool {
        self.offline()
    }

    /// Applies a connectivity verdict from the background health probe.
    ///
    /// The bridge flag and the session flag move together: list loaders read
    /// the former, the cover/network paths read the latter. Only a transition
    /// reaches the UI, and it is deliberately toast-free — the 5 s probe must
    /// never spam the user.
    pub(crate) fn note_connection(&self, online: bool) {
        let was_online = crate::session::set_online(online);
        if was_online != online {
            _ = self.tx.send(Event::Connection { online });
            if online {
                self.refresh_header();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::sync::{Notify, mpsc};

    struct DropCounter(Arc<AtomicUsize>);

    impl Drop for DropCounter {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn clear_immediately_aborts_in_flight_sync_while_online() {
        let queue = Arc::new(SyncQueue::new());
        let (events_tx, mut events) = mpsc::unbounded_channel();
        let (_online_tx, online_rx) = watch::channel(true);
        let (started_tx, mut started) = mpsc::unbounded_channel();
        let finish = Arc::new(Notify::new());
        let dropped = Arc::new(AtomicUsize::new(0));

        let run_started = started_tx.clone();
        let run_finish = Arc::clone(&finish);
        let run_dropped = Arc::clone(&dropped);
        let driver = tokio::spawn(drive_syncs(
            Arc::clone(&queue),
            events_tx,
            online_rx,
            move |mode| {
                let started = run_started.clone();
                let finish = Arc::clone(&run_finish);
                let dropped = Arc::clone(&run_dropped);
                async move {
                    started.send(mode).expect("run start channel");
                    let _guard = DropCounter(dropped);
                    finish.notified().await;
                    Ok(())
                }
            },
        ));

        assert!(queue.request(SyncMode::All));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), started.recv())
                .await
                .expect("in-flight pass starts"),
            Some(SyncMode::All)
        );

        // Account switch while online remains true: clear() must immediately
        // cancel the in-flight pass and let the driver exit cleanly.
        queue.clear();
        tokio::time::timeout(Duration::from_secs(1), driver)
            .await
            .expect("driver aborts in-flight pass without waiting for offline")
            .expect("driver task");
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        assert!(events.try_recv().is_err(), "aborted pass emits no event");

        // A subsequent sync for the new account can now claim the queue slot.
        assert!(queue.request(SyncMode::Incremental));
        assert_eq!(queue.next(), Some((SyncMode::Incremental, 1)));
    }
}
