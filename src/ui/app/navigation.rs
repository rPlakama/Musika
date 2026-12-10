//! List/page/queue navigation, windowing, scroll follow and cover preload.

use super::super::*;

impl AppRoot {
    pub(in crate::ui) fn reload(&mut self) {
        if let Some(covers) = COVERS.get()
            && let Ok(mut covers) = covers.lock()
        {
            covers.clear();
        }
        self.view.loading = true;
        self.view.rows.clear();
        self.view.sections = SectionIndex::default();
        self.view.covers.clear();
        self.warm.clear();
        self.preloaded = false;
        self.marks.signature = None;
        // The core owns the generation counter; it arrives with the events.
        self.generation = 0;
        self.bridge.load_library(self.view.scope, self.view.order);
    }

    pub(in crate::ui) fn follow_library(&mut self, animated: bool) {
        self.clock.tick();
        state::follow_rows(
            &mut self.library_scroll,
            self.view.display_len(),
            self.view.display_scroll_target(),
            animated,
            self.clock.now,
        );
    }

    pub(in crate::ui) fn follow_page(&mut self, animated: bool) {
        self.status_focus = None;
        self.clock.tick();
        let Some(page) = self.page.as_ref() else {
            return;
        };
        let count = page.display_len();
        let target = page.display_scroll_target();
        state::follow_rows(
            &mut self.page_scroll_modal,
            count,
            target,
            animated,
            self.clock.now,
        );
    }

    pub(in crate::ui) fn follow_search(&mut self, _animated: bool) {
        let Some(search) = self.search.as_ref() else {
            return;
        };
        let scope = search.scope;
        let count = search.scope_count(scope);
        let cursor = search.cursor();
        self.clock.tick();
        // Search navigation is keyboard-repeat heavy: snap the viewport to
        // the cursor so it can never lag behind and lose the active row.
        self.search_scroll
            .start(count, cursor, false, self.clock.now);
    }

    pub(in crate::ui) fn follow_queue(&mut self, animated: bool) {
        self.status_focus = None;
        self.clock.tick();
        let sections = SectionIndex::queue(self.player.len(), self.player.index());
        state::follow_rows(
            &mut self.queue_scroll_modal,
            sections.display_len(),
            sections.display_scroll_target(self.queue_list.cursor),
            animated,
            self.clock.now,
        );
    }

    /// Re-centre the active list after a window resize. The list surfaces
    /// normally only run this when a keyboard/scroll action happens; a
    /// resize changes the viewport under the cursor without any such action.
    pub(in crate::ui) fn recenter_after_resize(&mut self) {
        if self.search_open && self.search.is_some() {
            self.follow_search(false);
        }
        if self.queue_open {
            self.follow_queue(false);
        }
        if self.page.is_some() {
            self.follow_page(false);
        } else {
            self.follow_library(false);
        }
    }

    pub(in crate::ui) fn land_library(&mut self, index: usize) {
        self.status_focus = None;
        self.reset_row_scales();
        let data_len = self.view.rows.count;
        let display_len = self.view.display_len();
        let target = self.view.display_scroll_target_for(index);
        state::land_rows(
            &mut self.view.list,
            &mut self.library_scroll,
            data_len,
            display_len,
            target,
            index,
        );
        self.view.rows.requested = None;
        self.ensure_library_window();
        self.remember_current();
    }

    pub(in crate::ui) fn land_page(&mut self, index: usize) {
        self.status_focus = None;
        self.reset_row_scales();
        let Some(page) = self.page.as_mut() else {
            return;
        };
        // `index` is a data index; only the scroll surface uses the display
        // projection. Never call `land_rows` with a display index here — it
        // would overwrite `page.list.cursor` with a coordinate that can point
        // at a disc header.
        let data_len = page.rows.len();
        let display_len = page.display_len();
        let target = page.display_scroll_target_for(index);
        state::land_rows(
            &mut page.list,
            &mut self.page_scroll_modal,
            data_len,
            display_len,
            target,
            index,
        );
        self.hovered_page = None;
    }

    pub(in crate::ui) fn land_queue(&mut self, index: usize) {
        self.status_focus = None;
        self.reset_row_scales();
        let data_len = self.player.len();
        let sections = SectionIndex::queue(data_len, self.player.index());
        let target = sections.display_scroll_target(index);
        state::land_rows(
            &mut self.queue_list,
            &mut self.queue_scroll_modal,
            data_len,
            sections.display_len(),
            target,
            index,
        );
    }

