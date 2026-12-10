// Musika — GPUUI shell/list state (M1 first slice).

use std::sync::Arc;

use super::scroll_modal;
use super::sections::{DisplaySlot, SectionIndex};
use crate::model::Section;
use crate::ui::widgets::media::{CoverSource, cover_sources};

pub use crate::model::{PageDescriptor, PageHeader, PageKind, Row, RowKind, Scope};

pub use crate::model::SEARCH_VISIBLE_ROWS;

/// The legacy UI `RowWindow` contract: a count plus only the rows inside the live
/// window. The UI never materializes the whole library.
#[derive(Debug, Clone, Default)]
pub struct RowWindow {
    pub generation: u64,
    pub count: usize,
    pub live_start: usize,
    pub live: Vec<Row>,
    /// The absolute range of the latest request, used to dedupe band changes.
    pub requested: Option<(usize, usize)>,
}

impl RowWindow {
    pub fn full(rows: Vec<Row>) -> Self {
        Self {
            generation: 0,
            count: rows.len(),
            live_start: 0,
            live: rows,
            requested: None,
        }
    }

    pub fn clear(&mut self) {
        self.generation = 0;
        self.count = 0;
        self.live_start = 0;
        self.live.clear();
        self.requested = None;
    }

    pub fn install_count(&mut self, generation: u64, count: usize) {
        if generation != self.generation {
            self.live.clear();
            self.live_start = 0;
            self.requested = None;
        }
        self.generation = generation;
        self.count = count;
    }

    pub fn install_window(&mut self, start: usize, rows: Vec<Row>) {
        self.live_start = start;
        self.live = rows;
    }

    pub fn row(&self, index: usize) -> Option<&Row> {
        if index < self.live_start {
            return None;
        }
        self.live.get(index - self.live_start)
    }

    pub fn covers(&self, start: usize, end: usize) -> bool {
        match self.requested {
            Some((lo, hi)) => lo <= start && end <= hi,
            None => false,
        }
    }

    pub fn set_requested(&mut self, start: usize, end: usize) {
        self.requested = Some((start, end));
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
    scroll: &mut scroll_modal::ScrollModal,
    count: usize,
    target: usize,
    animated: bool,
    now: f64,
) {
    scroll.start(count, target, animated, now);
}

/// Land the scroll modal on a display target and clamp the shared cursor to
/// the data length. Returns the landed data cursor; the display target is
/// computed by the caller from its [`SectionIndex`].
pub fn land_rows(
    list: &mut ListState,
    scroll: &mut scroll_modal::ScrollModal,
    data_len: usize,
    display_len: usize,
    display_target: usize,
    index: usize,
) -> usize {
    list.select(index, data_len);
    _ = scroll.land(display_len, display_target);
    list.cursor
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
    /// Resolved cover per live row (offset by `rows.live_start`), built when a
    /// window/payload is installed instead of per frame.
    pub covers: Vec<Option<Arc<CoverSource>>>,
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
            covers: Vec::new(),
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
        self.covers.clear();
        self.loading = true;
        self.error = None;
    }

    /// Resolve the live row covers once, when the row window lands.
    pub fn rebuild_covers(&mut self) {
        self.covers = cover_sources(
            self.rows
                .live
                .iter()
                .map(|row| (row.cover_url.as_str(), row.cover_remote.as_str())),
        );
    }

    /// Cover for an absolute row index; `None` outside the live window.
    pub fn cover(&self, index: usize) -> Option<&Arc<CoverSource>> {
        let offset = index.checked_sub(self.rows.live_start)?;
        self.covers.get(offset).and_then(|cover| cover.as_ref())
    }

