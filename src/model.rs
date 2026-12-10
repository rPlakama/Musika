//! Shared UI/backend payload types.
//!
//! These were originally defined in `ui::state`; the core daemon needs them
//! without a GPUI window, so they live in a neutral module. Metric-only
//! constants stay in `ui::state`.

use serde::{Deserialize, Serialize};

/// Number of search results a scope can paint; also the backend query cap.
#[cfg_attr(
    not(feature = "gpuui"),
    expect(dead_code, reason = "consumed by the GPUI front end")
)]
pub const SEARCH_VISIBLE_ROWS: usize = 5;
/// Rows requested from the backend; the overlay scrolls beyond the visible 5.
pub const SEARCH_FETCH_ROWS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Scope {
    Albums,
    Songs,
    Artists,
    Playlists,
}

impl Scope {
    #[cfg_attr(
        not(feature = "gpuui"),
        expect(dead_code, reason = "consumed by the GPUI front end")
    )]
    pub const ALL: [Scope; 4] = [
        Scope::Albums,
        Scope::Songs,
        Scope::Artists,
        Scope::Playlists,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Scope::Albums => "albums",
            Scope::Songs => "songs",
            Scope::Artists => "artists",
            Scope::Playlists => "playlists",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Scope::Albums => "Albums",
            Scope::Songs => "Songs",
            Scope::Artists => "Artists",
            Scope::Playlists => "Playlists",
        }
    }

    #[cfg_attr(
        not(feature = "gpuui"),
        expect(dead_code, reason = "consumed by the GPUI front end")
    )]
    pub fn next(self) -> Self {
        match self {
            Scope::Albums => Scope::Songs,
            Scope::Songs => Scope::Artists,
            Scope::Artists => Scope::Playlists,
            Scope::Playlists => Scope::Albums,
        }
    }

    #[cfg_attr(
        not(feature = "gpuui"),
        expect(dead_code, reason = "consumed by the GPUI front end")
    )]
    pub fn prev(self) -> Self {
        match self {
            Scope::Albums => Scope::Playlists,
            Scope::Songs => Scope::Albums,
            Scope::Artists => Scope::Songs,
            Scope::Playlists => Scope::Artists,
        }
    }
}

/// The two sub-scopes of an Artist page (`Shift-J`/`Shift-K`): the discography
/// grid or the artist's song list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "consumed by the artist page and its IPC payloads")
)]
pub enum ArtistScope {
    #[default]
    Albums,
    Songs,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "consumed by the artist page and its IPC payloads")
)]
impl ArtistScope {
    /// Every sub-scope, in `Shift-J` cycle order.
    pub const ALL: [ArtistScope; 2] = [ArtistScope::Albums, ArtistScope::Songs];

    /// The wire/storage spelling.
    pub fn key(self) -> &'static str {
        match self {
            ArtistScope::Albums => "albums",
            ArtistScope::Songs => "songs",
        }
    }

    /// The filter-strip label.
    pub fn label(self) -> &'static str {
        match self {
            ArtistScope::Albums => "Albums",
            ArtistScope::Songs => "Songs",
        }
    }

    /// The next sub-scope (`Shift-J`).
    pub fn next(self) -> Self {
        match self {
            ArtistScope::Albums => ArtistScope::Songs,
            ArtistScope::Songs => ArtistScope::Albums,
        }
    }

    /// The previous sub-scope (`Shift-K`).
    pub fn prev(self) -> Self {
        match self {
            ArtistScope::Albums => ArtistScope::Songs,
            ArtistScope::Songs => ArtistScope::Albums,
        }
    }
}

/// The Artist page's sub-scope plus order index, carried by the `load_page`
/// RPC, `Event::Page` and the Travel history so a revisit restores the exact
/// view. `Default` is the discography view (`Albums` / `Year`); the fields
/// also serde-default individually, so older/partial payloads keep decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "consumed by the artist page and its IPC payloads")
)]
pub struct ArtistView {
    pub scope: ArtistScope,
    pub order: usize,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "consumed by the artist page and its IPC payloads")
)]
impl ArtistView {
    /// A view at `order` of `scope` (callers usually start from
    /// [`ArtistView::default`] and [`Self::with_scope`]).
    pub fn new(scope: ArtistScope, order: usize) -> Self {
        Self { scope, order }
    }

