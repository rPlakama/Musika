//! Headless core daemon.
//!
//! The daemon owns the databases, the backend bridge, the playback service, the
//! external text socket, the framed UI socket, MPRIS and the tray. It never
//! creates a GPUI window: `musika-ui` attaches over the framed protocol and is
//! disposable.
//!
//! Playback is event-driven: the daemon sends typed inputs to the playback
//! thread and publishes its outputs; nothing polls the audio engine from the
//! async loop.

pub(crate) mod clients;
pub(crate) mod playback;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;

use crate::bridge::{Bridge, Event, SyncMode};
use crate::ipc_command::{self, CommandTarget, CurrentTrack, IpcCommand, RadioSeed, ShuffleTarget};
use crate::ipc_protocol::{
    self as proto, ByeReason, ErrorCode, Frame, Message, PlayerReply, ReplyJson, Role,
};
use crate::model::PageDescriptor;
use crate::player::Track;
use crate::player::core::CoreCommand;

use self::clients::{Outbox, ServerEvent};
use self::playback::{PlaybackControl, PlaybackInput, PlaybackOutput, PlaybackService, Snapshot};

/// Last page hint loaded from the status row; preserved when the daemon
/// flushes so a later UI session can reopen it. The typed descriptor is the
/// single form in the daemon; only `status::{load,save}` speaks strings.
type LastPage = Option<PageDescriptor>;

/// Mirror of the loop-owned page hint so an account-switch task (which runs off
/// the daemon loop) can flush the outgoing account's status row before the
/// database set is swapped.
static LAST_PAGE: OnceLock<Mutex<LastPage>> = OnceLock::new();

fn page_slot() -> &'static Mutex<LastPage> {
    LAST_PAGE.get_or_init(|| Mutex::new(None))
}

fn store_page(page: &LastPage) {
    *page_slot().lock().unwrap_or_else(PoisonError::into_inner) = page.clone();
}

fn stored_page() -> LastPage {
    page_slot()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

#[derive(Clone, Copy, Debug)]
enum Lifecycle {
    Quit,
    Show,
}

/// Server health cadence. One cheap `ping` every five seconds is the contract:
/// while the probe fails the app serves the downloaded catalog only, and the
/// first successful probe restores online behaviour without a toast.
const CONNECTIVITY_PROBE: Duration = Duration::from_secs(5);
/// A probe that outlives this budget counts as a failure, so a wedged request
/// can never stall the next tick behind the inflight guard.
const CONNECTIVITY_TIMEOUT: Duration = Duration::from_secs(4);

/// One health probe against the active account's server.
///
/// Credentials come from the stored account, so this works for both a normal
/// and an offline login; without an account there is nothing to probe.
async fn server_reachable() -> bool {
    let Some(dbs) = crate::app::dbs() else {
        return false;
    };
    let Ok(client) = crate::session::client(&dbs).await else {
        return false;
    };
    tokio::time::timeout(CONNECTIVITY_TIMEOUT, client.ping())
        .await
        .is_ok_and(|result| result.is_ok())
}

/// Services shared with the synchronous text-socket dispatcher.
#[derive(Clone)]
struct Services {
    bridge: Arc<Bridge>,
    playback: PlaybackControl,
    lifecycle: mpsc::UnboundedSender<Lifecycle>,
    ui_forward: mpsc::UnboundedSender<String>,
}

struct UiClient {
    role: Role,
    features: u32,
    /// True while the per-client bootstrap task is still streaming the initial
    /// playback/queue frames: broadcasts are held back so nothing can
    /// interleave with the queue rows, but direct replies still work.
    bootstrapping: bool,
    outbox: Outbox,
}

/// Completion notice from a per-client bootstrap task.
enum BootstrapOutcome {
    Done(u64),
    Failed(u64),
}

pub fn run() -> ! {
    crate::db::warn_legacy_xdg_config_once();
    let instance_lock = match acquire_instance_lock() {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            eprintln!("musika: the core daemon is already running");
            std::process::exit(0);
        }
        Err(error) => {
            // A permission/read-only-filesystem failure must never look like a
            // successful "already running" exit (D-17).
            eprintln!("musika: cannot take the daemon instance lock: {error}");
            std::process::exit(1);
        }
    };
    if crate::ipc::daemon_is_running() {
        eprintln!("musika: the core daemon is already running");
        std::process::exit(0);
    }
    if !crate::entry::init_backend() {
        std::process::exit(1);
    }
    crate::app::runtime().block_on(run_async());
    drop(instance_lock);
    std::process::exit(0)
}

/// Single-instance lock. The socket probe alone has a launch race: two
/// simultaneous `musika` invocations could both decide to spawn a daemon and
/// the second would unlink the live UI socket. The flock is held for the
/// daemon's whole lifetime.
///
/// `Ok(None)` means another daemon holds the lock. Every other failure
/// (EACCES, EROFS, ENOSPC, ...) is returned as an error so the caller can exit
/// non-zero with a diagnostic instead of pretending the daemon is running.
fn acquire_instance_lock() -> std::io::Result<Option<std::fs::File>> {
    use std::os::fd::AsRawFd;
    let dir = crate::db::config_dir()
        .map_err(|error| std::io::Error::other(format!("no config dir: {error:#}")))?;
    std::fs::create_dir_all(&dir).map_err(|error| {
        std::io::Error::other(format!("cannot create {}: {error}", dir.display()))
    })?;
    let path = dir.join("daemon.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!("cannot open {}: {error}", path.display()),
            )
        })?;
    // SAFETY: flock only borrows the valid file descriptor and does not touch
    // any other memory; the file stays open for the lifetime of the caller.
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if locked == 0 {
        return Ok(Some(file));
    }
    let error = std::io::Error::last_os_error();
    if error.kind() == std::io::ErrorKind::WouldBlock {
        return Ok(None);
    }
    Err(std::io::Error::new(
        error.kind(),
        format!("cannot lock {}: {error}", path.display()),
    ))
}