    pub fn select(&mut self, index: usize) {
        self.list.select(index, self.rows.len());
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
            self.rows.count
        }
    }

    /// Painted row at a display index.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by the library header segment")
    )]
    pub fn display_slot(&self, display_idx: usize) -> Option<DisplaySlot<'_>> {
        if self.display_projection_current() {
            self.sections.display_to_slot(display_idx)
        } else {
            (display_idx < self.rows.count).then_some(DisplaySlot::Item(display_idx))
        }
    }

    /// Display index of a data row.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by the library header segment")
    )]
    pub fn display_index_for_row(&self, data_idx: usize) -> usize {
        if self.display_projection_current() {
            self.sections.data_to_display(data_idx)
        } else {
            data_idx
        }
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by the library header segment")
    )]
    pub fn display_cursor(&self) -> usize {
        self.display_index_for_row(self.list.cursor)
    }

    /// Display scroll target for a data cursor.
    pub fn display_scroll_target_for(&self, cursor: usize) -> usize {
        if self.display_projection_current() {
            self.sections.display_scroll_target(cursor)
        } else {
            cursor
        }
    }

    pub fn display_scroll_target(&self) -> usize {
        self.display_scroll_target_for(self.list.cursor)
    }

    /// Data range covered by a painted display window.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by the library windowing segment")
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
        page.install_payload(header(), rows.clone());
        let first = page.covers[0].as_ref().expect("remote cover").clone();
        page.install_payload(header(), rows);
        let second = page.covers[0].as_ref().expect("remote cover").clone();
        assert!(std::sync::Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn page_payload_reuses_untouched_rows_and_rebuilds_changed_ones() {
        let mut page = PageState::new(PageDescriptor::new(PageKind::Playlist, "p1".to_string()));
        let rows = vec![row("one", "https://img/one")];
        page.install_payload(header(), rows);
        let first = page.covers[0].as_ref().expect("remote cover").clone();
        let rows = vec![row("one", "https://img/one"), row("two", "https://img/two")];
        page.install_payload(header(), rows);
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
    fn row_window_only_exposes_loaded_rows() {
        let mut window = RowWindow::default();
        window.install_count(7, 50);
        assert_eq!(window.len(), 50);
        assert!(window.row(0).is_none());
        window.install_window(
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
        );
        assert!(window.row(9).is_none());
        assert_eq!(window.row(10).map(|row| row.id.as_str()), Some("ten"));
        assert!(window.row(11).is_none());
        assert!(!window.covers(0, 10));
        window.set_requested(0, 30);
        assert!(window.covers(0, 10));
        window.install_count(8, 4);
        assert_eq!(window.len(), 4);
        assert!(window.row(10).is_none());
    }
}

/// The effective disc a row belongs to: an untagged/zero disc is Disc 1.
fn effective_disc(row: &Row) -> i32 {
    row.disc_number.filter(|&disc| disc > 0).unwrap_or(1)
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
        let disc = effective_disc(row);
        distinct.insert(disc);
        max_disc = max_disc.max(disc);
    }
    if distinct.len() <= 1 && max_disc <= 1 {
        return Vec::new();
    }
    let mut sections: Vec<Section> = Vec::new();
    let mut current_disc = None;
    for (index, row) in rows.iter().enumerate() {
        let disc = effective_disc(row);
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

#[derive(Debug, Clone)]
pub struct PageState {
    pub descriptor: PageDescriptor,
    pub header: PageHeader,
    pub rows: Vec<Row>,
    /// Section projection painted by `uniform_list` (possibly with `Disc N`
    /// separators); `list.cursor` never indexes this projection.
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

impl PageState {
    pub fn new(descriptor: PageDescriptor) -> Self {
        Self {
            descriptor,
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
            sections: SectionIndex::default(),
            list: ListState::default(),
            loading: true,
            error: None,
            container_cached: false,
            container_downloading: false,
            covers: Vec::new(),
        }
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
    pub fn install_payload(&mut self, header: crate::model::PageHeader, rows: Vec<Row>) {
        if self.header != header {
            self.header = header;
        }
        if self.rows == rows {
            // A repeated payload can still arrive after a direct `rows`
            // assignment in tests/staging; rebuild when the projection no
            // longer matches the data.
            if self.sections.data_len() != self.rows.len() {
                self.rebuild_sections();
            }
            return;
        }
        let mut reused: std::collections::HashMap<(String, String), std::sync::Arc<CoverSource>> =
            std::collections::HashMap::new();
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
        self.rebuild_sections();
    }

    /// Rebuild the section projection from `rows` and the page kind.
    fn rebuild_sections(&mut self) {
        let sections = build_album_sections(self.descriptor.kind, &self.rows);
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

    /// Display index of a track data index.
    pub fn display_index_for_row(&self, data_idx: usize) -> usize {
        if self.display_projection_current() {
            self.sections.data_to_display(data_idx)
        } else {
            data_idx
        }
    }

    /// Display index of the cursor row.
    pub fn display_cursor(&self) -> usize {
        self.display_index_for_row(self.list.cursor)
    }

    /// Scroll target for a data cursor. At the head of a page whose first
    /// painted row is a disc header, target the header itself so `Disc 1`
    /// stays visible on first open and after `g g`.
    pub fn display_scroll_target_for(&self, cursor: usize) -> usize {
        if self.display_projection_current() {
            self.sections.display_scroll_target(cursor)
        } else {
            cursor
        }
    }

    pub fn display_scroll_target(&self) -> usize {
        self.display_scroll_target_for(self.list.cursor)
    }

    pub fn cover(&self, index: usize) -> Option<&Arc<CoverSource>> {
        self.covers.get(index).and_then(|cover| cover.as_ref())
    }

    pub fn select(&mut self, index: usize) {
        self.list.select(index, self.rows.len());
    }
}

/// Travel log: the legacy UI shell keeps the last 32 places. M1 keeps descriptors
/// (page content is reloaded on travel instead of cached).
#[derive(Default)]
pub struct Travel {
    pub places: Vec<PageDescriptor>,
    pub position: usize,
}

impl Travel {
    pub fn open(&mut self, descriptor: PageDescriptor) {
        if self.current() == Some(&descriptor) {
            return;
        }
        self.places.truncate(self.position.saturating_add(1));
        self.places.push(descriptor);
        if self.places.len() > 32 {
            self.places.remove(0);
        }
        self.position = self.places.len().saturating_sub(1);
    }

    /// Ends the travel session (arriving at Home starts a fresh one).
    pub fn clear(&mut self) {
        self.places.clear();
        self.position = 0;
    }

    pub fn back(&mut self) -> Option<PageDescriptor> {
        if self.position == 0 {
            return None;
        }
        self.position -= 1;
        self.places.get(self.position).cloned()
    }

    pub fn step(&mut self, delta: i32) -> Option<PageDescriptor> {
        let next = self.position as i32 + delta;
        if next < 0 || next as usize >= self.places.len() {
            return None;
        }
        self.position = next as usize;
        self.places.get(self.position).cloned()
    }

    pub fn current(&self) -> Option<&PageDescriptor> {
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
        page.install_payload(header, rows);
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
        assert_eq!(page.display_index_for_row(0), 1);
        assert_eq!(page.display_index_for_row(3), 5);
        assert_eq!(
            page.display_slot(0)
                .map(|slot| matches!(slot, DisplaySlot::Header(_))),
            Some(true)
        );
        assert_eq!(
            page.display_slot(3)
                .map(|slot| matches!(slot, DisplaySlot::Header(_))),
            Some(true)
        );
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
        assert_eq!(page.display_index_for_row(0), 1);
        assert_eq!(page.display_index_for_row(1), 2);
        assert_eq!(page.display_index_for_row(2), 4);
    }

    #[test]
    fn non_album_pages_never_emit_headers() {
        for kind in [PageKind::Artist, PageKind::Playlist, PageKind::Radio] {
            let mut page = PageState::new(PageDescriptor::new(kind, "p"));
            let header = page.header.clone();
            page.install_payload(header, vec![song_row("a", Some(1)), song_row("b", Some(2))]);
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
    fn display_scroll_target_keeps_a_leading_disc_header_visible() {
        let mut page = album_page(vec![song_row("a", Some(1)), song_row("b", Some(2))]);
        assert_eq!(page.display_scroll_target(), 0);
        page.select(1);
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
            Some(DisplaySlot::Header(section)) if section.label == "Disc 1"
        ));
        assert!(matches!(
            page.display_slot(3),
            Some(DisplaySlot::Header(section)) if section.label == "Disc 2"
        ));
    }

    #[test]
    fn cursor_landing_uses_display_coordinates_but_keeps_data_index() {
        let mut page = album_page(vec![
            song_row("d1", Some(1)),
            song_row("d2a", Some(2)),
            song_row("d2b", Some(2)),
        ]);
        page.select(1);
        assert_eq!(page.list.cursor, 1, "cursor stays a data index");
        assert_eq!(
            page.display_cursor(),
            3,
            "display index accounts for headers"
        );
        assert_eq!(page.rows[page.list.cursor].title, "d2a");
    }

    #[test]
    fn direct_rows_assignment_falls_back_to_identity_projection() {
        let mut page = PageState::new(PageDescriptor::new(PageKind::Album, "a"));
        page.rows = vec![song_row("a", Some(1)), song_row("b", Some(2))];
        assert_eq!(page.display_len(), 2);
        assert_eq!(page.display_slot(1), Some(DisplaySlot::Item(1)));
        assert_eq!(page.display_index_for_row(1), 1);
        page.select(1);
        assert_eq!(page.display_scroll_target(), 1);
        // A subsequent payload install repairs the projection.
        let header = page.header.clone();
        page.install_payload(header, page.rows.clone());
        assert_eq!(page.display_len(), 4);
        assert_eq!(page.display_index_for_row(1), 3);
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
        assert_eq!(view.display_index_for_row(2), 4);
        assert_eq!(view.display_cursor(), 1);
        assert!(matches!(
            view.display_slot(3),
            Some(DisplaySlot::Header(section)) if section.label == "B"
        ));
        assert_eq!(view.display_scroll_target_for(0), 0);
        assert_eq!(view.display_scroll_target_for(2), 4);
        assert_eq!(view.data_range_for_display(3, 5), Some((2, 3)));
    }

    #[test]
    fn view_cover_cache_follows_the_live_window_offset() {
        let mut view = ViewState::default();
        view.rows.install_window(10, vec![test_row(), test_row()]);
        view.rebuild_covers();
        assert_eq!(view.covers.len(), 2);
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

    #[test]
    fn home_clear_prevents_stale_back_targets() {
        let a = PageDescriptor::new(PageKind::Album, "a");
        let b = PageDescriptor::new(PageKind::Album, "b");
        let mut travel = Travel::default();
        travel.open(a);
        // Back from A reaches Home (no entry); the app then clears the log.
        assert!(travel.back().is_none());
        travel.clear();
        travel.open(b);
        // Back from B must reach Home, not the previous session's A.
        assert!(travel.back().is_none());
        assert_eq!(travel.places.len(), 1);
    }

    #[test]
    fn travel_log_back_and_forward() {
        let mut travel = Travel::default();
        travel.open(PageDescriptor::new(PageKind::Album, "a"));
        travel.open(PageDescriptor::new(PageKind::Artist, "b"));
        assert_eq!(travel.back().unwrap().id, "a");
        assert_eq!(travel.step(1).unwrap().id, "b");
        assert!(travel.step(1).is_none());
    }

    #[test]
    fn travel_skips_a_duplicate_consecutive_page() {
        let mut travel = Travel::default();
        let album = PageDescriptor::new(PageKind::Album, "same");
        travel.open(album.clone());
        travel.open(album);
        assert_eq!(travel.places.len(), 1);
        assert!(travel.back().is_none());
    }

    #[test]
    fn travel_truncates_forward_history_on_open() {
        let mut travel = Travel::default();
        for id in ["a", "b", "c"] {
            travel.open(PageDescriptor::new(PageKind::Album, id));
        }
        travel.back();
        travel.open(PageDescriptor::new(PageKind::Album, "d"));
        assert_eq!(travel.places.len(), 3);
        assert_eq!(travel.current().unwrap().id, "d");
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
/// view; this remembers only the anchor. (G2: range ids outside the window come
/// from a backend query in G2's next slice.)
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
