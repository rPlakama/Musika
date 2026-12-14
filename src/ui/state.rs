// Musika — GPUUI shell/list state (M1 first slice).

use std::sync::Arc;

use super::scroll_modal;
use super::sections::{DisplaySlot, SectionIndex};
use crate::model::Section;
use crate::ui::widgets::media::{CoverSource, cover_sources};

#[cfg(test)]
pub use crate::model::ArtistScope;
pub use crate::model::{ArtistView, PageDescriptor, PageHeader, PageKind, Row, RowKind, Scope};

pub use crate::model::SEARCH_VISIBLE_ROWS;

/// The artist sub-view a page of `kind` carries: artist pages always have one
/// (a `None` normalizes to the default `Albums`/`Year`), every other kind never
/// does. Shared by [`PageState`], the Travel log and the `Event::Page` handler
/// so the page, the bridge payload and the session history always agree on
/// whether a view exists.
pub fn artist_view_for(kind: PageKind, view: Option<ArtistView>) -> Option<ArtistView> {
    if kind == PageKind::Artist {
        Some(view.unwrap_or_default())
    } else {
        None
    }
}

/// Default retained live bands. A viewport normally needs one band per painted
/// data cluster (one, occasionally a few); this is the steady-state retention
/// budget. A pathological layout with many folded headers may need more bands
/// for one frame, so the window can raise its budget up to [`MAX_ROW_BANDS_HARD`].
pub const MAX_ROW_BANDS: usize = 16;

/// Absolute ceiling for dynamically raised band budgets. A viewport cannot
/// paint an unbounded number of data clusters (each needs at least one painted
/// row), so this only guards memory against an absurd window/row-height ratio.
pub const MAX_ROW_BANDS_HARD: usize = 256;

/// One disjoint live data range. A viewport split by folded sections paints
/// several data clusters, and the replies can land out of order, so every band
/// carries its own request marker, resolved covers and a monotonic id echoed by
/// `Event::LibraryWindow`.
#[derive(Debug, Clone, Default)]
pub struct RowBand {
    /// Monotonic request id echoed by `Event::LibraryWindow`.
    pub id: u64,
    pub start: usize,
    pub rows: Vec<Row>,
    /// Resolved covers for `rows`, aligned by offset. Kept on the band so
    /// evicting or abandoning a band can never desynchronize a cover vector.
    pub covers: Vec<Option<Arc<CoverSource>>>,
    /// Absolute data range of the request still in flight; cleared on install.
    pub requested: Option<(usize, usize)>,
    /// Wall-clock instant (UI clock) the in-flight request was sent, so a
    /// silently dropped reply can be retried instead of leaving holes.
    pub requested_at: f64,
}

impl RowBand {
    /// Exclusive end of the loaded rows.
    pub fn end(&self) -> usize {
        self.start.saturating_add(self.rows.len())
    }
}

/// The legacy UI `RowWindow` contract: a count plus only the rows inside the
/// live bands. The UI never materializes the whole library.
#[derive(Debug, Clone)]
pub struct RowWindow {
    pub generation: u64,
    pub count: usize,
    bands: Vec<RowBand>,
    next_id: u64,
    band_budget: usize,
}

impl Default for RowWindow {
    fn default() -> Self {
        Self {
            generation: 0,
            count: 0,
            bands: Vec::new(),
            next_id: 0,
            band_budget: MAX_ROW_BANDS,
        }
    }
}

impl RowWindow {
    pub fn full(rows: Vec<Row>) -> Self {
        let covers = band_covers(&rows);
        Self {
            generation: 0,
            count: rows.len(),
            bands: vec![RowBand {
                id: 0,
                start: 0,
                rows,
                covers,
                requested: None,
                requested_at: 0.0,
            }],
            next_id: 0,
            band_budget: MAX_ROW_BANDS,
        }
    }

    pub fn clear(&mut self) {
        self.generation = 0;
        self.count = 0;
        self.bands.clear();
        self.band_budget = MAX_ROW_BANDS;
    }

    pub fn install_count(&mut self, generation: u64, count: usize) {
        if generation != self.generation {
            self.bands.clear();
        }
        self.generation = generation;
        self.count = count;
    }

    /// Set how many bands are retained. The visible-cluster count raises this
    /// for the frames that paint more disjoint clusters than the default.
    pub fn set_band_budget(&mut self, budget: usize) {
        self.band_budget = budget.clamp(MAX_ROW_BANDS, MAX_ROW_BANDS_HARD);
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "the band-budget test reads it"))]
    pub fn band_budget(&self) -> usize {
        self.band_budget
    }

    /// Evict the oldest installed band, else the oldest pending one.
    fn evict_oldest(&mut self) -> bool {
        let Some((index, _)) = self
            .bands
            .iter()
            .enumerate()
            .filter(|(_, band)| band.requested.is_none())
            .min_by_key(|(_, band)| band.id)
            .or_else(|| {
                self.bands
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, band)| band.id)
            })
        else {
            return false;
        };
        self.bands.remove(index);
        true
    }

    /// Claim a band slot for one request. The returned id must be echoed by
    /// `Event::LibraryWindow` so a late reply can be matched to its slot.
    pub fn claim_band(&mut self, start: usize, end: usize, now: f64) -> u64 {
        while self.bands.len() >= self.band_budget && self.evict_oldest() {}
        self.next_id = self.next_id.saturating_add(1);
        let id = self.next_id;
        self.bands.push(RowBand {
            id,
            start,
            rows: Vec::new(),
            covers: Vec::new(),
            requested: Some((start, end)),
            requested_at: now,
        });
        id
    }

    /// Install one reply. `false` means the reply is late/stale (its band was
    /// evicted, already installed, or names a different range) and was dropped.
    /// A mismatched start clears the marker so the next ensure retries instead
    /// of trusting a band that will never arrive.
    pub fn install_band(&mut self, id: u64, start: usize, rows: Vec<Row>) -> bool {
        let Some(band) = self.bands.iter_mut().find(|band| band.id == id) else {
            return false;
        };
        let Some((lo, _)) = band.requested else {
            return false;
        };
        if start != lo {
            band.requested = None;
            return false;
        }
        band.requested = None;
        band.start = start;
        band.covers = band_covers(&rows);
        band.rows = rows;
        true
    }

    /// Drop in-flight request markers older than `timeout` so a silently lost
    /// reply does not wedge its painted rows forever.
    pub fn expire_requests(&mut self, now: f64, timeout: f64) -> bool {
        let mut expired = false;
        for band in &mut self.bands {
            if band
                .requested
                .is_some_and(|_| now - band.requested_at > timeout)
            {
                band.requested = None;
                expired = true;
            }
        }
        expired
    }

    /// Return to the steady-state band budget after a one-frame spike.
    pub fn prune_bands(&mut self) -> bool {
        let mut pruned = false;
        while self.bands.len() > self.band_budget && self.evict_oldest() {
            pruned = true;
        }
        pruned
    }

    pub fn row(&self, index: usize) -> Option<&Row> {
        self.bands
            .iter()
            .find_map(|band| band.rows.get(index.checked_sub(band.start)?))
    }

    /// Whether a request marker or loaded rows already cover `start..=end`.
    pub fn covers(&self, start: usize, end: usize) -> bool {
        self.bands.iter().any(|band| {
            band.requested
                .is_some_and(|(lo, hi)| lo <= start && end <= hi)
                || (start >= band.start && end < band.end())
        })
    }

    /// Cover for an absolute row index, resolved from the containing band.
    pub fn cover(&self, index: usize) -> Option<&Arc<CoverSource>> {
        self.bands.iter().find_map(|band| {
            let offset = index.checked_sub(band.start)?;
            if offset >= band.rows.len() {
                return None;
            }
            band.covers.get(offset).and_then(|cover| cover.as_ref())
        })
    }

    /// Rebuild every band's cover vector (test/staging payloads).
    pub fn rebuild_covers(&mut self) {
        for band in &mut self.bands {
            band.covers = band_covers(&band.rows);
        }
    }

    /// Remove a failed band and return the range it was fetching, so the
    /// caller can back off before asking again.
    pub fn abandon_band(&mut self, id: u64) -> Option<(usize, usize)> {
        let index = self.bands.iter().position(|band| band.id == id)?;
        let requested = self.bands[index].requested;
        self.bands.remove(index);
        requested
    }

    /// Drop in-flight request markers. Loaded bands stay usable; the next
    /// ensure re-requests only the ranges that are still missing.
    pub fn invalidate(&mut self) {
        for band in &mut self.bands {
            band.requested = None;
        }
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the window tests inspect bands")
    )]
    pub fn bands(&self) -> &[RowBand] {
        &self.bands
    }

    pub fn band_count(&self) -> usize {
        self.bands.len()
    }

    /// Start of the first live band (frame-trace HUD only).
    pub fn first_start(&self) -> usize {
        self.bands.first().map_or(0, |band| band.start)
    }

    pub fn iter_live(&self) -> impl Iterator<Item = &Row> {
        self.bands.iter().flat_map(|band| band.rows.iter())
    }

    pub fn iter_live_mut(&mut self) -> impl Iterator<Item = &mut Row> {
        self.bands.iter_mut().flat_map(|band| band.rows.iter_mut())
    }

    pub fn live_len(&self) -> usize {
        self.bands.iter().map(|band| band.rows.len()).sum()
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn get(&self, index: usize) -> Option<&Row> {
        self.row(index)
    }
}

/// Resolve the cover sources for one band of rows.
fn band_covers(rows: &[Row]) -> Vec<Option<Arc<CoverSource>>> {
    cover_sources(
        rows.iter()
            .map(|row| (row.cover_url.as_str(), row.cover_remote.as_str())),
    )
}

