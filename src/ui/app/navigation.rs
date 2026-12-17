//! List/page/queue navigation, windowing, scroll follow and cover preload.

use super::super::*;

use crate::bridge::BulkQuickVerb;

impl AppRoot {
    /// Upper bound for one library window fetch. A viewport can span a folded
    /// 5,000-row section between two unfolded sections; fetching the whole raw
    /// span would make one LibraryWindow frame needlessly huge.
    const MAX_WINDOW_FETCH: usize = 400;

    /// Backoff after a failed window query before the same span is retried.
    pub(in crate::ui) const WINDOW_RETRY_S: f64 = 0.75;

    /// A reply that never arrives is retried after this long instead of
    /// wedging its painted rows as permanent holes.
    const WINDOW_FETCH_TIMEOUT_S: f64 = 2.0;

    pub(in crate::ui) fn reload(&mut self) {
        if let Some(covers) = COVERS.get()
            && let Ok(mut covers) = covers.lock()
        {
            covers.clear();
        }
        // A sync/reconnect reload keeps the logical focus; scope/order
        // changes clear the pending anchor before calling this.
        if self.pending_library_focus.is_none() {
            self.pending_library_focus = self.view.focused_slot();
        }
        self.view.loading = true;
        self.view.rows.clear();
        self.view.sections = SectionIndex::default();
        self.library_window_retry_at.clear();
        self.warm.clear();
        self.preloaded = false;
        self.marks.signature = None;
        // The core owns the generation counter; it arrives with the events.
        self.generation = 0;
        self.bridge.load_library(self.view.scope, self.view.order);
    }

    /// Session fold labels for the current library scope/order.
    pub(in crate::ui) fn library_fold_labels(&self) -> std::collections::HashSet<String> {
        self.library_folds
            .get(&library_fold_key(self.view.scope, self.view.order))
            .cloned()
            .unwrap_or_default()
    }

    /// Re-apply session fold memory to a freshly installed projection.
    pub(in crate::ui) fn apply_library_folds(&mut self) {
        let labels = self.library_fold_labels();
        self.view.apply_folds(&labels);
        // The fold projection just changed under the animation store: seed a
        // new library surface settled, keep every surviving label's in-flight
        // animation, and animate a surviving label whose target changed.
        self.reconcile_library_fold_motion();
    }

    /// Re-project the library fold animation after its sections changed.
    pub(in crate::ui) fn reconcile_library_fold_motion(&mut self) {
        self.library_fold_motion.reconcile(
            (self.view.scope, self.view.order),
            &self.view.sections,
            &self.clock,
        );
    }

    /// Persist the current library projection's fold labels after a restore
    /// or reveal unfolded a section.
    pub(in crate::ui) fn remember_library_folds(&mut self) {
        let labels = self.view.sections.folded_labels();
        let key = library_fold_key(self.view.scope, self.view.order);
        if labels.is_empty() {
            self.library_folds.remove(&key);
        } else {
            self.library_folds.insert(key, labels);
        }
    }

    /// Re-project the page fold animation after its sections changed.
    pub(in crate::ui) fn reconcile_page_fold_motion(&mut self) {
        let Some(page) = self.page.as_ref() else {
            return;
        };
        let key = page_motion_key(page);
        self.page_fold_motion
            .reconcile(key, &page.sections, &self.clock);
    }

    /// Session fold labels for one page identity/view. The `Event::Page`
    /// handler passes the payload's view (guaranteed to equal the open page's
    /// view by its staleness guard); everything else uses the open page's
    /// view.
    pub(in crate::ui) fn page_fold_labels(
        &self,
        descriptor: &PageDescriptor,
        artist_view: Option<state::ArtistView>,
    ) -> std::collections::HashSet<String> {
        self.page_folds
            .get(&page_fold_key(descriptor, artist_view))
            .cloned()
            .unwrap_or_default()
    }

    /// Persist the open page's fold labels after a restore/reveal.
    pub(in crate::ui) fn remember_page_folds(&mut self) {
        let Some(page) = self.page.as_ref() else {
            return;
        };
        let key = page_fold_key(&page.descriptor, page.artist_view);
        let labels = page.sections.folded_labels();
        if labels.is_empty() {
            self.page_folds.remove(&key);
        } else {
            self.page_folds.insert(key, labels);
        }
    }

    /// Toggle one library section and remember it for this scope/order.
    ///
    /// `from_keyboard` clears the pointer-hovered header: a fold shifts every
    /// display index after it, so a stale hovered index would highlight a
    /// different section until the pointer moves. The click path keeps its
    /// hover because the pointer is still on the header it clicked.
    pub(in crate::ui) fn toggle_library_fold(&mut self, section_idx: usize, from_keyboard: bool) {
        if self.view.sections.section(section_idx).is_none() {
            return;
        }
        if from_keyboard {
            self.hovered_section = None;
        }
        // Folding shifts every painted index after the header. Keep the
        // logical focus and the visual range on the same data rows instead of
        // letting their display indices silently retarget.
        let focus = self.view.focused_slot();
        let selection_anchor = self.view.selection_anchor_data();
        self.view.sections.toggle_fold(section_idx);
        let labels = self.view.sections.folded_labels();
        let key = library_fold_key(self.view.scope, self.view.order);
        if labels.is_empty() {
            self.library_folds.remove(&key);
        } else {
            self.library_folds.insert(key, labels);
        }
        if let Some(slot) = focus {
            self.view.restore_focused_slot(&slot);
        }
        self.view.restore_selection_anchor(selection_anchor);
        self.view.select_display(self.view.list.cursor);
        self.library_fold_motion
            .on_toggle(section_idx, &self.view.sections, &self.clock);
        // Glide immediately (a clamped bottom edge should ease, not snap),
        // then re-target once the post-fold layout is measured.
        arm_fold_follow(self, FoldSurface::Library);
        self.follow_library(true);
        self.ensure_library_window();
    }

