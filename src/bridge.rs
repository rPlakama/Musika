// Musika — GPUI backend bridge (G1).
//!
//! UI thread never touches tokio/DBs directly. Requests go to the shared
//! runtime and return as plain `Event`s over a tokio channel; the GPUI root
//! task drains them and notifies its entity.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use tokio::sync::mpsc::UnboundedSender;

mod helpers;
use helpers::*;
/// Page-payload cores re-exported under `cfg(test)` so the full-DB integration
/// tests (`src/test/artist_page.rs`) can build payloads against their own
/// fixture [`crate::db::Dbs`] instead of the process-wide start-up databases.
#[cfg(test)]
pub(crate) use helpers::{PageData, artist_page_data, page_data_on};

mod actions;
// The scope -> row-kind mapping is shared with the GPUI Alt snapshot: an
// all-unloaded whole-section selection still has to arm the bulk board with the
// row kind its scope paints (W1). Gated because only the GPUI front end reads
// the re-export; the core uses the function through `actions` directly.
#[cfg(feature = "gpuui")]
pub(crate) use actions::scope_row_kind;
mod auth;
mod covers;
mod downloads;
mod library;
mod maintenance;
pub(crate) use maintenance::SyncQueue;
#[cfg(test)]
pub(crate) use maintenance::drive_syncs;
mod marks;
mod page;
mod playback;
mod playlists;
mod radio;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SyncMode {
    Incremental,
    All,
    Repair,
}

/// One quick action applied to a whole library section (`quick_selection_range`).
///
/// The UI derives the section's `(scope, order, start, count)` span from the
/// live projection and only forwards the verb: the core resolves the exact row
/// ids from the same ORDER BY/offline filter the library paints, so a
/// virtualized section never has to be loaded into the UI window first.
///
/// `on` follows the UI's quick verbs: it is the state the action leaves behind
/// (`Favorite { on: true }` stars, `false` unstars).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BulkQuickVerb {
    AddToQueue,
    Favorite { on: bool },
    Download { on: bool },
}

/// Source file facts for the fullscreen/status top bars. `bit_rate` is the
/// provider's kbps value; `size` lets the UI derive a rate when it is absent.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TrackInfo {
    pub song_id: String,
    pub suffix: Option<String>,
    pub bit_rate: Option<i64>,
    pub size: Option<i64>,
}

/// Which catalog entity an [`Event::Notes`] payload describes.
///
/// Album descriptions and artist biographies live in separate cache tables
/// (`album_info` / `artist_info`) and carry unrelated provider ids, so the
/// payload must say which id it names instead of passing an artist id through
/// the album field (D-27).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NotesKind {
    /// `album_info` description for an album id.
    #[default]
    Album,
    /// `artist_info` biography for an artist id.
    Artist,
}

fn is_all_library_availability(value: &crate::model::LibraryAvailability) -> bool {
    *value == crate::model::LibraryAvailability::ALL
}

