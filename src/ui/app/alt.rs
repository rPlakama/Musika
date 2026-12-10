//! Alt gesture snapshots, arm/release/aim, and quick-menu dispatch.

use super::super::*;

use super::navigation::selection_section_range;
use crate::bridge::{BulkQuickVerb, scope_row_kind};

impl AppRoot {
    pub(in crate::ui) fn page_alt_menu(
        &self,
        page: &PageBarState<'_>,
    ) -> Option<(QuickMenu, AltTarget)> {
        let (menu, kind, radio_seed_kind, radio_seed_id) = match page.kind {
            PageKind::Album => (
                QuickMenu::album_tool(page.cached, page.starred, page.rating),
                RowKind::Album,
                String::new(),
                String::new(),
            ),
            PageKind::Artist => (
                QuickMenu::artist_tool(page.cached, page.starred, page.rating),
                RowKind::Artist,
                String::new(),
                String::new(),
            ),
            PageKind::Radio => (
                QuickMenu::radio_tool(),
                RowKind::Song,
                page.radio_seed_kind.unwrap_or("album").to_string(),
                page.id.to_string(),
            ),
            PageKind::Playlist => return None,
        };
        Some((
            menu,
            AltTarget {
                kind,
                id: page.id.to_string(),
                album_id: if page.kind == PageKind::Album {
                    page.id.to_string()
                } else {
                    String::new()
                },
                song_id: String::new(),
                playlist_id: String::new(),
                radio_seed_kind,
                radio_seed_id,
                ids: vec![page.id.to_string()],
                selection: false,
                section: None,
                range: None,
                missing_rows: 0,
            },
        ))
    }

    pub(in crate::ui) fn open_page_menu(&mut self, anchor_slot: usize, sticky: bool) {
        let Some(page) = self.page_bar() else { return };
        let Some((menu, target)) = self.page_alt_menu(&page) else {
            return;
        };
        self.clock.tick();
        self.alt = AltGesture::with_sticky(sticky);
        if !self.alt.arm(&menu) {
            return;
        }
        self.alt_menu = Some(menu);
        self.alt_target = Some(target);
        self.alt_anchor = Some(self.status_anchor(anchor_slot));
        self.animate_alt(1.0);
    }

    pub(in crate::ui) fn open_wipe_menu(&mut self) {
        self.clock.tick();
        let menu = QuickMenu::wipe();
        self.alt = AltGesture::with_sticky(true);
        if !self.alt.arm(&menu) {
            return;
        }
        self.alt_menu = Some(menu);
        self.alt_target = None;
        self.alt_anchor = Some(self.status_anchor(1));
        self.animate_alt(1.0);
    }

    pub(in crate::ui) fn animate_alt(&mut self, target: f32) {
        // Keep the legacy PopFx pop on open; the faster ALT_MS applies to
        // both directions, and the collapse keeps its plain ease-in.
        let curve = if target > 0.5 {
            anim::Curve::OutBack
        } else {
            anim::Curve::Accelerate
        };
        self.alt_spawn
            .target(target, anim::ALT_MS, curve, &self.clock);
    }

    pub(in crate::ui) fn activate_status(&mut self, slot: usize) {
        self.status_focus = Some(slot);
        match slot {
            0 => self.start_sync(SyncMode::Incremental),
            1 => {
                if self.syncing {
                    self.push_toast(
                        "Wait for the sync to finish before wiping.".to_string(),
                        None,
                    );
                    return;
                }
                self.open_wipe_menu();
            }
            2 => self.activate_container_download(),
            3 => self.player.cycle_normalization(),
            4 => self.activate_container_favorite(),
            5 => self.open_page_menu(5, true),
            _ => {}
        }
    }

    pub(in crate::ui) fn activate_container_download(&mut self) {
        let Some(page) = self.page_bar() else { return };
        if page.downloading {
            return;
        }
        let on = !page.cached;
        let kind = page.kind;
        let id = page.id.to_string();
        if let Some(page) = self.page.as_mut() {
            page.container_cached = on;
            page.container_downloading = true;
        }
        match kind {
            PageKind::Album => {
                self.bridge.quick_download("album".to_string(), id, on);
            }
            PageKind::Artist => {
                self.bridge.download_artist(id, on);
            }
            PageKind::Playlist | PageKind::Radio => {}
        }
    }

    pub(in crate::ui) fn activate_container_favorite(&mut self) {
        let Some(page) = self.page_bar() else { return };
        if !matches!(page.kind, PageKind::Album | PageKind::Artist) {
            return;
        }
        let kind = page.kind.api_kind();
        let id = page.id.to_string();
        let on = !page.starred;
        if let Some(page) = self.page.as_mut() {
            page.header.starred = on;
        }
        self.bridge.quick_favorite(kind.to_string(), id, on);
    }

    pub(in crate::ui) fn alt_menu_for_row(&self, row: &Row) -> QuickMenu {
        match row.kind {
            RowKind::Song => QuickMenu::song_with(row.starred),
            RowKind::Album => QuickMenu::album_with(
                !row.album_id.is_empty() && self.marks.downloaded("", &row.album_id),
                row.starred,
                row.rating.clamp(0, 5) as u8,
            ),
            RowKind::Artist => QuickMenu::artist_with(row.starred, row.rating.clamp(0, 5) as u8),
            RowKind::Playlist => QuickMenu::playlist(),
        }
    }

    pub(in crate::ui) fn alt_anchor_for(
        &self,
        handle: &UniformListScrollHandle,
        index: usize,
        row_h: f32,
    ) -> (f32, f32) {
        let state = handle.0.borrow();
        let bounds = state.base_handle.bounds();
        let offset = state.base_handle.offset();
        let x = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
        let y =
            f32::from(bounds.origin.y) + index as f32 * row_h + f32::from(offset.y) + row_h * 0.5;
        (
            x.clamp(30.0, (self.win_w - 30.0).max(30.0)),
            y.clamp(30.0, (self.win_h - 30.0).max(30.0)),
        )
    }

    pub(in crate::ui) fn fullscreen_anchor(&self, focus: FullscreenFocus) -> (f32, f32) {
        let anchors = self.fullscreen_anchors.borrow();
        let stored = match focus {
            FullscreenFocus::Cover => anchors.cover,
            FullscreenFocus::Title => anchors.title,
            FullscreenFocus::Lyrics => None,
        };
        let layout = metrics::FullscreenMetrics::new(self.win_w, self.win_h);
        let player_x = layout.padding + layout.left_width * 0.5;
        let (x, y) = stored.unwrap_or(match focus {
            // The player column is left-aligned; the cover sits in its upper
            // half and the identity line under the cover.
            FullscreenFocus::Cover => (player_x, self.win_h * 0.42),
            FullscreenFocus::Title => (player_x, self.win_h * 0.82),
            FullscreenFocus::Lyrics => (self.win_w * 0.5, self.win_h * 0.5),
        });
        (
            x.clamp(30.0, (self.win_w - 30.0).max(30.0)),
            y.clamp(30.0, (self.win_h - 30.0).max(30.0)),
        )
    }