async fn run_async() {
    crate::startup::trace("daemon.start");
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<Event>();
    let bridge = Arc::new(Bridge::new(event_tx.clone()));

    // Load the playback document before the engine thread starts: the sink
    // backend (PipeWire vs. direct ALSA) is chosen at engine construction.
    let mut playback_settings = match crate::app::dbs() {
        Some(dbs) => crate::playback_settings::load(&dbs.status).await,
        None => crate::playback_settings::PlaybackSettings::default(),
    };
    crate::playback_settings::install(&playback_settings);
    let (playback_out_tx, mut playback_rx) = mpsc::unbounded_channel::<PlaybackOutput>();
    let playback = PlaybackService::spawn(playback_out_tx);
    let playback_control = playback.control();
    bridge.attach_playback(playback_control.clone());
    let mut settings_dirty = false;

    let (lifecycle_tx, mut lifecycle_rx) = mpsc::unbounded_channel::<Lifecycle>();
    let (ui_forward_tx, mut ui_forward_rx) = mpsc::unbounded_channel::<String>();
    let services = Services {
        bridge: Arc::clone(&bridge),
        playback: playback_control.clone(),
        lifecycle: lifecycle_tx,
        ui_forward: ui_forward_tx,
    };

    // The text socket executes core commands synchronously; presentation
    // commands are forwarded to the async loop for the UI fan-out.
    {
        let services = services.clone();
        crate::ipc::serve(crate::ipc::socket_path(), move |line| {
            dispatch_text(&services, &line, true)
        });
    }
    crate::startup::trace("daemon.ipc");

    // Local maintenance before the UI can attach: cap pathological cached
    // originals once (no network). This keeps the very first page open from
    // racing a URL rewrite; ordinary art costs only a header probe per file.
    match (crate::app::dbs(), crate::db::covers_dir()) {
        (Some(dbs), Ok(dir)) => {
            match crate::covers::cap_cached_oversized(&dbs.covers, &dir, 16, true).await {
                Ok(0) => {}
                Ok(capped) => eprintln!("covers: capped {capped} oversized original(s)"),
                Err(err) => eprintln!("covers: oversized-original migration failed: {err:#}"),
            }
        }
        _ => eprintln!("covers: oversized-original migration skipped (databases not ready)"),
    }
    // Crash leftovers: a download row still marked `active` from a killed
    // process must be reset before the UI can show phantom progress (N-05).
    if let Some(dbs) = crate::app::dbs() {
        match crate::media::reset_stale_downloads(&dbs).await {
            Ok(0) => {}
            Ok(recovered) => eprintln!("downloads: recovered {recovered} interrupted row(s)"),
            Err(err) => eprintln!("downloads: could not recover interrupted rows: {err:#}"),
        }
        crate::db::shrink_memory(&dbs.library).await;
        crate::db::shrink_memory(&dbs.media).await;
    }
    crate::startup::trace("daemon.cap");
    crate::linux::malloc_trim();

    let (server_tx, mut server_rx) = mpsc::unbounded_channel::<ServerEvent>();
    clients::spawn(
        crate::ipc::daemon_socket_path(),
        server_tx,
        crate::consts::now_nanos() as u64,
    );
    crate::startup::trace("daemon.socket");

    // Tray callbacks are in-process only: they push canonical command lines
    // into the daemon loop instead of blocking the SNI thread on the socket.
    let (tray_tx, mut tray_rx) = mpsc::unbounded_channel::<String>();
    crate::tray::start(tray_tx);
    let (mpris_tx, mut mpris_rx) = mpsc::unbounded_channel::<String>();
    crate::mpris::init(mpris_tx);
    // Clients stream their queue bootstrap in a task of their own (D-06); this
    // channel tells the loop when the stream finished (or the client left).
    let (bootstrapped_tx, mut bootstrapped_rx) = mpsc::unbounded_channel::<BootstrapOutcome>();
    crate::startup::trace("daemon.services");

    // Definite-assignment: the restore below always runs before the loop and
    // the first use of `page` (avoids a dead `None` initializer).
    let mut page: LastPage;
    let mut header: Option<Event> = None;
    let mut auth: Option<Event> = None;
    let mut connection: Option<Event> = None;
    let mut eq_state: Option<Event> = None;
    let mut settings_state: Option<Event> = None;
    let mut download_path_state: Option<Event> = Some(Event::DownloadPath {
        path: crate::db::media_dir_display(),
        moved: None,
    });
    let mut ui_clients: HashMap<u64, UiClient> = HashMap::new();
    let mut ui_child: Option<std::process::Child> = None;
    let mut status_dirty = false;
    let status_inflight = Arc::new(AtomicBool::new(false));
    // A stored account means the shell is (or will be) a live session; a
    // logout clears this until the next successful login.
    let mut connectivity_active = crate::accounts::active_identity().is_some();
    let connectivity_inflight = Arc::new(AtomicBool::new(false));
    // One incremental pass is owed per app opening (and per account switch):
    // the first health probe that reaches the server claims it. Interactive
    // logins request their own full pass in the `LoggedIn` arm, and later
    // reconnects must not trigger another sync.
    let startup_sync_owed = Arc::new(AtomicBool::new(connectivity_active));
    // A download-format change made while offline (or whose reconcile pass
    // was interrupted by the disconnect) is applied on the next online
    // transition. Kept separate from the sync pass so a normal reconnect does
    // not rescan the download ledger.
    let download_reconcile_owed = Arc::new(AtomicBool::new(connectivity_active));
    let restore_started = Instant::now();
    page = restore_status(
        &playback_control,
        restore_offline_mode(connectivity_active, bridge.is_offline()),
    )
    .await;
    store_page(&page);
    // Apply after the restored queue so its `load` repeat reset does not wipe
    // the persisted mode. Future phases consume the rest of this document.
    let _ = playback_control.send(PlaybackInput::SetSettings(Box::new(
        playback_settings.clone(),
    )));
    crate::startup::trace_elapsed("status.restore", restore_started.elapsed());

    // SIGTERM/SIGINT must reach the same graceful path as `quit`: flush the
    // session, save settings, stop the tray/audio and remove the sockets
    // (D-16). The handler task lives as long as the daemon loop.
    install_shutdown_signals(services.lifecycle.clone());

    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut connectivity_tick = tokio::time::interval(CONNECTIVITY_PROBE);
    connectivity_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut last_status = Instant::now();
    let mut quit = false;
    crate::startup::trace("daemon.ready");

    while !quit {
        tokio::select! {
            Some(event) = event_rx.recv() => {
                match &event {
                    Event::Header { .. } => header = Some(event.clone()),
                    Event::Connection { .. } => connection = Some(event.clone()),
                    Event::EqChanged(_) => eq_state = Some(event.clone()),
                    Event::Settings(_) => settings_state = Some(event.clone()),
                    Event::DownloadPath { path, .. } => {
                        download_path_state = Some(Event::DownloadPath {
                            path: path.clone(),
                            moved: None,
                        });
                    }
                    Event::LoginRequired { .. } => {
                        auth = Some(event.clone());
                        connection = None;
                        header = None;
                        page = None;
                        store_page(&page);
                        connectivity_active = false;
                        startup_sync_owed.store(false, Ordering::Release);
                        download_reconcile_owed.store(false, Ordering::Release);
                        let _ = playback_control.send(PlaybackInput::SetOffline(true));
                        reset_playback(&playback_control);
                    }
                    Event::LoggedIn { offline, .. } => {
                        auth = Some(event.clone());
                        connection = Some(Event::Connection { online: !offline });
                        connectivity_active = true;
                        let _ = playback_control.send(PlaybackInput::SetOffline(*offline));
                        if *offline {
                            // Offline login: the first successful probe owns
                            // the pass; downloads are reconciled then too.
                            startup_sync_owed.store(true, Ordering::Release);
                            download_reconcile_owed.store(true, Ordering::Release);
                        } else {
                            // `authenticate` already answered a ping, so the
                            // sync can start now instead of waiting a tick.
                            // An interactive login owns a full pass; the
                            // startup/reconnect passes stay incremental.
                            startup_sync_owed.store(false, Ordering::Release);
                            bridge.sync(SyncMode::All);
                            // Downloads belong to the incoming account; a
                            // profile change made while signed out is applied
                            // here rather than waiting for the next start.
                            download_reconcile_owed.store(false, Ordering::Release);
                            bridge.reconcile_downloads();
                        }
                        // An account switch: the switcher flushed the outgoing
                        // status row before swapping the pools (D-07). Drop the
                        // stale shell state and replay the incoming account's
                        // session, telling attached clients which page it is.
                        header = None;
                        reset_playback(&playback_control);
                        reload_account_settings(
                            &playback_control,
                            &mut playback_settings,
                            &mut download_path_state,
                            &mut ui_clients,
                        )
                        .await;
                        page = restore_status(&playback_control, *offline).await;
                        store_page(&page);
                        forward_restored_page(&mut ui_clients, &page);
                    }
                    Event::LoggedOut => {
                        auth = Some(event.clone());
                        connection = None;
                        header = None;
                        page = None;
                        store_page(&page);
                        connectivity_active = false;
                        startup_sync_owed.store(false, Ordering::Release);
                        download_reconcile_owed.store(false, Ordering::Release);
                        let _ = playback_control.send(PlaybackInput::SetOffline(true));
                        reset_playback(&playback_control);
                    }
                    Event::AccountRemoved { next, .. } => {
                        auth = Some(event.clone());
                        connection = None;
                        header = None;
                        connectivity_active = next.is_some();
                        startup_sync_owed.store(next.is_some(), Ordering::Release);
                        if next.is_some() {
                            // The bridge already swapped to the next account's
                            // data root; restore its local session.
                            reset_playback(&playback_control);
                            reload_account_settings(
                                &playback_control,
                                &mut playback_settings,
                                &mut download_path_state,
                                &mut ui_clients,
                            )
                            .await;
                            page = restore_status(&playback_control, true).await;
                        } else {
                            // No account left: serve the login database only.
                            page = None;
                            reset_playback(&playback_control);
                            let _ = playback_control.send(PlaybackInput::SetOffline(true));
                        }
                        store_page(&page);
                        forward_restored_page(&mut ui_clients, &page);
                    }
                    Event::AuthError(_) => {
                        // A failed login is not a live session; a later
                        // successful login re-arms the probe.
                        if header.is_none() {
                            connectivity_active = false;
                        }
                    }
                    Event::OpenPage { descriptor } => update_page(&mut page, descriptor),
                    Event::OpenPageReveal { descriptor, .. } => update_page(&mut page, descriptor),
                    Event::Queue { tracks, start } => {
                        let _ = playback_control.send(PlaybackInput::Load {
                            tracks: tracks.clone(),
                            start: *start,
                            paused: false,
                            position: None,
                            volume: None,
                            muted: None,
                        });
                    }
                    Event::QueueAppend { tracks } => {
                        let _ = playback_control.send(PlaybackInput::Control {
                            op: CoreCommand::Append(tracks.clone()),
                        });
                    }
                    Event::QueuePaste { tracks, at } => {
                        let _ = playback_control.send(PlaybackInput::Control {
                            op: CoreCommand::InsertMany { at: *at, tracks: tracks.clone() },
                        });
                    }
                    Event::Restore { volume, muted, tracks, start, position, page: restored } => {
                        let _ = playback_control.send(PlaybackInput::Load {
                            tracks: tracks.clone(),
                            start: *start,
                            paused: true,
                            position: Some(*position),
                            volume: Some(*volume),
                            muted: Some(*muted),
                        });
                        // The restored page is a UI event of its own: the
                        // restore itself is applied core-side (D-07).
                        if let Some(descriptor) = restored {
                            update_page(&mut page, descriptor);
                            let open = Event::OpenPage {
                                descriptor: descriptor.clone(),
                            };
                            let dead = broadcast_event(&ui_clients, &open);
                            drop_clients(&mut ui_clients, dead);
                        }
                    }
                    // A favourite change made through a bridge action updates
                    // the database only; mirror it into the live queue so the
                    // queue/fullscreen rows follow (and a Patch delta reaches
                    // every UI).
                    Event::RowsPatched {
                        kind: crate::model::RowKind::Song,
                        id,
                        starred: Some(true),
                        ..
                    } => {
                        let _ = playback_control.send(PlaybackInput::Control {
                            op: CoreCommand::SetTrackFavorite {
                                id: id.clone(),
                                favorite: true,
                            },
                        });
                    }
                    Event::RowsPatched {
                        kind: crate::model::RowKind::Song,
                        id,
                        starred: Some(false),
                        ..
                    } => {
                        let _ = playback_control.send(PlaybackInput::Control {
                            op: CoreCommand::SetTrackFavorite {
                                id: id.clone(),
                                favorite: false,
                            },
                        });
                    }
                    Event::Error(message) => eprintln!("daemon: backend error: {message}"),
                    // Everything else is UI-side only; the forwarding below
                    // still delivers it to every attached client verbatim.
                    Event::CommandSuggestions { .. }
                    | Event::PlaylistDeleted { .. }
                    | Event::PlaylistSaved { .. }
                    | Event::LibraryCount { .. }
                    | Event::LibraryWindow { .. }
                    | Event::LibraryWindowFailed { .. }
                    | Event::Library { .. }
                    | Event::Page { .. }
                    | Event::Notes { .. }
                    | Event::Marks { .. }
                    | Event::Preload { .. }
                    | Event::RowsPatched { .. }
                    | Event::AlbumState { .. }
                    | Event::LibrarySynced
                    | Event::RadioSaved { .. }
                    | Event::SyncProgress { .. }
                    | Event::SyncPaused
                    | Event::PageContainerState { .. }
                    | Event::Wiped { .. }
                    | Event::DownloadSettled
                    | Event::DownloadStarted { .. }
                    | Event::DownloadsUpgraded { .. }
                    | Event::Palette { .. }
                    | Event::PaletteReset { .. }
                    | Event::Command(_)
                    | Event::IpcRan(_)
                    | Event::Lyrics { .. }
                    | Event::OutputDevices { .. }
                    | Event::TrackInfo(_)
                    | Event::Search { .. } => {}
                }
                // Queue content travels as queue deltas, never as whole-queue
                // events; the rest of the bridge surface is forwarded verbatim.
                let forward = !matches!(
                    event,
                    Event::Queue { .. }
                        | Event::QueueAppend { .. }
                        | Event::QueuePaste { .. }
                        | Event::Restore { .. }
                );
                if forward {
                    let dead = broadcast_event(&ui_clients, &event);
                    drop_clients(&mut ui_clients, dead);
                }
                // Echo-only events do not change the persisted session.
                if !matches!(event, Event::IpcRan(_)) {
                    status_dirty = true;
                }
            }
            Some(lifecycle) = lifecycle_rx.recv() => match lifecycle {
                Lifecycle::Quit => quit = true,
                Lifecycle::Show => show_window(&mut ui_clients, &mut ui_child),
            },
            Some(line) = ui_forward_rx.recv() => {
                if !ui_clients.values().any(|client| client.role == Role::Ui) {
                    crate::debug_log!("daemon: presentation command with no UI attached: {line}");
                } else {
                    let event = Event::Command(line);
                    let dead = broadcast_event(&ui_clients, &event);
                    drop_clients(&mut ui_clients, dead);
                }
            }
            Some(line) = mpris_rx.recv() => {
                // MPRIS is not an IPC surface: no command echo toast.
                let _ = dispatch_text(&services, &line, false);
            }
            Some(line) = tray_rx.recv() => {
                // Tray callbacks hand their canonical command lines over
                // in-process; like MPRIS this is not a user-visible IPC echo.
                let _ = dispatch_text(&services, &line, false);
            }
            Some(outcome) = bootstrapped_rx.recv() => match outcome {
                BootstrapOutcome::Done(conn) => {
                    if let Some(client) = ui_clients.get_mut(&conn) {
                        client.bootstrapping = false;
                        status_dirty = true;
                    }
                }
                BootstrapOutcome::Failed(conn) => {
                    if let Some(client) = ui_clients.remove(&conn) {
                        crate::debug_log!(
                            "daemon: client {conn} disappeared during its bootstrap"
                        );
                        client.outbox.close();
                    }
                }
            },
            Some(output) = playback_rx.recv() => {
                handle_playback_output(
                    &mut ui_clients,
                    output,
                    &playback_control,
                    &bridge,
                    &mut playback_settings,
                    &mut settings_dirty,
                    &mut status_dirty,
                    &download_reconcile_owed,
                );
            }
            Some(server_event) = server_rx.recv() => match server_event {
                ServerEvent::Connected { conn, role, features, client, outbox } => {
                    crate::debug_log!("daemon: client {conn} ({client:?}, {role:?}) connected");
                    status_dirty = true;
                    if role == Role::Control {
                        // External tooling: handshake + replies only. It is
                        // registered now so request acknowledgements find its
                        // outbox, but it gets no playback/queue/page stream.
                        ui_clients.insert(
                            conn,
                            UiClient {
                                role,
                                features,
                                bootstrapping: false,
                                outbox,
                            },
                        );
                    } else {
                        // Register right away (request replies must still find
                        // the outbox) but hold broadcasts back until the
                        // backpressured queue bootstrap task finished, so no
                        // frame can interleave with the queue rows (D-06).
                        let bootstrapping = UiClient {
                            role,
                            features,
                            bootstrapping: true,
                            outbox: outbox.clone(),
                        };
                        ui_clients.insert(conn, bootstrapping);
                        let snapshot = playback_control.snapshot();
                        let header = header.clone();
                        let auth = auth.clone();
                        let connection = connection.clone();
                        let eq_state = eq_state.clone();
                        let settings_state = settings_state.clone();
                        let download_path_state = download_path_state.clone();
                        let page = page.clone();
                        let bootstrapped_tx = bootstrapped_tx.clone();
                        tokio::spawn(async move {
                            let outcome = if bootstrap_client(
                                &outbox,
                                &snapshot,
                                header.as_ref(),
                                auth.as_ref(),
                                connection.as_ref(),
                                eq_state.as_ref(),
                                settings_state.as_ref(),
                                download_path_state.as_ref(),
                                &page,
                                features,
                            )
                            .await
                            {
                                BootstrapOutcome::Done(conn)
                            } else {
                                BootstrapOutcome::Failed(conn)
                            };
                            _ = bootstrapped_tx.send(outcome);
                        });
                    }
                }
                ServerEvent::Gone { conn } => {
                    if ui_clients.remove(&conn).is_some() {
                        crate::debug_log!("daemon: client {conn} gone");
                        if !ui_clients.values().any(|client| client.role == Role::Ui)
                            && crate::search::index::is_loaded()
                        {
                            crate::search::index::clear();
                            crate::linux::malloc_trim();
                        }
                    }
                }
                ServerEvent::Message { conn, message } => {
                    handle_client_message(
                        &ui_clients,
                        conn,
                        message,
                        &services,
                        &playback_control,
                    );
                }
            },
            _ = ticker.tick() => {
                if let Some(child) = ui_child.as_mut()
                    && child.try_wait().ok().flatten().is_some()
                {
                    ui_child = None;
                }
                // While playing the 1 s tick keeps the MPRIS position current;
                // paused/stopped position is frozen and every state change
                // already published from `handle_playback_output`.
                let snapshot = playback_control.snapshot();
                if snapshot.state.state() == proto::StateWire::Playing {
                    publish_mpris(&snapshot);
                }
                if settings_dirty {
                    settings_dirty = false;
                    let settings = playback_settings.clone();
                    crate::app::runtime().spawn(async move {
                        if let Some(dbs) = crate::app::dbs()
                            && let Err(err) =
                                crate::playback_settings::save(&dbs.status, &settings).await
                        {
                            eprintln!("daemon: playback settings save failed: {err:#}");
                        }
                    });
                }
                if status_dirty
                    && last_status.elapsed() >= Duration::from_secs(5)
                    && !status_inflight.swap(true, Ordering::AcqRel)
                {
                    status_dirty = false;
                    last_status = Instant::now();
                    spawn_status_flush(&playback_control, &page, Arc::clone(&status_inflight));
                }
            }
            _ = connectivity_tick.tick() => {
                // The health probe is the only thing that changes connectivity
                // on its own. It never toasts and never blocks the loop: the
                // request runs off-loop and the inflight guard coalesces ticks.
                if connectivity_active
                    && !connectivity_inflight.swap(true, Ordering::AcqRel)
                {
                    let bridge = Arc::clone(&bridge);
                    let playback = playback_control.clone();
                    let inflight = Arc::clone(&connectivity_inflight);
                    let sync_owed = Arc::clone(&startup_sync_owed);
                    let reconcile_owed = Arc::clone(&download_reconcile_owed);
                    tokio::spawn(async move {
                        let online = server_reachable().await;
                        inflight.store(false, Ordering::Release);
                        bridge.note_connection(online);
                        if online
                            && let Some(dbs) = crate::app::dbs()
                            && let Err(error) = crate::scrobble::flush(&dbs).await
                        {
                            crate::debug_log!("scrobble: flush failed: {error:#}");
                        }
                        let _ = playback.send(PlaybackInput::SetOffline(!online));
                        if online && sync_owed.swap(false, Ordering::AcqRel) {
                            // First reachable probe since the app opened (or
                            // since an offline login / account switch): one
                            // incremental pass, never on plain reconnects.
                            crate::debug_log!(
                                "daemon: first reachable probe; starting an incremental sync"
                            );
                            bridge.sync(SyncMode::Incremental);
                        }
                        // A download-format change made while offline is
                        // applied now that the server is back.
                        if online && reconcile_owed.swap(false, Ordering::AcqRel) {
                            bridge.reconcile_downloads();
                        }
                    });
                }
            }
        }
    }

    // Clean shutdown: tell every client why, persist the session, stop tray,
    // MPRIS, audio and the child window.
    let bye = Frame::new(
        proto::KIND_BYE,
        proto::json_encode(&proto::Bye {
            reason: ByeReason::Quit,
        })
        .unwrap_or_default(),
    );
    for client in ui_clients.values() {
        let _ = client.outbox.send(&bye);
        client.outbox.close();
    }
    drop(ui_clients);
    flush_status_now(&playback_control, &page).await;
    if let Some(dbs) = crate::app::dbs()
        && let Err(err) = crate::playback_settings::save(&dbs.status, &playback_settings).await
    {
        eprintln!("daemon: final playback settings save failed: {err:#}");
    }
    crate::tray::shutdown().await;
    crate::mpris::shutdown();
    // The child window gets a SIGTERM first so GPUI can shut down cleanly; a
    // window that ignores it is killed after a short grace period (D-16).
    stop_ui_child(&mut ui_child).await;
    playback.shutdown();
    _ = std::fs::remove_file(crate::ipc::socket_path());
    _ = std::fs::remove_file(crate::ipc::daemon_socket_path());
    eprintln!("daemon: stopped");
}