    pub(in crate::ui) fn ensure_library_window(&mut self) {
        if self.page.is_some() {
            return;
        }
        let (top, measured) = {
            let state = self.library_scroll.handle.0.borrow();
            let top = state.base_handle.logical_scroll_top().0;
            let height = f32::from(state.base_handle.bounds().size.height);
            (top, (height > 0.0).then_some(height))
        };
        // Short lists and warm hits must still adapt their row height; only
        // the window request below needs a real generation/count.
        if let Some(viewport) = measured {
            self.ensure_library_metrics(viewport);
        }
        if self.view.scope == Scope::Playlists {
            return;
        }
        let count = self.view.rows.count;
        if count == 0 || self.view.rows.generation == 0 {
            return;
        }
        let display_len = self.view.display_len();
        let viewport = measured.unwrap_or(600.0);
        let row_h = self.library_scroll.row_h;
        let visible = ((viewport / row_h).ceil() as usize).max(1);
        let overscan = 10;
        let cursor = self.view.list.cursor.min(count - 1);
        let display_first = top.saturating_sub(overscan);
        let display_last = (top + visible + overscan).min(display_len.saturating_sub(1));
        let (mut first, mut last) = self
            .view
            .data_range_for_display(display_first, display_last)
            .unwrap_or((cursor, cursor));
        first = first.min(cursor);
        last = last.max(cursor);
        let start = first.saturating_sub(20);
        let end = (last + 20).min(count - 1);
        if self.view.rows.covers(start, end) {
            return;
        }
        self.view.rows.set_requested(start, end);
        if self.trace {
            crate::debug_log!(
                "GPUI trace: row window {}..{} cursor {} count {} row_h {:.1}",
                start,
                end,
                self.view.list.cursor,
                count,
                row_h
            );
        }
        self.bridge.request_library_window(
            self.view.rows.generation,
            self.view.scope,
            self.view.order,
            start,
            end - start + 1,
        );
    }

    fn ensure_library_metrics(&mut self, viewport: f32) {
        if self
            .library_scroll
            .ensure_metrics_for_rows(viewport, self.view.display_len())
        {
            self.view.rows.requested = None;
            self.follow_library(false);
        }
    }

    pub(in crate::ui) fn ensure_queue_metrics(&mut self) {
        let measured = {
            let height = f32::from(
                self.queue_scroll_modal
                    .handle
                    .0
                    .borrow()
                    .base_handle
                    .bounds()
                    .size
                    .height,
            );
            (height > 0.0).then_some(height)
        };
        let Some(viewport) = measured else { return };
        let display_len = SectionIndex::queue(self.player.len(), self.player.index()).display_len();
        if self
            .queue_scroll_modal
            .ensure_metrics_for_rows(viewport, display_len)
        {
            self.follow_queue(false);
        }
    }

    pub(in crate::ui) fn ensure_page_metrics(&mut self) {
        let measured = {
            let height = f32::from(
                self.page_scroll_modal
                    .handle
                    .0
                    .borrow()
                    .base_handle
                    .bounds()
                    .size
                    .height,
            );
            (height > 0.0).then_some(height)
        };
        let Some(_viewport) = measured else { return };
        let layout = metrics::WindowLayout::new(self.win_w, self.win_h).page();
        if self.page_layout_mode != Some(layout.mode) {
            self.page_layout_mode = Some(layout.mode);
            self.page_scroll_modal.reset_metrics();
            self.marks.signature = None;
        }
        let count = self.page.as_ref().map_or(0, state::PageState::display_len);
        if self
            .page_scroll_modal
            .ensure_metrics_for_rows(layout.row_reference(), count)
        {
            self.marks.signature = None;
            self.follow_page(false);
        }
    }