fn is_all_artist_availability(value: &crate::model::ArtistAvailability) -> bool {
    *value == crate::model::ArtistAvailability::ALL
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[expect(
    clippy::large_enum_variant,
    reason = "events are serialized frames consumed one at a time; boxing the page payload would move the cost to an allocation per frame and churn every construction site"
)]
pub enum Event {
    LoginRequired {
        offline_available: bool,
    },
    /// The server health probe changed the effective connection state. No
    /// toast is attached: pings are a background invariant, and the UI only
    /// refreshes its catalog on a transition.
    Connection {
        online: bool,
    },
    /// Core answer: the available PipeWire output sinks.
    OutputDevices {
        devices: Vec<crate::player::OutputDevice>,
    },
    /// Core answer: the active EQ profile (`None` = off).
    EqChanged(Option<String>),
    /// Core answer: the persisted playback preference snapshot.
    Settings(Box<crate::playback_settings::PlaybackSettings>),
    /// Core answer: active offline download directory (formatted Linux-style).
    /// `moved` is `Some(count)` after an explicit `download path` change so the
    /// UI toasts; `None` is a silent state sync (bootstrap / account switch).
    DownloadPath {
        path: String,
        moved: Option<usize>,
    },
    /// Core answer: source-file metadata for the current queue row.
    TrackInfo(TrackInfo),
    LoggedIn {
        server_url: String,
        username: String,
        offline: bool,
    },
    AuthError(String),
    LoggedOut,
    AccountRemoved {
        label: String,
        next: Option<String>,
    },
    CommandSuggestions {
        generation: u64,
        start: usize,
        end: usize,
        rows: Vec<(String, String)>,
    },
    PlaylistDeleted {
        id: String,
        name: String,
        error: Option<String>,
    },
    PlaylistSaved {
        name: String,
        offline: bool,
        created: bool,
        removed: bool,
        /// A playlist-page reorder; success is silent (no add/remove toast).
        moved: bool,
        /// Number of rows added/removed by a page paste/delete; 0 for the
        /// command-driven create/add/rm toasts.
        rows: usize,
        /// Playlist page the edit targeted (None for command-driven saves).
        playlist_id: Option<String>,
        /// Cursor row to reveal when the page reloads (Some for page edits).
        cursor: Option<usize>,
        error: Option<String>,
    },
    LibraryCount {
        generation: u64,
        scope: crate::model::Scope,
        order: usize,
        count: usize,
        /// Section spans for this scope/order; the UI paints focusable,
        /// foldable headers. Empty for old peers and for surfaces without
        /// headers.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sections: Vec<crate::model::Section>,
        /// Which library scopes have rows under their `Downloaded` filter.
        /// Defaulted to all-available so a payload serialized before the
        /// field keeps the full order cycle.
        #[serde(default, skip_serializing_if = "is_all_library_availability")]
        library_availability: crate::model::LibraryAvailability,
    },
    LibraryWindow {
        generation: u64,
        scope: crate::model::Scope,
        order: usize,
        start: usize,
        rows: Vec<crate::model::Row>,
        /// Band slot id echoed from `request_library_window`. A viewport split
        /// by folded sections paints several data clusters, and each band reply
        /// fills its own slot. Old peers send no id (band 0) and their replies
        /// are ignored by the id-matched install path; the handshake rejects
        /// peers built against the previous protocol version.
        #[serde(default)]
        band: u64,
    },
    /// A core-side row-window query failed. The UI frees the band and backs
    /// off before retrying, so a transient DB error cannot leave holes that
    /// repaint forever.
    LibraryWindowFailed {
        generation: u64,
        scope: crate::model::Scope,
        order: usize,
        band: u64,
    },
    Library {
        generation: u64,
        scope: crate::model::Scope,
        order: usize,
        rows: Vec<crate::model::Row>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sections: Vec<crate::model::Section>,
        #[serde(default, skip_serializing_if = "is_all_library_availability")]
        library_availability: crate::model::LibraryAvailability,
    },
    Page {
        generation: u64,
        descriptor: crate::model::PageDescriptor,
        header: crate::model::PageHeader,
        rows: Vec<crate::model::Row>,
        /// The artist view the payload was built with (`Some` for
        /// [`crate::model::PageKind::Artist`] only). The UI installs it as the
        /// page's sub-scope/order so a reload can never silently drop the
        /// active view. Defaulted so a payload serialized before the artist
        /// orders existed still reads back.
        #[serde(default)]
        artist_view: Option<crate::model::ArtistView>,
        /// Backend section spans partitioning `rows` (`PageKind::Artist` only).
        /// Empty for the surfaces whose sections the UI derives locally (album
        /// `Disc N` headers), so their payload keeps its old shape.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sections: Vec<crate::model::Section>,
        /// Which artist-page sub-scopes have rows under their `Downloaded`
        /// filter. Defaulted to all-available for non-artist payloads and
        /// legacy peers.
        #[serde(default, skip_serializing_if = "is_all_artist_availability")]
        artist_availability: crate::model::ArtistAvailability,
    },
    Notes {
        /// Album or artist id the payload belongs to.
        id: String,
        /// Which catalog entity [`Event::Notes::id`] names (D-27). Defaulted
        /// so a payload serialized before the discriminator existed still
        /// reads back as album notes, the only kind that shipped then.
        #[serde(default)]
        kind: NotesKind,
        notes: String,
    },
    Marks {
        generation: u64,
        result: crate::download::MarkWindowResult,
    },
    Preload {
        scope: crate::model::Scope,
        order: usize,
        count: usize,
        rows: Vec<crate::model::Row>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sections: Vec<crate::model::Section>,
        #[serde(default, skip_serializing_if = "is_all_library_availability")]
        library_availability: crate::model::LibraryAvailability,
    },
    RowsPatched {
        kind: crate::model::RowKind,
        id: String,
        starred: Option<bool>,
        rating: Option<u8>,
    },
    AlbumState {
        id: String,
        starred: bool,
        rating: u8,
    },
    LibrarySynced,
    RadioSaved {
        name: String,
        offline: bool,
        remote_error: Option<String>,
    },
    SyncProgress {
        message: String,
        done: usize,
        total: usize,
    },
    /// The live sync stopped because the server went away. It keeps its mode
    /// and resumes on the next online transition; no toast is attached.
    SyncPaused,
    PageContainerState {
        kind: crate::model::PageKind,
        id: String,
        cached: bool,
        starred: bool,
        rating: u8,
    },
    Wiped {
        scope: String,
    },
    QueueAppend {
        tracks: Vec<crate::player::Track>,
    },
    QueuePaste {
        tracks: Vec<crate::player::Track>,
        at: usize,
    },
    DownloadSettled,
    DownloadStarted {
        kind: String,
        id: String,
        on: bool,
    },
    /// One download-format reconcile pass finished: how many blobs were
    /// replaced and how many could not be (their old copies were kept).
    DownloadsUpgraded {
        updated: usize,
        failed: usize,
    },
    Palette {
        cover_art: String,
        roles: BTreeMap<String, String>,
    },
    PaletteReset {
        cover_art: String,
    },
    OpenPage {
        descriptor: crate::model::PageDescriptor,
    },
    OpenPageReveal {
        descriptor: crate::model::PageDescriptor,
        row_kind: crate::model::RowKind,
        row_id: String,
    },
    Command(String),
    /// One parsed IPC/`:` command that ran (or is about to). The attached UI
    /// echoes it in a toast so scripted calls are visible.
    IpcRan(String),
    Restore {
        volume: f64,
        muted: bool,
        tracks: Vec<crate::player::Track>,
        start: usize,
        position: f64,
        /// The page to reopen, already typed (the restore path is the only
        /// producer; it no longer ships loose `page_kind`/`page_id` strings).
        page: Option<crate::model::PageDescriptor>,
    },
    Lyrics {
        song_id: String,
        document: crate::lyrics::Document,
    },
    Queue {
        tracks: Vec<crate::player::Track>,
        start: usize,
    },
    Search {
        generation: u64,
        query: String,
        rows: Vec<crate::model::Row>,
        most_played: bool,
    },
    Header {
        server_url: String,
        username: String,
        server_type: String,
        last_sync: Option<String>,
        counts: (i64, i64, i64),
    },
    Error(String),
}

/// One playlist edit result. Every unrelated flag defaults, so a bridge
/// handler only names what its operation actually changed instead of
/// restating the whole nine-field [`Event::PlaylistSaved`] shape.
#[derive(Debug, Clone, Default)]
pub struct PlaylistSave {
    pub name: String,
    pub offline: bool,
    pub created: bool,
    pub removed: bool,
    pub moved: bool,
    pub rows: usize,
    pub playlist_id: Option<String>,
    pub cursor: Option<usize>,
    pub error: Option<String>,
}

impl PlaylistSave {
    /// A successful edit of `name`.
    pub fn ok(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// A failed edit; the UI toasts `error` under the playlist name.
    pub fn failed(name: impl Into<String>, error: impl std::fmt::Display) -> Self {
        Self {
            name: name.into(),
            error: Some(error.to_string()),
            ..Self::default()
        }
    }

    /// `playlist create`: the UI says "Created" instead of "Added".
    pub fn created(mut self, offline: bool) -> Self {
        self.created = true;
        self.offline = offline;
        self
    }

    /// `playlist rm`: the UI says "Removed from".
    pub fn removed(mut self) -> Self {
        self.removed = true;
        self
    }

    /// A page reorder; success is silent (the list itself shows it).
    pub fn moved(mut self) -> Self {
        self.moved = true;
        self
    }

    /// How many rows the edit added/removed (`playlist add selected`/paste).
    pub fn rows(mut self, rows: usize) -> Self {
        self.rows = rows;
        self
    }

    /// The edited page plus the row to reveal after its reload.
    pub fn at(mut self, playlist_id: impl Into<String>, cursor: Option<usize>) -> Self {
        self.playlist_id = Some(playlist_id.into());
        self.cursor = cursor;
        self
    }
}

impl From<PlaylistSave> for Event {
    fn from(save: PlaylistSave) -> Self {
        Event::PlaylistSaved {
            name: save.name,
            offline: save.offline,
            created: save.created,
            removed: save.removed,
            moved: save.moved,
            rows: save.rows,
            playlist_id: save.playlist_id,
            cursor: save.cursor,
            error: save.error,
        }
    }
}

pub struct Bridge {
    tx: UnboundedSender<Event>,
    generation: AtomicU64,
    page_generation: AtomicU64,
    search_generation: Arc<AtomicU64>,
    marks_generation: AtomicU64,
    /// Attached by the daemon immediately after the playback service is
    /// created. Settings requests go straight to the service; only core→UI
    /// notifications use `Event`.
    playback: OnceLock<crate::daemon::playback::PlaybackControl>,
    palette_inflight: Arc<Mutex<Option<String>>>,
    /// Serialises library passes and remembers one interrupted by offline.
    sync: Arc<SyncQueue>,
    /// Coalesces download-format reconciliation passes.
    download_upgrades: Arc<downloads::DownloadUpgradeGate>,
}

impl Bridge {
    pub fn new(tx: UnboundedSender<Event>) -> Self {
        let bridge = Self {
            tx,
            generation: AtomicU64::new(0),
            page_generation: AtomicU64::new(0),
            search_generation: Arc::new(AtomicU64::new(0)),
            marks_generation: AtomicU64::new(0),
            playback: OnceLock::new(),
            palette_inflight: Arc::new(Mutex::new(None)),
            sync: Arc::new(SyncQueue::new()),
            download_upgrades: Arc::new(downloads::DownloadUpgradeGate::default()),
        };
        bridge.refresh_header();
        bridge
    }

    pub(crate) fn attach_playback(&self, playback: crate::daemon::playback::PlaybackControl) {
        if self.playback.set(playback).is_err() {
            crate::debug_log!("bridge: playback control was already attached");
        }
    }

    fn send_playback(&self, input: crate::daemon::playback::PlaybackInput) {
        if let Some(playback) = self.playback.get() {
            let _ = playback.send(input);
        }
    }

    /// Emits a user-facing error event (toast) for a core-side rejection.
    pub fn error(&self, message: impl Into<String>) {
        _ = self.tx.send(Event::Error(message.into()));
    }

    /// Echoes one executed IPC command to the attached UI (canonical text).
    pub fn ipc_ran(&self, command: String) {
        _ = self.tx.send(Event::IpcRan(command));
    }

    /// Fullscreen cover focus: fetch the playing album's favourite/rating.
    pub fn request_album_state(&self, album_id: String) {
        let tx = self.tx.clone();
        crate::app::runtime().spawn(async move {
            let Some(dbs) = crate::app::dbs() else { return };
            let state = crate::library::album_states(&dbs.library, std::slice::from_ref(&album_id))
                .await
                .ok()
                .and_then(|states| states.get(&album_id).copied());
            if let Some((starred, rating)) = state {
                _ = tx.send(Event::AlbumState {
                    id: album_id,
                    starred,
                    rating: rating.clamp(0, 5) as u8,
                });
            }
        });
    }
}

pub(crate) fn albums_label(count: i64) -> String {
    if count == 1 {
        "1 album".to_string()
    } else {
        format!("{count} albums")
    }
}

#[cfg(test)]
mod serde_tests {
    use super::*;

    #[test]
    fn bridge_events_round_trip_json() {
        for event in [
            Event::OpenPage {
                descriptor: crate::model::PageDescriptor::new(crate::model::PageKind::Album, "al1"),
            },
            Event::IpcRan("playlist add selected; \"Mix\"".to_string()),
            Event::Connection { online: false },
            Event::SyncPaused,
            Event::OutputDevices {
                devices: vec![crate::player::OutputDevice {
                    id: "sink.one".to_string(),
                    label: "Sink One".to_string(),
                }],
            },
            Event::TrackInfo(TrackInfo {
                song_id: "song.one".to_string(),
                suffix: Some("flac".to_string()),
                bit_rate: Some(1_411),
                size: Some(42_000_000),
            }),
        ] {
            let json = serde_json::to_string(&event).unwrap();
            let back: Event = serde_json::from_str(&json).unwrap();
            assert_eq!(serde_json::to_string(&back).unwrap(), json);
        }
    }

    /// The range request's verb is a wire type: the macro-generated client and
    /// dispatcher serialize it as a JSON argument, so every `on` state must
    /// round-trip.
    #[test]
    fn bulk_quick_verbs_round_trip_json() {
        for verb in [
            BulkQuickVerb::AddToQueue,
            BulkQuickVerb::Favorite { on: true },
            BulkQuickVerb::Favorite { on: false },
            BulkQuickVerb::Download { on: true },
            BulkQuickVerb::Download { on: false },
        ] {
            let json = serde_json::to_string(&verb).unwrap();
            let back: BulkQuickVerb = serde_json::from_str(&json).unwrap();
            assert_eq!(back, verb);
        }
    }

    #[test]
    fn playlist_save_only_names_what_changed() {
        let event = Event::from(PlaylistSave::ok("Mix").rows(3).removed().at("p1", Some(2)));
        let Event::PlaylistSaved {
            name,
            offline,
            created,
            removed,
            moved,
            rows,
            playlist_id,
            cursor,
            error,
        } = event
        else {
            panic!("expected PlaylistSaved");
        };
        assert_eq!(name, "Mix");
        assert_eq!(rows, 3);
        assert!(removed && !offline && !created && !moved);
        assert_eq!(playlist_id.as_deref(), Some("p1"));
        assert_eq!(cursor, Some(2));
        assert!(error.is_none());

        let failed = Event::from(PlaylistSave::failed("Mix", "boom").created(true));
        let Event::PlaylistSaved {
            created,
            offline,
            error,
            rows,
            ..
        } = failed
        else {
            panic!("expected PlaylistSaved");
        };
        assert!(created && offline, "a --offline create keeps its flag");
        assert_eq!(rows, 0);
        assert_eq!(error.as_deref(), Some("boom"));
    }

    fn page_header() -> crate::model::PageHeader {
        crate::model::PageHeader {
            title: "Kid A".to_string(),
            subtitle: "Radiohead".to_string(),
            meta: "10 Tracks".to_string(),
            cover_url: String::new(),
            cover_remote: String::new(),
            collage: Vec::new(),
            collage_remote: Vec::new(),
            collage_art: Vec::new(),
            cover_art: String::new(),
            rating: 0,
            starred: false,
        }
    }

    fn artist_page_event() -> Event {
        Event::Page {
            generation: 7,
            descriptor: crate::model::PageDescriptor::new(crate::model::PageKind::Artist, "ar1"),
            header: page_header(),
            rows: Vec::new(),
            artist_view: Some(crate::model::ArtistView::new(
                crate::model::ArtistScope::Songs,
                2,
            )),
            sections: vec![crate::model::Section {
                label: "A".to_string(),
                kind: crate::model::SectionKind::Letter,
                data_start: 0,
                count: 2,
            }],
            artist_availability: crate::model::ArtistAvailability {
                albums: true,
                songs: false,
            },
        }
    }

    /// IPC v9: the artist page payload carries the resolved sub-scope/order and
    /// the backend section spans over the wire.
    #[test]
    fn page_event_round_trips_artist_view_and_sections() {
        let event = artist_page_event();
        let json = serde_json::to_string(&event).unwrap();
        let back: Event = serde_json::from_str(&json).unwrap();
        assert_eq!(serde_json::to_string(&back).unwrap(), json);

        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        let page = &value["Page"];
        assert_eq!(page["artist_view"]["scope"], "Songs");
        assert_eq!(page["artist_view"]["order"], 2);
        assert_eq!(page["sections"][0]["label"], "A");
        assert_eq!(page["sections"][0]["count"], 2);
        assert_eq!(page["artist_availability"]["albums"], true);
        assert_eq!(page["artist_availability"]["songs"], false);
    }

    /// The added fields are serde-defaulted: a payload serialized before the
    /// artist orders existed still decodes, with no view and no sections.
    #[test]
    fn legacy_page_payload_without_artist_fields_decodes() {
        let mut value = serde_json::to_value(artist_page_event()).unwrap();
        let page = value["Page"].as_object_mut().expect("page payload");
        page.remove("artist_view");
        page.remove("sections");
        page.remove("artist_availability");
        let event: Event = serde_json::from_value(value).expect("legacy page payload");
        let Event::Page {
            artist_view,
            sections,
            artist_availability,
            ..
        } = event
        else {
            panic!("expected a Page event");
        };
        assert_eq!(artist_view, None);
        assert!(sections.is_empty());
        assert_eq!(
            artist_availability,
            crate::model::ArtistAvailability::ALL,
            "a legacy payload assumes every sub-scope can filter"
        );
    }

    /// Non-artist pages keep their old wire shape: no view and the empty
    /// sections span stays off the wire entirely.
    #[test]
    fn non_artist_page_payload_omits_empty_sections() {
        let event = Event::Page {
            generation: 1,
            descriptor: crate::model::PageDescriptor::new(crate::model::PageKind::Album, "al1"),
            header: page_header(),
            rows: Vec::new(),
            artist_view: None,
            sections: Vec::new(),
            artist_availability: crate::model::ArtistAvailability::ALL,
        };
        let value = serde_json::to_value(event).unwrap();
        let page = value["Page"].as_object().expect("page payload");
        assert!(
            page.get("sections").is_none(),
            "an empty sections span must stay off the wire"
        );
        assert!(page["artist_view"].is_null());
        assert!(
            page.get("artist_availability").is_none(),
            "the default availability must stay off non-artist payloads"
        );
    }

    /// Library payloads carry the per-scope availability snapshot; a payload
    /// serialized before it existed decodes with every scope available.
    #[test]
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the test intentionally rejects every other event variant with one panic arm"
    )]
    fn library_payloads_carry_availability_and_legacy_decode_defaults_all() {
        let availability = crate::model::LibraryAvailability {
            albums: true,
            songs: false,
            artists: true,
            playlists: false,
        };
        let events = [
            (
                "LibraryCount",
                Event::LibraryCount {
                    generation: 3,
                    scope: crate::model::Scope::Songs,
                    order: 1,
                    count: 4,
                    sections: Vec::new(),
                    library_availability: availability,
                },
            ),
            (
                "Library",
                Event::Library {
                    generation: 4,
                    scope: crate::model::Scope::Playlists,
                    order: 0,
                    rows: Vec::new(),
                    sections: Vec::new(),
                    library_availability: availability,
                },
            ),
            (
                "Preload",
                Event::Preload {
                    scope: crate::model::Scope::Albums,
                    order: 2,
                    count: 8,
                    rows: Vec::new(),
                    sections: Vec::new(),
                    library_availability: availability,
                },
            ),
        ];
        for (key, event) in events {
            let json = serde_json::to_string(&event).unwrap();
            let back: Event = serde_json::from_str(&json).unwrap();
            assert_eq!(serde_json::to_string(&back).unwrap(), json);

            let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
            let payload = value[key].as_object_mut().expect("event payload");
            assert_eq!(payload["library_availability"]["songs"], false);
            payload.remove("library_availability");
            let legacy: Event = serde_json::from_value(value).expect("legacy library payload");
            let decoded = match legacy {
                Event::LibraryCount {
                    library_availability,
                    ..
                }
                | Event::Library {
                    library_availability,
                    ..
                }
                | Event::Preload {
                    library_availability,
                    ..
                } => library_availability,
                other => panic!("unexpected event: {other:?}"),
            };
            assert_eq!(
                decoded,
                crate::model::LibraryAvailability::ALL,
                "{key}: a legacy payload assumes every scope can filter"
            );
        }
    }

    #[test]
    fn all_available_library_payloads_omit_the_availability_field() {
        let all = crate::model::LibraryAvailability::ALL;
        for event in [
            Event::LibraryCount {
                generation: 1,
                scope: crate::model::Scope::Albums,
                order: 0,
                count: 0,
                sections: Vec::new(),
                library_availability: all,
            },
            Event::Library {
                generation: 2,
                scope: crate::model::Scope::Playlists,
                order: 0,
                rows: Vec::new(),
                sections: Vec::new(),
                library_availability: all,
            },
            Event::Preload {
                scope: crate::model::Scope::Artists,
                order: 1,
                count: 0,
                rows: Vec::new(),
                sections: Vec::new(),
                library_availability: all,
            },
        ] {
            let value = serde_json::to_value(&event).unwrap();
            let payload = value
                .as_object()
                .and_then(|object| object.values().next())
                .and_then(|payload| payload.as_object())
                .expect("event payload");
            assert!(
                payload.get("library_availability").is_none(),
                "the default availability must stay off the wire"
            );
        }
    }
}