/// The state every list surface shares: the cursor position and the visual
/// range anchor. Each surface owns its rows (a [`RowWindow`], a page's row
/// vector, the live queue) and reads the cursor through this state.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListState {
    pub cursor: usize,
    pub selection: Selection,
}

impl ListState {
    /// Clamp `index` into a list of `len` rows (an empty list keeps the head).
    pub fn select(&mut self, index: usize, len: usize) {
        self.cursor = if len == 0 { 0 } else { index.min(len - 1) };
    }

    /// Back to the head with no visual range.
    pub fn clear(&mut self) {
        self.cursor = 0;
        self.selection.clear();
    }
}

/// Start the scroll-follow animation for one list surface. `count`/`target`
/// are display coordinates: a sectioned surface paints headers between rows,
/// so the painted stride is not the data cursor.
pub fn follow_rows(
    scroll: &mut scroll_modal::ListScrollModal,
    sections: &super::sections::SectionIndex,
    target: usize,
    animated: bool,
    now: f64,
) {
    scroll.start(sections, target, animated, now);
}

/// Land the scroll modal on a display target and clamp the shared cursor to
/// the display length. Returns the landed display cursor; the caller computes
/// the display target from its [`SectionIndex`].
pub fn land_rows(
    list: &mut ListState,
    scroll: &mut scroll_modal::ListScrollModal,
    sections: &super::sections::SectionIndex,
    index: usize,
) -> usize {
    list.select(index, sections.display_len());
    _ = scroll.land(sections, list.cursor);
    list.cursor
}

/// The logical row under the cursor on a sectioned surface. Fold/reload
/// restoration uses this because display indices shift when sections fold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusedSlot {
    /// A section header, by its stable label.
    Header(String),
    /// A data row, by its data index.
    Item(usize),
}

impl FocusedSlot {
    /// The logical slot painted at `display_idx` by this projection.
    pub fn at(sections: &SectionIndex, display_idx: usize) -> Option<Self> {
        match sections.display_to_slot(display_idx)? {
            DisplaySlot::Header { section, .. } => Some(Self::Header(section.label.clone())),
            DisplaySlot::Item(data_idx) => Some(Self::Item(data_idx)),
        }
    }
}

/// The data row a painted slot anchors to. Headers (folded or not) anchor on
/// their section's first row so a display-space selection or scroll anchor can
/// be re-projected after folds shift the painted indices.
pub fn anchor_data(slot: Option<DisplaySlot<'_>>) -> Option<usize> {
    match slot? {
        DisplaySlot::Item(data_idx) => Some(data_idx),
        DisplaySlot::Header { section, .. } => Some(section.data_start),
    }
}

#[derive(Debug, Clone)]
pub struct ViewState {
    pub scope: Scope,
    pub order: usize,
    pub rows: RowWindow,
    /// Section projection for the library list. Kept in sync with
    /// `rows.count`; stale/default sections fall back to the identity.
    pub sections: SectionIndex,
    pub list: ListState,
    pub loading: bool,
    pub error: Option<String>,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            scope: Scope::Albums,
            order: 0,
            rows: RowWindow::default(),
            sections: SectionIndex::default(),
            list: ListState::default(),
            loading: true,
            error: None,
        }
    }
}