    pub(in crate::ui) fn follow_library(&mut self, animated: bool) {
        self.clock.tick();
        state::follow_rows(
            &mut self.library_scroll,
            &self.view.sections,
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
        state::follow_rows(
            &mut self.page_scroll_modal,
            &page.sections,
            page.display_scroll_target(),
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

    /// The queue projection with session fold memory applied.
    pub(in crate::ui) fn queue_sections(&self) -> SectionIndex {
        let mut sections = SectionIndex::queue(self.player.len(), self.player.index());
        sections.apply_folded_labels(&self.queue_folds);
        sections
    }

    /// Re-project the logical queue focus after the queue/sections changed.
    pub(in crate::ui) fn sync_queue_cursor(&mut self) {
        let sections = self.queue_sections();
        // A track advance or queue edit moves the Played/Now Playing/Up Next
        // boundaries: re-project the visual range onto the same data rows.
        if let Some(previous) = self.queue_sections_prev.as_ref()
            && *previous != sections
        {
            let anchor =
                remap_selection_anchor(previous, &sections, self.queue_list.selection.anchor());
            if let Some(anchor) = anchor {
                self.queue_list.selection.set_anchor(Some(anchor));
            }
        }
        self.queue_sections_prev = Some(sections.clone());
        let cursor = match &self.queue_focus {
            Some(FocusedSlot::Header(label)) => {
                sections.header_display_for_label(label).unwrap_or(0)
            }
            Some(FocusedSlot::Item(data_idx)) => sections.data_to_display(*data_idx),
            None => self.queue_list.cursor,
        };
        self.queue_list.select(cursor, sections.display_len());
        // The queue has at most three sections, so a per-frame reconcile is
        // cheap. Label-keyed reconciliation keeps "Up Next" animating across a
        // track advance that inserts "Played" and shifts every later section.
        self.queue_fold_motion.reconcile((), &sections, &self.clock);
    }

    pub(in crate::ui) fn toggle_queue_fold(&mut self, section_idx: usize, from_keyboard: bool) {
        let sections = self.queue_sections();
        if !sections.is_foldable(section_idx) {
            // The active track must always stay visible.
            return;
        }
        if from_keyboard {
            self.hovered_section = None;
        }
        let selection_anchor = self.queue_selection_anchor_data();
        let mut sections = self.queue_sections();
        sections.toggle_fold(section_idx);
        let labels = sections.folded_labels();
        if labels.is_empty() {
            self.queue_folds.clear();
        } else {
            self.queue_folds = labels;
        }
        self.queue_fold_motion
            .on_toggle(section_idx, &sections, &self.clock);
        self.sync_queue_cursor();
        self.restore_queue_selection_anchor(selection_anchor);
        arm_fold_follow(self, FoldSurface::Queue);
        self.follow_queue(true);
    }

    /// The live section projection of one Alt fold surface, cloned so an Alt
    /// target captured at arm time can be validated before anything mutates.
    ///
    /// `None` when the surface has no projection or its sections no longer
    /// describe the surface's data rows (a reload is in flight): both callers
    /// must drop the stale Alt target instead of acting on the old spans.
    fn surface_sections(&self, surface: FoldSurface) -> Option<SectionIndex> {
        match surface {
            FoldSurface::Library => {
                let sections = self.view.sections.clone();
                (sections.data_len() == self.view.rows.count).then_some(sections)
            }
            FoldSurface::Page => {
                let page = self.page.as_ref()?;
                let sections = page.sections.clone();
                (sections.data_len() == page.rows.len()).then_some(sections)
            }
            FoldSurface::Queue => Some(self.queue_sections()),
        }
    }

    /// Toggle one section's fold from its captured Alt target (S6).
    ///
    /// The target is re-validated against the live projection first, exactly
    /// like [`Self::select_section_visual`]: a library reload, page switch or
    /// queue edit while Alt was held invalidates the captured span, and the
    /// toggle drops instead of folding whichever section now lives at
    /// `section_idx`. The per-surface toggles keep their animation, persistence
    /// and follow behaviour.
    pub(in crate::ui) fn toggle_section_target(&mut self, target: AltSectionTarget) {
        let Some(sections) = self.surface_sections(target.surface) else {
            return;
        };
        if !section_target_current(&sections, target) {
            // The surface reloaded while Alt was held: the captured span no
            // longer describes this section.
            self.push_toast("The section changed; try again".to_string(), None);
            return;
        }
        match target.surface {
            FoldSurface::Library => self.toggle_library_fold(target.section_idx, true),
            FoldSurface::Page => self.toggle_page_fold(target.section_idx, true),
            FoldSurface::Queue => self.toggle_queue_fold(target.section_idx, true),
        }
    }

    /// Apply one bulk quick action to a whole section header target
    /// (`South` adds the section to the queue, `West` downloads it).
    ///
    /// Library sections with a windowed reader go through the core's whole-range
    /// request, so a section larger than the loaded row window still covers
    /// every row; page and queue sections are fully in RAM and are applied row
    /// by row. Artists-scope downloads keep their per-row download policy, so
    /// that direction applies to the loaded rows and reports the shortfall.
    pub(in crate::ui) fn section_bulk_action(
        &mut self,
        target: AltSectionTarget,
        verb: SectionBulkVerb,
    ) {
        let Some(sections) = self.surface_sections(target.surface) else {
            return;
        };
        if !section_target_current(&sections, target) {
            // A reload during the Alt hold: never act on a shifted span.
            self.push_toast("The section changed; try again".to_string(), None);
            return;
        }
        let Some(section) = sections.section(target.section_idx) else {
            return;
        };
        let (data_start, count, label) = (section.data_start, section.count, section.label.clone());
        match target.surface {
            FoldSurface::Library => self.section_bulk_library(data_start, count, &label, verb),
            FoldSurface::Page => self.section_bulk_page(data_start, count, &label, verb),
            FoldSurface::Queue => self.section_bulk_queue(data_start, count, &label, verb),
        }
    }

    /// Library half of [`Self::section_bulk_action`]: prefer the core's
    /// whole-range request (the one a whole-section visual selection uses) and
    /// fall back to the loaded row window only where the scope has no range
    /// verb (Playlists, Artists downloads).
    fn section_bulk_library(
        &mut self,
        data_start: usize,
        count: usize,
        label: &str,
        verb: SectionBulkVerb,
    ) {
        // Playlist rows have no downloadable container. The board disables the
        // tile, and this guard keeps a staged target from fanning out one
        // failing quick-download request per playlist.
        if matches!(verb, SectionBulkVerb::Download) && self.view.scope == Scope::Playlists {
            self.push_toast("Playlists can't be downloaded".to_string(), None);
            return;
        }
        if let Some(bulk) = library_section_bulk_verb(self.view.scope, verb) {
            self.bridge.quick_selection_range(
                self.view.scope,
                self.view.order,
                data_start,
                count,
                bulk,
            );
            self.push_toast(section_bulk_toast(label, count, 0, verb), None);
            return;
        }
        let end = data_start.saturating_add(count);
        let rows: Vec<(RowKind, String)> = (data_start..end)
            .filter_map(|index| {
                self.view
                    .rows
                    .get(index)
                    .map(|row| (row.kind, row.id.clone()))
            })
            .collect();
        let applied = self.apply_section_rows(&rows, verb);
        self.announce_section_bulk(label, applied, count.saturating_sub(applied), verb);
    }

    /// Page half of [`Self::section_bulk_action`]: page rows are fully in RAM.
    fn section_bulk_page(
        &mut self,
        data_start: usize,
        count: usize,
        label: &str,
        verb: SectionBulkVerb,
    ) {
        let Some(page) = self.page.as_ref() else {
            return;
        };
        let end = data_start.saturating_add(count).min(page.rows.len());
        let start = data_start.min(end);
        let rows: Vec<(RowKind, String)> = page.rows[start..end]
            .iter()
            .map(|row| (row.kind, row.id.clone()))
            .collect();
        let applied = self.apply_section_rows(&rows, verb);
        self.announce_section_bulk(label, applied, count.saturating_sub(applied), verb);
    }

    /// Queue-drawer half of [`Self::section_bulk_action`]: every queue row is a
    /// song, so both verbs map directly.
    fn section_bulk_queue(
        &mut self,
        data_start: usize,
        count: usize,
        label: &str,
        verb: SectionBulkVerb,
    ) {
        let queue = self.player.queue();
        let end = data_start.saturating_add(count).min(queue.len());
        let start = data_start.min(end);
        let rows: Vec<(RowKind, String)> = queue[start..end]
            .iter()
            .map(|track| (RowKind::Song, track.id.clone()))
            .collect();
        let applied = self.apply_section_rows(&rows, verb);
        self.announce_section_bulk(label, applied, count.saturating_sub(applied), verb);
    }

    /// Dispatch one bulk verb over explicit rows and return how many rows were
    /// actually handed to the core (empty ids are skipped).
    ///
    /// A section shares one row kind on every surface, so "add to queue"
    /// batches into a single paste request at the queue end; downloads still go
    /// one id per request (the per-item body is what applies the container
    /// policy for an album or artist row), matching the visual-selection path.
    fn apply_section_rows(&self, rows: &[(RowKind, String)], verb: SectionBulkVerb) -> usize {
        let rows: Vec<&(RowKind, String)> = rows.iter().filter(|(_, id)| !id.is_empty()).collect();
        if rows.is_empty() {
            return 0;
        }
        match verb {
            SectionBulkVerb::AddToQueue => {
                let kind = rows[0].0;
                if rows.iter().all(|(row_kind, _)| *row_kind == kind) {
                    let ids: Vec<String> = rows.iter().map(|(_, id)| id.clone()).collect();
                    _ = self.bridge.paste_queue(
                        kind.api_kind().to_string(),
                        ids,
                        self.player.len(),
                    );
                } else {
                    for (kind, id) in &rows {
                        _ = self
                            .bridge
                            .quick_queue_add(kind.api_kind().to_string(), id.clone());
                    }
                }
            }
            SectionBulkVerb::Download => {
                for (kind, id) in &rows {
                    // Artist downloads run the container policy, exactly like
                    // the per-row quick action.
                    if *kind == RowKind::Artist {
                        _ = self.bridge.download_artist(id.clone(), true);
                    } else {
                        _ = self.bridge.quick_download(
                            kind.api_kind().to_string(),
                            id.clone(),
                            true,
                        );
                    }
                }
            }
        }
        rows.len()
    }

    /// Announce a section bulk action, or explain why the loaded window had
    /// nothing to act on.
    fn announce_section_bulk(
        &mut self,
        label: &str,
        applied: usize,
        missing: usize,
        verb: SectionBulkVerb,
    ) {
        if applied == 0 && missing > 0 {
            self.push_toast(
                format!("No rows loaded for “{label}” — Select Section first"),
                None,
            );
            return;
        }
        if applied == 0 {
            return;
        }
        self.push_toast(section_bulk_toast(label, applied, missing, verb), None);
    }

    /// Visual-select a whole section from its Alt target (plan §2.1).
    ///
    /// The target is re-validated against the live projection first: a library
    /// reload, page switch or queue edit while Alt was held invalidates the
    /// captured section span and the action drops instead of selecting the
    /// wrong rows. A folded section is unfolded through the regular animated
    /// toggle before selecting, then the range is anchored on the section's last
    /// item and the cursor parked on its first item so a long section never
    /// jumps the viewport away from its header.
    pub(in crate::ui) fn select_section_visual(&mut self, target: AltSectionTarget) {
        let Some(sections) = self.surface_sections(target.surface) else {
            return;
        };
        if !section_target_current(&sections, target) {
            // The surface reloaded while Alt was held: the captured span no
            // longer describes this section.
            return;
        }
        let Some(section) = sections.section(target.section_idx) else {
            return;
        };
        let label = section.label.clone();
        let data_start = section.data_start;
        let count = section.count;
        let folded = sections.is_folded(target.section_idx);
        if folded {
            // Unfold before selecting: the fold toggle re-projects the cursor
            // and visual range, and painted items are only contiguous once the
            // section is open.
            self.toggle_section_target(target);
        }
        // Project the span again: unfolding shifted the later display indices.
        let Some(sections) = self.surface_sections(target.surface) else {
            return;
        };
        let Some((first_disp, last_disp)) = sections.section_display_endpoints(target.section_idx)
        else {
            return;
        };
        self.visual_mode = true;
        match target.surface {
            FoldSurface::Library => {
                self.view.list.selection.clear();
                self.view.list.selection.start(last_disp);
                self.view.select_display(first_disp);
            }
            FoldSurface::Page => {
                if let Some(page) = self.page.as_mut() {
                    page.list.selection.clear();
                    page.list.selection.start(last_disp);
                    page.select_display(first_disp);
                }
            }
            FoldSurface::Queue => {
                self.queue_list.selection.clear();
                self.queue_list.selection.start(last_disp);
                self.queue_list.select(first_disp, sections.display_len());
                self.queue_focus = FocusedSlot::at(&sections, self.queue_list.cursor);
            }
        }
        // A fold already armed its deferred post-layout follow; it re-targets
        // the viewport on the measured layout, so only an already-unfolded
        // section follows here.
        let fold_pending = self.pending_fold_follow.is_some();
        match target.surface {
            FoldSurface::Library => {
                // Segment 3: claim the section's RowWindow band here so the
                // follow-up Alt bulk hold can see every row loaded. Claimed
                // after the ensure below, whose `prune_bands` would otherwise
                // be able to drop the fresh band in the same frame.
                self.ensure_library_window();
                self.prefetch_library_section(data_start, count);
                if !fold_pending {
                    self.follow_library(true);
                }
            }
            FoldSurface::Page => {
                self.ensure_page_metrics();
                if !fold_pending {
                    self.follow_page(true);
                }
            }
            FoldSurface::Queue => {
                self.ensure_queue_metrics();
                if !fold_pending {
                    self.follow_queue(true);
                }
            }
        }
        self.push_toast(
            format!(
                "Selected {} {} in “{}”",
                count,
                Self::rows_word(count),
                label
            ),
            None,
        );
    }

    pub(in crate::ui) fn follow_queue(&mut self, animated: bool) {
        self.status_focus = None;
        self.clock.tick();
        let sections = self.queue_sections();
        state::follow_rows(
            &mut self.queue_scroll_modal,
            &sections,
            self.queue_list.cursor,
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

    pub(in crate::ui) fn select_library_display(&mut self, display_idx: usize) {
        self.status_focus = None;
        if !self.visual_mode {
            self.view.list.selection.clear();
        }
        self.view.select(display_idx);
        self.hovered_row = None;
        self.follow_library(true);
        self.remember_current();
    }

    pub(in crate::ui) fn select_page_display(&mut self, display_idx: usize) {
        self.status_focus = None;
        if let Some(page) = self.page.as_mut() {
            if !self.visual_mode {
                page.list.selection.clear();
            }
            page.select(display_idx);
        }
        self.hovered_page = None;
        self.follow_page(true);
    }

    pub(in crate::ui) fn select_queue_display(&mut self, display_idx: usize) {
        let sections = self.queue_sections();
        self.queue_list.select(display_idx, sections.display_len());
        self.queue_focus = FocusedSlot::at(&sections, self.queue_list.cursor);
    }

    pub(in crate::ui) fn toggle_page_fold(&mut self, section_idx: usize, from_keyboard: bool) {
        let Some(page) = self.page.as_ref() else {
            return;
        };
        if page.sections.section(section_idx).is_none() {
            return;
        }
        if from_keyboard {
            self.hovered_section = None;
        }
        let key = page_fold_key(&page.descriptor, page.artist_view);
        let focus = page.focused_slot();
        let selection_anchor = page.selection_anchor_data();
        if let Some(page) = self.page.as_mut() {
            page.sections.toggle_fold(section_idx);
            let labels = page.sections.folded_labels();
            if labels.is_empty() {
                self.page_folds.remove(&key);
            } else {
                self.page_folds.insert(key, labels);
            }
            if let Some(slot) = focus {
                page.restore_focused_slot(&slot);
            }
            page.restore_selection_anchor(selection_anchor);
            page.select_display(page.list.cursor);
            self.page_fold_motion
                .on_toggle(section_idx, &page.sections, &self.clock);
        }
        arm_fold_follow(self, FoldSurface::Page);
        self.follow_page(true);
    }

    /// Data rows covered by the library selection (headers skipped).
    pub(in crate::ui) fn library_selection_data(&self, row_only: bool) -> Vec<usize> {
        self.view
            .list
            .selection
            .indices(self.view.list.cursor, row_only)
            .into_iter()
            .filter_map(|display| match self.view.display_slot(display) {
                Some(DisplaySlot::Item(data_idx)) => Some(data_idx),
                Some(DisplaySlot::Header { .. }) | None => None,
            })
            .collect()
    }

    /// Data rows covered by the page selection (disc headers skipped).
    pub(in crate::ui) fn page_selection_data(&self, row_only: bool) -> Vec<usize> {
        let Some(page) = self.page.as_ref() else {
            return Vec::new();
        };
        page.list
            .selection
            .indices(page.list.cursor, row_only)
            .into_iter()
            .filter_map(|display| match page.display_slot(display) {
                Some(DisplaySlot::Item(data_idx)) => Some(data_idx),
                Some(DisplaySlot::Header { .. }) | None => None,
            })
            .collect()
    }

    /// Data rows covered by the queue selection (section headers skipped).
    pub(in crate::ui) fn queue_selection_data(&self, row_only: bool) -> Vec<usize> {
        let sections = self.queue_sections();
        self.queue_list
            .selection
            .indices(self.queue_list.cursor, row_only)
            .into_iter()
            .filter_map(|display| match sections.display_to_slot(display) {
                Some(DisplaySlot::Item(data_idx)) => Some(data_idx),
                Some(DisplaySlot::Header { .. }) | None => None,
            })
            .collect()
    }

    /// The data track under the queue cursor, `None` on a section header.
    pub(in crate::ui) fn queue_cursor_item(&self) -> Option<usize> {
        let sections = self.queue_sections();
        match sections.display_to_slot(self.queue_list.cursor)? {
            DisplaySlot::Item(data_idx) => Some(data_idx),
            DisplaySlot::Header { .. } => None,
        }
    }

    /// The data row a paste should anchor on for the queue cursor.
    pub(in crate::ui) fn queue_cursor_data_anchor(&self) -> Option<usize> {
        let sections = self.queue_sections();
        match sections.display_to_slot(self.queue_list.cursor)? {
            DisplaySlot::Item(data_idx) => Some(data_idx),
            DisplaySlot::Header { section, .. } => Some(section.data_start),
        }
    }

    /// Data anchor of the queue visual-selection start.
    fn queue_selection_anchor_data(&self) -> Option<usize> {
        let sections = self.queue_sections();
        state::anchor_data(sections.display_to_slot(self.queue_list.selection.anchor()?))
    }

    /// Re-project the queue visual-selection anchor after folds changed.
    fn restore_queue_selection_anchor(&mut self, data_anchor: Option<usize>) {
        let sections = self.queue_sections();
        let anchor = data_anchor.map(|data| sections.data_to_display(data));
        self.queue_list.selection.set_anchor(anchor);
    }

    /// The data row a paste should anchor on for the page cursor.
    pub(in crate::ui) fn page_cursor_data_anchor(&self) -> Option<usize> {
        let page = self.page.as_ref()?;
        match page.display_slot(page.list.cursor)? {
            DisplaySlot::Item(data_idx) => Some(data_idx),
            DisplaySlot::Header { section, .. } => Some(section.data_start),
        }
    }

    pub(in crate::ui) fn land_library(&mut self, index: usize) {
        self.status_focus = None;
        self.reset_row_scales();
        state::land_rows(
            &mut self.view.list,
            &mut self.library_scroll,
            &self.view.sections,
            index,
        );
        self.view.rows.invalidate();
        self.ensure_library_window();
        self.remember_current();
    }

    pub(in crate::ui) fn land_page(&mut self, index: usize) {
        self.status_focus = None;
        self.reset_row_scales();
        let Some(page) = self.page.as_mut() else {
            return;
        };
        state::land_rows(
            &mut page.list,
            &mut self.page_scroll_modal,
            &page.sections,
            index,
        );
        self.hovered_page = None;
    }

    pub(in crate::ui) fn land_queue(&mut self, index: usize) {
        self.status_focus = None;
        self.reset_row_scales();
        let sections = self.queue_sections();
        state::land_rows(
            &mut self.queue_list,
            &mut self.queue_scroll_modal,
            &sections,
            index,
        );
        self.queue_focus = FocusedSlot::at(&sections, self.queue_list.cursor);
    }

    /// Land the queue on a data track (playback/index callers).
    pub(in crate::ui) fn land_queue_data(&mut self, data_idx: usize) {
        let display_idx = self.queue_sections().data_to_display(data_idx);
        self.land_queue(display_idx);
    }

    pub(in crate::ui) fn ensure_library_window(&mut self) {
        if self.page.is_some() {
            return;
        }
        let (top, measured) = {
            let top = self.library_scroll.handle.logical_scroll_top().item_ix;
            let height = f32::from(self.library_scroll.handle.viewport_bounds().size.height);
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
        let cursor_item = self.view.cursor_item();
        let display_first = top.saturating_sub(overscan);
        let display_last = (top + visible + overscan).min(display_len.saturating_sub(1));
        let clusters = self
            .view
            .data_clusters_for_display(display_first, display_last);
        self.library_window_retry_at
            .retain(|_, retry_at| *retry_at > self.clock.now);
        self.view
            .rows
            .expire_requests(self.clock.now, Self::WINDOW_FETCH_TIMEOUT_S);
        let requests = window_requests(&clusters, count, cursor_item);
        // One band per painted cluster; a pathological layout can paint more
        // clusters than the steady-state budget, so raise it for this frame.
        self.view
            .rows
            .set_band_budget(requests.len().max(state::MAX_ROW_BANDS));
        for (start, end) in requests {
            if self.view.rows.covers(start, end)
                || self.library_window_retry_at.contains_key(&(start, end))
            {
                continue;
            }
            self.request_library_band(start, end);
        }
        self.view.rows.prune_bands();
    }

    /// Claim one live band and send its window request. The viewport ensure and
    /// the section prefetch share this claim/trace/request shape so both
    /// produce identical `Event::LibraryWindow` replies.
    fn request_library_band(&mut self, start: usize, end: usize) {
        let band = self.view.rows.claim_band(start, end, self.clock.now);
        if self.trace {
            crate::debug_log!(
                "GPUI trace: row window {}..{} band={} cursor {} count {} row_h {:.1}",
                start,
                end,
                band,
                self.view.list.cursor,
                self.view.rows.count,
                self.library_scroll.row_h
            );
        }
        self.bridge.request_library_window(
            self.view.rows.generation,
            self.view.scope,
            self.view.order,
            start,
            end - start + 1,
            band,
        );
    }

    /// Warm one modest library section in a single row-window request so the
    /// follow-up Alt bulk hold sees every selected row loaded (plan §2.2
    /// Stage A).
    ///
    /// Best-effort: a lost reply only leaves rows unloaded, and the bulk
    /// action's honest toast then reports how many rows it could not reach.
    fn prefetch_library_section(&mut self, data_start: usize, count: usize) {
        let Some((start, end)) =
            modest_section_prefetch_range(&self.view.rows, self.view.scope, data_start, count)
        else {
            return;
        };
        // Claimed after `ensure_library_window`, whose `prune_bands` would
        // otherwise be able to drop the fresh band in the same frame.
        self.request_library_band(start, end);
    }

    fn ensure_library_metrics(&mut self, viewport: f32) {
        if self
            .library_scroll
            .ensure_metrics_for_rows(viewport, self.view.display_len())
        {
            self.view.rows.invalidate();
            self.follow_library(false);
        }
    }

    pub(in crate::ui) fn ensure_queue_metrics(&mut self) {
        let height = f32::from(self.queue_scroll_modal.handle.viewport_bounds().size.height);
        let Some(viewport) = (height > 0.0).then_some(height) else {
            return;
        };
        let display_len = self.queue_sections().display_len();
        if self
            .queue_scroll_modal
            .ensure_metrics_for_rows(viewport, display_len)
        {
            self.follow_queue(false);
        }
    }

    pub(in crate::ui) fn ensure_page_metrics(&mut self) {
        let height = f32::from(self.page_scroll_modal.handle.viewport_bounds().size.height);
        let Some(_viewport) = (height > 0.0).then_some(height) else {
            return;
        };
        let page_profile = self.page.as_ref().map(|page| {
            let flags = page_profile::PageProfile::for_descriptor(&page.descriptor).row_flags;
            if flags.show_cover {
                scroll_modal::PAGE_COVER
            } else {
                scroll_modal::ALBUM
            }
        });
        if let Some(profile) = page_profile
            && self.page_scroll_modal.set_profile(profile)
        {
            self.marks.signature = None;
        }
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
        let top = self.page_scroll_modal.handle.logical_scroll_top().item_ix;
        let height = f32::from(self.page_scroll_modal.handle.viewport_bounds().size.height);
        let viewport = if height > 0.0 { height } else { 600.0 };
        let visible = ((viewport / self.page_scroll_modal.row_h).ceil() as usize).max(1);
        let display_len = page.display_len();
        let lo = top.saturating_sub(10);
        let hi = (top + visible + 10).min(display_len.saturating_sub(1));
        (lo..=hi).filter_map(|display_index| match page.display_slot(display_index) {
            Some(DisplaySlot::Item(data_index)) => page.rows.get(data_index),
            Some(DisplaySlot::Header { .. }) | None => None,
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
                    .iter_live()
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
            for row in self.view.rows.iter_live() {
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
        self.hovered_section = None;
        self.pending_library_focus = None;
        let wanted = (scope, 0);
        if let Some((count, sections, rows)) = self.warm.remove(&wanted) {
            self.view.clear_for(scope);
            self.view.rows = RowWindow::full(rows);
            self.view.rows.count = count;
            self.view.sections = SectionIndex::new(count, sections);
            self.apply_library_folds();
            self.view.rebuild_covers();
            self.view.loading = false;
            self.view.select_display(0);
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
        self.hovered_section = None;
        // A new page identity settles its fold animation instead of replaying
        // an older page's in-flight fold on coincident labels.
        self.page_fold_motion.clear();
        self.pending_fold_follow = None;
        self.request_page_notes(&descriptor);
        self.remember_current();
        self.hovered_page = None;
        // A fresh visit opens the artist page at its default sub-scope/order
        // (`Albums`/`Year`); Travel restores an explicit view instead.
        let page = PageState::new(descriptor.clone());
        let artist_view = page.artist_view;
        self.travel.open(descriptor.clone(), artist_view);
        self.page = Some(page);
        // `page_generation` is the highest accepted reply token, assigned by
        // the bridge per request. Never reset it on navigation: the bridge
        // counter is monotonic, so keeping the last accepted value lets a
        // delayed reply for an earlier request (same descriptor reopened
        // before the first answer landed) be rejected as stale. Resetting it
        // to 0 made every such reply look current.
        self.bridge.load_page(descriptor, artist_view);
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
        self.hovered_section = None;
        self.page_fold_motion.clear();
        self.pending_fold_follow = None;
        self.remember_current();
        match self.travel.back() {
            Some((descriptor, artist_view)) => {
                self.hovered_page = None;
                self.page = Some(PageState::new_with_view(descriptor.clone(), artist_view));
                self.request_page_notes(&descriptor);
                self.bridge.load_page(descriptor, artist_view);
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
        self.hovered_section = None;
        self.remember_current();
        if let Some((descriptor, artist_view)) = self.travel.step(delta) {
            self.retract_playback();
            self.page_fold_motion.clear();
            self.pending_fold_follow = None;
            self.page = Some(PageState::new_with_view(descriptor.clone(), artist_view));
            self.request_page_notes(&descriptor);
            self.bridge.load_page(descriptor, artist_view);
            self.follow_page(false);
        }
    }

    /// Reload the open page for the current session/connection, carrying its
    /// artist sub-view so a reconnect or sync never silently drops an artist
    /// page back to the default order.
    pub(in crate::ui) fn reload_current_page(&self) {
        let Some(page) = self.page.as_ref() else {
            return;
        };
        self.bridge
            .load_page(page.descriptor.clone(), page.artist_view);
    }

    /// Switch the open artist page to another sub-scope/order (`Shift-J/K`,
    /// `Shift-H/L`).
    ///
    /// The old view's scroll row and fold labels are remembered first, then the
    /// page is cleared to a loading state with the cursor/selection/scroll at
    /// the head of the new view. The bridge reply carries the new `Event::Page`
    /// generation, so rapid Shift presses race safely: a reply for an older
    /// request is dropped by the generation guard.
    pub(in crate::ui) fn reload_artist_page(&mut self, view: state::ArtistView) {
        let Some(page) = self.page.as_ref() else {
            return;
        };
        if page.descriptor.kind != PageKind::Artist || page.artist_view == Some(view) {
            return;
        }
        let descriptor = page.descriptor.clone();
        self.remember_current();
        self.remember_page_folds();
        self.status_focus = None;
        self.hovered_page = None;
        self.hovered_section = None;
        // A different sub-scope/order is a new fold surface: seed it settled
        // instead of replaying the old view's in-flight fold on shared labels.
        self.page_fold_motion.clear();
        self.pending_fold_follow = None;
        // A reveal queued for the outgoing view must not land on the new one.
        self.pending_page_reveal = None;
        let Some(page) = self.page.as_mut() else {
            return;
        };
        // The switch is not navigation: keep the Travel place's view in sync so
        // `[ b`/`] b` returns to the sub-scope/order the user last saw here.
        remember_artist_view(page, &mut self.travel, view);
        // The container chips describe the old payload until the new one asks
        // for its state again.
        page.container_cached = false;
        page.container_downloading = false;
        page.rows.clear();
        page.backend_sections.clear();
        page.sections = SectionIndex::default();
        page.covers.clear();
        page.list.clear();
        page.loading = true;
        page.error = None;
        // `land_page(0)` clamps the display cursor to the empty projection and
        // resets the scroll modal so the new order always starts at the top.
        self.land_page(0);
        self.bridge.load_page(descriptor, Some(view));
    }

    pub(in crate::ui) fn cycle_order(&mut self, next: bool) {
        let orders = crate::library::orders_for_scope(self.view.scope);
        if orders.len() <= 1 {
            return;
        }
        let next_label = crate::library::cycle_in_available(
            orders,
            self.view.order_label(),
            if next { 1 } else { -1 },
            self.library_availability.for_scope(self.view.scope),
        );
        let Some(next_index) = orders.iter().position(|order| *order == next_label) else {
            return;
        };
        if next_index == self.view.order {
            return;
        }
        self.view.order = next_index;
        // An order switch starts at the top of the new order.
        self.pending_library_focus = Some(FocusedSlot::Item(0));
        self.reload();
    }

    /// Leaves an active `Downloaded` library order when the fresh availability
    /// snapshot says this scope has no downloaded rows to show.
    pub(in crate::ui) fn fallback_unavailable_library_order(&mut self) {
        if !crate::library::is_downloaded_order(self.view.order_label())
            || self.library_availability.for_scope(self.view.scope)
        {
            return;
        }
        let orders = crate::library::orders_for_scope(self.view.scope);
        self.view.order = crate::library::fallback_order_index(orders);
        self.pending_library_focus = Some(FocusedSlot::Item(0));
        self.reload();
    }

    pub(in crate::ui) fn remember_current(&self) {
        if let Some(page) = self.page.as_ref() {
            let key = page_key(&page.descriptor, page.artist_view);
            let Some(anchor) = page.focused_data_anchor() else {
                return;
            };
            crate::scroll_memory::remember(
                &key,
                anchor as i64,
                0.0,
                page.descriptor.kind as i64,
                "list",
            );
        } else {
            let Some(anchor) = self.view.focused_data_anchor() else {
                return;
            };
            crate::scroll_memory::remember(
                self.view.scope.key(),
                anchor as i64,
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
        let Some(index) = page.cursor_item() else {
            // A disc header toggles instead of activating a track.
            if let Some(DisplaySlot::Header { section_idx, .. }) = page.cursor_slot() {
                self.toggle_page_fold(section_idx, true);
            }
            return;
        };
        let Some(row) = page.rows.get(index) else {
            return;
        };
        let profile = page_profile::PageProfile::for_descriptor(&page.descriptor);
        let action = profile.row_action(row);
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
                    self.bridge.play_album(page.descriptor.id.clone(), index);
                }
            }
            page_profile::PageAction::PlayPlaylist => {
                // A playlist page starts at the row under the cursor, not the
                // playlist head. The core maps the row to its queue index after
                // offline rows are skipped.
                self.bridge.quick_play_playlist(descriptor.id, index);
            }
            page_profile::PageAction::PlayArtistSongs => {
                if let Some(page) = self.page.as_ref()
                    && let Some(view) = page.artist_view
                {
                    // The backend built the same ordered/filtered list the
                    // page paints, so the row's data index is its queue start.
                    self.bridge.play_artist_songs(
                        page.descriptor.id.clone(),
                        view.order_label().to_string(),
                        index,
                    );
                }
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

/// Clamp one window fetch to `limit` rows, keeping `anchor` inside it.
fn cap_window(start: usize, end: usize, anchor: usize, limit: usize) -> (usize, usize) {
    if end.saturating_sub(start).saturating_add(1) <= limit {
        return (start, end);
    }
    let anchor = anchor.clamp(start, end);
    let mut first = anchor.saturating_sub(limit / 2);
    let mut last = first.saturating_add(limit - 1);
    if last > end {
        last = end;
        first = last.saturating_sub(limit - 1);
    }
    (first, last)
}

/// Map a display-space visual anchor across a projection change by preserving
/// the data row it points at.
fn remap_selection_anchor(
    previous: &SectionIndex,
    next: &SectionIndex,
    anchor: Option<usize>,
) -> Option<usize> {
    let anchor = anchor?;
    match state::anchor_data(previous.display_to_slot(anchor)) {
        Some(data) => Some(next.data_to_display(data)),
        None => Some(anchor.min(next.display_len().saturating_sub(1))),
    }
}

/// Session fold-memory key for a library scope/order.
fn library_fold_key(scope: Scope, order: usize) -> (Scope, usize) {
    (scope, order)
}

/// Record an artist sub-scope/order switch on both the open page and the
/// Travel place that names it. Switching the view is not navigation (it keeps
/// one Travel place), so the place must remember the view the user last saw or
/// `[ b`/`] b` would restore the view the page was opened with.
fn remember_artist_view(page: &mut PageState, travel: &mut Travel, view: state::ArtistView) {
    page.artist_view = Some(view);
    travel.update_current_view(&page.descriptor, Some(view));
}

/// Session fold-memory key for one page identity.
///
/// The artist sub-scope/order is part of the identity: folding `"2024"` under
/// `Albums/Year` must never collide with `Songs/Year` (or `Albums/Name`) on the
/// same artist. Album/Playlist/Radio pages pass `None`.
pub(in crate::ui) fn page_fold_key(
    descriptor: &PageDescriptor,
    artist_view: Option<state::ArtistView>,
) -> (PageKind, String, Option<state::ArtistView>) {
    (descriptor.kind, descriptor.id.clone(), artist_view)
}

/// Whether an `Event::OpenPage` replay can refresh the already-open page
/// instead of reopening it.
///
/// The core replays the stored page on every UI attach/reconnect. Reopening
/// builds a fresh `PageState` (which resets an artist page to the default
/// sub-scope/order) and pushes a duplicate Travel place, so an incoming
/// descriptor that is already open is refreshed in place instead.
pub(in crate::ui) fn open_page_reuses_current(
    current: Option<&PageDescriptor>,
    incoming: &PageDescriptor,
) -> bool {
    current.is_some_and(|descriptor| descriptor == incoming)
}

/// Animation identity of the open page: the session fold key, so the fold
/// animation store and the fold memory can never disagree about the surface.
fn page_motion_key(page: &PageState) -> (PageKind, String, Option<state::ArtistView>) {
    page_fold_key(&page.descriptor, page.artist_view)
}

/// Arm the deferred post-prepaint follow for a fold.
///
/// A fold changes `display_len()` before the `uniform_list` re-measures, so
/// following immediately would target the stale pre-fold stride. The store
/// remembers the surface and the current frame; render applies it once the new
/// layout has necessarily been painted.
fn arm_fold_follow(app: &mut AppRoot, surface: FoldSurface) {
    app.pending_fold_follow = Some((surface, app.frames));
}

/// Turn the painted data clusters into bounded row-window requests. Each
/// cluster is padded by 20 rows so wheel scrolling does not refetch every row;
/// adjacent padded ranges merge; a merged span longer than
/// `AppRoot::MAX_WINDOW_FETCH` is split so a single reply never carries an
/// unbounded row count. The cursor's row always seeds a request and anchors the
/// cap when it lies inside a cluster.
fn window_requests(
    clusters: &[(usize, usize)],
    count: usize,
    cursor: Option<usize>,
) -> Vec<(usize, usize)> {
    const PAD: usize = 20;
    if count == 0 || clusters.is_empty() {
        return Vec::new();
    }
    let mut contexts = clusters.to_vec();
    // The cursor row stays warm even after a plain wheel scroll leaves it
    // off-screen: Enter/Alt/yank act on that row, so it must never be evicted
    // from the live window.
    if let Some(cursor) = cursor
        && cursor < count
        && !contexts
            .iter()
            .any(|(lo, hi)| cursor >= *lo && cursor <= *hi)
    {
        contexts.push((cursor, cursor));
    }
    let mut bands: Vec<(usize, usize)> = contexts
        .iter()
        .map(|(lo, hi)| {
            let lo = (*lo).min(count - 1);
            let hi = (*hi).min(count - 1);
            let anchor = cursor
                .filter(|cursor| *cursor >= lo && *cursor <= hi)
                .unwrap_or_else(|| (lo + hi) / 2);
            cap_window(
                lo.saturating_sub(PAD),
                hi.saturating_add(PAD).min(count - 1),
                anchor,
                AppRoot::MAX_WINDOW_FETCH,
            )
        })
        .collect();
    bands.sort_unstable();
    bands.dedup();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (lo, hi) in bands {
        match merged.last_mut() {
            Some((_, end)) if lo <= end.saturating_add(1) => *end = (*end).max(hi),
            _ => merged.push((lo, hi)),
        }
    }
    let mut requests: Vec<(usize, usize)> = Vec::new();
    for (lo, hi) in merged {
        let mut start = lo;
        loop {
            let end = hi.min(start.saturating_add(AppRoot::MAX_WINDOW_FETCH - 1));
            requests.push((start, end));
            if end == hi {
                break;
            }
            start = end.saturating_add(1);
        }
    }
    // Every request covers a painted cluster and stays under MAX_WINDOW_FETCH.
    // A viewport cannot paint an unbounded number of clusters (each needs at
    // least one painted row), so the hard ceiling is only a memory guard; if it
    // were ever reached, the remaining clusters are fetched on later frames as
    // bands free up rather than merging hidden row spans into an oversized
    // reply.
    requests.truncate(state::MAX_ROW_BANDS_HARD);
    requests
}

/// The core range verb for one whole-library-section bulk action, or `None`
/// when the scope has no matching range path.
///
/// The row kind comes from [`crate::bridge::scope_row_kind`], the same mapping
/// the range request resolves with: Playlists have no windowed reader (and no
/// downloadable container), and an Artists download runs the
/// whole-discography container policy rather than the per-item download body,
/// so both keep the per-row loop.
fn library_section_bulk_verb(scope: Scope, verb: SectionBulkVerb) -> Option<BulkQuickVerb> {
    let kind = crate::bridge::scope_row_kind(scope)?;
    match verb {
        SectionBulkVerb::AddToQueue => Some(BulkQuickVerb::AddToQueue),
        SectionBulkVerb::Download if kind == RowKind::Artist => None,
        SectionBulkVerb::Download => Some(BulkQuickVerb::Download { on: true }),
    }
}

/// The toast a whole-section bulk action pushes. `missing` is non-zero only on
/// the loaded-window fallback (Playlists / Artists downloads).
fn section_bulk_toast(
    label: &str,
    applied: usize,
    missing: usize,
    verb: SectionBulkVerb,
) -> String {
    let rows = AppRoot::rows_word(applied);
    let suffix = if missing > 0 {
        format!(" ({missing} not loaded)")
    } else {
        String::new()
    };
    match verb {
        SectionBulkVerb::AddToQueue => {
            format!("Added {applied} {rows} from “{label}” to the queue{suffix}")
        }
        SectionBulkVerb::Download => format!("Downloading {applied} {rows} from “{label}”{suffix}"),
    }
}

/// Whether a library scope is served by the windowed row reader. Albums,
/// Songs and Artists paint through `crate::rows::window`; Playlists are loaded
/// whole into the UI window, so neither the modest prefetch nor the backend
/// range resolution applies to them.
fn is_windowed_scope(scope: Scope) -> bool {
    matches!(scope, Scope::Albums | Scope::Songs | Scope::Artists)
}

/// The data range a modest library section should be warmed with so a
/// follow-up bulk action sees every row loaded (plan §2.2 Stage A), or `None`
/// when the live window already reaches it.
///
/// Only one fetch worth of rows is prefetched: a section wider than
/// [`AppRoot::MAX_WINDOW_FETCH`] needs Segment 4's backend range resolution
/// instead of an oversized reply. Playlists are loaded whole into the window,
/// and a window without a real generation has no live rows to ask for.
fn modest_section_prefetch_range(
    rows: &RowWindow,
    scope: Scope,
    data_start: usize,
    count: usize,
) -> Option<(usize, usize)> {
    if count == 0 || count > AppRoot::MAX_WINDOW_FETCH || rows.generation == 0 {
        return None;
    }
    if !is_windowed_scope(scope) {
        return None;
    }
    let end = data_start.saturating_add(count - 1);
    (!rows.covers(data_start, end)).then_some((data_start, end))
}

/// The whole-section range a live library visual selection covers, or `None`
/// when the selection is not exactly one section's data span.
///
/// The backend range path (`quick_selection_range`) trusts this span, so it is
/// proven from the live projection instead of inferred: both selection ends
/// are item rows, the section owning the first one paints exactly that display
/// span, and its data span matches the selected data span. A partial range, a
/// folded section (its items collapse onto the header), leading/trailing rows
/// outside every section, a gap between sections, or a projection that no
/// longer matches the live row count all reject. Playlists are loaded whole in
/// the UI, so they keep the per-id path.
pub(in crate::ui) fn selection_section_range(
    sections: &SectionIndex,
    rows_count: usize,
    scope: Scope,
    order: usize,
    selection_anchor: usize,
    cursor: usize,
) -> Option<SelectionRange> {
    if !is_windowed_scope(scope) {
        return None;
    }
    // A projection that disagrees with the live row count cannot address the
    // painted rows; never translate a stale one into a backend span.
    if sections.data_len() != rows_count {
        return None;
    }
    let first_disp = selection_anchor.min(cursor);
    let last_disp = selection_anchor.max(cursor);
    // Both ends of a whole-section selection are item rows: a folded section
    // collapses its span onto the header, and every other range includes a
    // header or a row outside the section.
    let Some(DisplaySlot::Item(first_data)) = sections.display_to_slot(first_disp) else {
        return None;
    };
    let Some(DisplaySlot::Item(last_data)) = sections.display_to_slot(last_disp) else {
        return None;
    };
    let (section_idx, section) = sections.section_for_data(first_data)?;
    if sections.section_display_endpoints(section_idx) != Some((first_disp, last_disp)) {
        return None;
    }
    if section.data_start != first_data
        || section.data_start.saturating_add(section.count) != last_data.saturating_add(1)
    {
        return None;
    }
    Some(SelectionRange {
        scope,
        order,
        start: section.data_start,
        count: section.count,
    })
}

/// Whether a captured header Alt target still names the live section span.
///
/// A fold toggle or whole-section selection must never act on a section that
/// reloaded while Alt was held: the captured `section_idx` would then name a
/// different span.
fn section_target_current(sections: &SectionIndex, target: AltSectionTarget) -> bool {
    let Some(section) = sections.section(target.section_idx) else {
        return false;
    };
    section.count > 0 && section.data_start == target.data_start && section.count == target.count
}

#[cfg(test)]
mod tests {
    use super::{
        AppRoot, BulkQuickVerb, SectionBulkVerb, cap_window, library_fold_key,
        library_section_bulk_verb, marks_signature, modest_section_prefetch_range,
        needs_page_prune, open_page_reuses_current, page_fold_key, page_motion_key,
        prune_page_emphases, remap_selection_anchor, remember_artist_view, section_bulk_toast,
        section_target_current, selection_section_range, window_requests,
    };
    use crate::model::{Section, SectionKind};
    use crate::ui::sections::SectionIndex;
    use crate::ui::state::{ArtistScope, ArtistView, Row, RowKind, RowWindow};
    use crate::ui::{
        AltSectionTarget, FoldSurface, LineSurface, PageDescriptor, PageKind, PageState,
        RowEmphasis, Scope, Travel,
    };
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

    /// A live library window of `count` rows (generation 1) with no bands yet.
    fn window(count: usize) -> RowWindow {
        let mut window = RowWindow::default();
        window.install_count(1, count);
        window
    }

    fn row(id: &str) -> Row {
        Row {
            item: crate::model::ItemMeta {
                id: id.to_string(),
                title: id.to_string(),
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

    #[test]
    fn an_open_page_replay_refreshes_in_place_instead_of_reopening() {
        // Startup: nothing open yet, so the replayed page opens normally.
        let artist = PageDescriptor::new(PageKind::Artist, "ar");
        assert!(!open_page_reuses_current(None, &artist));
        // Core restart/reconnect while that page is open: refresh it in place
        // so its artist sub-scope/order and Travel place survive.
        assert!(open_page_reuses_current(Some(&artist), &artist.clone()));
        // Replays of a different page still open it: the core owns the place.
        let album = PageDescriptor::new(PageKind::Album, "al");
        assert!(!open_page_reuses_current(Some(&artist), &album));
        // Kind/id both matter.
        assert!(!open_page_reuses_current(
            Some(&artist),
            &PageDescriptor::new(PageKind::Artist, "other")
        ));
    }

    #[test]
    fn cap_window_keeps_the_anchor_and_the_limit() {
        assert_eq!(cap_window(0, 9, 4, 400), (0, 9));
        assert_eq!(cap_window(0, 999, 500, 400), (300, 699));
        assert_eq!(cap_window(0, 999, 0, 400), (0, 399));
        assert_eq!(cap_window(0, 999, 999, 400), (600, 999));
        assert_eq!(cap_window(10, 20, 12, 5), (10, 14));
    }

    #[test]
    fn fold_memory_keys_are_scoped_to_their_surface_identity() {
        assert_eq!(
            library_fold_key(Scope::Albums, 1),
            library_fold_key(Scope::Albums, 1)
        );
        assert_ne!(
            library_fold_key(Scope::Albums, 1),
            library_fold_key(Scope::Albums, 2),
            "order is part of the library key"
        );
        assert_ne!(
            library_fold_key(Scope::Albums, 0),
            library_fold_key(Scope::Songs, 0),
            "scope is part of the library key"
        );
        let album = PageDescriptor::new(PageKind::Album, "x");
        let artist = PageDescriptor::new(PageKind::Artist, "x");
        assert_eq!(
            page_fold_key(&album, None),
            page_fold_key(&album.clone(), None)
        );
        assert_ne!(
            page_fold_key(&album, None),
            page_fold_key(&PageDescriptor::new(PageKind::Album, "y"), None),
            "page id is part of the page key"
        );
        assert_ne!(
            page_fold_key(&album, None),
            page_fold_key(&artist, None),
            "page kind is part of the page key"
        );
    }

    #[test]
    fn artist_fold_keys_are_scoped_to_the_sub_scope_and_order() {
        let artist = PageDescriptor::new(PageKind::Artist, "ar");
        let albums_year = Some(ArtistView::default());
        let albums_name = Some(ArtistView::new(ArtistScope::Albums, 1));
        let songs_year = Some(ArtistView::new(ArtistScope::Songs, 2));
        assert_eq!(
            page_fold_key(&artist, albums_year),
            page_fold_key(&artist.clone(), albums_year)
        );
        assert_ne!(
            page_fold_key(&artist, albums_year),
            page_fold_key(&artist.clone(), albums_name),
            "the order is part of an artist page's fold key"
        );
        assert_ne!(
            page_fold_key(&artist, albums_year),
            page_fold_key(&artist.clone(), songs_year),
            "the sub-scope is part of an artist page's fold key"
        );
        assert_ne!(
            page_fold_key(&artist, songs_year),
            page_fold_key(&artist, None),
            "a page without a view never shares an artist page's folds"
        );
    }

    #[test]
    fn page_motion_keys_are_scoped_to_the_page_identity() {
        let album = PageState::new(PageDescriptor::new(PageKind::Album, "x"));
        let same = PageState::new(PageDescriptor::new(PageKind::Album, "x"));
        let other_id = PageState::new(PageDescriptor::new(PageKind::Album, "y"));
        let other_kind = PageState::new(PageDescriptor::new(PageKind::Artist, "x"));
        assert_eq!(page_motion_key(&album), page_motion_key(&same));
        assert_eq!(
            page_motion_key(&album),
            (PageKind::Album, "x".to_string(), None),
            "non-artist pages carry no artist sub-view"
        );
        assert_eq!(
            page_motion_key(&album),
            page_fold_key(&album.descriptor, album.artist_view),
            "the animation key mirrors the session fold-memory key"
        );
        assert_ne!(
            page_motion_key(&album),
            page_motion_key(&other_id),
            "the page id is part of the animation key"
        );
        assert_ne!(
            page_motion_key(&album),
            page_motion_key(&other_kind),
            "the page kind is part of the animation key"
        );
    }

    #[test]
    fn artist_page_motion_keys_are_isolated_per_sub_scope_and_order() {
        let descriptor = PageDescriptor::new(PageKind::Artist, "ar");
        let albums_year = PageState::new_with_view(descriptor.clone(), None);
        let albums_name = PageState::new_with_view(
            descriptor.clone(),
            Some(ArtistView::new(ArtistScope::Albums, 1)),
        );
        let songs_year =
            PageState::new_with_view(descriptor, Some(ArtistView::new(ArtistScope::Songs, 0)));
        assert_eq!(
            page_motion_key(&albums_year),
            page_motion_key(&albums_year.clone())
        );
        assert_ne!(
            page_motion_key(&albums_year),
            page_motion_key(&albums_name),
            "folding a shared label (`2024`) under another order is another surface"
        );
        assert_ne!(
            page_motion_key(&albums_year),
            page_motion_key(&songs_year),
            "folding a shared label under another sub-scope is another surface"
        );
    }

    #[test]
    fn artist_view_switch_updates_the_travel_place_so_back_restores_it() {
        // Mirrors `reload_artist_page`'s bookkeeping without an `AppRoot`:
        // open the artist at Albums/Year, switch the open page to Songs/Album,
        // travel away, `[ b` back — the place must restore Songs/Album.
        let artist = PageDescriptor::new(PageKind::Artist, "ar");
        let mut page = PageState::new(artist.clone());
        let mut travel = Travel::default();
        travel.open(artist.clone(), page.artist_view);
        let songs = ArtistView::new(ArtistScope::Songs, 0);
        remember_artist_view(&mut page, &mut travel, songs);
        assert_eq!(page.artist_view, Some(songs));
        assert_eq!(
            travel.current().map(|(_, view)| *view),
            Some(Some(songs)),
            "the open place follows the view switch"
        );
        travel.open(PageDescriptor::new(PageKind::Album, "al"), None);
        let (descriptor, view) = travel.back().unwrap();
        assert_eq!(descriptor, artist);
        assert_eq!(view, Some(songs), "`[ b` restores the switched view");
    }

    #[test]
    fn queue_selection_anchor_survives_a_track_advance() {
        // Sections: Played(0..1), Now Playing(1), Up Next(2..4).
        let before = SectionIndex::queue(4, 1);
        // The active track moves to the head: Played disappears, Now Playing is 0.
        let after = SectionIndex::queue(4, 0);
        // Display 5 in the old projection is data row 3 (Up Next's second row).
        let anchor = remap_selection_anchor(&before, &after, Some(5));
        assert_eq!(anchor, Some(4), "the same data row stays selected");
        let data_before = crate::ui::state::anchor_data(before.display_to_slot(5));
        let data_after = anchor
            .and_then(|display| crate::ui::state::anchor_data(after.display_to_slot(display)));
        assert_eq!(data_before, data_after);

        // Folding a section before the anchor keeps it on the same data row;
        // an anchor inside the folded section collapses onto its header.
        let mut folded = SectionIndex::queue(4, 2);
        assert!(folded.toggle_fold(0));
        assert_eq!(
            remap_selection_anchor(&SectionIndex::queue(4, 2), &folded, Some(2)),
            Some(0),
            "the hidden Played range anchors on its folded header"
        );
        assert_eq!(remap_selection_anchor(&before, &after, None), None);
    }

    #[test]
    fn window_requests_cover_every_visible_cluster() {
        // A folded section can split the viewport into several data clusters;
        // every one of them must be requested, capped per reply.
        let clusters = [(10, 20), (120, 130), (230, 240)];
        let requests = window_requests(&clusters, 400, Some(125));
        assert_eq!(requests.len(), 3, "one request per visible cluster");
        for (lo, hi) in clusters {
            assert!(
                requests
                    .iter()
                    .any(|(start, end)| *start <= lo && hi <= *end),
                "cluster {lo}..={hi} must be covered"
            );
        }
        for (start, end) in &requests {
            assert!(end - start < AppRoot::MAX_WINDOW_FETCH);
        }
    }

    #[test]
    fn window_requests_merge_close_clusters_and_keep_the_cursor_warm() {
        let merged = window_requests(&[(10, 20), (55, 70)], 400, None);
        assert_eq!(merged, vec![(0, 90)], "padded clusters merge");

        let cursor = window_requests(&[(10, 20), (55, 70)], 400, Some(300));
        assert_eq!(
            cursor,
            vec![(0, 90), (280, 320)],
            "an off-screen cursor row gets its own band"
        );

        let clamped = window_requests(&[(90, 99)], 100, Some(99));
        assert_eq!(clamped, vec![(70, 99)]);
    }

    #[test]
    fn window_requests_split_oversized_spans_under_the_cap() {
        // §41-spaced one-row clusters merge into one long padded chain; the
        // chain must be split so no reply exceeds MAX_WINDOW_FETCH.
        let clusters: Vec<(usize, usize)> = (0..12).map(|index| (index * 41, index * 41)).collect();
        let requests = window_requests(&clusters, 12 * 41 + 1000, Some(0));
        assert!(requests.len() > 1, "a long span is split");
        for (start, end) in &requests {
            assert!(end - start < AppRoot::MAX_WINDOW_FETCH);
        }
        let last = *clusters.last().unwrap();
        assert!(
            requests
                .iter()
                .any(|(start, end)| *start <= last.0 && last.0 <= *end),
            "the final cluster stays covered"
        );
    }

    #[test]
    fn window_requests_stay_under_the_fetch_cap_for_many_clusters() {
        // Pathological: 20 far-apart clusters need 20 bands, more than the
        // steady-state budget. Each request must still stay under the cap and
        // no cluster may be dropped.
        let clusters: Vec<(usize, usize)> = (0..20)
            .map(|index| (index * 500, index * 500 + 5))
            .collect();
        let requests = window_requests(&clusters, 20 * 500 + 10, None);
        assert_eq!(requests.len(), clusters.len(), "one capped request each");
        for (start, end) in &requests {
            assert!(
                end - start < AppRoot::MAX_WINDOW_FETCH,
                "request {start}..={end} exceeds the fetch cap"
            );
        }
        for (lo, hi) in clusters {
            assert!(
                requests
                    .iter()
                    .any(|(start, end)| *start <= lo && hi <= *end),
                "every cluster must be covered"
            );
        }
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

    #[test]
    fn modest_section_prefetch_covers_a_section_the_window_is_missing() {
        let rows = window(50);
        assert_eq!(
            modest_section_prefetch_range(&rows, Scope::Albums, 20, 5),
            Some((20, 24)),
            "a missing section is warmed from its own head"
        );
        assert_eq!(
            modest_section_prefetch_range(&rows, Scope::Artists, 0, 1),
            Some((0, 0)),
            "a clean zero-based one-row window is still prefetched"
        );
        assert_eq!(
            modest_section_prefetch_range(&rows, Scope::Songs, 0, 0),
            None,
            "an empty section has nothing to warm"
        );
    }

    #[test]
    fn modest_section_prefetch_stays_inside_one_row_window_reply() {
        let rows = window(AppRoot::MAX_WINDOW_FETCH);
        assert_eq!(
            modest_section_prefetch_range(&rows, Scope::Songs, 0, AppRoot::MAX_WINDOW_FETCH),
            Some((0, AppRoot::MAX_WINDOW_FETCH - 1)),
            "the fetch cap itself is still one band"
        );
        assert_eq!(
            modest_section_prefetch_range(&rows, Scope::Songs, 0, AppRoot::MAX_WINDOW_FETCH + 1),
            None,
            "a larger section is Segment 4's backend range resolution"
        );
    }

    #[test]
    fn modest_section_prefetch_skips_unwindowed_fully_loaded_and_covered_sections() {
        // No live window count/generation: there are no rows to ask for yet.
        assert_eq!(
            modest_section_prefetch_range(&RowWindow::default(), Scope::Albums, 0, 3),
            None
        );
        // Playlists are loaded whole into the window, never window-fetched.
        assert_eq!(
            modest_section_prefetch_range(&window(10), Scope::Playlists, 0, 3),
            None
        );
        // A loaded band already covering the section needs no request.
        let mut covered = window(10);
        let band = covered.claim_band(2, 4, 0.0);
        assert!(covered.install_band(band, 2, vec![row("2"), row("3"), row("4")]));
        assert_eq!(
            modest_section_prefetch_range(&covered, Scope::Artists, 2, 3),
            None
        );
        // An in-flight band for the same range counts as covered too, so a
        // repeated select never duplicates the request.
        let mut requested = window(10);
        requested.claim_band(2, 4, 0.0);
        assert_eq!(
            modest_section_prefetch_range(&requested, Scope::Albums, 2, 3),
            None
        );
        // A partially loaded section is still prefetched as one full band.
        assert_eq!(
            modest_section_prefetch_range(&requested, Scope::Albums, 2, 5),
            Some((2, 6))
        );
    }

    fn range_section(label: &str, data_start: usize, count: usize) -> Section {
        Section {
            label: label.to_string(),
            kind: SectionKind::Letter,
            data_start,
            count,
        }
    }

    /// A three-letter library, two data rows per section: the painted slots are
    /// `header A, A1, A2, header B, B1, B2, header C, C1, C2`.
    fn range_index() -> SectionIndex {
        SectionIndex::new(
            6,
            vec![
                range_section("A", 0, 2),
                range_section("B", 2, 2),
                range_section("C", 4, 2),
            ],
        )
    }

    #[test]
    fn a_whole_section_selection_maps_to_its_exact_library_range() {
        let sections = range_index();
        // `SelectSection` anchors on the section's last painted item and parks
        // the cursor on its first item; either order must resolve.
        assert_eq!(
            selection_section_range(&sections, 6, Scope::Albums, 1, 2, 1),
            Some(crate::ui::SelectionRange {
                scope: Scope::Albums,
                order: 1,
                start: 0,
                count: 2,
            })
        );
        assert_eq!(
            selection_section_range(&sections, 6, Scope::Songs, 3, 1, 2),
            Some(crate::ui::SelectionRange {
                scope: Scope::Songs,
                order: 3,
                start: 0,
                count: 2,
            })
        );
        assert_eq!(
            selection_section_range(&sections, 6, Scope::Artists, 0, 8, 7),
            Some(crate::ui::SelectionRange {
                scope: Scope::Artists,
                order: 0,
                start: 4,
                count: 2,
            })
        );
    }

    #[test]
    fn a_single_row_section_is_a_whole_section_range() {
        let sections =
            SectionIndex::new(2, vec![range_section("A", 0, 1), range_section("B", 1, 1)]);
        assert_eq!(
            selection_section_range(&sections, 2, Scope::Albums, 0, 3, 3),
            Some(crate::ui::SelectionRange {
                scope: Scope::Albums,
                order: 0,
                start: 1,
                count: 1,
            })
        );
    }

    #[test]
    fn a_partial_or_header_anchored_selection_is_not_a_section_range() {
        let sections = range_index();
        // One row shorter/longer than the section: the loaded per-row path and
        // its honest "not loaded" toast stay in charge.
        assert_eq!(
            selection_section_range(&sections, 6, Scope::Albums, 0, 2, 2),
            None
        );
        assert_eq!(
            selection_section_range(&sections, 6, Scope::Albums, 0, 4, 1),
            None
        );
        // A range that ends on a header is not a data span either.
        assert_eq!(
            selection_section_range(&sections, 6, Scope::Albums, 0, 3, 1),
            None
        );
    }

    #[test]
    fn a_folded_section_is_not_a_section_range() {
        let mut sections = range_index();
        assert!(sections.set_folded(0, true));
        // The folded section's items collapse onto its header, so its painted
        // span has no item endpoints to range-resolve.
        assert_eq!(
            selection_section_range(&sections, 6, Scope::Albums, 0, 0, 0),
            None
        );
        // Unfolding restores the exact span.
        assert!(sections.set_folded(0, false));
        assert_eq!(
            selection_section_range(&sections, 6, Scope::Albums, 0, 2, 1),
            Some(crate::ui::SelectionRange {
                scope: Scope::Albums,
                order: 0,
                start: 0,
                count: 2,
            })
        );
    }

    #[test]
    fn rows_outside_a_section_or_inside_a_gap_are_not_a_section_range() {
        // Leading/trailing unsectioned rows: only the section's own span
        // qualifies, a range that also covers a loose row does not.
        let trailing = SectionIndex::new(5, vec![range_section("B", 2, 2)]);
        assert_eq!(
            selection_section_range(&trailing, 5, Scope::Albums, 0, 3, 4),
            Some(crate::ui::SelectionRange {
                scope: Scope::Albums,
                order: 0,
                start: 2,
                count: 2,
            })
        );
        assert_eq!(
            selection_section_range(&trailing, 5, Scope::Albums, 0, 1, 4),
            None
        );
        assert_eq!(
            selection_section_range(&trailing, 5, Scope::Albums, 0, 3, 5),
            None
        );

        // A gap between two sections: neither the loose gap rows nor a range
        // spanning two sections is one whole section.
        let gapped = SectionIndex::new(8, vec![range_section("A", 0, 2), range_section("B", 4, 2)]);
        assert_eq!(
            selection_section_range(&gapped, 8, Scope::Albums, 0, 3, 4),
            None
        );
        assert_eq!(
            selection_section_range(&gapped, 8, Scope::Albums, 0, 1, 7),
            None
        );
        assert_eq!(
            selection_section_range(&gapped, 8, Scope::Albums, 0, 6, 7),
            Some(crate::ui::SelectionRange {
                scope: Scope::Albums,
                order: 0,
                start: 4,
                count: 2,
            })
        );
    }

    fn library_section_target(
        section_idx: usize,
        data_start: usize,
        count: usize,
    ) -> AltSectionTarget {
        AltSectionTarget {
            surface: FoldSurface::Library,
            section_idx,
            data_start,
            count,
        }
    }

    #[test]
    fn a_captured_section_target_is_only_current_for_its_live_span() {
        let sections = range_index();
        assert!(section_target_current(
            &sections,
            library_section_target(0, 0, 2)
        ));
        assert!(section_target_current(
            &sections,
            library_section_target(2, 4, 2)
        ));
        // A reload that moved or resized the span invalidates the capture.
        assert!(!section_target_current(
            &sections,
            library_section_target(0, 1, 2)
        ));
        assert!(!section_target_current(
            &sections,
            library_section_target(0, 0, 3)
        ));
        // A section that no longer exists (the projection shrank) invalidates
        // it too, instead of folding whatever landed at that index.
        assert!(!section_target_current(
            &sections,
            library_section_target(3, 6, 2)
        ));
        // Fold state is layout, not span: a folded section keeps its target
        // valid so the toggle can unfold it again.
        let mut folded = range_index();
        assert!(folded.set_folded(1, true));
        assert!(section_target_current(
            &folded,
            library_section_target(1, 2, 2)
        ));
    }

    #[test]
    fn a_stale_projection_or_the_playlist_scope_is_never_range_resolved() {
        let sections = range_index();
        // `rows_count` disagrees with the projection: it cannot address the
        // painted rows, so no backend span.
        assert_eq!(
            selection_section_range(&sections, 7, Scope::Albums, 0, 2, 1),
            None
        );
        // Playlists are loaded whole in the UI and keep the per-id path.
        assert_eq!(
            selection_section_range(&sections, 6, Scope::Playlists, 0, 2, 1),
            None
        );
    }
    #[test]
    fn library_section_bulk_verbs_follow_the_scope_range_paths() {
        for scope in [Scope::Albums, Scope::Songs] {
            assert_eq!(
                library_section_bulk_verb(scope, SectionBulkVerb::AddToQueue),
                Some(BulkQuickVerb::AddToQueue)
            );
            assert_eq!(
                library_section_bulk_verb(scope, SectionBulkVerb::Download),
                Some(BulkQuickVerb::Download { on: true })
            );
        }
        // Artists can queue a whole section, but downloads keep the per-row
        // container policy (the core range path rejects artist downloads).
        assert_eq!(
            library_section_bulk_verb(Scope::Artists, SectionBulkVerb::AddToQueue),
            Some(BulkQuickVerb::AddToQueue)
        );
        assert_eq!(
            library_section_bulk_verb(Scope::Artists, SectionBulkVerb::Download),
            None
        );
        // Playlists are fully loaded in the UI and have no range reader.
        for verb in [SectionBulkVerb::AddToQueue, SectionBulkVerb::Download] {
            assert_eq!(
                library_section_bulk_verb(Scope::Playlists, verb),
                None,
                "{verb:?}"
            );
        }
    }

    #[test]
    fn section_bulk_toasts_name_the_action_and_the_loaded_rows() {
        assert_eq!(
            section_bulk_toast("A", 12, 0, SectionBulkVerb::AddToQueue),
            "Added 12 rows from “A” to the queue"
        );
        assert_eq!(
            section_bulk_toast("Disc 2", 1, 0, SectionBulkVerb::AddToQueue),
            "Added 1 row from “Disc 2” to the queue"
        );
        assert_eq!(
            section_bulk_toast("A", 12, 3, SectionBulkVerb::Download),
            "Downloading 12 rows from “A” (3 not loaded)"
        );
        assert_eq!(
            section_bulk_toast("A", 1, 0, SectionBulkVerb::Download),
            "Downloading 1 row from “A”"
        );
    }
}