/// Asks the child UI window to terminate and escalates to SIGKILL only when it
/// does not exit within the grace period.
async fn stop_ui_child(child: &mut Option<std::process::Child>) {
    let Some(mut child) = child.take() else {
        return;
    };
    // SAFETY: `child.id()` is the pid of our own child process and `kill` with
    // SIGTERM is async-signal-safe; an already-exited child is ignored.
    unsafe {
        _ = libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            _ => break,
        }
    }
    _ = child.kill();
    _ = child.wait();
}

/// Installs SIGTERM/SIGINT handlers that feed the daemon's existing graceful
/// shutdown path (`Lifecycle::Quit`) instead of letting the process die with a
/// half-flushed session (D-16).
fn install_shutdown_signals(lifecycle: mpsc::UnboundedSender<Lifecycle>) {
    use tokio::signal::unix::{SignalKind, signal};
    // Register the OS handlers synchronously so a signal that arrives in the
    // first daemon-loop tick is already routed to the graceful path.
    let Ok(mut terminate) = signal(SignalKind::terminate()) else {
        eprintln!("daemon: cannot install the SIGTERM handler");
        return;
    };
    let Ok(mut interrupt) = signal(SignalKind::interrupt()) else {
        eprintln!("daemon: cannot install the SIGINT handler");
        return;
    };
    tokio::spawn(async move {
        tokio::select! {
            _ = terminate.recv() => crate::debug_log!("daemon: SIGTERM received"),
            _ = interrupt.recv() => crate::debug_log!("daemon: SIGINT received"),
        }
        _ = lifecycle.send(Lifecycle::Quit);
    });
}