impl ViewState {
    pub fn order_label(&self) -> &'static str {
        match self.scope {
            Scope::Albums | Scope::Songs => {
                crate::library::ORDERS[self.order.min(crate::library::ORDERS.len() - 1)]
            }
            Scope::Artists => {
                crate::library::ARTIST_ORDERS
                    [self.order.min(crate::library::ARTIST_ORDERS.len() - 1)]
            }
            Scope::Playlists => {
                crate::library::PLAYLIST_ORDERS
                    [self.order.min(crate::library::PLAYLIST_ORDERS.len() - 1)]
            }
        }
    }

    pub fn order_len(&self) -> usize {
        match self.scope {
            Scope::Albums | Scope::Songs => crate::library::ORDERS.len(),
            Scope::Artists => crate::library::ARTIST_ORDERS.len(),
            Scope::Playlists => crate::library::PLAYLIST_ORDERS.len(),
        }
    }

    pub fn clear_for(&mut self, scope: Scope) {
        self.list.clear();
        self.scope = scope;
        self.order = 0;
        self.rows.clear();
        self.sections = SectionIndex::default();
        self.loading = true;
        self.error = None;
    }

    /// Rebuild the live row covers (the bands normally resolve them on
    /// install; this is the test/staging seam).
    pub fn rebuild_covers(&mut self) {
        self.rows.rebuild_covers();
    }

    /// Cover for an absolute row index; `None` outside the live bands.
    pub fn cover(&self, index: usize) -> Option<&Arc<CoverSource>> {
        self.rows.cover(index)
    }

    /// Select a painted row (headers included).
    pub fn select_display(&mut self, index: usize) {
        self.list.select(index, self.display_len());
    }

    /// Display-space selection alias; the navigation surface helpers call it.
    pub fn select(&mut self, index: usize) {
        self.select_display(index);
    }

    /// True when the section projection still describes `rows.count`. Direct
    /// test/staging row assignments leave the default projection in place, so
    /// every accessor falls back to identity.
    fn display_projection_current(&self) -> bool {
        self.sections.data_len() == self.rows.count
    }

    /// Number of rows `uniform_list` paints (items plus section headers).
    pub fn display_len(&self) -> usize {
        if self.display_projection_current() {
            self.sections.display_len()
        } else {
            self.rows.len()
        }
    }

    /// Painted row at a display index.
    pub fn display_slot(&self, display_idx: usize) -> Option<DisplaySlot<'_>> {
        if self.display_projection_current() {
            self.sections.display_to_slot(display_idx)
        } else {
            (display_idx < self.rows.count).then_some(DisplaySlot::Item(display_idx))
        }
    }

    /// The cursor is already a painted-row index.
    pub fn display_cursor(&self) -> usize {
        self.list.cursor
    }

    pub fn display_scroll_target(&self) -> usize {
        if self.display_projection_current() {
            self.sections.display_scroll_target(self.list.cursor)
        } else {
            self.list.cursor
        }
    }

    /// The painted slot under the cursor.
    pub fn cursor_slot(&self) -> Option<DisplaySlot<'_>> {
        self.display_slot(self.list.cursor)
    }

    /// The data row under the cursor, `None` when a header is focused.
    pub fn cursor_item(&self) -> Option<usize> {
        match self.cursor_slot()? {
            DisplaySlot::Item(data_idx) => Some(data_idx),
            DisplaySlot::Header { .. } => None,
        }
    }

    pub fn focused_slot(&self) -> Option<FocusedSlot> {
        if self.display_projection_current() {
            FocusedSlot::at(&self.sections, self.list.cursor)
        } else {
            self.cursor_slot()?;
            Some(FocusedSlot::Item(self.list.cursor))
        }
    }

    /// Data index used by scroll memory for the focused row: a header anchors
    /// on its section's first item.
    pub fn focused_data_anchor(&self) -> Option<usize> {
        anchor_data(self.cursor_slot())
    }

    /// Data anchor of the visual-selection start, used to re-project the
    /// display range when folds or a reload change the projection.
    pub fn selection_anchor_data(&self) -> Option<usize> {
        anchor_data(self.display_slot(self.list.selection.anchor()?))
    }

    /// Re-project the visual-selection anchor after the projection changed.
    pub fn restore_selection_anchor(&mut self, data_anchor: Option<usize>) {
        let anchor = data_anchor.map(|data| {
            if self.display_projection_current() {
                self.sections.data_to_display(data)
            } else {
                data.min(self.rows.len().saturating_sub(1))
            }
        });
        self.list.selection.set_anchor(anchor);
    }

    /// Number of data rows the active visual range covers (section headers
    /// excluded), for the selection badge. Inactive ranges count zero.
    pub fn selection_item_count(&self) -> usize {
        selection_item_count_in(
            self.list.selection.anchor(),
            self.list.cursor,
            self.display_projection_current().then_some(&self.sections),
            self.rows.len(),
        )
    }

    /// Restore a logical focus after sections/rows were replaced. Restoring a
    /// hidden data row unfolds its section so the focus lands on a painted row.
    pub fn restore_focused_slot(&mut self, slot: &FocusedSlot) {
        let cursor = if self.display_projection_current() {
            match slot {
                FocusedSlot::Header(label) => {
                    self.sections.header_display_for_label(label).unwrap_or(0)
                }
                FocusedSlot::Item(data_idx) => {
                    self.sections.unfold_containing_data(*data_idx);
                    self.sections.data_to_display(*data_idx)
                }
            }
        } else {
            match slot {
                FocusedSlot::Header(_) => 0,
                FocusedSlot::Item(data_idx) => *data_idx,
            }
        };
        self.select_display(cursor);
    }

    /// Apply session fold memory to the current projection and clamp the
    /// cursor into the new display length.
    pub fn apply_folds(&mut self, folded: &std::collections::HashSet<String>) {
        if self.display_projection_current() {
            self.sections.apply_folded_labels(folded);
        }
        self.select_display(self.list.cursor);
    }

    /// Contiguous data clusters painted by a display window.
    pub fn data_clusters_for_display(&self, lo: usize, hi: usize) -> Vec<(usize, usize)> {
        if self.display_projection_current() {
            self.sections.data_clusters_for_display(lo, hi)
        } else if self.rows.count == 0 {
            Vec::new()
        } else {
            let lo = lo.min(self.rows.count - 1);
            let hi = hi.min(self.rows.count - 1);
            if lo <= hi { vec![(lo, hi)] } else { Vec::new() }
        }
    }

    /// Data range covered by a painted display window.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the list-state tests exercise this helper")
    )]
    pub fn data_range_for_display(&self, lo: usize, hi: usize) -> Option<(usize, usize)> {
        if self.display_projection_current() {
            self.sections.data_range_for_display(lo, hi)
        } else if self.rows.count == 0 {
            None
        } else {
            let lo = lo.min(self.rows.count - 1);
            let hi = hi.min(self.rows.count - 1);
            (lo <= hi).then_some((lo, hi))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_cycle_in_both_directions() {
        let mut scope = Scope::Albums;
        for _ in 0..4 {
            scope = scope.next();
        }
        assert_eq!(scope, Scope::Albums);
        for _ in 0..4 {
            scope = scope.prev();
        }
        assert_eq!(scope, Scope::Albums);
    }

    fn header() -> crate::model::PageHeader {
        crate::model::PageHeader {
            title: "Playlist".into(),
            subtitle: String::new(),
            meta: String::new(),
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

    fn row(title: &str, remote: &str) -> Row {
        Row {
            item: crate::model::ItemMeta {
                id: title.into(),
                title: title.into(),
                cover_url: String::new(),
                cover_remote: remote.into(),
                album_id: String::new(),
            },
            track: String::new(),
            disc_number: None,
            kind: RowKind::Song,
            subtitle: String::new(),
            meta: String::new(),
            song_id: String::new(),
            starred: false,
            rating: 0,
        }
    }

    #[test]
    fn repeated_page_payload_keeps_cover_source_identity() {
        let mut page = PageState::new(PageDescriptor::new(PageKind::Playlist, "p1".to_string()));
        let rows = vec![row("one", "https://img/one")];
        page.install_payload(header(), rows.clone(), None, Vec::new());
        let first = page.covers[0].as_ref().expect("remote cover").clone();
        page.install_payload(header(), rows, None, Vec::new());
        let second = page.covers[0].as_ref().expect("remote cover").clone();
        assert!(std::sync::Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn page_payload_reuses_untouched_rows_and_rebuilds_changed_ones() {
        let mut page = PageState::new(PageDescriptor::new(PageKind::Playlist, "p1".to_string()));
        let rows = vec![row("one", "https://img/one")];
        page.install_payload(header(), rows, None, Vec::new());
        let first = page.covers[0].as_ref().expect("remote cover").clone();
        let rows = vec![row("one", "https://img/one"), row("two", "https://img/two")];
        page.install_payload(header(), rows, None, Vec::new());
        let kept = page.covers[0].as_ref().expect("remote cover").clone();
        assert!(std::sync::Arc::ptr_eq(&first, &kept));
        assert_eq!(
            page.covers[1].as_ref().expect("new cover").key(),
            "https://img/two"
        );
    }

    #[test]
    fn cursor_is_clamped_to_rows() {
        let mut view = ViewState {
            rows: RowWindow::full(vec![Row {
                item: crate::model::ItemMeta {
                    id: "a".into(),
                    title: "A".into(),
                    cover_url: String::new(),
                    cover_remote: String::new(),
                    album_id: "a".into(),
                },
                track: String::new(),
                disc_number: None,
                kind: RowKind::Album,
                subtitle: String::new(),
                meta: String::new(),
                song_id: String::new(),
                starred: false,
                rating: 0,
            }]),
            ..ViewState::default()
        };
        view.select(99);
        assert_eq!(view.list.cursor, 0);
        view.rows.clear();
        view.select(4);
        assert_eq!(view.list.cursor, 0);
    }

    #[test]
    fn order_labels_follow_the_scope() {
        let mut view = ViewState::default();
        assert_eq!(view.order_label(), "Artist");
        view.scope = Scope::Artists;
        view.order = 1;
        assert_eq!(view.order_label(), "Albums");
        assert_eq!(view.order_len(), 3);
        view.order = 2;
        assert_eq!(view.order_label(), crate::library::DOWNLOADED_ORDER);
        view.scope = Scope::Playlists;
        view.order = 1;
        assert_eq!(view.order_label(), crate::library::DOWNLOADED_ORDER);
        assert_eq!(view.order_len(), 2);
    }

    #[test]
    fn row_window_holds_multiple_disjoint_bands() {
        let mut window = RowWindow::default();
        window.install_count(1, 100);
        let first = window.claim_band(10, 11, 0.0);
        assert!(window.install_band(first, 10, vec![row("ten", ""), row("eleven", "")]));
        let second = window.claim_band(90, 90, 0.0);
        assert!(window.install_band(second, 90, vec![row("ninety", "")]));
        assert_eq!(window.row(10).map(|row| row.id.as_str()), Some("ten"));
        assert_eq!(window.row(11).map(|row| row.id.as_str()), Some("eleven"));
        assert_eq!(window.row(90).map(|row| row.id.as_str()), Some("ninety"));
        assert!(window.row(50).is_none());
        assert!(window.covers(90, 90));
        assert_eq!(window.live_len(), 3);
        assert_eq!(
            window
                .iter_live()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ["ten", "eleven", "ninety"]
        );
        for row in window.iter_live_mut() {
            row.starred = true;
        }
        assert!(
            window.iter_live().all(|row| row.starred),
            "patch passes visit every live band"
        );
        assert!(
            !window.install_band(first, 10, vec![row("late", "")]),
            "an already-installed reply is dropped"
        );
        let pending = window.claim_band(40, 40, 0.0);
        assert!(window.covers(40, 40), "an in-flight request covers");
        window.invalidate();
        assert!(!window.covers(40, 40), "request markers were cleared");
        assert!(window.covers(10, 10), "installed rows still cover");
        assert!(!window.install_band(pending, 40, vec![row("late", "")]));
        window.install_count(2, 100);
        assert!(
            window.bands().is_empty(),
            "a new generation clears the bands"
        );
    }

    #[test]
    fn row_window_install_clears_a_mismatched_marker() {
        let mut window = RowWindow::default();
        window.install_count(1, 100);
        let band = window.claim_band(10, 20, 0.0);
        assert!(
            !window.install_band(band, 11, vec![row("eleven", "")]),
            "a start mismatch is dropped"
        );
        assert!(
            !window.covers(10, 20),
            "the stale marker must be cleared so the next ensure retries"
        );
    }

    #[test]
    fn row_window_expires_silently_dropped_requests() {
        let mut window = RowWindow::default();
        window.install_count(1, 100);
        window.claim_band(10, 20, 5.0);
        assert!(window.covers(10, 20));
        assert!(
            !window.expire_requests(6.0, 2.0),
            "an in-time request stays pending"
        );
        assert!(window.covers(10, 20));
        assert!(
            window.expire_requests(8.0, 2.0),
            "a silent drop expires after the timeout"
        );
        assert!(!window.covers(10, 20), "the span is retried next frame");
    }

    #[test]
    fn row_window_band_budget_raises_and_prunes() {
        let mut window = RowWindow::default();
        window.install_count(1, 10_000);
        assert_eq!(window.band_budget(), MAX_ROW_BANDS);
        window.set_band_budget(20);
        assert_eq!(window.band_budget(), 20);
        for index in 0..20 {
            window.claim_band(index * 10, index * 10 + 5, 0.0);
        }
        assert_eq!(window.band_count(), 20, "a raised budget holds every band");
        window.set_band_budget(MAX_ROW_BANDS);
        assert!(window.prune_bands());
        assert_eq!(
            window.band_count(),
            MAX_ROW_BANDS,
            "the steady-state budget trims installed bands"
        );
        // The hard ceiling clamps absurd requests.
        window.set_band_budget(usize::MAX);
        assert_eq!(window.band_budget(), MAX_ROW_BANDS_HARD);
    }

    #[test]
    fn row_window_abandons_a_failed_band() {
        let mut window = RowWindow::default();
        window.install_count(1, 100);
        let band = window.claim_band(10, 20, 0.0);
        assert!(window.covers(10, 20));
        assert_eq!(window.abandon_band(band), Some((10, 20)));
        assert!(!window.covers(10, 20), "the failed marker is gone");
        assert_eq!(window.abandon_band(band), None, "double failure is a no-op");
        assert!(!window.install_band(band, 10, vec![row("late", "")]));
    }

    #[test]
    fn row_window_claims_are_unique_and_bounded() {
        let mut window = RowWindow::default();
        window.install_count(1, 1000);
        let mut ids = Vec::new();
        for index in 0..(MAX_ROW_BANDS + 4) {
            ids.push(window.claim_band(index, index, 0.0));
        }
        assert_eq!(
            window.band_count(),
            MAX_ROW_BANDS,
            "old bands are evicted under pressure"
        );
        let unique: std::collections::HashSet<_> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "claim ids never repeat");
        let last = *ids.last().unwrap();
        assert!(window.install_band(last, MAX_ROW_BANDS + 3, vec![row("last", "")]));
        assert!(
            !window.install_band(ids[0], 0, vec![row("evicted", "")]),
            "an evicted band's late reply is dropped"
        );
    }

    #[test]
    fn row_window_only_exposes_loaded_rows() {
        let mut window = RowWindow::default();
        window.install_count(7, 50);
        assert_eq!(window.len(), 50);
        assert!(window.row(0).is_none());
        let band = window.claim_band(10, 10, 0.0);
        assert!(window.install_band(
            band,
            10,
            vec![Row {
                item: crate::model::ItemMeta {
                    id: "ten".into(),
                    title: "Ten".into(),
                    cover_url: String::new(),
                    cover_remote: String::new(),
                    album_id: "ten".into(),
                },
                track: String::new(),
                disc_number: None,
                kind: RowKind::Album,
                subtitle: String::new(),
                meta: String::new(),
                song_id: String::new(),
                starred: false,
                rating: 0,
            }],
        ));
        assert!(window.row(9).is_none());
        assert_eq!(window.row(10).map(|row| row.id.as_str()), Some("ten"));
        assert!(window.row(11).is_none());
        assert!(!window.covers(0, 10), "loaded rows end at 10");
        let pending = window.claim_band(0, 30, 0.0);
        assert!(window.covers(0, 10), "an in-flight request covers");
        assert!(window.install_band(pending, 0, vec![row("zero", "")]));
        window.install_count(8, 4);
        assert_eq!(window.len(), 4);
        assert!(window.row(10).is_none());
    }

    #[test]
    fn selection_item_count_skips_section_headers() {
        let mut view = ViewState::default();
        view.rows.install_count(1, 6);
        view.sections = SectionIndex::new(
            6,
            vec![
                crate::model::Section {
                    label: "A".into(),
                    kind: crate::model::SectionKind::Letter,
                    data_start: 0,
                    count: 2,
                },
                crate::model::Section {
                    label: "B".into(),
                    kind: crate::model::SectionKind::Letter,
                    data_start: 2,
                    count: 4,
                },
            ],
        );
        // Painted: hdr A(0), items(1,2), hdr B(3), items(4..=7).
        assert_eq!(view.selection_item_count(), 0, "inactive selection");
        view.select_display(2);
        view.list.selection.start(0);
        assert_eq!(
            view.selection_item_count(),
            2,
            "display 0..=2 covers the header and two items"
        );
        view.apply_folds(&std::collections::HashSet::from(["B".to_string()]));
        view.select_display(view.list.cursor);
        assert_eq!(
            view.selection_item_count(),
            2,
            "both items above the folded header still count"
        );
    }

    #[test]
    fn page_selection_item_count_is_zero_without_visual_selection() {
        let mut page = PageState::new(PageDescriptor {
            kind: PageKind::Artist,
            id: "a1".into(),
            radio_seed_kind: None,
        });
        page.rows = (0..3).map(|i| row(&format!("id-{i}"), "")).collect();
        page.sections = SectionIndex::new(3, Vec::new());
        page.list.cursor = 0;
        assert_eq!(page.selection_item_count(), 0);
        page.list.selection.start(0);
        page.list.cursor = 2;
        assert_eq!(page.selection_item_count(), 3);
        page.list.selection.clear();
        assert_eq!(page.selection_item_count(), 0);
    }

    #[test]
    fn fold_toggle_reprojects_the_selection_anchor() {
        let mut view = ViewState::default();
        view.rows.install_count(1, 20);
        view.sections = SectionIndex::new(
            20,
            vec![
                crate::model::Section {
                    label: "A".into(),
                    kind: crate::model::SectionKind::Letter,
                    data_start: 0,
                    count: 10,
                },
                crate::model::Section {
                    label: "B".into(),
                    kind: crate::model::SectionKind::Letter,
                    data_start: 10,
                    count: 10,
                },
            ],
        );
        // Painted: hdr A(0), items 1..=10, hdr B(11), items 12..=21.
        view.select_display(13);
        assert_eq!(view.cursor_item(), Some(11));
        view.list.selection.start(13);
        view.select_display(12);
        assert_eq!(view.cursor_item(), Some(10));
        let focus = view.focused_slot().expect("cursor is a data row");
        let anchor = view.selection_anchor_data().expect("active selection");
        assert_eq!(anchor, 11, "anchor display 13 is data row 11");

        assert!(view.sections.toggle_fold(0));
        view.restore_focused_slot(&focus);
        view.restore_selection_anchor(Some(anchor));
        view.select_display(view.list.cursor);

        // Folded A: hdr A(0), hdr B(1), B items data 10..=19 at display 2..=11.
        assert_eq!(view.list.cursor, 2);
        assert_eq!(view.cursor_item(), Some(10));
        assert_eq!(view.list.selection.anchor(), Some(3));
        let selected: Vec<usize> = view
            .list
            .selection
            .indices(view.list.cursor, false)
            .into_iter()
            .filter_map(|display| match view.display_slot(display) {
                Some(DisplaySlot::Item(data_idx)) => Some(data_idx),
                _ => None,
            })
            .collect();
        assert_eq!(
            selected,
            vec![10, 11],
            "the selection still covers the same data rows"
        );
    }
}

/// Build the page section projection. Only multi-disc album pages synthesize
/// `Disc N` headers; every other page has no sections and paints its tracks
/// one-to-one.
fn build_album_sections(kind: PageKind, rows: &[Row]) -> Vec<Section> {
    if kind != PageKind::Album || rows.is_empty() {
        return Vec::new();
    }

    // Show headers when the album actually uses more than one disc. The max
    // check also catches a partially downloaded album whose only available
    // disc is Disc 2+ (e.g. an offline subset).
    let mut distinct = std::collections::BTreeSet::new();
    let mut max_disc = 0;
    for row in rows {
        let disc = crate::sections::effective_disc(row.disc_number);
        distinct.insert(disc);
        max_disc = max_disc.max(disc);
    }
    if distinct.len() <= 1 && max_disc <= 1 {
        return Vec::new();
    }
    let mut sections: Vec<Section> = Vec::new();
    let mut current_disc = None;
    for (index, row) in rows.iter().enumerate() {
        let disc = crate::sections::effective_disc(row.disc_number);
        if current_disc != Some(disc) {
            sections.push(Section {
                label: format!("Disc {disc}"),
                kind: crate::model::SectionKind::Disc,
                data_start: index,
                count: 1,
            });
            current_disc = Some(disc);
        } else if let Some(section) = sections.last_mut() {
            section.count += 1;
        }
    }
    sections
}

/// Whether backend section spans partition `rows` exactly: contiguous from row
/// zero, no zero/gap/overlap, ending at `rows`. [`SectionIndex::new`] tolerates
/// gaps, but a page header must describe a real bucket boundary, so a payload
/// that does not align degrades to the identity projection instead.
fn artist_spans_partition(sections: &[Section], rows: usize) -> bool {
    let mut start = 0usize;
    for section in sections {
        if section.count == 0 || section.data_start != start {
            return false;
        }
        let Some(end) = start.checked_add(section.count) else {
            return false;
        };
        start = end;
    }
    start == rows
}

#[derive(Debug, Clone)]
pub struct PageState {
    pub descriptor: PageDescriptor,
    /// Artist sub-scope + order (`Shift-J/K` / `Shift-H/L`). `Some` exactly on
    /// `PageKind::Artist` pages; `None` everywhere else.
    pub artist_view: Option<ArtistView>,
    pub header: PageHeader,
    pub rows: Vec<Row>,
    /// Backend section spans for artist pages, as shipped by `Event::Page`.
    /// Published through [`Self::sections`] by [`Self::rebuild_sections`]; kept
    /// so the projection can be rebuilt without losing the spans.
    pub backend_sections: Vec<Section>,
    /// Section projection painted by `uniform_list` (possibly with `Disc N`
    /// separators); `list.cursor` is a display index into it.
    pub sections: SectionIndex,
    pub list: ListState,
    pub loading: bool,
    pub error: Option<String>,
    /// Container state for the superior bar's contextual chips (Album/Artist).
    pub container_cached: bool,
    pub container_downloading: bool,
    /// Resolved cover per row, rebuilt when the page payload lands.
    pub covers: Vec<Option<Arc<CoverSource>>>,
}

/// Shared selection badge count for both library and page surfaces.
/// Returns `0` whenever no visual selection anchor is active.
fn selection_item_count_in(
    anchor: Option<usize>,
    cursor: usize,
    sections: Option<&SectionIndex>,
    row_len: usize,
) -> usize {
    let Some(anchor) = anchor else {
        return 0;
    };
    let lo = anchor.min(cursor);
    let hi = anchor.max(cursor);
    if let Some(sections) = sections {
        sections.items_in_display_range(lo, hi)
    } else if lo >= row_len {
        0
    } else {
        hi.min(row_len.saturating_sub(1)) - lo + 1
    }
}

impl PageState {
    pub fn new(descriptor: PageDescriptor) -> Self {
        Self::new_with_view(descriptor, None)
    }

    /// Open a page at an explicit artist sub-scope/order. `Travel` restores the
    /// exact view with this; `view` is ignored (and normalized to `None`) for
    /// every non-artist page kind.
    pub fn new_with_view(descriptor: PageDescriptor, view: Option<ArtistView>) -> Self {
        let artist_view = artist_view_for(descriptor.kind, view);
        Self {
            descriptor,
            artist_view,
            header: PageHeader {
                title: String::new(),
                subtitle: String::new(),
                meta: String::new(),
                cover_url: String::new(),
                cover_remote: String::new(),
                collage: Vec::new(),
                collage_remote: Vec::new(),
                collage_art: Vec::new(),
                cover_art: String::new(),
                rating: 0,
                starred: false,
            },
            rows: Vec::new(),
            backend_sections: Vec::new(),
            sections: SectionIndex::default(),
            list: ListState::default(),
            loading: true,
            error: None,
            container_cached: false,
            container_downloading: false,
            covers: Vec::new(),
        }
    }

    /// Number of data rows the active visual selection covers (section headers
    /// excluded). Returns `0` when no visual selection is active.
    pub fn selection_item_count(&self) -> usize {
        selection_item_count_in(
            self.list.selection.anchor(),
            self.list.cursor,
            Some(&self.sections),
            self.rows.len(),
        )
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
    )]
    pub fn rebuild_covers(&mut self) {
        self.covers = cover_sources(
            self.rows
                .iter()
                .map(|row| (row.cover_url.as_str(), row.cover_remote.as_str())),
        );
    }

    /// Installs a page payload without churning identities that did not
    /// change. A repeated payload (or a reload where only one row's cover
    /// warmed up) keeps the existing decoded `CoverSource` Arcs, so the image
    /// cache never sees a needless resource swap.
    ///
    /// `artist_view`/`sections` are part of the payload identity: switching a
    /// 1-album artist from `Year` to `Name` ships the same row with different
    /// header spans, and the projection must rebuild even though `rows` is
    /// unchanged.
    pub fn install_payload(
        &mut self,
        header: crate::model::PageHeader,
        rows: Vec<Row>,
        artist_view: Option<ArtistView>,
        sections: Vec<Section>,
    ) {
        let resolved_view = artist_view_for(self.descriptor.kind, artist_view);
        if self.header != header {
            self.header = header;
        }
        let rows_unchanged = self.rows == rows;
        if rows_unchanged && self.artist_view == resolved_view && self.backend_sections == sections
        {
            // A repeated payload can still arrive after a direct `rows`
            // assignment in tests/staging; rebuild when the projection no
            // longer matches the data.
            if self.sections.data_len() != self.rows.len() {
                self.rebuild_sections();
            }
            return;
        }
        self.artist_view = resolved_view;
        self.backend_sections = sections;
        if !rows_unchanged {
            let mut reused: std::collections::HashMap<
                (String, String),
                std::sync::Arc<CoverSource>,
            > = std::collections::HashMap::new();
            for (row, cover) in self.rows.iter().zip(self.covers.iter()) {
                if let Some(cover) = cover {
                    reused
                        .entry((row.cover_url.clone(), row.cover_remote.clone()))
                        .or_insert_with(|| std::sync::Arc::clone(cover));
                }
            }
            self.covers = rows
                .iter()
                .map(|row| {
                    let key = (row.cover_url.clone(), row.cover_remote.clone());
                    reused.get(&key).cloned().or_else(|| {
                        cover_sources(std::iter::once((
                            row.cover_url.as_str(),
                            row.cover_remote.as_str(),
                        )))
                        .into_iter()
                        .next()
                        .flatten()
                    })
                })
                .collect();
            self.rows = rows;
        }
        self.rebuild_sections();
    }

    /// Rebuild the section projection. Artist pages publish the backend spans
    /// (the backend owns the order's bucket labels); every other page kind
    /// synthesizes `Disc N` separators or paints identity.
    fn rebuild_sections(&mut self) {
        let sections = if self.descriptor.kind == PageKind::Artist {
            if artist_spans_partition(&self.backend_sections, self.rows.len()) {
                self.backend_sections.clone()
            } else {
                // A stale section list (a filtered/ordered payload racing a
                // sync) must never paint a header over the wrong row: fall
                // back to the identity projection.
                Vec::new()
            }
        } else {
            build_album_sections(self.descriptor.kind, &self.rows)
        };
        self.sections = SectionIndex::new(self.rows.len(), sections);
    }

    /// True when the projection can be trusted for the current rows. Tests
    /// assign `rows` directly; every accessor then falls back to identity.
    fn display_projection_current(&self) -> bool {
        self.sections.data_len() == self.rows.len()
    }

    /// Number of rows `uniform_list` paints (tracks plus disc separators).
    pub fn display_len(&self) -> usize {
        if self.display_projection_current() {
            self.sections.display_len()
        } else {
            self.rows.len()
        }
    }

    /// Painted row at a display index.
    pub fn display_slot(&self, display_idx: usize) -> Option<DisplaySlot<'_>> {
        if self.display_projection_current() {
            self.sections.display_to_slot(display_idx)
        } else {
            (display_idx < self.rows.len()).then_some(DisplaySlot::Item(display_idx))
        }
    }

    /// The cursor is already a painted-row index.
    pub fn display_cursor(&self) -> usize {
        self.list.cursor
    }

    pub fn display_scroll_target(&self) -> usize {
        if self.display_projection_current() {
            self.sections.display_scroll_target(self.list.cursor)
        } else {
            self.list.cursor
        }
    }

    /// The painted slot under the cursor.
    pub fn cursor_slot(&self) -> Option<DisplaySlot<'_>> {
        self.display_slot(self.list.cursor)
    }

    /// The data track under the cursor, `None` when a header is focused.
    pub fn cursor_item(&self) -> Option<usize> {
        match self.cursor_slot()? {
            DisplaySlot::Item(data_idx) => Some(data_idx),
            DisplaySlot::Header { .. } => None,
        }
    }

    pub fn focused_slot(&self) -> Option<FocusedSlot> {
        if self.display_projection_current() {
            FocusedSlot::at(&self.sections, self.list.cursor)
        } else {
            self.cursor_slot()?;
            Some(FocusedSlot::Item(self.list.cursor))
        }
    }

    pub fn focused_data_anchor(&self) -> Option<usize> {
        anchor_data(self.cursor_slot())
    }

    /// Data anchor of the visual-selection start, used to re-project the
    /// display range when folds or a reload change the projection.
    pub fn selection_anchor_data(&self) -> Option<usize> {
        anchor_data(self.display_slot(self.list.selection.anchor()?))
    }

    /// Re-project the visual-selection anchor after the projection changed.
    pub fn restore_selection_anchor(&mut self, data_anchor: Option<usize>) {
        let anchor = data_anchor.map(|data| {
            if self.display_projection_current() {
                self.sections.data_to_display(data)
            } else {
                data.min(self.rows.len().saturating_sub(1))
            }
        });
        self.list.selection.set_anchor(anchor);
    }

    /// Restore a logical focus after sections/rows were replaced. Restoring a
    /// hidden data row unfolds its section so the focus lands on a painted row.
    pub fn restore_focused_slot(&mut self, slot: &FocusedSlot) {
        let cursor = if self.display_projection_current() {
            match slot {
                FocusedSlot::Header(label) => {
                    self.sections.header_display_for_label(label).unwrap_or(0)
                }
                FocusedSlot::Item(data_idx) => {
                    self.sections.unfold_containing_data(*data_idx);
                    self.sections.data_to_display(*data_idx)
                }
            }
        } else {
            match slot {
                FocusedSlot::Header(_) => 0,
                FocusedSlot::Item(data_idx) => *data_idx,
            }
        };
        self.select_display(cursor);
    }

    pub fn apply_folds(&mut self, folded: &std::collections::HashSet<String>) {
        if self.display_projection_current() {
            self.sections.apply_folded_labels(folded);
        }
        self.select_display(self.list.cursor);
    }

    pub fn cover(&self, index: usize) -> Option<&Arc<CoverSource>> {
        self.covers.get(index).and_then(|cover| cover.as_ref())
    }

    /// Select a painted row (disc headers included).
    pub fn select_display(&mut self, index: usize) {
        self.list.select(index, self.display_len());
    }

    /// Display-space selection alias; the navigation surface helpers call it.
    pub fn select(&mut self, index: usize) {
        self.select_display(index);
    }
}

/// Travel log: the legacy UI shell keeps the last 32 places. M1 keeps
/// descriptors plus the artist sub-view (page content is reloaded on travel
/// instead of cached), so `[ b`/`] b` restore the exact artist scope/order.
#[derive(Default)]
pub struct Travel {
    pub places: Vec<(PageDescriptor, Option<ArtistView>)>,
    pub position: usize,
}

impl Travel {
    pub fn open(&mut self, descriptor: PageDescriptor, view: Option<ArtistView>) {
        let place = (descriptor, view);
        if self.current() == Some(&place) {
            return;
        }
        self.places.truncate(self.position.saturating_add(1));
        self.places.push(place);
        if self.places.len() > 32 {
            self.places.remove(0);
        }
        self.position = self.places.len().saturating_sub(1);
    }

    /// Overwrite the current place's stored artist view in place.
    ///
    /// `Shift-J/K/H/L` changes the open page's sub-scope/order without
    /// navigating, so the place was still holding the view it was opened with;
    /// `[ b`/`] b` must instead restore the view the user last saw there. Only
    /// the current place is rewritten, and only when its descriptor still names
    /// the open page (a stale caller is a no-op).
    pub fn update_current_view(&mut self, descriptor: &PageDescriptor, view: Option<ArtistView>) {
        let Some((place, place_view)) = self.places.get_mut(self.position) else {
            return;
        };
        if *place == *descriptor {
            *place_view = view;
        }
    }

    /// Ends the travel session (arriving at Home starts a fresh one).
    pub fn clear(&mut self) {
        self.places.clear();
        self.position = 0;
    }

    pub fn back(&mut self) -> Option<(PageDescriptor, Option<ArtistView>)> {
        if self.position == 0 {
            return None;
        }
        self.position -= 1;
        self.places.get(self.position).cloned()
    }

    pub fn step(&mut self, delta: i32) -> Option<(PageDescriptor, Option<ArtistView>)> {
        let next = self.position as i32 + delta;
        if next < 0 || next as usize >= self.places.len() {
            return None;
        }
        self.position = next as usize;
        self.places.get(self.position).cloned()
    }

    pub fn current(&self) -> Option<&(PageDescriptor, Option<ArtistView>)> {
        self.places.get(self.position)
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;

    #[test]
    fn radio_descriptor_keeps_seed_kind() {
        let descriptor = PageDescriptor::radio("album", "a1");
        assert_eq!(descriptor.kind, PageKind::Radio);
        assert_eq!(descriptor.id, "a1");
        assert_eq!(descriptor.radio_seed_kind.as_deref(), Some("album"));
        assert_eq!(PageKind::Radio.label(), "Radio");
        assert_eq!(
            PageDescriptor::new(PageKind::Album, "x").radio_seed_kind,
            None
        );
    }

    #[test]
    fn page_selection_anchor_remaps_across_a_fold() {
        let mut page = PageState::new(PageDescriptor::new(PageKind::Album, "a"));
        page.rows = vec![test_row(); 20];
        page.sections = SectionIndex::new(
            20,
            vec![
                crate::model::Section {
                    label: "Disc 1".into(),
                    kind: crate::model::SectionKind::Disc,
                    data_start: 0,
                    count: 10,
                },
                crate::model::Section {
                    label: "Disc 2".into(),
                    kind: crate::model::SectionKind::Disc,
                    data_start: 10,
                    count: 10,
                },
            ],
        );
        page.select_display(13);
        page.list.selection.start(13);
        page.select_display(12);
        let focus = page.focused_slot().expect("cursor is a track");
        let anchor = page.selection_anchor_data().expect("active selection");
        assert!(page.sections.toggle_fold(0));
        page.restore_focused_slot(&focus);
        page.restore_selection_anchor(Some(anchor));
        page.select_display(page.list.cursor);
        assert_eq!(page.list.cursor, 2);
        assert_eq!(page.cursor_item(), Some(10));
        assert_eq!(page.list.selection.anchor(), Some(3));
    }

    fn test_row() -> Row {
        Row {
            item: crate::model::ItemMeta {
                id: "r".into(),
                title: String::new(),
                cover_url: String::new(),
                cover_remote: String::new(),
                album_id: String::new(),
            },
            track: String::new(),
            disc_number: None,
            kind: RowKind::Song,
            subtitle: String::new(),
            meta: String::new(),
            song_id: String::new(),
            starred: false,
            rating: 0,
        }
    }

    fn song_row(title: &str, disc: Option<i32>) -> Row {
        let mut row = test_row();
        row.item.title = title.into();
        row.item.id = title.into();
        row.song_id = title.into();
        row.disc_number = disc;
        row
    }

    fn album_page(rows: Vec<Row>) -> PageState {
        let mut page = PageState::new(PageDescriptor::new(PageKind::Album, "a"));
        let header = page.header.clone();
        page.install_payload(header, rows, None, Vec::new());
        page
    }

    fn headers(page: &PageState) -> Vec<String> {
        page.sections
            .iter()
            .map(|section| section.label.clone())
            .collect()
    }

    #[test]
    fn single_disc_albums_have_no_headers() {
        for disc in [None, Some(0), Some(1), Some(-2)] {
            let page = album_page((0..3).map(|i| song_row(&format!("s{i}"), disc)).collect());
            assert!(headers(&page).is_empty(), "disc {disc:?}");
            assert_eq!(page.display_len(), 3);
            assert_eq!(page.display_cursor(), 0);
            for display_index in 0..3 {
                assert_eq!(
                    page.display_slot(display_index),
                    Some(DisplaySlot::Item(display_index))
                );
            }
        }
    }

    #[test]
    fn multi_disc_albums_emit_a_header_before_each_run() {
        let page = album_page(vec![
            song_row("a", Some(1)),
            song_row("b", Some(1)),
            song_row("c", Some(2)),
            song_row("d", Some(2)),
        ]);
        assert_eq!(headers(&page), vec!["Disc 1", "Disc 2"]);
        assert_eq!(page.display_len(), 6);
        assert_eq!(page.sections.data_to_display(0), 1);
        assert_eq!(page.sections.data_to_display(3), 5);
        assert!(matches!(
            page.display_slot(0),
            Some(DisplaySlot::Header { .. })
        ));
        assert!(matches!(
            page.display_slot(3),
            Some(DisplaySlot::Header { .. })
        ));
    }

    #[test]
    fn sparse_discs_never_synthesize_missing_headers() {
        let page = album_page(vec![
            song_row("a", Some(1)),
            song_row("b", Some(3)),
            song_row("c", Some(3)),
        ]);
        assert_eq!(headers(&page), vec!["Disc 1", "Disc 3"]);
        assert_eq!(page.display_len(), 5);
    }

    #[test]
    fn disc_two_only_offline_album_shows_its_header() {
        let page = album_page(vec![song_row("a", Some(2)), song_row("b", Some(2))]);
        assert_eq!(headers(&page), vec!["Disc 2"]);
        assert_eq!(page.rows[0].title, "a");
    }

    #[test]
    fn untagged_tracks_join_disc_one_before_disc_two() {
        let page = album_page(vec![
            song_row("a", None),
            song_row("b", Some(1)),
            song_row("c", Some(2)),
        ]);
        assert_eq!(headers(&page), vec!["Disc 1", "Disc 2"]);
        assert_eq!(page.display_len(), 5);
        assert_eq!(page.sections.data_to_display(0), 1);
        assert_eq!(page.sections.data_to_display(1), 2);
        assert_eq!(page.sections.data_to_display(2), 4);
    }

    #[test]
    fn non_album_pages_never_emit_headers() {
        for kind in [PageKind::Artist, PageKind::Playlist, PageKind::Radio] {
            let mut page = PageState::new(PageDescriptor::new(kind, "p"));
            let header = page.header.clone();
            page.install_payload(
                header,
                vec![song_row("a", Some(1)), song_row("b", Some(2))],
                None,
                Vec::new(),
            );
            assert!(headers(&page).is_empty(), "{kind:?}");
            assert_eq!(page.display_len(), 2);
        }
    }

    #[test]
    fn empty_album_has_no_display_rows() {
        let page = album_page(Vec::new());
        assert_eq!(page.display_len(), 0);
        assert!(page.sections.iter().next().is_none());
        assert_eq!(page.sections.data_len(), 0);
    }

    #[test]
    fn display_scroll_target_is_the_display_cursor() {
        let mut page = album_page(vec![song_row("a", Some(1)), song_row("b", Some(2))]);
        assert_eq!(page.display_scroll_target(), 0);
        page.select(3);
        assert_eq!(page.display_cursor(), 3);
        assert_eq!(page.display_scroll_target(), 3);
    }

    #[test]
    fn visible_display_window_filters_headers_and_keeps_data_indices() {
        let page = album_page(vec![
            song_row("d1a", Some(1)),
            song_row("d1b", Some(1)),
            song_row("d2a", Some(2)),
            song_row("d2b", Some(2)),
        ]);
        // Marks and `/` both walk the display window and must land on tracks,
        // never on a separator, while keeping data indices intact.
        let mut data_rows = Vec::new();
        for display_index in 0..page.display_len() {
            if let Some(DisplaySlot::Item(data_index)) = page.display_slot(display_index) {
                data_rows.push(data_index);
            }
        }
        assert_eq!(data_rows, vec![0, 1, 2, 3]);
        assert!(matches!(
            page.display_slot(0),
            Some(DisplaySlot::Header { section, .. }) if section.label == "Disc 1"
        ));
        assert!(matches!(
            page.display_slot(3),
            Some(DisplaySlot::Header { section, .. }) if section.label == "Disc 2"
        ));
    }

    #[test]
    fn cursor_landing_uses_display_coordinates_but_keeps_data_index() {
        let mut page = album_page(vec![
            song_row("d1", Some(1)),
            song_row("d2a", Some(2)),
            song_row("d2b", Some(2)),
        ]);
        page.select(3);
        assert_eq!(page.list.cursor, 3, "cursor is a display index");
        assert_eq!(page.cursor_item(), Some(1));
        assert_eq!(page.rows[page.cursor_item().unwrap()].title, "d2a");
    }

    #[test]
    fn direct_rows_assignment_falls_back_to_identity_projection() {
        let mut page = PageState::new(PageDescriptor::new(PageKind::Album, "a"));
        page.rows = vec![song_row("a", Some(1)), song_row("b", Some(2))];
        assert_eq!(page.display_len(), 2);
        assert_eq!(page.display_slot(1), Some(DisplaySlot::Item(1)));
        page.select(1);
        assert_eq!(page.display_scroll_target(), 1);
        // A subsequent payload install repairs the projection.
        let header = page.header.clone();
        page.install_payload(header, page.rows.clone(), None, Vec::new());
        assert_eq!(page.display_len(), 4);
        assert_eq!(page.sections.data_to_display(1), 3);
    }

    #[test]
    fn view_sections_bridge_data_and_display_coordinates() {
        let mut view = ViewState::default();
        view.rows.install_count(1, 4);
        view.sections = SectionIndex::new(
            4,
            vec![
                crate::model::Section {
                    label: "A".into(),
                    kind: crate::model::SectionKind::Letter,
                    data_start: 0,
                    count: 2,
                },
                crate::model::Section {
                    label: "B".into(),
                    kind: crate::model::SectionKind::Letter,
                    data_start: 2,
                    count: 2,
                },
            ],
        );
        assert_eq!(view.display_len(), 6);
        assert_eq!(view.sections.data_to_display(2), 4);
        view.select_display(1);
        assert_eq!(view.display_cursor(), 1);
        assert_eq!(view.cursor_item(), Some(0));
        assert!(matches!(
            view.display_slot(3),
            Some(DisplaySlot::Header { section, .. }) if section.label == "B"
        ));
        assert_eq!(view.data_range_for_display(3, 5), Some((2, 3)));
    }

    #[test]
    fn folded_sections_keep_the_header_focusable() {
        let mut page = album_page(vec![
            song_row("d1a", Some(1)),
            song_row("d1b", Some(1)),
            song_row("d2a", Some(2)),
        ]);
        page.sections.toggle_fold(0);
        page.select_display(0);
        assert_eq!(page.display_len(), 3);
        assert!(matches!(
            page.cursor_slot(),
            Some(DisplaySlot::Header { folded: true, .. })
        ));
        assert_eq!(page.cursor_item(), None);
        assert_eq!(
            page.focused_slot(),
            Some(FocusedSlot::Header("Disc 1".into()))
        );
        // An item hidden by the fold maps back to its header.
        assert_eq!(page.sections.data_to_display(1), 0);
    }

    #[test]
    fn focused_slot_restore_unfolds_hidden_items() {
        let mut page = album_page(vec![
            song_row("d1", Some(1)),
            song_row("d2a", Some(2)),
            song_row("d2b", Some(2)),
        ]);
        page.sections.set_folded(1, true);
        page.restore_focused_slot(&FocusedSlot::Item(1));
        assert!(!page.sections.is_folded(1));
        assert_eq!(page.cursor_item(), Some(1));
        page.restore_focused_slot(&FocusedSlot::Header("Disc 2".into()));
        assert_eq!(page.cursor_item(), None);
        assert!(matches!(
            page.cursor_slot(),
            Some(DisplaySlot::Header { section, .. }) if section.label == "Disc 2"
        ));
    }

    #[test]
    fn view_apply_folds_clamps_the_display_cursor() {
        let mut view = ViewState::default();
        view.rows.install_count(1, 4);
        view.sections = SectionIndex::new(
            4,
            vec![
                crate::model::Section {
                    label: "A".into(),
                    kind: crate::model::SectionKind::Letter,
                    data_start: 0,
                    count: 2,
                },
                crate::model::Section {
                    label: "B".into(),
                    kind: crate::model::SectionKind::Letter,
                    data_start: 2,
                    count: 2,
                },
            ],
        );
        view.select_display(4);
        view.apply_folds(&std::collections::HashSet::from(["A".to_string()]));
        assert_eq!(view.display_len(), 4);
        assert_eq!(view.list.cursor, 3);
        assert_eq!(view.cursor_item(), Some(3));
        assert_eq!(view.focused_data_anchor(), Some(3));
    }

    #[test]
    fn view_cover_cache_follows_the_live_window_offset() {
        let mut view = ViewState::default();
        view.rows.install_count(1, 40);
        let band = view.rows.claim_band(10, 11, 0.0);
        assert!(
            view.rows
                .install_band(band, 10, vec![test_row(), test_row()])
        );
        view.rebuild_covers();
        assert_eq!(
            view.rows.bands()[0].covers.len(),
            2,
            "covers live on the band"
        );
        assert!(view.cover(9).is_none(), "before the live window");
        assert!(view.cover(12).is_none(), "past the live window");
        assert!(view.cover(10).is_none(), "no cover url resolves to none");
    }

    #[test]
    fn page_cover_cache_is_indexed_by_row() {
        let mut page = PageState::new(PageDescriptor::new(PageKind::Album, "a"));
        page.rows = vec![test_row(), test_row(), test_row()];
        page.rebuild_covers();
        assert_eq!(page.covers.len(), 3);
        assert!(page.cover(3).is_none());
    }

    fn remote_song_row(title: &str, remote: &str) -> Row {
        let mut row = song_row(title, None);
        row.item.cover_remote = remote.into();
        row
    }

    fn section(label: &str, data_start: usize, count: usize) -> Section {
        Section {
            label: label.to_string(),
            kind: crate::model::SectionKind::Year,
            data_start,
            count,
        }
    }

    fn artist_page(view: Option<ArtistView>) -> PageState {
        PageState::new_with_view(PageDescriptor::new(PageKind::Artist, "ar"), view)
    }

    #[test]
    fn artist_page_installs_backend_sections() {
        let mut page = artist_page(None);
        assert_eq!(
            page.artist_view,
            Some(ArtistView::default()),
            "an artist page always carries a view, defaulting to Albums/Year"
        );
        let header = page.header.clone();
        page.install_payload(
            header,
            vec![
                song_row("a", None),
                song_row("b", None),
                song_row("c", None),
            ],
            None,
            vec![section("2026", 0, 1), section("2025", 1, 2)],
        );
        assert_eq!(page.artist_view, Some(ArtistView::default()));
        assert_eq!(
            page.backend_sections,
            vec![section("2026", 0, 1), section("2025", 1, 2)]
        );
        assert_eq!(headers(&page), vec!["2026", "2025"]);
        assert_eq!(
            page.display_len(),
            5,
            "three rows plus the two backend headers"
        );
        assert!(matches!(
            page.display_slot(0),
            Some(DisplaySlot::Header { section, .. }) if section.label == "2026"
        ));
        assert_eq!(page.display_slot(1), Some(DisplaySlot::Item(0)));
        assert_eq!(page.sections.data_to_display(2), 4);
    }

    #[test]
    fn artist_sections_fold_and_clamp_the_cursor() {
        let mut page = artist_page(None);
        let header = page.header.clone();
        page.install_payload(
            header,
            vec![
                song_row("a", None),
                song_row("b", None),
                song_row("c", None),
            ],
            None,
            vec![section("2026", 0, 1), section("2025", 1, 2)],
        );
        page.select_display(4);
        assert_eq!(page.cursor_item(), Some(2));
        page.apply_folds(&std::collections::HashSet::from(["2026".to_string()]));
        assert_eq!(page.display_len(), 4);
        assert_eq!(page.cursor_item(), Some(2), "the cursor keeps its data row");
        page.apply_folds(&std::collections::HashSet::new());
        assert_eq!(page.display_len(), 5);
    }

    #[test]
    fn repeated_artist_payload_keeps_the_projection_and_covers() {
        let mut page = artist_page(Some(ArtistView::new(ArtistScope::Albums, 1)));
        let header = page.header.clone();
        let rows = vec![
            remote_song_row("one", "https://img/one"),
            remote_song_row("two", "https://img/two"),
        ];
        let spans = vec![section("#", 0, 2)];
        let view = page.artist_view;
        page.install_payload(header.clone(), rows.clone(), view, spans.clone());
        let first = page.covers[0].as_ref().expect("remote cover").clone();
        assert_eq!(headers(&page), vec!["#"]);
        page.install_payload(header, rows, view, spans);
        assert_eq!(headers(&page), vec!["#"]);
        assert!(
            std::sync::Arc::ptr_eq(&first, page.covers[0].as_ref().expect("remote cover")),
            "a repeated payload reuses the decoded cover"
        );
    }

    #[test]
    fn single_album_order_change_rebuilds_sections_with_unchanged_rows() {
        // The 1-album artist: `Year` and `Name` ship the same single row, but
        // different header spans. The old guard returned early on equal rows
        // and left the `Year` header over a `Name` ordering.
        let mut page = artist_page(Some(ArtistView::default()));
        let header = page.header.clone();
        let rows = vec![song_row("only", None)];
        page.install_payload(
            header.clone(),
            rows.clone(),
            Some(ArtistView::default()),
            vec![Section {
                label: "2026".into(),
                kind: crate::model::SectionKind::Year,
                data_start: 0,
                count: 1,
            }],
        );
        assert_eq!(headers(&page), vec!["2026"]);
        let named = ArtistView::new(ArtistScope::Albums, 1);
        page.install_payload(
            header,
            rows,
            Some(named),
            vec![Section {
                label: "#".into(),
                kind: crate::model::SectionKind::Letter,
                data_start: 0,
                count: 1,
            }],
        );
        assert_eq!(
            page.artist_view,
            Some(named),
            "the page adopts the new view"
        );
        assert_eq!(headers(&page), vec!["#"], "the projection rebuilt");
        assert_eq!(page.display_len(), 2);
    }

    #[test]
    fn non_artist_payloads_ignore_spans_and_synthesize_disc_sections() {
        let mut page = PageState::new(PageDescriptor::new(PageKind::Album, "a"));
        let header = page.header.clone();
        page.install_payload(
            header,
            vec![song_row("a", Some(1)), song_row("b", Some(2))],
            Some(ArtistView::new(ArtistScope::Songs, 2)),
            vec![section("Album", 0, 2)],
        );
        assert_eq!(page.artist_view, None, "non-artist pages never keep a view");
        assert_eq!(
            page.backend_sections.len(),
            1,
            "the payload is stored verbatim, but never published as sections"
        );
        assert_eq!(headers(&page), vec!["Disc 1", "Disc 2"]);
        assert_eq!(page.display_len(), 4);
    }

    #[test]
    fn malformed_artist_spans_fall_back_to_identity() {
        for spans in [
            vec![section("A", 1, 2)],
            vec![section("A", 0, 2), section("B", 3, 2)],
            vec![section("A", 0, 1), section("B", 1, 1)],
            vec![section("A", 0, 0)],
        ] {
            let mut page = artist_page(None);
            let header = page.header.clone();
            let view = page.artist_view;
            page.install_payload(
                header,
                vec![
                    song_row("a", None),
                    song_row("b", None),
                    song_row("c", None),
                ],
                view,
                spans.clone(),
            );
            assert!(
                headers(&page).is_empty(),
                "unpartitioned spans {spans:?} must degrade to the identity"
            );
            assert_eq!(page.display_len(), 3);
            assert_eq!(page.display_slot(1), Some(DisplaySlot::Item(1)));
        }
    }

    #[test]
    fn empty_backend_spans_keep_artist_rows_identity() {
        let mut page = artist_page(None);
        let header = page.header.clone();
        let view = page.artist_view;
        page.install_payload(header, vec![song_row("a", None)], view, Vec::new());
        assert!(headers(&page).is_empty());
        assert_eq!(page.display_len(), 1);
    }

    #[test]
    fn home_clear_prevents_stale_back_targets() {
        let a = PageDescriptor::new(PageKind::Album, "a");
        let b = PageDescriptor::new(PageKind::Album, "b");
        let mut travel = Travel::default();
        travel.open(a, None);
        // Back from A reaches Home (no entry); the app then clears the log.
        assert!(travel.back().is_none());
        travel.clear();
        travel.open(b, None);
        // Back from B must reach Home, not the previous session's A.
        assert!(travel.back().is_none());
        assert_eq!(travel.places.len(), 1);
    }

    #[test]
    fn travel_log_back_and_forward() {
        let mut travel = Travel::default();
        travel.open(PageDescriptor::new(PageKind::Album, "a"), None);
        travel.open(PageDescriptor::new(PageKind::Artist, "b"), None);
        assert_eq!(travel.back().unwrap().0.id, "a");
        assert_eq!(travel.step(1).unwrap().0.id, "b");
        assert!(travel.step(1).is_none());
    }

    #[test]
    fn travel_skips_a_duplicate_consecutive_page() {
        let mut travel = Travel::default();
        let album = PageDescriptor::new(PageKind::Album, "same");
        travel.open(album.clone(), None);
        travel.open(album, None);
        assert_eq!(travel.places.len(), 1);
        assert!(travel.back().is_none());
    }

    #[test]
    fn travel_truncates_forward_history_on_open() {
        let mut travel = Travel::default();
        for id in ["a", "b", "c"] {
            travel.open(PageDescriptor::new(PageKind::Album, id), None);
        }
        travel.back();
        travel.open(PageDescriptor::new(PageKind::Album, "d"), None);
        assert_eq!(travel.places.len(), 3);
        assert_eq!(travel.current().unwrap().0.id, "d");
    }

    #[test]
    fn travel_restores_the_exact_artist_view() {
        let artist = PageDescriptor::new(PageKind::Artist, "ar");
        let albums = PageState::new(artist.clone()).artist_view;
        let songs = Some(ArtistView::new(ArtistScope::Songs, 2));
        assert_eq!(albums, Some(ArtistView::default()));
        let mut travel = Travel::default();
        travel.open(artist.clone(), albums);
        travel.open(PageDescriptor::new(PageKind::Album, "x"), None);
        travel.open(artist.clone(), songs);
        let (descriptor, view) = travel.back().unwrap();
        assert_eq!(descriptor, PageDescriptor::new(PageKind::Album, "x"));
        assert_eq!(view, None, "album pages never carry an artist view");
        let (descriptor, view) = travel.back().unwrap();
        assert_eq!(descriptor, artist);
        assert_eq!(view, albums, "the first artist visit restores Albums/Year");
        assert_eq!(travel.step(1).unwrap().1, None);
        let (_, view) = travel.step(1).unwrap();
        assert_eq!(
            view, songs,
            "the second artist visit restores Songs/Year (order 2)"
        );
    }

    #[test]
    fn travel_update_current_view_rewrites_the_current_place() {
        let artist = PageDescriptor::new(PageKind::Artist, "ar");
        let albums = Some(ArtistView::default());
        let songs = Some(ArtistView::new(ArtistScope::Songs, 0));
        let mut travel = Travel::default();
        travel.open(artist.clone(), albums);
        travel.update_current_view(&artist, songs);
        assert_eq!(
            travel.current().map(|(_, view)| *view),
            Some(songs),
            "the current place remembers the switched view"
        );
        // A descriptor that does not name the current place never rewrites it.
        travel.update_current_view(&PageDescriptor::new(PageKind::Artist, "other"), albums);
        assert_eq!(travel.current().map(|(_, view)| *view), Some(songs));
        // The switched view is what travel away-and-back restores.
        travel.open(PageDescriptor::new(PageKind::Album, "x"), None);
        assert_eq!(travel.back().unwrap().1, songs, "`[ b` restores Songs");
        assert_eq!(travel.step(1).unwrap().1, None);
        assert_eq!(travel.back().unwrap().1, songs);
    }

    #[test]
    fn travel_update_current_view_without_a_place_is_a_noop() {
        let mut travel = Travel::default();
        travel.update_current_view(
            &PageDescriptor::new(PageKind::Artist, "ar"),
            Some(ArtistView::new(ArtistScope::Songs, 0)),
        );
        assert!(travel.current().is_none());
        assert!(travel.places.is_empty());
    }

    #[test]
    fn travel_dedupes_on_the_descriptor_view_pair() {
        let artist = PageDescriptor::new(PageKind::Artist, "ar");
        let mut travel = Travel::default();
        let albums = Some(ArtistView::default());
        travel.open(artist.clone(), albums);
        // Re-opening the same artist page at the same view is the same place...
        travel.open(artist.clone(), albums);
        assert_eq!(travel.places.len(), 1);
        // ...but switching its sub-scope is a distinct place.
        travel.open(artist, Some(ArtistView::new(ArtistScope::Songs, 0)));
        assert_eq!(travel.places.len(), 2);
        assert!(travel.back().is_some());
    }
}

#[cfg(test)]
mod page_kind_tests {
    use super::*;

    #[test]
    fn page_select_clamps() {
        let mut page = PageState::new(PageDescriptor::new(PageKind::Album, "a"));
        page.select(4);
        assert_eq!(page.list.cursor, 0);
        page.rows = vec![Row {
            item: crate::model::ItemMeta {
                id: "s".into(),
                title: "S".into(),
                cover_url: String::new(),
                cover_remote: String::new(),
                album_id: "a".into(),
            },
            track: String::new(),
            disc_number: None,
            kind: RowKind::Song,
            subtitle: String::new(),
            meta: String::new(),
            song_id: "s".into(),
            starred: false,
            rating: 0,
        }];
        page.select(9);
        assert_eq!(page.list.cursor, 0);
    }
}

/// Visual selection over the live virtual window. The cursor is owned by the
/// view; this remembers only the anchor. A whole-section range whose rows sit
/// outside the window is resolved by the core through
/// `Bridge::quick_selection_range` (AltArm Segment 4), so the anchor plus the
/// live section projection are enough to act on every row.
#[derive(Debug, Clone, Copy, Default)]
pub struct Selection {
    anchor: Option<usize>,
}

impl Selection {
    pub fn active(&self) -> bool {
        self.anchor.is_some()
    }

    pub fn anchor(&self) -> Option<usize> {
        self.anchor
    }

    /// Re-project the range start after the display projection changed (a fold
    /// toggle or a section reload). `None` clears the range.
    pub fn set_anchor(&mut self, anchor: Option<usize>) {
        self.anchor = anchor;
    }

    pub fn start(&mut self, cursor: usize) {
        if self.anchor.is_none() {
            self.anchor = Some(cursor);
        }
    }

    pub fn clear(&mut self) {
        self.anchor = None;
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
    }

    pub fn contains(&self, cursor: usize, index: usize) -> bool {
        let Some(anchor) = self.anchor else {
            return false;
        };
        let lo = anchor.min(cursor);
        let hi = anchor.max(cursor);
        index >= lo && index <= hi
    }

    pub fn count(&self, cursor: usize) -> usize {
        self.anchor
            .map(|anchor| anchor.abs_diff(cursor) + 1)
            .unwrap_or(0)
    }

    /// The inclusive indices this selection covers, ascending. `row_only`
    /// and an inactive selection both mean just the cursor row.
    /// Shift an active range anchor (a block move keeps the range selected).
    pub fn shift(&mut self, delta: i32) {
        let Some(anchor) = self.anchor else {
            return;
        };
        let next = anchor as i64 + i64::from(delta);
        if next >= 0 {
            self.anchor = Some(next as usize);
        }
    }

    pub fn indices(&self, cursor: usize, row_only: bool) -> Vec<usize> {
        let Some(anchor) = self.anchor else {
            return vec![cursor];
        };
        if row_only {
            return vec![cursor];
        }
        let lo = anchor.min(cursor);
        let hi = anchor.max(cursor);
        (lo..=hi).collect()
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    #[test]
    fn selection_indices_are_ascending_and_row_only_short_circuits() {
        let mut selection = Selection::default();
        assert_eq!(selection.indices(7, false), vec![7]);
        selection.start(5);
        assert_eq!(selection.indices(8, false), vec![5, 6, 7, 8]);
        assert_eq!(selection.indices(2, false), vec![2, 3, 4, 5]);
        assert_eq!(selection.indices(8, true), vec![8]);
        selection.clear();
        assert_eq!(selection.indices(3, false), vec![3]);
    }

    #[test]
    fn shifting_keeps_a_block_selection_in_sync() {
        let mut selection = Selection::default();
        selection.start(3);
        selection.shift(-1);
        assert_eq!(selection.anchor(), Some(2));
        selection.shift(1);
        assert_eq!(selection.anchor(), Some(3));
        selection.clear();
        selection.shift(1);
        assert!(!selection.active());
    }

    #[test]
    fn visual_range_tracks_both_cursor_directions() {
        let mut selection = Selection::default();
        selection.start(5);
        assert!(selection.contains(8, 6));
        assert!(selection.contains(8, 8));
        assert!(!selection.contains(8, 9));
        assert!(selection.contains(2, 3));
        assert_eq!(selection.count(8), 4);
        selection.clear();
        assert!(!selection.active());
    }
}