    pub(in crate::ui) fn alt_scroll_anchor(
        &self,
        modal: &scroll_modal::ScrollModal,
        index: usize,
        count: usize,
    ) -> (f32, f32) {
        modal
            .row_center(index, count)
            .map(|(x, y)| {
                (
                    x.clamp(30.0, (self.win_w - 30.0).max(30.0)),
                    y.clamp(30.0, (self.win_h - 30.0).max(30.0)),
                )
            })
            .unwrap_or_else(|| self.alt_anchor_for(&modal.handle, index, modal.row_h))
    }

    /// Alt radial anchor for the queue drawer: display coordinates include
    /// the Played/Now Playing/Up Next headers.
    fn queue_alt_anchor(&self) -> (f32, f32) {
        let sections = self.queue_sections();
        self.alt_scroll_anchor(
            &self.queue_scroll_modal,
            self.queue_list.cursor,
            sections.display_len(),
        )
    }

    pub(in crate::ui) fn quick_kind(kind: RowKind) -> QuickKind {
        match kind {
            RowKind::Song => QuickKind::Song,
            RowKind::Album => QuickKind::Album,
            RowKind::Artist => QuickKind::Artist,
            RowKind::Playlist => QuickKind::Playlist,
        }
    }

    /// The whole-section range the live library visual selection covers, if
    /// any. Recomputed both when the board arms (to carry the span) and again
    /// when the range verb dispatches (W2), so a projection that changed under
    /// the menu is never dispatched as a stale span.
    fn library_selection_range(&self) -> Option<SelectionRange> {
        self.view.list.selection.anchor().and_then(|anchor| {
            selection_section_range(
                &self.view.sections,
                self.view.rows.count,
                self.view.scope,
                self.view.order,
                anchor,
                self.view.list.cursor,
            )
        })
    }

    pub(in crate::ui) fn alt_selection_target(
        &self,
        rows: Vec<Row>,
        cursor: usize,
        missing_rows: usize,
        range: Option<SelectionRange>,
        anchor: (f32, f32),
    ) -> Option<(QuickMenu, AltTarget, (f32, f32))> {
        if rows.is_empty() {
            return None;
        }
        let kind = rows[0].kind;
        let all_starred =
            selection_all_starred(rows.iter().all(|row| row.starred), missing_rows, range);
        let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
        let target = AltTarget {
            kind,
            id: rows[cursor.min(rows.len() - 1)].id.clone(),
            album_id: rows[cursor.min(rows.len() - 1)].album_id.clone(),
            song_id: rows[cursor.min(rows.len() - 1)].song_id.clone(),
            playlist_id: String::new(),
            radio_seed_kind: String::new(),
            radio_seed_id: String::new(),
            ids,
            selection: true,
            section: None,
            range,
            missing_rows,
        };
        Some((
            QuickMenu::selection(Self::quick_kind(kind), all_starred),
            target,
            anchor,
        ))
    }

    pub(in crate::ui) fn search_anchor_for(&self, index: usize, row_h: f32) -> (f32, f32) {
        if let Some(search) = self.search.as_ref() {
            let count = search.scope_count(search.scope);
            if let Some((x, y)) = self.search_scroll.row_center(index, count) {
                return (
                    x.clamp(30.0, (self.win_w - 30.0).max(30.0)),
                    y.clamp(30.0, (self.win_h - 30.0).max(30.0)),
                );
            }
        }
        let state = self.search_scroll.handle.0.borrow();
        let bounds = state.base_handle.bounds();
        let height = f32::from(bounds.size.height);
        let (x, y) = if height > 0.0 {
            (
                f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5,
                f32::from(bounds.origin.y)
                    + index as f32 * row_h
                    + f32::from(state.base_handle.offset().y)
                    + row_h * 0.5,
            )
        } else {
            (
                self.win_w * 0.5,
                self.win_h * 0.14
                    + 16.0
                    + 54.0
                    + 12.0
                    + 30.0
                    + 12.0
                    + index as f32 * row_h
                    + row_h * 0.5,
            )
        };
        (
            x.clamp(30.0, (self.win_w - 30.0).max(30.0)),
            y.clamp(30.0, (self.win_h - 30.0).max(30.0)),
        )
    }

    pub(in crate::ui) fn superior_mode(&self) -> SuperiorMode {
        SuperiorMode::from_page(self.page.as_ref())
    }