fn update_page(page: &mut LastPage, descriptor: &PageDescriptor) {
    *page = Some(descriptor.clone());
    store_page(page);
}

/// Publishes a restored page so already-attached clients follow the account
/// switch (bootstrap covers freshly connecting clients).
fn forward_restored_page(ui_clients: &mut HashMap<u64, UiClient>, page: &LastPage) {
    let Some(descriptor) = page.clone() else {
        return;
    };
    let dead = broadcast_event(ui_clients, &Event::OpenPage { descriptor });
    drop_clients(ui_clients, dead);
}

/// Stops the transport and drops the queue. An account switch, logout or last
/// account removal must never leave the outgoing account's session playing.
fn reset_playback(playback: &PlaybackControl) {
    // An empty load stops the engine and publishes an empty queue reset.
    let _ = playback.send(PlaybackInput::Load {
        tracks: Vec::new(),
        start: 0,
        paused: true,
        position: None,
        volume: None,
        muted: None,
    });
}

async fn reload_account_settings(
    playback: &PlaybackControl,
    playback_settings: &mut crate::playback_settings::PlaybackSettings,
    download_path_state: &mut Option<Event>,
    ui_clients: &mut HashMap<u64, UiClient>,
) {
    if let Some(dbs) = crate::app::dbs() {
        let loaded = crate::playback_settings::load(&dbs.status).await;
        crate::playback_settings::install(&loaded);
        *playback_settings = loaded.clone();
        let _ = playback.send(PlaybackInput::SetSettings(Box::new(loaded)));
    }
    let path_event = Event::DownloadPath {
        path: crate::db::media_dir_display(),
        moved: None,
    };
    *download_path_state = Some(path_event.clone());
    let dead = broadcast_event(ui_clients, &path_event);
    drop_clients(ui_clients, dead);
}

/// Flushes the live session status before an account switch swaps the pools.
/// The bridge calls this off-loop; the page mirror supplies the outgoing
/// account's page hint. (D-07)
pub(crate) async fn flush_status_for_account_switch(playback: &PlaybackControl) {
    let page = stored_page();
    flush_status_now(playback, &page).await;
}

fn restore_offline_mode(has_active_account: bool, bridge_offline: bool) -> bool {
    !has_active_account && bridge_offline
}

/// Loads the stored session for the active data root and returns the restored
/// page hint (if any), applying the queue/volume to the playback service.
async fn restore_status(playback: &PlaybackControl, offline: bool) -> LastPage {
    let dbs = crate::app::dbs()?;
    let Ok(Some(status)) = crate::status::load(&dbs.status).await else {
        return None;
    };
    let page = PageDescriptor::from_stored_parts(&status.page_kind, &status.page_id);
    let Ok(resume) = crate::queue::resume(&dbs, &status, offline).await else {
        return page;
    };
    if !resume.tracks.is_empty() {
        let _ = playback.send(PlaybackInput::Load {
            tracks: resume.tracks,
            start: resume.start,
            paused: true,
            position: Some(resume.position),
            volume: Some(status.volume),
            muted: Some(status.muted),
        });
    } else {
        let _ = playback.send(PlaybackInput::Control {
            op: CoreCommand::SetVolume(status.volume),
        });
        let _ = playback.send(PlaybackInput::Control {
            op: CoreCommand::SetMuted(status.muted),
        });
    }
    page
}