    /// The page rows inside the painted display window, projected back to
    /// data rows. Disc headers occupy a display slot but never a data row.
    fn visible_page_rows<'a>(&self, page: &'a state::PageState) -> impl Iterator<Item = &'a Row> {
        let (top, viewport) = {
            let state = self.page_scroll_modal.handle.0.borrow();
            let top = state.base_handle.logical_scroll_top().0;
            let viewport = state
                .last_item_size
                .map(|size| f32::from(size.item.height))
                .unwrap_or(600.0);
            (top, viewport)
        };
        let visible = ((viewport / self.page_scroll_modal.row_h).ceil() as usize).max(1);
        let display_len = page.display_len();
        let lo = top.saturating_sub(10);
        let hi = (top + visible + 10).min(display_len.saturating_sub(1));
        (lo..=hi).filter_map(|display_index| match page.display_slot(display_index) {
            Some(DisplaySlot::Item(data_index)) => page.rows.get(data_index),
            Some(DisplaySlot::Header(_)) | None => None,
        })
    }

    /// Stable hash of the marks window: the current track ids plus the ids of
    /// the visible rows. An unchanged window therefore costs a hash per frame
    /// and no allocation; a scroll, page change, track change or explicit
    /// invalidation (`signature = None`) triggers one request.
    fn marks_signature(&self) -> u64 {
        let player = self
            .player
            .current()
            .map(|track| (track.id.as_str(), track.album_id.as_str()));
        if let Some(page) = self.page.as_ref() {
            let rows = self
                .visible_page_rows(page)
                .map(|row| (row.song_id.as_str(), row.album_id.as_str()));
            marks_signature(1, player, rows)
        } else {
            marks_signature(
                0,
                player,
                self.view
                    .rows
                    .live
                    .iter()
                    .map(|row| (row.song_id.as_str(), row.album_id.as_str())),
            )
        }
    }

    pub(in crate::ui) fn ensure_marks(&mut self) {
        let signature = self.marks_signature();
        if self.marks.signature == Some(signature) || self.marks.inflight {
            return;
        }
        let mut songs: Vec<String> = Vec::new();
        let mut albums: Vec<String> = Vec::new();
        // The fullscreen top bar shows the current track's marks even when it
        // is not part of the visible list window.
        if let Some(track) = self.player.current() {
            if !track.id.is_empty() {
                songs.push(track.id.clone());
            }
            if !track.album_id.is_empty() {
                albums.push(track.album_id.clone());
            }
        }
        let push = |row: &Row, songs: &mut Vec<String>, albums: &mut Vec<String>| {
            if !row.song_id.is_empty() {
                songs.push(row.song_id.clone());
            }
            if !row.album_id.is_empty() {
                albums.push(row.album_id.clone());
            }
        };
        if let Some(page) = self.page.as_ref() {
            // Disc headers are not rows: filter the display window back to
            // data rows so marks still cover only real tracks.
            for row in self.visible_page_rows(page) {
                push(row, &mut songs, &mut albums);
            }
        } else {
            for row in &self.view.rows.live {
                push(row, &mut songs, &mut albums);
            }
        }
        songs.sort_unstable();
        songs.dedup();
        albums.sort_unstable();
        albums.dedup();
        if songs.is_empty() && albums.is_empty() {
            return;
        }
        self.marks.signature = Some(signature);
        self.marks.inflight = true;
        if self.trace {
            crate::debug_log!(
                "GPUI trace: marks window {} songs, {} albums",
                songs.len(),
                albums.len()
            );
        }
        self.bridge.request_marks(songs, albums);
    }

    pub(in crate::ui) fn refresh_fullscreen_album_state(&mut self) {
        let Some(track) = self.player.current() else {
            return;
        };
        let album_id = track.album_id.clone();
        if album_id.is_empty() {
            return;
        }
        if self
            .fullscreen_album
            .as_ref()
            .is_some_and(|(id, _, _)| *id == album_id)
        {
            return;
        }
        if self.fullscreen_album_requested.as_deref() == Some(album_id.as_str()) {
            return;
        }
        self.fullscreen_album_requested = Some(album_id.clone());
        self.bridge.request_album_state(album_id);
    }

    /// Drops render-side bookkeeping that belongs to a page that is no longer
    /// open.
    ///
    /// Page entries are virtual: [`AppRoot::page`] is replaced on every
    /// navigation, never stacked, and [`state::Travel`] stores descriptors
    /// only. Row emphasis animations are keyed by the page generation, so the
    /// retired page's entries are dropped here; decoded cover pixels are
    /// bounded separately by the shared image cache.
    pub(in crate::ui) fn prune_page_state(&self) {
        let generation = self.page.as_ref().map(|_| self.page_generation as usize);
        prune_page_emphases(&mut self.row_scales.borrow_mut(), generation);
    }

    pub(in crate::ui) fn set_scope(&mut self, scope: Scope) {
        if scope == self.view.scope {
            return;
        }
        self.remember_current();
        self.hovered_row = None;
        let wanted = (scope, 0);
        if let Some((count, sections, rows)) = self.warm.remove(&wanted) {
            self.view.clear_for(scope);
            self.view.rows = RowWindow::full(rows);
            self.view.rows.count = count;
            self.view.sections = SectionIndex::new(count, sections);
            self.view.rebuild_covers();
            self.view.loading = false;
            self.generation = 0;
            self.follow_library(false);
            self.bridge.load_library(scope, 0);
        } else {
            self.view.clear_for(scope);
            self.reload();
        }
    }

    pub(in crate::ui) fn reset_row_scales(&mut self) {
        self.clock.tick();
        let curve = self.visuals.motion.row_curve;
        for emphasis in self.row_scales.borrow_mut().values_mut() {
            emphasis.cover.target(0.0, 0.0, curve, &self.clock);
            emphasis.text.target(0.0, 0.0, curve, &self.clock);
        }
    }

    /// Row selection emphasis: 0 at rest, 1 when selected or hovered.
    ///
    /// Cover and text use separate factors because the text needs a little
    /// longer to settle. Both are linear; covers stay brief, text is 80%
    /// slower so the glyphs do not feel like they snapped into place. Keys are
    /// numeric `(surface, scope, index)` keys: the list paint path never
    /// formats or allocates a string per visible row.
    pub(in crate::ui) fn row_emphasis(
        &self,
        surface: LineSurface,
        scope: usize,
        index: usize,
        active: bool,
    ) -> (f32, f32) {
        let target = if active { 1.0 } else { 0.0 };
        let motion = self.visuals.motion;
        let curve = motion.row_curve;
        let mut scales = self.row_scales.borrow_mut();
        let emphasis = scales
            .entry((surface, scope, index))
            .or_insert_with(|| RowEmphasis::new(active));
        let cover = emphasis
            .cover
            .target(target, motion.row_cover_ms, curve, &self.clock);
        let text = emphasis
            .text
            .target(target, motion.row_text_ms, curve, &self.clock);
        (cover, text)
    }

    pub(in crate::ui) fn select(&mut self, index: usize) {
        self.status_focus = None;
        if !self.visual_mode {
            self.view.list.selection.clear();
        }
        self.view.select(index);
        self.hovered_row = None;
        self.follow_library(true);
        self.remember_current();
    }

    pub(in crate::ui) fn open_row_page(&mut self, row: &Row) {
        let kind = match row.kind {
            state::RowKind::Album => PageKind::Album,
            state::RowKind::Artist => PageKind::Artist,
            state::RowKind::Playlist => PageKind::Playlist,
            state::RowKind::Song => return,
        };
        self.open_descriptor(PageDescriptor::new(kind, row.id.clone()));
    }

    pub(in crate::ui) fn open_descriptor(&mut self, descriptor: PageDescriptor) {
        self.retract_playback();
        self.status_focus = None;
        self.pending_page_reveal = None;
        self.request_page_notes(&descriptor);
        self.remember_current();
        self.hovered_page = None;
        self.travel.open(descriptor.clone());
        self.page = Some(PageState::new(descriptor.clone()));
        // `page_generation` is the highest accepted reply token, assigned by
        // the bridge per request. Never reset it on navigation: the bridge
        // counter is monotonic, so keeping the last accepted value lets a
        // delayed reply for an earlier request (same descriptor reopened
        // before the first answer landed) be rejected as stale. Resetting it
        // to 0 made every such reply look current.
        self.bridge.load_page(descriptor);
        self.follow_page(false);
    }

    /// Requests the description notes for a page whose profile carries them.
    /// `back_page`/`step_travel` open a page exactly like `open_descriptor`
    /// does, so they must ask too; the bridge serves its cache first and only
    /// then hits the server, so repeated visits stay cheap.
    fn request_page_notes(&self, descriptor: &PageDescriptor) {
        let profile = page_profile::PageProfile::for_descriptor(descriptor);
        if !profile.notes {
            return;
        }
        if descriptor.kind == PageKind::Artist {
            self.bridge.request_artist_notes(descriptor.id.clone());
        } else {
            self.bridge.request_notes(descriptor.id.clone());
        }
    }

    pub(in crate::ui) fn open_descriptor_reveal(
        &mut self,
        descriptor: PageDescriptor,
        reveal: Option<PendingReveal>,
    ) {
        self.open_descriptor(descriptor);
        self.pending_page_reveal = reveal;
    }

    pub(in crate::ui) fn back_page(&mut self) {
        self.retract_playback();
        self.status_focus = None;
        self.remember_current();
        match self.travel.back() {
            Some(descriptor) => {
                self.hovered_page = None;
                self.page = Some(PageState::new(descriptor.clone()));
                self.request_page_notes(&descriptor);
                self.bridge.load_page(descriptor);
                self.follow_page(false);
            }
            None => {
                self.page = None;
                // Keep `page_generation` monotonic (see `open_descriptor`): a
                // late reply for the page just left matches no open page now,
                // but must not be accepted after the next page opens.
                // Arriving Home ends the travel session; a later page must not
                // inherit places from before the trip to Home.
                self.travel.clear();
                // Playlist edits (and a page's own server refresh/dedupe)
                // update the list rows behind the page. Reload the list on the
                // way back instead of showing its pre-edit count/order.
                self.reload();
            }
        }
    }

    pub(in crate::ui) fn step_travel(&mut self, delta: i32) {
        self.status_focus = None;
        self.remember_current();
        if let Some(descriptor) = self.travel.step(delta) {
            self.retract_playback();
            self.page = Some(PageState::new(descriptor.clone()));
            self.request_page_notes(&descriptor);
            self.bridge.load_page(descriptor);
            self.follow_page(false);
        }
    }

    pub(in crate::ui) fn cycle_order(&mut self, next: bool) {
        let len = self.view.order_len();
        if len <= 1 {
            return;
        }
        self.view.order = if next {
            (self.view.order + 1) % len
        } else {
            (self.view.order + len - 1) % len
        };
        self.reload();
    }

    pub(in crate::ui) fn remember_current(&self) {
        if let Some(page) = self.page.as_ref() {
            let key = page_key(&page.descriptor);
            crate::scroll_memory::remember(
                &key,
                page.list.cursor as i64,
                0.0,
                page.descriptor.kind as i64,
                "list",
            );
        } else {
            crate::scroll_memory::remember(
                self.view.scope.key(),
                self.view.list.cursor as i64,
                0.0,
                self.view.scope as i64,
                "list",
            );
        }
    }

    pub(in crate::ui) fn activate_page_cursor(&mut self) {
        let Some(page) = self.page.as_ref() else {
            return;
        };
        let Some(row) = page.rows.get(page.list.cursor) else {
            return;
        };
        let profile = page_profile::PageProfile::for_descriptor(&page.descriptor);
        let action = profile.row_action(row);
        let index = page.list.cursor;
        let descriptor = page.descriptor.clone();
        let album_id = row.album_id.clone();
        match action {
            page_profile::PageAction::OpenAlbum => {
                if !album_id.is_empty() {
                    self.open_descriptor(PageDescriptor::new(PageKind::Album, album_id));
                }
            }
            page_profile::PageAction::PlayAlbum => {
                if let Some(page) = self.page.as_ref() {
                    self.bridge
                        .play_album(page.descriptor.id.clone(), page.list.cursor);
                }
            }
            page_profile::PageAction::PlayPlaylist => {
                // A playlist page starts at the row under the cursor, not the
                // playlist head. The core maps the row to its queue index after
                // offline rows are skipped.
                self.bridge.quick_play_playlist(descriptor.id, index);
            }
            page_profile::PageAction::PlayRadio => {
                let seed_kind = descriptor
                    .radio_seed_kind
                    .clone()
                    .unwrap_or_else(|| "album".to_string());
                self.bridge.play_radio(seed_kind, descriptor.id, index);
            }
        }
    }
    pub(in crate::ui) fn activate_row(&mut self, row: &Row) {
        if row.song_id.is_empty() && matches!(row.kind, state::RowKind::Song) {
            return;
        }
        if matches!(row.kind, state::RowKind::Song) {
            self.last_play = Some((row.song_id.clone(), self.view.order_label().to_string()));
            self.bridge
                .play_song(row.song_id.clone(), self.view.order_label().to_string());
            return;
        }
        self.open_row_page(row);
    }
}