    pub(in crate::ui) fn page_bar(&self) -> Option<PageBarState<'_>> {
        let page = self.page.as_ref()?;
        Some(PageBarState {
            kind: page.descriptor.kind,
            id: &page.descriptor.id,
            title: &page.header.title,
            subtitle: &page.header.subtitle,
            meta: &page.header.meta,
            rating: page.header.rating.clamp(0, 5) as u8,
            starred: page.header.starred,
            cached: page.container_cached,
            downloading: page.container_downloading,
            radio_seed_kind: page.descriptor.radio_seed_kind.as_deref(),
        })
    }

    pub(in crate::ui) fn topbar_actions(&self) -> Vec<TopBarAction> {
        let page = self.page_bar();
        topbar_actions_for(self.superior_mode(), page.as_ref())
    }

    pub(in crate::ui) fn topbar_tab_order(&self) -> Vec<usize> {
        self.topbar_actions()
            .into_iter()
            .map(TopBarAction::slot)
            .collect()
    }

    pub(in crate::ui) fn status_anchor(&self, scope: usize) -> (f32, f32) {
        let stored = self.status_anchors.borrow()[scope.min(5)];
        let (x, y) = stored.unwrap_or_else(|| {
            (
                (self.win_w - 42.0).max(30.0),
                (self.win_h * 0.0648 * 0.5).max(30.0),
            )
        });
        (
            x.clamp(30.0, (self.win_w - 30.0).max(30.0)),
            y.clamp(30.0, (self.win_h - 30.0).max(30.0)),
        )
    }

    pub(in crate::ui) fn alt_snapshot(&self) -> Option<(QuickMenu, AltTarget, (f32, f32))> {
        if self.fullscreen {
            let track = self.player.current()?;
            if self.fullscreen_focus == FullscreenFocus::Lyrics {
                return None;
            }
            if self.fullscreen_focus == FullscreenFocus::Cover && !track.album_id.is_empty() {
                let album_id = track.album_id.clone();
                let (starred, rating) = self
                    .fullscreen_album
                    .as_ref()
                    .filter(|(id, _, _)| *id == album_id)
                    .map(|(_, starred, rating)| (*starred, *rating))
                    .unwrap_or((false, 0));
                // Honor the optimistic removal overlay: a downloaded badge
                // (or the download verb's cached direction) must flip back
                // immediately after "remove download", even before the next
                // marks window lands.
                let cached = self.marks.downloaded("", &album_id);
                let menu = QuickMenu::album_with(cached, starred, rating);
                let target = AltTarget {
                    kind: RowKind::Album,
                    id: album_id.clone(),
                    album_id: album_id.clone(),
                    song_id: String::new(),
                    playlist_id: String::new(),
                    radio_seed_kind: String::new(),
                    radio_seed_id: String::new(),
                    ids: vec![album_id],
                    selection: false,
                    section: None,
                    range: None,
                    missing_rows: 0,
                };
                return Some((menu, target, self.fullscreen_anchor(FullscreenFocus::Cover)));
            }
            let menu = QuickMenu::song_with(track.favorite);
            let target = AltTarget {
                kind: RowKind::Song,
                id: track.id.clone(),
                album_id: track.album_id.clone(),
                song_id: track.id.clone(),
                playlist_id: String::new(),
                radio_seed_kind: String::new(),
                radio_seed_id: String::new(),
                ids: vec![track.id.clone()],
                selection: false,
                section: None,
                range: None,
                missing_rows: 0,
            };
            return Some((menu, target, self.fullscreen_anchor(FullscreenFocus::Title)));
        }
        if let Some(focus) = self.status_focus {
            // The scoped status region owns Alt. Wipe opens the maintenance
            // board; Favorite and Tool open the page's contextual actions.
            if focus == TopBarAction::Wipe.slot() {
                if self.syncing {
                    return None;
                }
                return Some((
                    QuickMenu::wipe(),
                    AltTarget {
                        kind: RowKind::Song,
                        id: String::new(),
                        album_id: String::new(),
                        song_id: String::new(),
                        playlist_id: String::new(),
                        radio_seed_kind: String::new(),
                        radio_seed_id: String::new(),
                        ids: Vec::new(),
                        selection: false,
                        section: None,
                        range: None,
                        missing_rows: 0,
                    },
                    self.status_anchor(focus),
                ));
            }
            if focus == TopBarAction::Favorite.slot() || focus == TopBarAction::Tool.slot() {
                let page = self.page_bar()?;
                let (menu, target) = self.page_alt_menu(&page)?;
                return Some((menu, target, self.status_anchor(focus)));
            }
            return None;
        }
        if let Some(search) = self.search.as_ref().filter(|_| self.search_open) {
            let scoped = search.scoped();
            let cursor = search.cursor();
            let anchor = self.search_anchor_for(cursor, 56.0);
            if search.selection.active() {
                let anchor_index = search.selection.anchor().unwrap_or(cursor);
                let lo = anchor_index.min(cursor);
                let hi = anchor_index.max(cursor);
                let rows = scoped
                    .get(lo..=hi.min(scoped.len().saturating_sub(1)))
                    .unwrap_or_default()
                    .iter()
                    .map(|row| (*row).clone())
                    .collect::<Vec<_>>();
                if let Some(hit) =
                    self.alt_selection_target(rows, cursor.saturating_sub(lo), 0, None, anchor)
                {
                    return Some(hit);
                }
            }
            let row = scoped.get(cursor)?;
            return Some((self.alt_menu_for_row(row), alt_target_for_row(row), anchor));
        }

        if self.queue_open {
            if self.queue_list.selection.active() {
                let queue = self.player.queue_snapshot();
                let indices = self.queue_selection_data(false);
                let tracks: Vec<&crate::player::Track> = indices
                    .iter()
                    .filter_map(|index| queue.get(*index))
                    .collect();
                if !tracks.is_empty() {
                    let all_starred = tracks.iter().all(|track| track.favorite);
                    let ids: Vec<String> = tracks.iter().map(|track| track.id.clone()).collect();
                    let anchor = self.queue_cursor_data_anchor().unwrap_or(indices[0]);
                    let cursor = nearest_selected(&indices, anchor);
                    let track = tracks.get(cursor)?;
                    let target = AltTarget {
                        kind: RowKind::Song,
                        id: track.id.clone(),
                        album_id: track.album_id.clone(),
                        song_id: track.id.clone(),
                        playlist_id: String::new(),
                        radio_seed_kind: String::new(),
                        radio_seed_id: String::new(),
                        ids,
                        selection: true,
                        section: None,
                        range: None,
                        missing_rows: 0,
                    };
                    return Some((
                        QuickMenu::selection(QuickKind::Song, all_starred),
                        target,
                        self.queue_alt_anchor(),
                    ));
                }
                // A range covering only section headers (or no loaded rows)
                // falls through to the header board below.
            }
            let sections = self.queue_sections();
            if let Some(DisplaySlot::Header { section_idx, .. }) =
                sections.display_to_slot(self.queue_list.cursor)
                && let Some((menu, target)) =
                    section_alt_hit(FoldSurface::Queue, &sections, section_idx, true)
            {
                return Some((menu, target, self.queue_alt_anchor()));
            }
            let queue = self.player.queue_snapshot();
            let track = queue.get(self.queue_cursor_item()?)?;
            let menu = QuickMenu::song_with(track.favorite);
            let target = AltTarget {
                kind: RowKind::Song,
                id: track.id.clone(),
                album_id: track.album_id.clone(),
                song_id: track.id.clone(),
                playlist_id: String::new(),
                radio_seed_kind: String::new(),
                radio_seed_id: String::new(),
                ids: vec![track.id.clone()],
                selection: false,
                section: None,
                range: None,
                missing_rows: 0,
            };
            return Some((menu, target, self.queue_alt_anchor()));
        }
        if let Some(page) = self.page.as_ref()
            && page.list.selection.active()
        {
            let indices = self.page_selection_data(false);
            if !indices.is_empty() {
                let anchor = self.page_cursor_data_anchor().unwrap_or(indices[0]);
                let cursor = nearest_selected(&indices, anchor);
                let rows: Vec<Row> = indices
                    .iter()
                    .filter_map(|index| page.rows.get(*index).cloned())
                    .collect();
                if let Some(hit) = self.alt_selection_target(
                    rows,
                    cursor,
                    0,
                    None,
                    self.alt_scroll_anchor(
                        &self.page_scroll_modal,
                        page.display_cursor(),
                        page.display_len(),
                    ),
                ) {
                    return Some(hit);
                }
            }
            // A range covering only headers falls through to the header board;
            // unloaded rows fall through to the cursor row.
        }
        if let Some(page) = self.page.as_ref() {
            if let Some(DisplaySlot::Header { section_idx, .. }) = page.cursor_slot()
                && let Some((menu, target)) =
                    section_alt_hit(FoldSurface::Page, &page.sections, section_idx, true)
            {
                return Some((
                    menu,
                    target,
                    self.alt_scroll_anchor(
                        &self.page_scroll_modal,
                        page.display_cursor(),
                        page.display_len(),
                    ),
                ));
            }
            let row = page.rows.get(page.cursor_item()?)?;
            return Some((
                self.alt_menu_for_row(row),
                alt_target_for_row(row),
                self.alt_scroll_anchor(
                    &self.page_scroll_modal,
                    page.display_cursor(),
                    page.display_len(),
                ),
            ));
        }
        if self.view.list.selection.active() {
            let indices = self.library_selection_data(false);
            if !indices.is_empty() {
                let anchor = self.view.focused_data_anchor().unwrap_or(indices[0]);
                let cursor = nearest_selected(&indices, anchor);
                let rows: Vec<Row> = indices
                    .iter()
                    .filter_map(|index| self.view.rows.get(*index).cloned())
                    .collect();
                // The virtual window only holds live bands: a large selection
                // can span rows that were never fetched. Carry the shortfall so
                // the bulk action reports it instead of silently truncating,
                // and prove whether the selection is exactly one live section
                // so the core can resolve the whole span in one request.
                let missing_rows = indices.len().saturating_sub(rows.len());
                let range = self.library_selection_range();
                let alt_anchor = self.alt_scroll_anchor(
                    &self.library_scroll,
                    self.view.display_cursor(),
                    self.view.display_len(),
                );
                // W1: a whole-section selection can have every row outside the
                // live window (a section wider than one fetch band). The core
                // range request still resolves all of them, so the board must
                // arm even though no row id is loaded.
                if rows.is_empty()
                    && let Some(range) = range
                    && let Some((menu, target)) =
                        unloaded_section_target(self.view.scope, range, missing_rows)
                {
                    return Some((menu, target, alt_anchor));
                }
                if let Some(hit) =
                    self.alt_selection_target(rows, cursor, missing_rows, range, alt_anchor)
                {
                    return Some(hit);
                }
            }
            // A range covering only headers falls through to the header board.
        }
        if let Some(DisplaySlot::Header { section_idx, .. }) = self.view.cursor_slot()
            && let Some((menu, target)) = section_alt_hit(
                FoldSurface::Library,
                &self.view.sections,
                section_idx,
                self.view.scope != Scope::Playlists,
            )
        {
            return Some((
                menu,
                target,
                self.alt_scroll_anchor(
                    &self.library_scroll,
                    self.view.display_cursor(),
                    self.view.display_len(),
                ),
            ));
        }
        let row = self.view.rows.get(self.view.cursor_item()?)?;
        Some((
            self.alt_menu_for_row(row),
            alt_target_for_row(row),
            self.alt_scroll_anchor(
                &self.library_scroll,
                self.view.display_cursor(),
                self.view.display_len(),
            ),
        ))
    }

    pub(in crate::ui) fn alt_arm(&mut self) {
        self.clock.tick();
        if self.login.is_some() || self.line_search.open {
            return;
        }
        let Some((menu, target, anchor)) = self.alt_snapshot() else {
            return;
        };
        if self.status_focus.is_some() {
            self.alt = AltGesture::new();
        }
        if !self.alt.arm(&menu) {
            return;
        }
        if let Some(search) = self.search.as_mut()
            && search.typing
        {
            self.alt_was_typing = true;
            search.typing = false;
        }
        self.alt_menu = Some(menu);
        self.alt_target = Some(target);
        self.alt_anchor = Some(anchor);
        self.animate_alt(1.0);
    }

    pub(in crate::ui) fn alt_release(&mut self) {
        self.clock.tick();
        let from_search = self.search_open
            && self.search.is_some()
            && self.alt_target.is_some()
            && self.status_focus.is_none();
        let mut acted = false;
        if self.alt_was_typing {
            if let Some(search) = self.search.as_mut() {
                search.selection.clear();
                search.typing = true;
            }
            self.alt_was_typing = false;
        }
        if self.alt.armed {
            let menu = self.alt_menu.clone();
            if let Some(menu) = menu
                && self.alt.release_hold()
            {
                if let Some(verb) = self.alt.confirm_plan(&menu) {
                    self.dispatch_quick(verb);
                    acted = true;
                }
                // Every rating step was already pushed by `alt_cycle`; this
                // flush only catches a level that never got sent.
                if let Some(verb) = self.alt.commit_rating(&menu) {
                    self.dispatch_quick(verb);
                    acted = true;
                }
            }
            self.alt.cancel();
        }
        if acted && from_search {
            self.dismiss_search_after_quick();
        }
        self.animate_alt(0.0);
    }

    pub(in crate::ui) fn dispatch_quick(&mut self, verb: QuickVerb) {
        // Section-scoped verbs carry their target on the Alt target captured at
        // arm time. They run before the radio/selection/row branches, which
        // would otherwise resolve them against the header's placeholder
        // identity. A header's board is Select Section (North), Add to Queue
        // (South), Download (West) and Expand/Collapse (East).
        if let Some(section) = self.alt_target.as_ref().and_then(|target| target.section)
            && let Some(action) = section_action(verb)
        {
            match action {
                SectionAction::Select => self.select_section_visual(section),
                SectionAction::ToggleFold => self.toggle_section_target(section),
                SectionAction::Bulk(verb) => self.section_bulk_action(section, verb),
            }
            return;
        }
        match verb {
            QuickVerb::WipeLibrary => {
                self.bridge.wipe("library".to_string());
                return;
            }
            QuickVerb::WipeIndexes => {
                self.bridge.wipe("indexes".to_string());
                return;
            }
            QuickVerb::WipeCovers => {
                self.bridge.wipe("covers".to_string());
                return;
            }
            // The section verbs have no row/selection meaning: without a
            // header target they are no-ops.
            QuickVerb::SelectSection | QuickVerb::ToggleSectionFold { .. } => return,
            QuickVerb::AddToQueue
            | QuickVerb::StartRadio
            | QuickVerb::Favorite { .. }
            | QuickVerb::RateAlbum { .. }
            | QuickVerb::RateArtist { .. }
            | QuickVerb::GoToArtist
            | QuickVerb::GoToAlbum
            | QuickVerb::Download { .. }
            | QuickVerb::PlayPlaylist
            | QuickVerb::DeletePlaylist
            | QuickVerb::ShuffleArtist
            | QuickVerb::ShuffleAlbum
            | QuickVerb::SaveRadio
            | QuickVerb::ShuffleRadio
            | QuickVerb::DownloadRadio => {}
        }
        let Some(target) = self.alt_target.clone() else {
            return;
        };
        if !target.radio_seed_id.is_empty() {
            let seed_kind = target.radio_seed_kind.clone();
            let seed_id = target.radio_seed_id;
            match verb {
                QuickVerb::AddToQueue => {
                    self.bridge.queue_add_radio(seed_kind, seed_id);
                }
                QuickVerb::SaveRadio => {
                    let title = self
                        .page
                        .as_ref()
                        .map(|page| page.header.title.trim().to_string())
                        .filter(|title| !title.is_empty())
                        .unwrap_or_else(|| "Radio".to_string());
                    self.bridge.save_radio(seed_kind, seed_id, title);
                }
                QuickVerb::ShuffleRadio => {
                    self.bridge.shuffle_radio(seed_kind, seed_id);
                }
                QuickVerb::DownloadRadio => {
                    self.bridge.download_radio(seed_kind, seed_id);
                }
                QuickVerb::StartRadio
                | QuickVerb::Favorite { .. }
                | QuickVerb::RateAlbum { .. }
                | QuickVerb::RateArtist { .. }
                | QuickVerb::GoToArtist
                | QuickVerb::GoToAlbum
                | QuickVerb::Download { .. }
                | QuickVerb::PlayPlaylist
                | QuickVerb::DeletePlaylist
                | QuickVerb::ShuffleArtist
                | QuickVerb::ShuffleAlbum
                | QuickVerb::WipeLibrary
                | QuickVerb::WipeIndexes
                | QuickVerb::WipeCovers
                // The section verbs were already routed before this branch.
                | QuickVerb::SelectSection
                | QuickVerb::ToggleSectionFold { .. } => {}
            }
            return;
        }
        if target.selection {
            // Playlist rows have no downloadable container: the board never
            // offers it for those rows, and a stale/staged target must not
            // spam one failed quick-download request per playlist.
            if target.kind == RowKind::Playlist && matches!(verb, QuickVerb::Download { .. }) {
                self.push_toast("Playlists can't be downloaded".to_string(), None);
                return;
            }
            // Only these verbs dispatch once per selected id; the rest are
            // no-ops on a range.
            let applied = matches!(
                verb,
                QuickVerb::Favorite { .. } | QuickVerb::AddToQueue | QuickVerb::Download { .. }
            );
            // A whole-section selection whose rows the virtual window never
            // loaded travels to the core as one range request. Returning here
            // keeps the two paths exclusive, so no loaded row is ever applied
            // twice (the per-id loop below is skipped entirely).
            if target.missing_rows > 0
                && let Some(range) = target.range
                && let Some(bulk) = bulk_quick_verb(verb, target.kind)
            {
                // W2: the span captured at arm time is re-proven against the
                // live projection before it is sent. A library reload, scope or
                // order switch while the menu was open can retarget
                // `(scope, order, start, count)`, and a stale span would apply
                // the verb to a different set of rows.
                if self.library_selection_range() != Some(range) {
                    self.push_toast("The section changed; try again".to_string(), None);
                    return;
                }
                self.bridge.quick_selection_range(
                    range.scope,
                    range.order,
                    range.start,
                    range.count,
                    bulk,
                );
                self.push_toast(Self::selection_range_applied_toast(range.count), None);
                return;
            }
            match verb {
                QuickVerb::Favorite { on } => {
                    for id in &target.ids {
                        self.bridge
                            .quick_favorite(target.api_kind().to_string(), id.clone(), on);
                    }
                }
                QuickVerb::AddToQueue => {
                    for id in &target.ids {
                        self.bridge
                            .quick_queue_add(target.api_kind().to_string(), id.clone());
                    }
                }
                QuickVerb::Download { on } => {
                    // Artists have no generic quick-download path: the bridge
                    // resolves the whole discography through `download_artist`,
                    // exactly like the single-row branch below.
                    for id in &target.ids {
                        if target.kind == RowKind::Artist {
                            self.bridge.download_artist(id.clone(), on);
                        } else {
                            self.bridge.quick_download(
                                target.api_kind().to_string(),
                                id.clone(),
                                on,
                            );
                        }
                    }
                }
                QuickVerb::StartRadio
                | QuickVerb::RateAlbum { .. }
                | QuickVerb::RateArtist { .. }
                | QuickVerb::GoToArtist
                | QuickVerb::GoToAlbum
                | QuickVerb::PlayPlaylist
                | QuickVerb::DeletePlaylist
                | QuickVerb::ShuffleArtist
                | QuickVerb::ShuffleAlbum
                | QuickVerb::SaveRadio
                | QuickVerb::ShuffleRadio
                | QuickVerb::DownloadRadio
                | QuickVerb::WipeLibrary
                | QuickVerb::WipeIndexes
                | QuickVerb::WipeCovers
                // The section verbs were already routed before this branch.
                | QuickVerb::SelectSection
                | QuickVerb::ToggleSectionFold { .. } => {}
            }
            if applied {
                // A virtualized selection can only reach its loaded rows; say
                // so once instead of silently truncating the bulk action.
                self.announce_selection_applied(&target);
            }
            return;
        }
        match verb {
            QuickVerb::AddToQueue => {
                self.bridge
                    .quick_queue_add(target.api_kind().to_string(), target.id.clone());
            }
            QuickVerb::StartRadio => {
                let seed_id = if !target.song_id.is_empty() {
                    target.song_id.clone()
                } else {
                    target.id.clone()
                };
                self.open_descriptor(PageDescriptor::radio(
                    target.api_kind().to_string(),
                    seed_id,
                ));
            }
            QuickVerb::Favorite { on } => {
                self.bridge
                    .quick_favorite(target.api_kind().to_string(), target.id.clone(), on);
            }
            QuickVerb::RateAlbum { level } => {
                self.bridge
                    .quick_rate("album".to_string(), target.id, level);
            }
            QuickVerb::RateArtist { level } => {
                self.bridge
                    .quick_rate("artist".to_string(), target.id, level);
            }
            QuickVerb::GoToAlbum => {
                self.bridge.quick_go_album(target.song_id);
            }
            QuickVerb::GoToArtist => {
                self.bridge.quick_go_artist(target.album_id);
            }
            QuickVerb::PlayPlaylist => {
                // The quick verb plays the whole playlist from its head.
                self.bridge.quick_play_playlist(target.playlist_id, 0);
            }
            QuickVerb::DeletePlaylist => {
                self.bridge.delete_playlist(target.playlist_id);
            }
            QuickVerb::ShuffleArtist => {
                self.bridge.shuffle_artist(target.id);
            }
            QuickVerb::ShuffleAlbum => {
                self.bridge.shuffle_album(target.id);
            }
            QuickVerb::Download { on } => {
                if target.kind == RowKind::Artist {
                    self.bridge.download_artist(target.id, on);
                } else {
                    self.bridge.quick_download(
                        target.api_kind().to_string(),
                        target.id.clone(),
                        on,
                    );
                }
            }
            QuickVerb::SaveRadio
            | QuickVerb::ShuffleRadio
            | QuickVerb::DownloadRadio
            | QuickVerb::WipeLibrary
            | QuickVerb::WipeIndexes
            | QuickVerb::WipeCovers
            // Routed before the branch above.
            | QuickVerb::SelectSection
            | QuickVerb::ToggleSectionFold { .. } => {}
        }
    }

    /// The honest bulk-action toast for a visual selection: how many rows the
    /// action reached, plus the ones the virtual window never loaded (plan
    /// §3.2). The suffix wording matches `announce_yank`'s.
    fn selection_applied_toast(loaded: usize, missing: usize) -> String {
        format!(
            "Applied to {} {} ({} not loaded)",
            loaded,
            Self::rows_word(loaded),
            missing
        )
    }

    /// The whole-section bulk toast: the core resolved the section's full
    /// range, so the loaded-window shortfall no longer applies.
    fn selection_range_applied_toast(applied: usize) -> String {
        format!(
            "Applied to all {} {} (whole section)",
            applied,
            Self::rows_word(applied)
        )
    }

    /// Report the rows a bulk quick action could not reach. The loaded count is
    /// exactly the ids the target resolved, so only a virtualized library
    /// selection can have a shortfall; zero missing keeps the old silence.
    fn announce_selection_applied(&mut self, target: &AltTarget) {
        if target.missing_rows == 0 {
            return;
        }
        self.push_toast(
            Self::selection_applied_toast(target.ids.len(), target.missing_rows),
            None,
        );
    }

    pub(in crate::ui) fn on_modifiers_changed(
        &mut self,
        event: &gpui::ModifiersChangedEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let alt = event.modifiers.alt;
        // Every Ctrl/Shift/Super press also reports a modifiers change; only an
        // actual Alt transition touches the gesture, so an unchanged state must
        // not repaint the frame.
        if alt == self.alt_held {
            return;
        }
        if alt {
            self.alt_held = true;
            self.alt_arm();
        } else {
            self.alt_held = false;
            self.alt_release();
        }
        cx.notify();
    }

    /// Shift-H/L over the aimed tile: step a rating or rotate a multi-action
    /// slot. A rating step is pushed to the core immediately, so the header
    /// star row follows every increase/decrease instead of only the release
    /// commit (a clamped step sends nothing because the level did not change).
    pub(in crate::ui) fn alt_cycle(&mut self, delta: i32) {
        let Some(menu) = self.alt_menu.clone() else {
            return;
        };
        let before = self.alt.rating_value;
        if !self.alt.cycle(delta, &menu) {
            return;
        }
        if self.alt.rating_value == before {
            self.alt.discard_rating();
            return;
        }
        if let Some(verb) = self.alt.commit_rating(&menu) {
            self.dispatch_quick(verb);
        }
    }

    pub(in crate::ui) fn on_alt_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let shift = event.keystroke.modifiers.shift;
        let control = event.keystroke.modifiers.control;
        match key {
            "escape" => {
                self.alt.dismiss();
                self.alt_menu = None;
                self.animate_alt(0.0);
            }
            "h" if shift => {
                self.alt_cycle(-1);
            }
            "l" if shift => {
                self.alt_cycle(1);
            }
            "h" | "left" => {
                if let Some(menu) = self.alt_menu.clone() {
                    self.alt.aim(Direction::West, &menu, false);
                }
            }
            "j" if control => {
                self.alt_cycle(1);
            }
            "k" if control => {
                self.alt_cycle(-1);
            }
            "j" | "down" | "ctrl-j" => {
                if let Some(menu) = self.alt_menu.clone() {
                    self.alt.aim(Direction::South, &menu, false);
                }
            }
            "k" | "up" | "ctrl-k" => {
                if let Some(menu) = self.alt_menu.clone() {
                    self.alt.aim(Direction::North, &menu, false);
                }
            }
            "l" | "right" => {
                if let Some(menu) = self.alt_menu.clone() {
                    self.alt.aim(Direction::East, &menu, false);
                }
            }
            _ => {}
        }
        cx.notify();
    }
}