/// Executes one text command. Returns a reply for read-only query commands;
/// everything else stays fire-and-forget. `announce` echoes the canonical
/// command to the attached UI as a toast (socket/tray calls; MPRIS opts out).
fn dispatch_text(services: &Services, line: &str, announce: bool) -> Option<String> {
    let command = match ipc_command::parse(line) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("daemon: ignored command {line:?}: {error}");
            return None;
        }
    };
    if announce {
        services
            .bridge
            .ipc_ran(ipc_command::canonical_string(&command));
    }
    match command.target() {
        CommandTarget::CorePlayback => {
            if let Some(op) = playback::command_for_text(&command) {
                let _ = services.playback.send(PlaybackInput::Control { op });
            }
            None
        }
        CommandTarget::CoreBridge => {
            dispatch_core_bridge(services, &command);
            None
        }
        CommandTarget::Query => Some(query_json(&services.playback.snapshot(), &command)),
        CommandTarget::Presentation => {
            _ = services.ui_forward.send(line.to_string());
            None
        }
        CommandTarget::Lifecycle => {
            #[expect(
                clippy::wildcard_enum_match_arm,
                reason = "lifecycle dispatch over the 83-variant IpcCommand handles Quit/Show; enumerating the no-op fallback would restate the vocabulary"
            )]
            match command {
                IpcCommand::Quit => {
                    _ = services.lifecycle.send(Lifecycle::Quit);
                }
                IpcCommand::Show => {
                    _ = services.lifecycle.send(Lifecycle::Show);
                }
                _ => {}
            }
            None
        }
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "open query dispatch over the 83-variant IpcCommand; the empty-object fallback covers every non-query command"
)]
fn query_json(snapshot: &Snapshot, command: &IpcCommand) -> String {
    let state = snapshot.state;
    match command {
        IpcCommand::Status => {
            let value = serde_json::json!({
                "state": format!("{:?}", state.state()).to_lowercase(),
                "index": state.index,
                "queue_rev": state.queue_rev,
                "duration": state.duration(),
                "position": state.position_at(crate::linux::monotonic_ns()),
                "volume": state.volume(),
                "muted": state.muted(),
                "loading": state.loading(),
                "normalization": state.normalization_code(),
                "eq": snapshot.eq_profile,
                "rss_kib": crate::linux::rss_kib(),
                "engine_available": snapshot.engine_available,
                "retrying": snapshot.retrying,
                "retry_attempt": snapshot.retry_attempt,
                "sleep_remaining": snapshot.sleep_remaining_secs,
                "metrics": snapshot.metrics,
                "current": snapshot
                    .queue
                    .get(state.index as usize)
                    .map(|track| serde_json::json!({
                        "id": track.id,
                        "title": track.title,
                        "artist": track.artist,
                        "album": track.album,
                    })),
                "last_error": snapshot.last_error,
            });
            value.to_string()
        }
        IpcCommand::QueueQuery => {
            let ids: Vec<&str> = snapshot
                .queue
                .iter()
                .map(|track| track.id.as_str())
                .collect();
            serde_json::json!({
                "rev": snapshot.queue_rev,
                "index": state.index,
                "len": ids.len(),
                "ids": ids,
            })
            .to_string()
        }
        IpcCommand::OutputList => {
            // The text-socket dispatcher invokes this from a synchronous
            // callback. Run PipeWire output discovery on the blocking pool so
            // a slow or connecting audio server never stalls the dispatcher.
            let discover = crate::player::list_output_devices;
            let result = match tokio::runtime::Handle::try_current() {
                Ok(handle)
                    if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread =>
                {
                    tokio::task::block_in_place(|| {
                        handle
                            .block_on(tokio::task::spawn_blocking(discover))
                            .unwrap_or_else(|error| Err(format!("output discovery task: {error}")))
                    })
                }
                // Tests and current-thread callers cannot block-in-place;
                // discovery is short enough to run inline there.
                _ => discover(),
            };
            match result {
                Ok(devices) => serde_json::json!({ "devices": devices }).to_string(),
                Err(error) => serde_json::json!({ "error": error }).to_string(),
            }
        }
        IpcCommand::EqList => serde_json::json!({
            "active": snapshot.eq_profile,
            "preamp_db": snapshot.eq_preamp_db,
            "filters": snapshot.eq_filters,
            "graphic_bands": snapshot.eq_graphic_bands,
            "profiles": crate::eq::list_profiles(),
        })
        .to_string(),
        IpcCommand::DownloadPathQuery => {
            let resolved = crate::db::media_dir()
                .map(|path| path.display().to_string())
                .unwrap_or_default();
            serde_json::json!({
                "path": crate::db::media_dir_display(),
                "resolved": resolved,
            })
            .to_string()
        }
        _ => "{}".to_string(),
    }
}

fn current_track(snapshot: &Snapshot) -> Option<&Track> {
    snapshot.queue.get(snapshot.state.index as usize)
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "open core-bridge dispatch over the 83-variant IpcCommand; enumerating the unhandled fallback would restate the vocabulary"
)]
fn dispatch_core_bridge(services: &Services, command: &IpcCommand) {
    let bridge = &services.bridge;
    let snapshot = services.playback.snapshot();
    let current = current_track(&snapshot);
    match command {
        IpcCommand::Sync(mode) => bridge.sync(*mode),
        IpcCommand::Refresh => bridge.sync(SyncMode::Incremental),
        IpcCommand::Sleep(minutes) => {
            let _ = services
                .playback
                .send(PlaybackInput::SetSleepTimer(*minutes));
        }
        IpcCommand::EqNext => {
            let _ = services.playback.send(PlaybackInput::CycleEq);
        }
        IpcCommand::EqOff => {
            let _ = services.playback.send(PlaybackInput::SetEq(None));
        }
        IpcCommand::EqSet(profile) => {
            let _ = services
                .playback
                .send(PlaybackInput::SetEq(Some(profile.clone())));
        }
        IpcCommand::Scrobble(enabled) => {
            let _ = services.playback.send(PlaybackInput::SetScrobble(*enabled));
        }
        IpcCommand::Stream(change) => {
            let _ = services
                .playback
                .send(PlaybackInput::ApplyStreamChange(change.clone()));
        }
        IpcCommand::ColorContrast(contrast) => {
            bridge.set_color_contrast(*contrast);
        }
        IpcCommand::ColorSaturation(saturation) => {
            bridge.set_color_saturation(*saturation);
        }
        IpcCommand::OutputBackend { backend, device } => {
            let _ = services.playback.send(PlaybackInput::SetOutputBackend {
                backend: *backend,
                device: device.clone(),
            });
        }
        IpcCommand::OutputMode {
            exclusive,
            bit_perfect,
        } => {
            let _ = services.playback.send(PlaybackInput::SetOutputMode {
                exclusive: *exclusive,
                bit_perfect: *bit_perfect,
            });
        }
        IpcCommand::OutputSet(device) => {
            let _ = services.playback.send(PlaybackInput::SetOutputDevice {
                device: Some(device.clone()),
                follow_default: false,
            });
        }
        IpcCommand::OutputDefault => {
            let _ = services.playback.send(PlaybackInput::SetOutputDevice {
                device: None,
                follow_default: true,
            });
        }
        IpcCommand::Wipe(scope) => {
            let scope = match scope {
                ipc_command::WipeScope::Album => "album",
                ipc_command::WipeScope::Lyrics => "lyrics",
                ipc_command::WipeScope::Covers => "covers",
            };
            bridge.wipe(scope.to_string());
        }
        IpcCommand::Logout => bridge.logout(),
        IpcCommand::RemoveAccount { keep_data } => bridge.remove_account(*keep_data),
        IpcCommand::PlaylistCreate { name, offline } => match current {
            Some(track) => bridge.create_playlist(name.clone(), vec![track.id.clone()], *offline),
            None => bridge.error("Nothing is playing; playlist create needs a current track."),
        },
        IpcCommand::PlaylistAdd { targets, playlist } => {
            let current_id = current.map(|track| track.id.clone());
            bridge.playlist_add(targets.clone(), playlist.clone(), current_id);
        }
        IpcCommand::PlaylistAddQueue { playlist } => {
            // The queue is playback state, so the core resolves it from the
            // same snapshot the transport uses; no UI attachment required.
            let ids: Vec<String> = snapshot
                .queue
                .iter()
                .map(|track| track.id.clone())
                .filter(|id| !id.is_empty())
                .collect();
            if ids.is_empty() {
                bridge.error("The queue is empty; nothing to save.");
            } else {
                bridge.playlist_add_ids(ids, playlist.clone());
            }
        }
        IpcCommand::PlaylistRemove { targets, playlist } => {
            let current_id = current.map(|track| track.id.clone());
            bridge.playlist_remove(targets.clone(), playlist.clone(), current_id);
        }
        IpcCommand::PlaylistDelete { playlist } => bridge.delete_playlist(playlist.clone()),
        IpcCommand::Download { request } => {
            let wire = current.map(|track| CurrentTrack {
                id: track.id.clone(),
                title: track.title.clone(),
                artist: track.artist.clone(),
                album: track.album.clone(),
                album_id: track.album_id.clone(),
            });
            bridge.download_request(request.clone(), wire);
        }
        IpcCommand::DownloadPathSet(path) => {
            bridge.set_download_path(path.clone());
        }
        IpcCommand::Shuffle {
            target: ShuffleTarget::Album(Some(query)),
        } => bridge.shuffle_album_query(query.clone()),
        IpcCommand::Shuffle {
            target: ShuffleTarget::Artist(Some(query)),
        } => bridge.shuffle_artist_query(query.clone()),
        IpcCommand::Shuffle {
            target: ShuffleTarget::Album(None),
        } => match current
            .and_then(|track| (!track.album_id.is_empty()).then(|| track.album_id.clone()))
        {
            // The text surface names albums; with no name, the playing album is
            // the only sensible target.
            Some(album_id) => bridge.shuffle_album(album_id),
            None => bridge.error("Shuffle album needs a playing album or an album name."),
        },
        IpcCommand::Shuffle {
            target: ShuffleTarget::Artist(None),
        } => match current.map(|track| track.artist.clone()) {
            Some(artist) if !artist.is_empty() => bridge.shuffle_artist_query(artist),
            _ => bridge.error("Shuffle artist needs a playing artist or an artist name."),
        },
        IpcCommand::Shuffle {
            target: ShuffleTarget::Queue,
        } => {
            // `shuffle queue` is playback-owned; reaching here means the
            // command classification drifted.
            eprintln!("daemon: shuffle queue belongs to the playback core");
        }
        IpcCommand::Radio { seed } => {
            let (kind, id) = match seed {
                RadioSeed::Current | RadioSeed::Song(None) => match current {
                    Some(track) => ("song".to_string(), track.id.clone()),
                    None => {
                        bridge.error("Radio current needs a playing track.");
                        return;
                    }
                },
                RadioSeed::Album(None) => match current
                    .and_then(|track| (!track.album_id.is_empty()).then(|| track.album_id.clone()))
                {
                    Some(id) => ("album".to_string(), id),
                    None => {
                        bridge.error("Radio album needs a playing album.");
                        return;
                    }
                },
                // Text-socket seeds are names (or ids); resolve them through
                // the same search the UI's named requests use (D-13).
                RadioSeed::Song(Some(query)) => {
                    bridge.play_radio_query("song".to_string(), query.clone(), 0);
                    return;
                }
                RadioSeed::Album(Some(query)) => {
                    bridge.play_radio_query("album".to_string(), query.clone(), 0);
                    return;
                }
            };
            bridge.play_radio(kind, id, 0);
        }
        IpcCommand::RandomAlbum => bridge.play_random_album(),
        IpcCommand::PlaySong(id) => bridge.play_song(id.clone(), String::new()),
        IpcCommand::PlaySongInAlbum(id) => bridge.play_song_in_album(id.clone()),
        IpcCommand::DownloadSong(id) => bridge.quick_download("song".to_string(), id.clone(), true),
        _ => {
            eprintln!("daemon: core bridge dispatch does not handle {command:?}");
        }
    }
}