    /// The order vocabulary of the active sub-scope.
    fn orders(self) -> &'static [&'static str] {
        crate::library::orders_for_artist_scope(self.scope)
    }

    /// How many orders the active sub-scope offers.
    pub fn order_len(self) -> usize {
        self.orders().len()
    }

    /// The active order label; an out-of-range index clamps to the scope's
    /// last order instead of panicking.
    pub fn order_label(self) -> &'static str {
        let orders = self.orders();
        orders[self.order.min(orders.len() - 1)]
    }

    /// Cycles the active order by `delta` (wrapping both ways), reusing the
    /// library's shared order cycler so the vocabulary never drifts.
    pub fn cycle_order(&mut self, delta: i64) {
        let orders = self.orders();
        let next = crate::library::cycle_in(orders, self.order_label(), delta);
        self.order = orders.iter().position(|order| *order == next).unwrap_or(0);
    }

    /// Switches the sub-scope and resets to that scope's default order
    /// (`Albums` = `Year`, `Songs` = `Album`).
    pub fn with_scope(self, scope: ArtistScope) -> Self {
        Self { scope, order: 0 }
    }

    /// `Shift-J`: the next sub-scope at its default order.
    pub fn next_scope(self) -> Self {
        self.with_scope(self.scope.next())
    }

    /// `Shift-K`: the previous sub-scope at its default order.
    pub fn prev_scope(self) -> Self {
        self.with_scope(self.scope.prev())
    }
}

/// The canonical item vocabulary: the five things a row, page or queue entry
/// can name. Each surface keeps its own narrow enum (a library row has no
/// Radio, a `:` command suggestion names tracks) and adapts to this one, so
/// the wire spellings and labels are declared once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ItemKind {
    Song,
    Album,
    Artist,
    Playlist,
    Radio,
}

impl ItemKind {
    /// The canonical wire spelling (the bridge, daemon and pages all use it).
    pub fn api_kind(self) -> &'static str {
        match self {
            Self::Song => "song",
            Self::Album => "album",
            Self::Artist => "artist",
            Self::Playlist => "playlist",
            Self::Radio => "radio",
        }
    }

    /// Parse the wire vocabulary; `None` for an unknown value. `track` is
    /// accepted as the search/browse payload spelling of a song.
    pub fn from_api_kind(value: &str) -> Option<Self> {
        match value {
            "song" | "track" => Some(Self::Song),
            "album" => Some(Self::Album),
            "artist" => Some(Self::Artist),
            "playlist" => Some(Self::Playlist),
            "radio" => Some(Self::Radio),
            _ => None,
        }
    }

    /// The display label used by page bars and suggestions.
    pub fn label(self) -> &'static str {
        match self {
            Self::Song => "Song",
            Self::Album => "Album",
            Self::Artist => "Artist",
            Self::Playlist => "Playlist",
            Self::Radio => "Radio",
        }
    }

    /// The command-suggestion vocabulary (`track` instead of `song`).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the model tests exercise this vocabulary")
    )]
    pub fn suggestion_kind(self) -> &'static str {
        match self {
            Self::Song => "track",
            Self::Album | Self::Artist | Self::Playlist | Self::Radio => self.api_kind(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RowKind {
    Album,
    Song,
    Artist,
    Playlist,
}

impl RowKind {
    /// The canonical vocabulary this row belongs to.
    pub fn item_kind(self) -> ItemKind {
        match self {
            Self::Song => ItemKind::Song,
            Self::Album => ItemKind::Album,
            Self::Artist => ItemKind::Artist,
            Self::Playlist => ItemKind::Playlist,
        }
    }

    /// The wire vocabulary shared by the quick actions, the bridge RPCs and
    /// the daemon (`song` is the canonical track spelling at this boundary).
    pub fn api_kind(self) -> &'static str {
        self.item_kind().api_kind()
    }

    /// Parse the wire vocabulary; `None` for an unknown value or a kind a
    /// library row cannot represent (`radio`).
    pub fn from_api_kind(value: &str) -> Option<Self> {
        Self::from_item_kind(ItemKind::from_api_kind(value)?)
    }

    /// The row form of a canonical item kind; `None` for Radio.
    pub fn from_item_kind(kind: ItemKind) -> Option<Self> {
        match kind {
            ItemKind::Song => Some(Self::Song),
            ItemKind::Album => Some(Self::Album),
            ItemKind::Artist => Some(Self::Artist),
            ItemKind::Playlist => Some(Self::Playlist),
            ItemKind::Radio => None,
        }
    }

    /// The row-clipboard kind; playlists are not yankable/queueable.
    #[cfg_attr(
        not(any(test, feature = "gpuui")),
        expect(dead_code, reason = "consumed by the GPUI front end and its tests")
    )]
    pub fn clipboard_kind(self) -> Option<&'static str> {
        (self != Self::Playlist).then(|| self.api_kind())
    }

    /// The command-suggestion vocabulary (`track` instead of `song`).
    #[cfg_attr(
        not(any(test, feature = "gpuui")),
        expect(dead_code, reason = "consumed by the GPUI front end and its tests")
    )]
    pub fn suggestion_kind(self) -> &'static str {
        match self {
            Self::Song => "track",
            Self::Album | Self::Artist | Self::Playlist => self.api_kind(),
        }
    }
}