/// The quick-action target of one row. Pure (unlike the `AppRoot` wrappers)
/// so the row-kind mapping is unit-testable: an artist page's song rows must
/// carry their song/album ids so favorite, go-to-album and go-to-artist all
/// dispatch as songs, not as the album the row sits under.
pub(in crate::ui) fn alt_target_for_row(row: &Row) -> AltTarget {
    AltTarget {
        kind: row.kind,
        id: row.id.clone(),
        album_id: row.album_id.clone(),
        song_id: row.song_id.clone(),
        playlist_id: if row.kind == RowKind::Playlist {
            row.id.clone()
        } else {
            String::new()
        },
        radio_seed_kind: String::new(),
        radio_seed_id: String::new(),
        ids: vec![row.id.clone()],
        selection: false,
        section: None,
        range: None,
        missing_rows: 0,
    }
}

/// Whether a whole-section selection can be treated as fully favourite.
///
/// The loaded rows can only answer for themselves: when the core range path
/// will resolve the section and rows are still outside the live window, their
/// star state is unknown, so the conservative direction (star) wins. Starring
/// an already-starred row is a no-op, while unstarring an unknown range could
/// silently clear favourites the user never saw (W4).
fn selection_all_starred(
    loaded_all_starred: bool,
    missing_rows: usize,
    range: Option<SelectionRange>,
) -> bool {
    if missing_rows > 0 && range.is_some() {
        return false;
    }
    loaded_all_starred
}