fn handle_client_message(
    ui_clients: &HashMap<u64, UiClient>,
    conn: u64,
    message: Message,
    services: &Services,
    playback: &PlaybackControl,
) {
    match message {
        Message::PlayerRequest(request) => {
            if ui_clients
                .get(&conn)
                .is_some_and(|client| client.role == Role::Control)
            {
                // The typed transport surface belongs to the UI window;
                // external tooling uses the JSON bridge requests instead.
                let reply = PlayerReply {
                    req: request.req,
                    ok: false,
                    code: ErrorCode::InvalidArgs,
                    applied_seq: 0,
                };
                if let Some(client) = ui_clients.get(&conn) {
                    let _ = client
                        .outbox
                        .send(&Frame::new(proto::KIND_PLAYER_REPLY, reply.encode()));
                }
                return;
            }
            let input = if matches!(request.op, proto::PlayerOp::Resync) {
                PlaybackInput::Resync {
                    conn,
                    req: request.req,
                }
            } else {
                PlaybackInput::Ui {
                    conn,
                    req: request.req,
                    op: request.op,
                }
            };
            let _ = playback.send(input);
        }
        Message::Request(request) => {
            // `qq` asks the core to quit through the bridge-shaped surface; it
            // is a lifecycle action, not a bridge method.
            if request.method == "shutdown_core" {
                _ = services.lifecycle.send(Lifecycle::Quit);
                if let Ok(bytes) = proto::json_encode(&ReplyJson::ok(request.req))
                    && let Some(client) = ui_clients.get(&conn)
                {
                    let _ = client
                        .outbox
                        .send(&Frame::new(proto::KIND_REPLY_JSON, bytes));
                }
                return;
            }
            // A malformed or misnamed request is an error reply, never a
            // successful no-op (D-08).
            let reply = match dispatch_bridge(&services.bridge, &request.method, &request.args) {
                Ok(()) => ReplyJson::ok(request.req),
                Err((code, message)) => ReplyJson::err(request.req, code, message),
            };
            if let Ok(bytes) = proto::json_encode(&reply)
                && let Some(client) = ui_clients.get(&conn)
            {
                let _ = client
                    .outbox
                    .send(&Frame::new(proto::KIND_REPLY_JSON, bytes));
            }
        }
        other @ (Message::Hello(_)
        | Message::Welcome(_)
        | Message::Reject(_)
        | Message::Bye(_)
        | Message::ProtocolError(_)
        | Message::Activate
        | Message::Ping(_)
        | Message::Pong(_)
        | Message::Reply(_)
        | Message::Event(_)
        | Message::PlayerReply(_)
        | Message::PlaybackState(_)
        | Message::QueueDelta(_)
        | Message::QueueRows(_)) => {
            crate::debug_log!("daemon: unexpected client frame: {other:?}");
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "the daemon loop passes its independent state slots; bundling them would restate the loop"
)]
fn handle_playback_output(
    ui_clients: &mut HashMap<u64, UiClient>,
    output: PlaybackOutput,
    playback: &PlaybackControl,
    bridge: &Bridge,
    settings: &mut crate::playback_settings::PlaybackSettings,
    settings_dirty: &mut bool,
    status_dirty: &mut bool,
    download_reconcile_owed: &AtomicBool,
) {
    match output {
        PlaybackOutput::Ack {
            conn,
            req,
            ok,
            code,
            applied_seq,
        } => {
            if let Some(conn) = conn
                && let Some(client) = ui_clients.get(&conn)
            {
                let reply = PlayerReply {
                    req,
                    ok,
                    code,
                    applied_seq,
                };
                let _ = client
                    .outbox
                    .send(&Frame::new(proto::KIND_PLAYER_REPLY, reply.encode()));
            }
            if !ok {
                eprintln!("daemon: player request failed: {code:?}");
            }
        }
        PlaybackOutput::State(state) => {
            let frame = Frame::new(proto::KIND_PLAYBACK_STATE, state.encode());
            let dead: Vec<u64> = ui_clients
                .iter()
                .filter(|(_, client)| client.role == Role::Ui)
                .filter(|(_, client)| !client.bootstrapping)
                .filter(|(_, client)| client.features & proto::FEATURE_PLAYBACK_STREAM != 0)
                .filter(|(_, client)| !client.outbox.send_latest(&frame))
                .map(|(conn, _)| *conn)
                .collect();
            drop_clients(ui_clients, dead);
            *status_dirty = true;
        }
        PlaybackOutput::Delta(delta) => {
            if let Ok(bytes) = delta.encode() {
                let frame = Frame::new(proto::KIND_QUEUE_DELTA, bytes);
                let dead = broadcast_frame(ui_clients, &frame);
                drop_clients(ui_clients, dead);
            }
            *status_dirty = true;
        }
        PlaybackOutput::Reset { rev, queue } => {
            for frame in playback::reset_frames(rev, &queue) {
                let dead: Vec<u64> = ui_clients
                    .iter()
                    .filter(|(_, client)| !client.bootstrapping)
                    .filter(|(_, client)| wants_frame(client, proto::KIND_QUEUE_DELTA))
                    .filter(|(_, client)| !client.outbox.send_bytes(Arc::clone(&frame)))
                    .map(|(conn, _)| *conn)
                    .collect();
                drop_clients(ui_clients, dead);
            }
            *status_dirty = true;
        }
        PlaybackOutput::Error(message) => {
            eprintln!("daemon: playback error: {message}");
            let dead = broadcast_event(ui_clients, &Event::Error(message));
            drop_clients(ui_clients, dead);
        }
        PlaybackOutput::Notice(message) => {
            eprintln!("daemon: playback: {message}");
            let dead = broadcast_event(ui_clients, &Event::IpcRan(message));
            drop_clients(ui_clients, dead);
        }
        PlaybackOutput::EngineUnavailable(message) => {
            eprintln!("daemon: audio engine unavailable: {message}");
            let dead = broadcast_event(
                ui_clients,
                &Event::Error(format!("Audio engine unavailable: {message}")),
            );
            drop_clients(ui_clients, dead);
        }
        PlaybackOutput::EqChanged(name) => {
            bridge.eq_changed(name);
        }
        PlaybackOutput::SettingsChanged(next) => {
            let download_format_changed = settings.download_format != next.download_format;
            *settings = *next;
            *settings_dirty = true;
            bridge.settings_changed(settings.clone());
            if download_format_changed {
                // Existing config-tier downloads are re-fetched in the new
                // profile; the bridge scan no-ops when nothing mismatches.
                // The owed flag makes the next online probe retry a pass that
                // an offline transition interrupted.
                download_reconcile_owed.store(true, Ordering::Release);
                if crate::session::online() {
                    bridge.reconcile_downloads();
                }
            }
        }
        PlaybackOutput::ServerUnavailable => {
            // The core already stopped the transport. Flip the whole app to
            // the downloaded catalog and surface the one canonical message;
            // the 5 s health probe owns the way back online.
            eprintln!("daemon: server unavailable; serving local downloads");
            bridge.note_connection(false);
            let _ = playback.send(PlaybackInput::SetOffline(true));
            bridge.error(crate::player::SERVER_UNAVAILABLE);
            *status_dirty = true;
        }
    }
    publish_mpris(&playback.snapshot());
}

fn broadcast_frame(ui_clients: &HashMap<u64, UiClient>, frame: &Frame) -> Vec<u64> {
    ui_clients
        .iter()
        .filter(|(_, client)| !client.bootstrapping)
        .filter(|(_, client)| wants_frame(client, frame.kind))
        .filter(|(_, client)| !client.outbox.send(frame))
        .map(|(conn, _)| *conn)
        .collect()
}

/// Whether one attached client asked for this frame kind. UI clients may
/// advertise a subset of the streams in `Hello` (`UiClient.features`); the
/// kinds that have a feature bit are only sent when that bit is set (D-15).
fn wants_frame(client: &UiClient, kind: u8) -> bool {
    if client.role != Role::Ui {
        return false;
    }
    match kind {
        proto::KIND_PLAYBACK_STATE => client.features & proto::FEATURE_PLAYBACK_STREAM != 0,
        proto::KIND_QUEUE_DELTA | proto::KIND_QUEUE_ROWS => {
            client.features & proto::FEATURE_QUEUE_STREAM != 0
        }
        _ => true,
    }
}

fn broadcast_event(ui_clients: &HashMap<u64, UiClient>, event: &Event) -> Vec<u64> {
    let Ok(frame) = proto::event_frame(event) else {
        return Vec::new();
    };
    broadcast_frame(ui_clients, &frame)
}

fn drop_clients(ui_clients: &mut HashMap<u64, UiClient>, dead: Vec<u64>) {
    for conn in dead {
        if let Some(client) = ui_clients.remove(&conn) {
            crate::debug_log!("daemon: dropping slow client {conn}");
            client.outbox.close();
        }
    }
}

/// Streams the initial session state to one freshly connected UI client.
///
/// The queue can be thousands of rows (`QueueRows` bootstrap frames), so this
/// runs in a per-client task and waits for outbox capacity instead of
/// overflowing the bounded queue and disconnecting a healthy client (D-06).
/// `false` means the client went away (or rejected the backlog) mid-bootstrap
/// and must not be registered.
#[expect(
    clippy::too_many_arguments,
    reason = "the bootstrap frames are independent pieces of the session; a wrapper would restate them"
)]
async fn bootstrap_client(
    outbox: &Outbox,
    snapshot: &Snapshot,
    header: Option<&Event>,
    auth: Option<&Event>,
    connection: Option<&Event>,
    eq: Option<&Event>,
    settings: Option<&Event>,
    download_path: Option<&Event>,
    page: &LastPage,
    features: u32,
) -> bool {
    if features & proto::FEATURE_PLAYBACK_STREAM != 0 {
        let mut state = snapshot.state;
        state.seq = state.seq.max(1);
        let frame = Frame::new(proto::KIND_PLAYBACK_STATE, state.encode());
        if !outbox.send_await(&frame).await {
            return false;
        }
    }
    if features & proto::FEATURE_QUEUE_STREAM != 0 {
        for frame in playback::reset_frames(snapshot.queue_rev, &snapshot.queue) {
            if !outbox.send_bytes_await(frame).await {
                return false;
            }
        }
    }
    // Header/auth/connection/eq/settings/download_path/page are single events
    // every UI client needs regardless of its stream feature bits.
    for event in [header, auth, connection, eq, settings, download_path]
        .into_iter()
        .flatten()
    {
        if let Ok(frame) = proto::event_frame(event)
            && !outbox.send_await(&frame).await
        {
            return false;
        }
    }
    if let Some(descriptor) = page {
        let event = Event::OpenPage {
            descriptor: descriptor.clone(),
        };
        if let Ok(frame) = proto::event_frame(&event)
            && !outbox.send_await(&frame).await
        {
            return false;
        }
    }
    true
}