/// The identity every item carries across playback, presentation and
/// storage: the library id, the display title, the source album id and the
/// resolved cover URLs. Surfacing types embed it (wire-compatible through
/// `#[serde(flatten)]`) and project their own extras on top of it; DB rows
/// convert with [`crate::library::SongRow::item_meta`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ItemMeta {
    pub id: String,
    pub title: String,
    /// Source album id (empty when the item has none).
    pub album_id: String,
    pub cover_url: String,
    /// Provider URL used when the cached row cover does not load.
    pub cover_remote: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    /// The shared item identity (id/title/album id/cover URLs).
    #[serde(flatten)]
    pub item: ItemMeta,
    pub kind: RowKind,
    pub subtitle: String,
    pub meta: String,
    /// Album track number/module text, searchable by `/` but not painted.
    pub track: String,
    /// Album disc number; only album-page song rows populate it. Omitted
    /// from the wire when absent so non-album payloads keep their old size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc_number: Option<i32>,
    /// Source song id (empty for containers); the row's Go-to jumps use it.
    pub song_id: String,
    pub starred: bool,
    pub rating: i64,
}

impl std::ops::Deref for Row {
    type Target = ItemMeta;

    fn deref(&self) -> &Self::Target {
        &self.item
    }
}

impl std::ops::DerefMut for Row {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.item
    }
}

/// The kind of grouping a [`Section`] describes. The kind decides the header
/// icon/affordance; the label is always supplied by the backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SectionKind {
    /// `#` / `A`..`Z` / `Unknown …` alphabetical bucket.
    Letter,
    /// `2026`, `2025`, … / `Unknown Year`.
    Year,
    /// `December 2026`, … / `Unknown Date`.
    Date,
    /// `20+ Albums`, `10–19 Albums`, … / `1 Album`.
    Count,
    /// `Disc 1`, `Disc 2`, … on a multi-disc album page.
    Disc,
    /// `Played` / `Now Playing` / `Up Next` in the queue drawer.
    Queue,
}

/// A visual section of a list surface; the UI paints a focusable, foldable
/// header for it. `data_start`/`count` describe the contiguous data rows the
/// section covers; the UI derives the painted header position from the section
/// order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    pub label: String,
    pub kind: SectionKind,
    pub data_start: usize,
    pub count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PageKind {
    Album,
    Artist,
    Playlist,
    Radio,
}

impl PageKind {
    /// The canonical vocabulary this page belongs to.
    pub fn item_kind(self) -> ItemKind {
        match self {
            PageKind::Album => ItemKind::Album,
            PageKind::Artist => ItemKind::Artist,
            PageKind::Playlist => ItemKind::Playlist,
            PageKind::Radio => ItemKind::Radio,
        }
    }