/// The Alt target of a whole-section visual selection whose rows are all
/// outside the live row window (W1).
///
/// Segment 4's core request resolves the section from `range`, so the bulk
/// board must arm even though no row id is loaded. The star direction is the
/// conservative one because none of the rows' star state is known, and `ids`
/// stays empty: only the range path may dispatch this target.
fn unloaded_section_target(
    scope: Scope,
    range: SelectionRange,
    missing_rows: usize,
) -> Option<(QuickMenu, AltTarget)> {
    let kind = scope_row_kind(scope)?;
    Some((
        QuickMenu::selection(AppRoot::quick_kind(kind), false),
        AltTarget {
            kind,
            id: String::new(),
            album_id: String::new(),
            song_id: String::new(),
            playlist_id: String::new(),
            radio_seed_kind: String::new(),
            radio_seed_id: String::new(),
            ids: Vec::new(),
            selection: true,
            section: None,
            range: Some(range),
            missing_rows,
        },
    ))
}

/// What one quick verb does when the board was armed on a section header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum SectionAction {
    Select,
    ToggleFold,
    Bulk(SectionBulkVerb),
}

/// The section action a verb performs, or `None` when the verb is row- or
/// selection-scoped. Kept pure so the dispatch seam is testable without an
/// `AppRoot`: a header target + a `Some` action is the only route into the
/// section handlers, so row/selection verbs can never double-fire.
pub(in crate::ui) fn section_action(verb: QuickVerb) -> Option<SectionAction> {
    match verb {
        QuickVerb::SelectSection => Some(SectionAction::Select),
        QuickVerb::ToggleSectionFold { .. } => Some(SectionAction::ToggleFold),
        QuickVerb::AddToQueue => Some(SectionAction::Bulk(SectionBulkVerb::AddToQueue)),
        QuickVerb::Download { .. } => Some(SectionAction::Bulk(SectionBulkVerb::Download)),
        QuickVerb::StartRadio
        | QuickVerb::Favorite { .. }
        | QuickVerb::RateAlbum { .. }
        | QuickVerb::RateArtist { .. }
        | QuickVerb::GoToArtist
        | QuickVerb::GoToAlbum
        | QuickVerb::PlayPlaylist
        | QuickVerb::DeletePlaylist
        | QuickVerb::ShuffleArtist
        | QuickVerb::ShuffleAlbum
        | QuickVerb::SaveRadio
        | QuickVerb::ShuffleRadio
        | QuickVerb::DownloadRadio
        | QuickVerb::WipeLibrary
        | QuickVerb::WipeIndexes
        | QuickVerb::WipeCovers => None,
    }
}