fn publish_mpris(snapshot: &Snapshot) {
    let state = snapshot.state;
    crate::inhibit::set(matches!(state.state(), proto::StateWire::Playing));
    // The tray icon doubles as a playback indicator: the pause glyph while
    // audio plays, the play glyph while the core is paused or stopped.
    crate::tray::set_playing(matches!(state.state(), proto::StateWire::Playing));
    let current = current_track(snapshot);
    crate::mpris::publish(crate::mpris::Snapshot {
        playback_status: match state.state() {
            proto::StateWire::Playing => "Playing",
            proto::StateWire::Paused => "Paused",
            proto::StateWire::Stopped => "Stopped",
        }
        .to_string(),
        loop_status: match state.repeat() {
            proto::RepeatWire::Off => "None",
            proto::RepeatWire::One => "Track",
            proto::RepeatWire::All => "Playlist",
        }
        .to_string(),
        shuffle: state.shuffle(),
        title: current.map(|track| track.title.clone()).unwrap_or_default(),
        artist: current
            .map(|track| track.artist.clone())
            .unwrap_or_default(),
        album: current.map(|track| track.album.clone()).unwrap_or_default(),
        track_id: current.map(|track| track.id.clone()).unwrap_or_default(),
        duration_us: (state.duration() * 1_000_000.0) as i64,
        position_us: (state.position_at(crate::linux::monotonic_ns()) * 1_000_000.0) as i64,
        volume: state.volume() / 100.0,
        can_next: !snapshot.queue.is_empty(),
        can_prev: !snapshot.queue.is_empty(),
        art_url: current
            .map(|track| track.cover_url.clone())
            .unwrap_or_default(),
    });
}

fn build_status(snapshot: &Snapshot, page: &LastPage) -> crate::status::SessionStatus {
    let account = crate::accounts::active_identity();
    let current = current_track(snapshot);
    let queue: Vec<&str> = snapshot
        .queue
        .iter()
        .map(|track| track.id.as_str())
        .collect();
    let queue = serde_json::to_string(&queue).unwrap_or_default();
    crate::status::SessionStatus {
        server_url: account
            .as_ref()
            .map(|account| account.server_url.clone())
            .unwrap_or_default(),
        username: account
            .as_ref()
            .map(|account| account.username.clone())
            .unwrap_or_default(),
        album_id: current
            .and_then(|track| (!track.album_id.is_empty()).then(|| track.album_id.clone())),
        song_id: current.map(|track| track.id.clone()),
        page_kind: page
            .as_ref()
            .map(|page| page.kind.api_kind().to_string())
            .unwrap_or_default(),
        page_id: page
            .as_ref()
            .map(|page| page.id.clone())
            .unwrap_or_default(),
        queue,
        queue_index: snapshot.state.index as i64,
        position: snapshot.state.position_at(crate::linux::monotonic_ns()),
        volume: snapshot.state.volume(),
        muted: snapshot.state.muted(),
        updated_at: crate::consts::now_secs(),
    }
}

fn spawn_status_flush(playback: &PlaybackControl, page: &LastPage, inflight: Arc<AtomicBool>) {
    let Some(dbs) = crate::app::dbs() else {
        inflight.store(false, Ordering::Release);
        return;
    };
    let status = build_status(&playback.snapshot(), page);
    crate::app::runtime().spawn(async move {
        if let Err(error) = crate::status::save(&dbs.status, &status).await {
            eprintln!("daemon: status flush failed: {error:#}");
        }
        inflight.store(false, Ordering::Release);
    });
}

async fn flush_status_now(playback: &PlaybackControl, page: &LastPage) {
    let Some(dbs) = crate::app::dbs() else {
        return;
    };
    let status = build_status(&playback.snapshot(), page);
    if let Err(error) = crate::status::save(&dbs.status, &status).await {
        eprintln!("daemon: status flush failed: {error:#}");
    }
}