/// Whether the render frame has to prune per-page state: it does exactly when
/// the page identity (generation counter or open/closed) changed.
pub(in crate::ui) fn needs_page_prune(
    previous: Option<(u64, bool)>,
    generation: u64,
    page_open: bool,
) -> bool {
    previous != Some((generation, page_open))
}

/// Retains row emphasis entries for every surface except rows of a retired
/// page generation. `generation` is `None` when no page is open.
fn prune_page_emphases(
    scales: &mut std::collections::HashMap<(LineSurface, usize, usize), RowEmphasis>,
    generation: Option<usize>,
) {
    scales.retain(|(surface, scope, _), _| {
        !matches!(surface, LineSurface::Page) || generation == Some(*scope)
    });
}

/// Hash of one marks window. Split out so the "unchanged window is a no-op"
/// contract has a unit test without a window.
fn marks_signature<'a, I>(domain: u8, player: Option<(&'a str, &'a str)>, rows: I) -> u64
where
    I: Iterator<Item = (&'a str, &'a str)>,
{
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    domain.hash(&mut hasher);
    match player {
        Some((song, album)) => {
            song.hash(&mut hasher);
            album.hash(&mut hasher);
        }
        None => u8::MAX.hash(&mut hasher),
    }
    for (song, album) in rows {
        song.hash(&mut hasher);
        album.hash(&mut hasher);
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::{marks_signature, needs_page_prune, prune_page_emphases};
    use crate::ui::{LineSurface, RowEmphasis};
    use std::collections::HashMap;

    fn rows<'a>(ids: &'a [(&'a str, &'a str)]) -> impl Iterator<Item = (&'a str, &'a str)> + 'a {
        ids.iter().copied()
    }

    fn scales() -> HashMap<(LineSurface, usize, usize), RowEmphasis> {
        [
            (LineSurface::Page, 1),
            (LineSurface::Page, 2),
            (LineSurface::Library, 0),
        ]
        .into_iter()
        .map(|(surface, scope)| ((surface, scope, 0), RowEmphasis::new(false)))
        .collect()
    }

    #[test]
    fn page_prune_triggers_on_every_identity_change() {
        assert!(needs_page_prune(None, 0, false), "first frame");
        assert!(!needs_page_prune(Some((3, true)), 3, true), "idle page");
        assert!(needs_page_prune(Some((3, true)), 4, true), "opened a page");
        assert!(
            needs_page_prune(Some((3, true)), 3, false),
            "back home does not bump the generation"
        );
        assert!(
            !needs_page_prune(Some((3, false)), 3, false),
            "same home state is a no-op"
        );
        assert!(
            needs_page_prune(Some((3, false)), 0, false),
            "account reset"
        );
    }

    #[test]
    fn page_pruning_keeps_only_the_open_page_generation() {
        let mut scales = scales();
        scales.insert((LineSurface::Queue, 0, 0), RowEmphasis::new(false));
        prune_page_emphases(&mut scales, Some(2));
        assert_eq!(scales.len(), 3, "retired Page generation 1 is dropped");
        assert!(scales.contains_key(&(LineSurface::Page, 2, 0)));
        assert!(scales.contains_key(&(LineSurface::Library, 0, 0)));
        assert!(scales.contains_key(&(LineSurface::Queue, 0, 0)));
        assert!(!scales.contains_key(&(LineSurface::Page, 1, 0)));
    }

    #[test]
    fn page_pruning_drops_every_page_row_when_home() {
        let mut scales = scales();
        prune_page_emphases(&mut scales, None);
        assert_eq!(scales.len(), 1, "only the non-page surface survives");
        assert!(scales.contains_key(&(LineSurface::Library, 0, 0)));
    }

    #[test]
    fn identical_windows_hash_equal() {
        let a = [("s1", "a1"), ("s2", "a2")];
        let b = [("s1", "a1"), ("s2", "a2")];
        assert_eq!(
            marks_signature(0, Some(("p1", "pa")), rows(&a)),
            marks_signature(0, Some(("p1", "pa")), rows(&b)),
        );
    }

    #[test]
    fn changed_rows_player_or_domain_hash_differently() {
        let window = [("s1", "a1"), ("s2", "a2")];
        let scrolled = [("s2", "a2"), ("s3", "a3")];
        let base = marks_signature(0, Some(("p1", "pa")), rows(&window));
        assert_ne!(
            base,
            marks_signature(0, Some(("p1", "pa")), rows(&scrolled))
        );
        assert_ne!(base, marks_signature(0, Some(("p2", "pa")), rows(&window)));
        assert_ne!(base, marks_signature(0, None, rows(&window)));
        assert_ne!(base, marks_signature(1, Some(("p1", "pa")), rows(&window)));
    }
}