    pub fn label(self) -> &'static str {
        self.item_kind().label()
    }

    /// The wire vocabulary shared by the daemon, the bridge and the UI.
    pub fn api_kind(self) -> &'static str {
        self.item_kind().api_kind()
    }

    /// Parse the wire vocabulary; `None` for an unknown value or a kind no
    /// page can represent (`song`).
    pub fn from_api_kind(value: &str) -> Option<Self> {
        Self::from_item_kind(ItemKind::from_api_kind(value)?)
    }

    /// The page form of a canonical item kind; `None` for Song.
    pub fn from_item_kind(kind: ItemKind) -> Option<Self> {
        match kind {
            ItemKind::Album => Some(PageKind::Album),
            ItemKind::Artist => Some(PageKind::Artist),
            ItemKind::Playlist => Some(PageKind::Playlist),
            ItemKind::Radio => Some(PageKind::Radio),
            ItemKind::Song => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PageDescriptor {
    pub kind: PageKind,
    pub id: String,
    /// Radio pages carry their seed kind alongside the seed id.
    pub radio_seed_kind: Option<String>,
}

impl PageDescriptor {
    pub fn new(kind: PageKind, id: impl Into<String>) -> Self {
        Self {
            kind,
            id: id.into(),
            radio_seed_kind: None,
        }
    }

    pub fn radio(seed_kind: impl Into<String>, seed_id: impl Into<String>) -> Self {
        Self {
            kind: PageKind::Radio,
            id: seed_id.into(),
            radio_seed_kind: Some(seed_kind.into()),
        }
    }

    /// Rebuild the descriptor from the persisted session status's text fields
    /// (`page_kind`/`page_id`). This is the one place those strings become a
    /// descriptor; the caller writes them back with [`PageKind::api_kind`].
    pub fn from_stored_parts(kind: &str, id: &str) -> Option<Self> {
        if id.is_empty() {
            return None;
        }
        let kind = PageKind::from_api_kind(kind)?;
        Some(Self::new(kind, id))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageHeader {
    pub title: String,
    pub subtitle: String,
    pub meta: String,
    pub cover_url: String,
    /// Provider `getCoverArt` URL used when the cached copy does not load.
    pub cover_remote: String,
    /// Distinct cover URLs for the Playlist/Radio golden-ratio mosaic.
    pub collage: Vec<String>,
    /// Provider fallbacks aligned with [`Self::collage`].
    pub collage_remote: Vec<String>,
    /// Cover ids aligned with [`Self::collage`], used to prefer local hero
    /// caches over streamed provider art.
    pub collage_art: Vec<String>,
    /// Cover id for display-copy requests.
    pub cover_art: String,
    /// User star count (0..=5) for the one-line page phrase.
    pub rating: i64,
    pub starred: bool,
}

#[cfg(test)]
mod serde_tests {
    use super::*;

    #[test]
    fn row_and_page_payloads_round_trip_json() {
        let row = Row {
            item: crate::model::ItemMeta {
                id: "s1".into(),
                title: "Title".into(),
                cover_url: "file:///cover.jpg".into(),
                cover_remote: "https://example.test/art".into(),
                album_id: "al1".into(),
            },
            kind: RowKind::Song,
            subtitle: "Artist".into(),
            meta: "Album".into(),
            track: "1".into(),
            disc_number: None,
            song_id: "s1".into(),
            starred: true,
            rating: 3,
        };
        let json = serde_json::to_string(&row).unwrap();
        assert_eq!(serde_json::from_str::<Row>(&json).unwrap(), row);

        let descriptor = PageDescriptor::radio("album", "al1");
        let json = serde_json::to_string(&descriptor).unwrap();
        assert_eq!(
            serde_json::from_str::<PageDescriptor>(&json).unwrap(),
            descriptor
        );
    }
}

#[cfg(test)]
mod artist_view_tests {
    use super::*;
    use crate::library::{
        ARTIST_ALBUM_ORDERS, ARTIST_SONG_ORDERS, DOWNLOADED_ORDER, orders_for_artist_scope,
    };

    #[test]
    fn artist_scope_round_trips_labels_keys_and_cycling() {
        assert_eq!(ArtistScope::ALL, [ArtistScope::Albums, ArtistScope::Songs]);
        assert_eq!(ArtistScope::default(), ArtistScope::Albums);
        for scope in ArtistScope::ALL {
            assert_eq!(scope.key(), scope.label().to_ascii_lowercase());
            assert_eq!(scope.next().prev(), scope);
            assert_eq!(scope.prev().next(), scope);
            assert_ne!(scope.next(), scope);
        }
        assert_eq!(ArtistScope::Albums.key(), "albums");
        assert_eq!(ArtistScope::Songs.key(), "songs");
        assert_eq!(ArtistScope::Albums.label(), "Albums");
        assert_eq!(ArtistScope::Songs.label(), "Songs");
    }

    #[test]
    fn artist_view_default_is_albums_by_year() {
        let view = ArtistView::default();
        assert_eq!(view, ArtistView::new(ArtistScope::Albums, 0));
        assert_eq!(view.order_label(), "Year");
        assert_eq!(view.order_len(), ARTIST_ALBUM_ORDERS.len());
        assert_eq!(
            orders_for_artist_scope(ArtistScope::Albums),
            &ARTIST_ALBUM_ORDERS[..]
        );
    }

    #[test]
    fn artist_view_order_label_clamps_out_of_range_indices() {
        // An out-of-range index (a stale payload) clamps to the last order of
        // the active scope instead of panicking.
        assert_eq!(
            ArtistView::new(ArtistScope::Albums, usize::MAX).order_label(),
            DOWNLOADED_ORDER
        );
        assert_eq!(
            ArtistView::new(ArtistScope::Songs, 99).order_label(),
            DOWNLOADED_ORDER
        );
        // Clamped cycling starts from the visible label: Albums' last order
        // (`Downloaded`) + 1 wraps to the first (`Year`).
        let mut view = ArtistView::new(ArtistScope::Albums, 99);
        view.cycle_order(1);
        assert_eq!(view.order, 0);
        assert_eq!(view.order_label(), "Year");
    }

    #[test]
    fn artist_view_cycles_orders_both_ways() {
        let mut view = ArtistView::default();
        let mut seen = vec![view.order_label()];
        for _ in 1..ARTIST_ALBUM_ORDERS.len() {
            view.cycle_order(1);
            seen.push(view.order_label());
        }
        assert_eq!(seen, ARTIST_ALBUM_ORDERS.to_vec());
        // One more step wraps back to the first order.
        view.cycle_order(1);
        assert_eq!(view.order, 0);
        // Backwards from the first order wraps to the last.
        view.cycle_order(-1);
        assert_eq!(view.order_label(), DOWNLOADED_ORDER);
        // Songs has its own vocabulary (`Album` default, five orders).
        let mut songs = view.with_scope(ArtistScope::Songs);
        assert_eq!(songs.order_label(), "Album");
        songs.cycle_order(-1);
        assert_eq!(songs.order_label(), DOWNLOADED_ORDER);
        songs.cycle_order(1);
        assert_eq!(songs.order, 0);
    }

    #[test]
    fn artist_view_scope_switch_resets_to_the_scope_default() {
        let songs = ArtistView::new(ArtistScope::Albums, 2).with_scope(ArtistScope::Songs);
        assert_eq!(songs.scope, ArtistScope::Songs);
        assert_eq!(songs.order, 0);
        assert_eq!(songs.order_label(), "Album");
        assert_eq!(songs.order_len(), ARTIST_SONG_ORDERS.len());
        assert_eq!(
            orders_for_artist_scope(ArtistScope::Songs),
            &ARTIST_SONG_ORDERS[..]
        );
        // Shift-J / Shift-K reuse `next`/`prev` and seed the default order.
        let view = ArtistView::default();
        assert_eq!(view.next_scope().scope, ArtistScope::Songs);
        assert_eq!(view.next_scope().order, 0);
        assert_eq!(view.prev_scope().scope, ArtistScope::Songs);
        assert_eq!(view.prev_scope().order, 0);
        assert_eq!(
            view.next_scope().next_scope(),
            ArtistView::new(ArtistScope::Albums, 0)
        );
    }

    #[test]
    fn artist_view_decodes_partial_and_round_trips_full_payloads() {
        // A legacy payload with no `artist_view` decodes into the default.
        assert_eq!(
            serde_json::from_str::<ArtistView>("{}").unwrap(),
            ArtistView::default()
        );
        let songs: ArtistView = serde_json::from_str(r#"{"scope":"Songs"}"#).unwrap();
        assert_eq!(songs, ArtistView::new(ArtistScope::Songs, 0));
        let named: ArtistView = serde_json::from_str(r#"{"order":2}"#).unwrap();
        assert_eq!(named.scope, ArtistScope::Albums);
        assert_eq!(named.order_label(), "Recent");
        let view = ArtistView::new(ArtistScope::Songs, 1);
        let json = serde_json::to_string(&view).unwrap();
        assert_eq!(serde_json::from_str::<ArtistView>(&json).unwrap(), view);
    }
}