/// The range-dispatched form of a bulk quick verb, or `None` when the verb has
/// no backend range path. Add to Queue and Favorite resolve every row kind the
/// same way; Download keeps artist rows on the per-id path because their
/// container action (`download_artist`) is not a per-item body the range
/// request can reuse, so an Artists-scope selection keeps the per-id loop and
/// its honest "not loaded" toast.
fn bulk_quick_verb(verb: QuickVerb, kind: RowKind) -> Option<BulkQuickVerb> {
    match verb {
        QuickVerb::AddToQueue => Some(BulkQuickVerb::AddToQueue),
        QuickVerb::Favorite { on } => Some(BulkQuickVerb::Favorite { on }),
        QuickVerb::Download { on } if !matches!(kind, RowKind::Artist | RowKind::Playlist) => {
            Some(BulkQuickVerb::Download { on })
        }
        QuickVerb::StartRadio
        | QuickVerb::RateAlbum { .. }
        | QuickVerb::RateArtist { .. }
        | QuickVerb::GoToArtist
        | QuickVerb::GoToAlbum
        | QuickVerb::PlayPlaylist
        | QuickVerb::DeletePlaylist
        | QuickVerb::ShuffleArtist
        | QuickVerb::ShuffleAlbum
        | QuickVerb::SaveRadio
        | QuickVerb::ShuffleRadio
        | QuickVerb::DownloadRadio
        | QuickVerb::WipeLibrary
        | QuickVerb::WipeIndexes
        | QuickVerb::WipeCovers
        | QuickVerb::Download { .. }
        | QuickVerb::SelectSection
        | QuickVerb::ToggleSectionFold { .. } => None,
    }
}