fn show_window(
    ui_clients: &mut HashMap<u64, UiClient>,
    ui_child: &mut Option<std::process::Child>,
) {
    let ui_attached = ui_clients.values().any(|client| client.role == Role::Ui);
    if ui_attached {
        let frame = Frame::new(proto::KIND_ACTIVATE, Vec::new());
        let dead = broadcast_frame(ui_clients, &frame);
        drop_clients(ui_clients, dead);
    } else {
        ensure_ui_child(ui_child);
    }
}

/// The GPUI child binary: `MUSIKA_UI_BIN`, else the `musika-ui` sibling of the
/// current executable (the installed wrapper and cargo target dirs both put it
/// next to `musika`). Shared with `musika --ui`, which execs the same path.
pub(crate) fn ui_binary_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("MUSIKA_UI_BIN") {
        return Some(PathBuf::from(path));
    }
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("musika-ui"))
}

fn ensure_ui_child(child: &mut Option<std::process::Child>) {
    if let Some(child) = child.as_mut()
        && child.try_wait().ok().flatten().is_none()
    {
        return;
    }
    let Some(ui) = ui_binary_path() else {
        eprintln!("daemon: cannot locate the UI binary");
        return;
    };
    let log = crate::db::config_dir()
        .ok()
        .map(|dir| dir.join("musika-ui.log"));
    let mut command = std::process::Command::new(&ui);
    command.stdin(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `pre_exec` runs in the forked child; the closure only calls
        // `close_range(CLOEXEC)` (async-signal-safe, no allocation) and returns
        // an integer error.
        unsafe {
            command.pre_exec(crate::linux::close_inherited_fds);
        }
    }
    if let Some(log) = log
        && let Ok(file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
        && let Ok(file2) = file.try_clone()
    {
        command.stdout(std::process::Stdio::from(file));
        command.stderr(std::process::Stdio::from(file2));
    }
    match command.spawn() {
        Ok(spawned) => {
            eprintln!("daemon: spawned UI child pid {}", spawned.id());
            *child = Some(spawned);
        }
        Err(error) => eprintln!("daemon: could not spawn {}: {error}", ui.display()),
    }
}

fn arg<T: DeserializeOwned>(args: &serde_json::Value, key: &str) -> Option<T> {
    args.get(key)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

/// Generate the core's request dispatcher from the shared bridge RPC table:
/// each arm extracts the declared arguments from the request's JSON object and
/// calls the matching `Bridge` handler.
///
/// Failures are typed `(ErrorCode, message)` so the caller can answer with an
/// error reply instead of a bogus `ok: true` (D-08): a missing or mistyped
/// argument is `InvalidArgs`, an unknown method is `UnknownRequest`.
macro_rules! bridge_dispatch {
    ($( $name:ident ( $( $field:ident : $ty:ty ),* $(,)? ), )*) => {
        fn dispatch_bridge(
            bridge: &Bridge,
            method: &str,
            args: &serde_json::Value,
        ) -> Result<(), (ErrorCode, String)> {
            match method {
                $(
                    stringify!($name) => {
                        $(
                            let Some($field) = arg::<$ty>(args, stringify!($field)) else {
                                return Err((
                                    ErrorCode::InvalidArgs,
                                    format!(
                                        "{} requires argument `{}`",
                                        stringify!($name),
                                        stringify!($field)
                                    ),
                                ));
                            };
                        )*
                        let _ = bridge.$name($($field),*);
                    }
                )*
                _ => {
                    return Err((
                        ErrorCode::UnknownRequest,
                        format!("unknown bridge method {method}"),
                    ));
                }
            }
            Ok(())
        }
    };
}

crate::for_each_bridge_rpc!(bridge_dispatch);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_has_exactly_one_target() {
        // The classification is exhaustive by construction; this guards against
        // a variant silently changing category.
        assert_eq!(
            ipc_command::parse("play_pause").unwrap().target(),
            CommandTarget::CorePlayback
        );
        assert_eq!(
            ipc_command::parse("status").unwrap().target(),
            CommandTarget::Query
        );
        assert_eq!(
            ipc_command::parse("sync").unwrap().target(),
            CommandTarget::CoreBridge
        );
        assert_eq!(
            ipc_command::parse("move_down").unwrap().target(),
            CommandTarget::Presentation
        );
        // The selection lives in the UI, so the selected-rows playlist add is
        // forwarded to the attached UI instead of running in the core.
        assert_eq!(
            ipc_command::parse("playlist add selected; Mix")
                .unwrap()
                .target(),
            CommandTarget::Presentation
        );
        assert_eq!(
            ipc_command::parse("playlist add current; Mix")
                .unwrap()
                .target(),
            CommandTarget::CoreBridge
        );
        // The queue lives in the core, so saving it is core-owned work.
        assert_eq!(
            ipc_command::parse("playlist add queue; Mix")
                .unwrap()
                .target(),
            CommandTarget::CoreBridge
        );
        assert_eq!(
            ipc_command::parse("quit").unwrap().target(),
            CommandTarget::Lifecycle
        );
        assert_eq!(
            ipc_command::parse("eq list").unwrap().target(),
            CommandTarget::Query
        );
        assert_eq!(
            ipc_command::parse("eq next").unwrap().target(),
            CommandTarget::CoreBridge
        );
        assert_eq!(
            ipc_command::parse("eq off").unwrap().target(),
            CommandTarget::CoreBridge
        );
        assert_eq!(
            ipc_command::parse("eq \"HD 650\"").unwrap().target(),
            CommandTarget::CoreBridge
        );
    }

    #[test]
    fn query_json_exposes_active_eq_and_inhouse_dsp_summary() {
        let snapshot = Snapshot {
            eq_profile: Some("HD 650".to_string()),
            eq_preamp_db: -4.5,
            eq_filters: 3,
            eq_graphic_bands: 127,
            ..Default::default()
        };

        let status: serde_json::Value =
            serde_json::from_str(&query_json(&snapshot, &IpcCommand::Status)).unwrap();
        assert_eq!(status["eq"], serde_json::json!("HD 650"));
        #[cfg(target_os = "linux")]
        assert!(status["rss_kib"].as_u64().unwrap_or(0) > 0);

        let eq_list: serde_json::Value =
            serde_json::from_str(&query_json(&snapshot, &IpcCommand::EqList)).unwrap();
        assert_eq!(eq_list["active"], serde_json::json!("HD 650"));
        assert_eq!(eq_list["preamp_db"], serde_json::json!(-4.5));
        assert_eq!(eq_list["filters"], serde_json::json!(3));
        assert_eq!(eq_list["graphic_bands"], serde_json::json!(127));
        assert!(eq_list["profiles"].is_array());
    }

    #[test]
    fn restore_offline_mode_preserves_queue_when_account_exists() {
        assert!(!restore_offline_mode(true, true));
        assert!(!restore_offline_mode(true, false));
        assert!(restore_offline_mode(false, true));
        assert!(!restore_offline_mode(false, false));
    }

    #[test]
    fn dispatch_bridge_reports_invalid_args_instead_of_success() {
        // D-08: a missing argument must be an `InvalidArgs` error reply, not a
        // silent `ok: true`.
        let (tx, mut rx) = mpsc::unbounded_channel();
        let bridge = Bridge::new(tx);
        let missing = dispatch_bridge(
            &bridge,
            "play_song",
            &serde_json::json!({ "song_id": "s1" }),
        );
        let Err((code, message)) = missing else {
            panic!("a missing argument must fail");
        };
        assert_eq!(code, ErrorCode::InvalidArgs);
        assert!(message.contains("order"), "diagnostic names the argument");

        let unknown = dispatch_bridge(&bridge, "not_a_method", &serde_json::json!({}));
        let Err((code, _)) = unknown else {
            panic!("an unknown method must fail");
        };
        assert_eq!(code, ErrorCode::UnknownRequest);
        // Bridge::new queues a header refresh; drain it so the test leaves no
        // task behind that could touch a database during teardown.
        while rx.try_recv().is_ok() {}
    }

    #[test]
    fn blocking_output_query_offloads_without_panicking() {
        // Mirrors `query_json`'s `OutputList` path: the text-socket callback is
        // synchronous, so the blocking probe runs on the blocking pool while
        // only the callback thread parks (D-18).
        let runtime = crate::app::runtime();
        let value = runtime.block_on(async {
            tokio::task::block_in_place(|| {
                runtime
                    .handle()
                    .block_on(tokio::task::spawn_blocking(|| 7u32))
                    .expect("blocking task joins")
            })
        });
        assert_eq!(value, 7);
    }
}