/// The Alt board for a focused section header. The live projection supplies the
/// fold state (so a header whose section reloaded still shows its real state)
/// and whether the section may fold at all (the queue's pinned active track
/// cannot). `downloadable` is false for a library playlist section, whose rows
/// have no downloadable container.
fn section_alt_hit(
    surface: FoldSurface,
    sections: &SectionIndex,
    section_idx: usize,
    downloadable: bool,
) -> Option<(QuickMenu, AltTarget)> {
    let section = sections.section(section_idx)?;
    Some((
        QuickMenu::section(
            sections.is_foldable(section_idx),
            sections.is_folded(section_idx),
            downloadable,
        ),
        AltTarget::for_section(surface, section_idx, section),
    ))
}

/// Position of `anchor` among the selected data indices. A header cursor
/// anchors on its section start, which can sit just outside the selected rows
/// (the range may end on the header); fall back to the nearest selected row so
/// the quick menu never jumps to the first row of the range.
fn nearest_selected(indices: &[usize], anchor: usize) -> usize {
    indices
        .iter()
        .position(|index| *index == anchor)
        .or_else(|| indices.iter().position(|index| *index > anchor))
        .unwrap_or_else(|| indices.len().saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Section, SectionKind};
    use crate::ui::quick_actions::QuickSlot;
    use crate::ui::state::{Row, RowKind};

    fn section(label: &str, data_start: usize, count: usize) -> Section {
        Section {
            label: label.to_string(),
            kind: SectionKind::Letter,
            data_start,
            count,
        }
    }

    fn slot(menu: &QuickMenu, direction: Direction) -> &QuickSlot {
        menu.slot(direction).expect("section board tile")
    }

    fn row(kind: RowKind, id: &str, album_id: &str, song_id: &str) -> Row {
        Row {
            item: crate::model::ItemMeta {
                id: id.to_string(),
                title: String::new(),
                cover_url: String::new(),
                cover_remote: String::new(),
                album_id: album_id.to_string(),
            },
            track: String::new(),
            disc_number: None,
            kind,
            subtitle: String::new(),
            meta: String::new(),
            song_id: song_id.to_string(),
            starred: false,
            rating: 0,
        }
    }

    #[test]
    fn section_targets_carry_the_live_section_span() {
        let target = AltTarget::for_section(FoldSurface::Page, 2, &section("Disc 2", 7, 5));
        assert_eq!(
            target.section,
            Some(AltSectionTarget {
                surface: FoldSurface::Page,
                section_idx: 2,
                data_start: 7,
                count: 5,
            })
        );
        // Only section verbs read the target: the row identity stays empty.
        assert_eq!(target.kind, RowKind::Song);
        assert!(!target.selection);
        assert!(target.ids.is_empty());
        assert!(target.id.is_empty() && target.song_id.is_empty());
        assert_eq!(target.range, None);
        assert_eq!(target.missing_rows, 0);
    }

    #[test]
    fn section_alt_hit_reads_the_surface_fold_state() {
        let mut sections = SectionIndex::new(6, vec![section("A", 0, 2), section("B", 2, 4)]);
        let (menu, target) = section_alt_hit(FoldSurface::Library, &sections, 0, true)
            .expect("section A has a board");
        assert_eq!(
            slot(&menu, Direction::North).actions,
            vec![QuickVerb::SelectSection]
        );
        // The bulk verbs never depend on fold state; only East changes.
        assert_eq!(
            slot(&menu, Direction::South).actions,
            vec![QuickVerb::AddToQueue]
        );
        assert_eq!(
            slot(&menu, Direction::West).actions,
            vec![QuickVerb::Download { on: true }]
        );
        assert!(!menu.is_disabled(Direction::East), "A is foldable");
        assert_eq!(slot(&menu, Direction::East).label, "Collapse Section");
        assert_eq!(
            target
                .section
                .map(|hit| (hit.surface, hit.section_idx, hit.data_start, hit.count)),
            Some((FoldSurface::Library, 0, 0, 2))
        );

        // A folded header offers to expand again; its bulk neighbours do not
        // change.
        sections.set_folded(1, true);
        let (menu, _) = section_alt_hit(FoldSurface::Library, &sections, 1, true)
            .expect("section B has a board");
        assert_eq!(slot(&menu, Direction::East).label, "Expand Section");
        assert_eq!(slot(&menu, Direction::East).icon, "unfold-more.svg");
        assert_eq!(
            slot(&menu, Direction::South).actions,
            vec![QuickVerb::AddToQueue]
        );
        assert_eq!(
            slot(&menu, Direction::West).actions,
            vec![QuickVerb::Download { on: true }]
        );

        assert!(section_alt_hit(FoldSurface::Library, &sections, 9, true).is_none());
    }

    #[test]
    fn playlist_section_board_disables_download_but_keeps_the_bulk_queue() {
        let sections = SectionIndex::new(2, vec![section("A", 0, 2)]);
        let (menu, _) = section_alt_hit(FoldSurface::Library, &sections, 0, false)
            .expect("the playlist letter has a board");
        assert!(
            menu.is_disabled(Direction::West),
            "playlist rows have no downloadable container"
        );
        assert!(!menu.is_disabled(Direction::South));
        assert!(!menu.is_disabled(Direction::North));
        assert!(!menu.is_disabled(Direction::East));
    }

    #[test]
    fn only_section_verbs_map_to_a_section_action() {
        assert_eq!(
            section_action(QuickVerb::SelectSection),
            Some(SectionAction::Select)
        );
        assert_eq!(
            section_action(QuickVerb::ToggleSectionFold { folded: false }),
            Some(SectionAction::ToggleFold)
        );
        assert_eq!(
            section_action(QuickVerb::AddToQueue),
            Some(SectionAction::Bulk(SectionBulkVerb::AddToQueue))
        );
        assert_eq!(
            section_action(QuickVerb::Download { on: true }),
            Some(SectionAction::Bulk(SectionBulkVerb::Download))
        );
        // Row/selection verbs never take the section path, so a header target
        // cannot double-fire them.
        for verb in [
            QuickVerb::StartRadio,
            QuickVerb::Favorite { on: true },
            QuickVerb::RateAlbum { level: 3 },
            QuickVerb::RateArtist { level: 3 },
            QuickVerb::GoToArtist,
            QuickVerb::GoToAlbum,
            QuickVerb::PlayPlaylist,
            QuickVerb::DeletePlaylist,
            QuickVerb::ShuffleArtist,
            QuickVerb::ShuffleAlbum,
            QuickVerb::SaveRadio,
            QuickVerb::ShuffleRadio,
            QuickVerb::DownloadRadio,
            QuickVerb::WipeLibrary,
            QuickVerb::WipeIndexes,
            QuickVerb::WipeCovers,
        ] {
            assert_eq!(section_action(verb), None, "{verb:?}");
        }
    }

    #[test]
    fn queue_now_playing_board_only_disables_the_fold_verb() {
        let queue = SectionIndex::queue(4, 1);
        let (menu, target) = section_alt_hit(FoldSurface::Queue, &queue, 1, true)
            .expect("the active track section has a board");
        assert_eq!(
            slot(&menu, Direction::North).actions,
            vec![QuickVerb::SelectSection]
        );
        assert_eq!(
            slot(&menu, Direction::South).actions,
            vec![QuickVerb::AddToQueue]
        );
        assert_eq!(
            slot(&menu, Direction::West).actions,
            vec![QuickVerb::Download { on: true }]
        );
        assert!(
            menu.is_disabled(Direction::East),
            "Now Playing must never fold"
        );
        assert_eq!(
            target.section.map(|hit| (hit.surface, hit.section_idx)),
            Some((FoldSurface::Queue, 1))
        );
    }

    #[test]
    fn nearest_selected_finds_the_anchor_or_the_next_row() {
        assert_eq!(nearest_selected(&[3, 4, 5], 4), 1);
        assert_eq!(nearest_selected(&[3, 4, 5], 1), 0);
        assert_eq!(nearest_selected(&[3, 4, 5], 9), 2);
        assert_eq!(nearest_selected(&[], 0), 0);
    }

    #[test]
    fn artist_page_rows_keep_their_quick_action_ids() {
        // `PageKind::Artist` / `ArtistScope::Albums` row.
        let album = alt_target_for_row(&row(RowKind::Album, "al", "al", ""));
        assert_eq!(album.kind, RowKind::Album);
        assert_eq!((album.id.as_str(), album.album_id.as_str()), ("al", "al"));
        assert_eq!(album.song_id, "");
        // `PageKind::Artist` / `ArtistScope::Songs` row: the ids must name the
        // song, with its album kept for the go-to-album/artist verbs.
        let song = alt_target_for_row(&row(RowKind::Song, "s1", "al", "s1"));
        assert_eq!(song.kind, RowKind::Song);
        assert_eq!((song.id.as_str(), song.song_id.as_str()), ("s1", "s1"));
        assert_eq!(song.album_id, "al");
        assert_eq!(song.ids, vec!["s1".to_string()]);
        assert!(!song.selection);
    }

    #[test]
    fn an_all_unloaded_whole_section_selection_arms_the_range_board() {
        let range = crate::ui::SelectionRange {
            scope: Scope::Albums,
            order: 2,
            start: 40,
            count: 800,
        };
        let (menu, target) =
            unloaded_section_target(Scope::Albums, range, 800).expect("windowed scope");
        assert!(target.selection);
        assert!(target.ids.is_empty(), "only the core range resolves ids");
        assert_eq!(target.kind, RowKind::Album);
        assert_eq!(target.range, Some(range));
        assert_eq!(target.missing_rows, 800);
        assert!(target.section.is_none());
        // Conservative direction: none of the unloaded rows' star state is
        // known, so the south verb stars instead of unstaring.
        assert_eq!(
            slot(&menu, Direction::South).actions,
            vec![QuickVerb::Favorite { on: true }]
        );
        // The row kind follows the live scope, not the captured range.
        let songs = crate::ui::SelectionRange {
            scope: Scope::Songs,
            ..range
        };
        assert_eq!(
            unloaded_section_target(Scope::Songs, songs, 3).map(|(_, target)| target.kind),
            Some(RowKind::Song)
        );
        // Playlists are loaded whole in the UI and never range-dispatch.
        assert!(unloaded_section_target(Scope::Playlists, range, 3).is_none());
    }

    #[test]
    fn an_incomplete_range_keeps_the_conservative_star_direction() {
        let range = crate::ui::SelectionRange {
            scope: Scope::Songs,
            order: 0,
            start: 0,
            count: 12,
        };
        assert!(
            !selection_all_starred(true, 3, Some(range)),
            "the unloaded rows may be unstarred"
        );
        assert!(
            selection_all_starred(true, 0, Some(range)),
            "a fully loaded range trusts its rows"
        );
        assert!(
            selection_all_starred(true, 3, None),
            "without a range only the loaded ids dispatch"
        );
        assert!(!selection_all_starred(false, 0, None));
    }

    #[test]
    fn only_the_three_bulk_verbs_convert_to_a_range_request() {
        // Add to Queue and Favorite resolve every library row kind the same
        // way, so they always have a backend range form.
        for kind in [RowKind::Song, RowKind::Album, RowKind::Artist] {
            assert_eq!(
                bulk_quick_verb(QuickVerb::AddToQueue, kind),
                Some(BulkQuickVerb::AddToQueue)
            );
            assert_eq!(
                bulk_quick_verb(QuickVerb::Favorite { on: true }, kind),
                Some(BulkQuickVerb::Favorite { on: true })
            );
            assert_eq!(
                bulk_quick_verb(QuickVerb::Favorite { on: false }, kind),
                Some(BulkQuickVerb::Favorite { on: false })
            );
        }
        // Song/album downloads share the per-item body the range path fans out.
        for kind in [RowKind::Song, RowKind::Album] {
            assert_eq!(
                bulk_quick_verb(QuickVerb::Download { on: true }, kind),
                Some(BulkQuickVerb::Download { on: true })
            );
            assert_eq!(
                bulk_quick_verb(QuickVerb::Download { on: false }, kind),
                Some(BulkQuickVerb::Download { on: false })
            );
        }
        // An artist download runs the whole-discography container action, so
        // the range path keeps that selection on the per-id loop.
        assert_eq!(
            bulk_quick_verb(QuickVerb::Download { on: true }, RowKind::Artist),
            None
        );
        // Every non-bulk verb stays out of the range dispatch.
        for verb in [
            QuickVerb::StartRadio,
            QuickVerb::RateAlbum { level: 3 },
            QuickVerb::RateArtist { level: 3 },
            QuickVerb::GoToArtist,
            QuickVerb::GoToAlbum,
            QuickVerb::PlayPlaylist,
            QuickVerb::DeletePlaylist,
            QuickVerb::ShuffleArtist,
            QuickVerb::ShuffleAlbum,
            QuickVerb::SaveRadio,
            QuickVerb::ShuffleRadio,
            QuickVerb::DownloadRadio,
            QuickVerb::WipeLibrary,
            QuickVerb::WipeIndexes,
            QuickVerb::WipeCovers,
            QuickVerb::SelectSection,
            QuickVerb::ToggleSectionFold { folded: false },
        ] {
            assert_eq!(bulk_quick_verb(verb, RowKind::Song), None, "{verb:?}");
        }
    }

    #[test]
    fn selection_range_toast_reports_the_whole_section() {
        assert_eq!(
            AppRoot::selection_range_applied_toast(812),
            "Applied to all 812 rows (whole section)"
        );
        assert_eq!(
            AppRoot::selection_range_applied_toast(1),
            "Applied to all 1 row (whole section)"
        );
    }

    #[test]
    fn selection_applied_toast_pluralizes_the_loaded_rows() {
        assert_eq!(
            AppRoot::selection_applied_toast(12, 3),
            "Applied to 12 rows (3 not loaded)"
        );
        assert_eq!(
            AppRoot::selection_applied_toast(200, 1),
            "Applied to 200 rows (1 not loaded)"
        );
    }

    #[test]
    fn selection_applied_toast_uses_the_singular_for_one_loaded_row() {
        assert_eq!(
            AppRoot::selection_applied_toast(1, 2),
            "Applied to 1 row (2 not loaded)"
        );
        assert_eq!(
            AppRoot::selection_applied_toast(1, 1),
            "Applied to 1 row (1 not loaded)"
        );
        // The caller only pushes the toast when rows are missing, so a fully
        // loaded range stays silent.
    }
}
