//! Applies backend `Event`s to the root state.

use super::super::*;

impl AppRoot {
    pub(in crate::ui) fn apply(&mut self, event: Event) {
        match event {
            Event::Command(_) => {}
            Event::IpcRan(command) => self.toast_ipc(&command),
            Event::Settings(settings) => {
                let colors_changed = (self.settings.color_contrast - settings.color_contrast).abs()
                    > 0.001
                    || (self.settings.color_saturation - settings.color_saturation).abs() > 0.001;
                self.settings = *settings;
                if colors_changed {
                    let cover = self
                        .player
                        .current()
                        .map(|track| track.cover_art.clone())
                        .unwrap_or_default();
                    if !cover.is_empty() {
                        self.bridge.request_colors(cover);
                    }
                }
            }
            Event::DownloadPath { path, moved } => {
                self.download_path = Some(path.clone());
                if let Some(moved) = moved {
                    let message = match moved {
                        0 => format!("Download path: {path}"),
                        1 => format!("Download path: {path} (moved 1 file)"),
                        n => format!("Download path: {path} (moved {n} files)"),
                    };
                    self.push_toast(message, None);
                }
            }
            Event::TrackInfo(info) => {
                let current = self
                    .player
                    .current()
                    .map(|track| track.id.as_str())
                    .unwrap_or_default();
                if current == info.song_id {
                    self.track_info = Some(info);
                }
            }
            Event::EqChanged(name) => {
                let changed = self.eq_profile != name;
                self.eq_profile = name;
                if changed {
                    let message = self
                        .eq_profile
                        .as_ref()
                        .map(|name| format!("EQ: {name}"))
                        .unwrap_or_else(|| "EQ off".to_string());
                    self.push_toast(message, None);
                }
            }
            Event::OutputDevices { devices } => {
                let message = if devices.is_empty() {
                    "No audio output devices.".to_string()
                } else {
                    let labels: Vec<&str> =
                        devices.iter().map(|device| device.label.as_str()).collect();
                    format!("Outputs: {}", labels.join(" · "))
                };
                self.push_toast(message, None);
            }
            Event::Connection { online } => {
                let changed = self.connection_offline == online;
                self.connection_offline = !online;
                if !changed {
                    return;
                }
                // The catalog behind every list changed shape (full library
                // vs downloads only). Re-run the active surfaces so a row the
                // server no longer serves cannot stay clickable. The health
                // probe emits this, so there is deliberately no toast.
                self.error = if online {
                    None
                } else {
                    Some("Offline · downloaded catalog only".to_string())
                };
                self.marks.signature = None;
                self.reload();
                self.reload_current_page();
                if let Some(search) = self.search.as_ref() {
                    // Even the empty query (most-played) is catalog-backed.
                    self.bridge.search(search.editor.text.clone());
                }
            }
            Event::Header {
                server_url,
                username,
                last_sync,
                ..
            } => {
                self.header = Some(Header {
                    server_url,
                    username,
                    last_sync,
                });
                self.error = None;
                if !self.restored {
                    self.restored = true;
                }
            }
            Event::LibraryCount {
                generation,
                scope,
                order,
                count,
                sections,
                library_availability,
            } => {
                if generation < self.generation
                    || scope != self.view.scope
                    || order != self.view.order
                {
                    return;
                }
                self.library_availability = library_availability;
                if crate::library::is_downloaded_order(self.view.order_label())
                    && !library_availability.for_scope(self.view.scope)
                {
                    self.fallback_unavailable_library_order();
                    return;
                }
                let old_focus = self.view.focused_slot();
                let old_selection = self.view.selection_anchor_data();
                self.generation = generation;
                self.view.rows.install_count(generation, count);
                self.view.sections = SectionIndex::new(count, sections);
                self.apply_library_folds();
                if let Some(slot) = self.pending_library_focus.take() {
                    self.view.restore_focused_slot(&slot);
                } else {
                    let saved = crate::scroll_memory::saved_index(scope.key());
                    if saved >= 0 {
                        let data_idx = saved as usize;
                        self.view.sections.unfold_containing_data(data_idx);
                        self.view
                            .select_display(self.view.sections.data_to_display(data_idx));
                    } else if let Some(slot) = old_focus {
                        self.view.restore_focused_slot(&slot);
                    }
                }
                self.view.restore_selection_anchor(old_selection);
                self.view.select_display(self.view.list.cursor);
                self.remember_library_folds();
                // The cursor restore above can unfold a section for scroll
                // memory after the fold memory was applied; re-project so the
                // animation store matches the final projection.
                self.reconcile_library_fold_motion();
                self.view.loading = false;
                self.view.error = None;
                self.follow_library(false);
                self.ensure_library_window();
            }
            Event::LibraryWindow {
                generation,
                scope,
                order,
                start,
                rows,
                band,
            } => {
                if generation < self.generation
                    || scope != self.view.scope
                    || order != self.view.order
                {
                    return;
                }
                if !self.view.rows.install_band(band, start, rows) {
                    // A late reply for an evicted/replaced band: the visible
                    // ranges are re-requested from the current markers.
                    return;
                }
                self.view.rebuild_covers();
                self.reconcile_library_fold_motion();
                self.view.loading = false;
                self.view.error = None;
                self.ensure_marks();
            }
            Event::LibraryWindowFailed {
                generation,
                scope,
                order,
                band,
            } => {
                if generation < self.generation
                    || scope != self.view.scope
                    || order != self.view.order
                {
                    return;
                }
                if let Some(span) = self.view.rows.abandon_band(band) {
                    self.library_window_retry_at
                        .insert(span, self.clock.now + Self::WINDOW_RETRY_S);
                }
            }
            Event::Library {
                generation,
                scope,
                order,
                rows,
                sections,
                library_availability,
            } => {
                if generation < self.generation
                    || scope != self.view.scope
                    || order != self.view.order
                {
                    return;
                }
                self.library_availability = library_availability;
                if crate::library::is_downloaded_order(self.view.order_label())
                    && !library_availability.for_scope(self.view.scope)
                {
                    self.fallback_unavailable_library_order();
                    return;
                }
                let old_focus = self.view.focused_slot();
                let old_selection = self.view.selection_anchor_data();
                self.generation = generation;
                self.view.rows = RowWindow::full(rows);
                self.view.rows.generation = generation;
                self.view.sections = SectionIndex::new(self.view.rows.count, sections);
                self.apply_library_folds();
                if let Some(slot) = self.pending_library_focus.take() {
                    self.view.restore_focused_slot(&slot);
                } else {
                    let saved = crate::scroll_memory::saved_index(scope.key());
                    if saved >= 0 {
                        let data_idx = saved as usize;
                        self.view.sections.unfold_containing_data(data_idx);
                        self.view
                            .select_display(self.view.sections.data_to_display(data_idx));
                    } else if let Some(slot) = old_focus {
                        self.view.restore_focused_slot(&slot);
                    }
                }
                self.view.restore_selection_anchor(old_selection);
                self.view.select_display(self.view.list.cursor);
                self.remember_library_folds();
                self.reconcile_library_fold_motion();
                self.view.rebuild_covers();
                self.view.loading = false;
                self.ensure_marks();
                self.view.error = None;
                self.follow_library(false);
            }
            Event::CommandSuggestions {
                generation,
                start,
                end,
                rows,
            } => {
                if generation != self.command_suggestions_generation || !self.command_line.is_open()
                {
                    return;
                }
                self.command_line
                    .install_search_suggestions(start, end, &rows);
            }
            Event::Notes { id, kind, notes } => {
                // Notes are keyed by (kind, id): an artist biography carries an
                // artist id, so it must never be matched against an album page
                // whose id happens to string-compare equal (D-27).
                if self
                    .page
                    .as_ref()
                    .is_some_and(|page| notes_match_page(&page.descriptor, kind, &id))
                {
                    self.notes = Some((id, notes));
                }
            }
            Event::RowsPatched {
                kind,
                id,
                starred,
                rating,
            } => {
                let patch = |row: &mut Row| {
                    if row.id == id && row.kind == kind {
                        if let Some(starred) = starred {
                            row.starred = starred;
                        }
                        if let Some(rating) = rating {
                            row.rating = i64::from(rating);
                        }
                    }
                };
                for row in self.view.rows.iter_live_mut() {
                    patch(row);
                }
                if let Some(page) = self.page.as_mut() {
                    for row in &mut page.rows {
                        patch(row);
                    }
                }
                if let Some(search) = self.search.as_mut() {
                    for row in &mut search.rows {
                        patch(row);
                    }
                }
                // The page header's favourite/rating belongs to the page's own
                // container kind: compare `PageKind` with `RowKind` instead of
                // only excluding the kinds without those chips, so an Album
                // patch can never land on an Artist page whose id happens to
                // equal the album id.
                if let Some(page) = self
                    .page
                    .as_mut()
                    .filter(|page| page_header_patch_matches(&page.descriptor, kind, &id))
                {
                    if let Some(starred) = starred {
                        page.header.starred = starred;
                    }
                    if let Some(rating) = rating {
                        page.header.rating = i64::from(rating);
                    }
                }
                // The queue's favourite mark is owned by the core: it arrives
                // as a `QueueDelta::Patch`, so echoing a `SetTrackFavorite`
                // here would feed the mutation back into the core.
                if kind == RowKind::Album
                    && let Some((album_id, album_starred, album_rating)) =
                        self.fullscreen_album.as_mut()
                    && *album_id == id
                {
                    if let Some(starred) = starred {
                        *album_starred = starred;
                    }
                    if let Some(rating) = rating {
                        *album_rating = rating;
                    }
                }
            }
            Event::AlbumState {
                id,
                starred,
                rating,
            } => {
                if self
                    .player
                    .current()
                    .is_some_and(|track| track.album_id == id)
                {
                    self.fullscreen_album = Some((id, starred, rating));
                }
            }
            Event::SyncProgress {
                message: _,
                done,
                total,
            } => {
                self.mark_sync_progress(done, total);
            }
            Event::SyncPaused => {
                self.pause_sync();
            }
            Event::LibrarySynced => {
                self.sync_progress = 1.0;
                self.finish_sync();
                self.marks.signature = None;
                self.bridge.refresh_header();
                self.reload();
                self.reload_current_page();
                self.push_toast("Library synced".to_string(), None);
            }
            Event::RadioSaved {
                name,
                offline,
                remote_error,
            } => {
                if let Some(error) = remote_error {
                    self.push_toast(
                        format!("Saved “{name}” locally; server save failed: {error}"),
                        None,
                    );
                } else if offline {
                    self.push_toast(format!("Saved radio “{name}” locally"), None);
                } else {
                    self.push_toast(format!("Saved radio “{name}”"), None);
                }
                if self.page.is_none() && self.view.scope == Scope::Playlists {
                    self.reload();
                }
            }
            Event::Wiped { scope } => {
                self.marks.signature = None;
                match scope.as_str() {
                    "covers" => {
                        if let Some(covers) = COVERS.get()
                            && let Ok(mut covers) = covers.lock()
                        {
                            covers.clear();
                        }
                        self.palette_cover = None;
                        self.clock.tick();
                        self.palette_motion.reset(&self.clock);
                        // The cover files the wipe removed are gone, so the
                        // identity that drives the palette/crossfade must be
                        // dropped too; the library/page reload below paints the
                        // fresh covers.
                        self.current_cover.clear();
                        // Drop every decoded cover (warm slots included) on
                        // the next frame start: the cache works through a
                        // process-wide flag because this event handler has no
                        // `Window`/`App` to update the entity with.
                        crate::ui::image_cache::request_clear();
                        // The wiped originals invalidate every display-sized
                        // derivative cut from them; prune the on-disk cache off
                        // the UI thread (it can hold thousands of files). The
                        // handle is detached: the prune is fire-and-forget.
                        let _prune = crate::app::runtime()
                            .spawn_blocking(crate::ui::fast_image::clear_derivatives);
                    }
                    "lyrics" => {
                        self.lyrics = None;
                        self.lyrics_requested = self.player.current().map(|track| track.id.clone());
                        self.lyrics_overlay = false;
                        self.lyrics_overlay_wanted = false;
                        self.lyrics_layout = None;
                        self.release_lyrics_hold();
                    }
                    "album" => {
                        if let Some(page) = self.page.as_ref()
                            && matches!(page.descriptor.kind, PageKind::Album | PageKind::Artist)
                        {
                            let kind = page.descriptor.kind;
                            let id = page.descriptor.id.clone();
                            self.bridge.request_container_state(kind, id);
                        }
                    }
                    _ => {}
                }
                self.bridge.refresh_header();
                self.reload();
                self.reload_current_page();
                self.push_toast(format!("Wiped {scope}"), None);
            }

            Event::PageContainerState {
                kind,
                id,
                cached,
                starred,
                rating,
            } => {
                if let Some(page) = self
                    .page
                    .as_mut()
                    .filter(|page| page.descriptor.kind == kind && page.descriptor.id == id)
                {
                    page.container_cached = cached;
                    page.header.starred = starred;
                    page.header.rating = i64::from(rating);
                    if !cached {
                        page.container_downloading = false;
                    }
                }
            }
            Event::QueueAppend { tracks: _ } => {
                // Retired in IPC v2: the core streams `QueueDelta::Insert`.
            }
            Event::QueuePaste { tracks: _, at: _ } => {
                // Retired in IPC v2: the core streams `QueueDelta::Insert` and
                // the rows themselves; only the local clipboard bookkeeping
                // stays here.
                self.paste_backup = None;
                self.pending_playlist_cursor = None;
            }
            Event::DownloadStarted { kind, id, on } => {
                self.apply_download_started(&kind, &id, on);
            }
            Event::DownloadSettled => {
                self.push_toast("Download updated.".to_string(), None);
                self.refresh_download_surfaces();
            }
            Event::DownloadsUpgraded { updated, failed } => {
                let message = if failed == 0 {
                    format!("Re-downloaded {updated} track(s) in the configured format.")
                } else if updated == 0 {
                    format!(
                        "{failed} download(s) could not be converted; \
                         the old copies were kept."
                    )
                } else {
                    format!(
                        "{updated} download(s) updated, {failed} failed; \
                         the old copies were kept."
                    )
                };
                self.push_toast(message, None);
                self.refresh_download_surfaces();
            }
            Event::OpenPage { descriptor } => {
                // The core replays the stored page on every UI attach and
                // reconnect. Reopening an already-open page would reset the
                // artist sub-scope/order and push a duplicate Travel place, so
                // that replay refreshes the page in place instead.
                if super::navigation::open_page_reuses_current(
                    self.page.as_ref().map(|page| &page.descriptor),
                    &descriptor,
                ) {
                    self.reload_current_page();
                } else {
                    self.open_descriptor(descriptor);
                }
            }
            Event::OpenPageReveal {
                descriptor,
                row_kind,
                row_id,
            } => {
                let reveal = PendingReveal {
                    page_kind: descriptor.kind,
                    page_id: descriptor.id.clone(),
                    row_kind,
                    row_id,
                };
                self.open_descriptor_reveal(descriptor, Some(reveal));
            }
            Event::Preload {
                scope,
                order,
                count,
                rows,
                sections,
                library_availability,
            } => {
                self.library_availability = library_availability;
                if self.trace {
                    crate::debug_log!(
                        "GPUI trace: preload {} order {} count {}",
                        scope.label(),
                        order,
                        count
                    );
                }
                self.warm.insert((scope, order), (count, sections, rows));
            }
            Event::Marks { generation, result } => {
                // The next render re-checks the window signature; while the
                // player/fullscreen surfaces render every frame this is enough.
                self.marks.update(generation, result);
            }
            Event::Restore { .. } => {
                // Retired in IPC v2: the core replays `PlaybackState` and the
                // queue (Reset + rows) on connect, and sends `OpenPage` for the
                // restored page itself.
            }
            Event::Page {
                generation,
                descriptor,
                header,
                rows,
                artist_view,
                sections,
                artist_availability,
            } => {
                if generation < self.page_generation {
                    return;
                }
                // The payload's view selects the fold memory for the view it is
                // about to install; the staleness guard right below requires it
                // to match the open page, so a reply can never install another
                // view's payload.
                let resolved_view = state::artist_view_for(descriptor.kind, artist_view);
                // Rapid `Shift-J/K/H/L` presses queue several requests; when a
                // reply for a view the page has already switched away from
                // lands, it must not roll the page back. The newer request's
                // reply carries a higher generation and installs next.
                if !self.page.as_ref().is_some_and(|page| {
                    page.descriptor == descriptor && page.artist_view == resolved_view
                }) {
                    return;
                }
                if descriptor.kind == PageKind::Artist {
                    self.artist_availability = artist_availability;
                    if let Some(view) = resolved_view {
                        let fallback = view.without_unavailable_downloaded(artist_availability);
                        if fallback != view {
                            self.page_generation = generation;
                            self.reload_artist_page(fallback);
                            return;
                        }
                    }
                }
                let fold_labels = self.page_fold_labels(&descriptor, resolved_view);
                let Some(page) = self.page.as_mut() else {
                    return;
                };
                let old_slot = page.focused_slot();
                let old_selection = page.selection_anchor_data();
                self.page_generation = generation;
                crate::debug_log!(
                    "GPUI: page cover={:?} title={}",
                    header.cover_url,
                    header.title
                );
                page.install_payload(header, rows, resolved_view, sections);
                page.apply_folds(&fold_labels);
                page.loading = false;
                page.error = None;
                let mut reveal_display = None;
                let mut pending_cursor_applied = false;
                if let Some((id, row, keep_selection)) = self.pending_playlist_cursor.as_ref()
                    && page.descriptor.kind == PageKind::Playlist
                    && &page.descriptor.id == id
                {
                    let row = *row;
                    let keep_selection = *keep_selection;
                    self.pending_playlist_cursor = None;
                    pending_cursor_applied = true;
                    page.sections.unfold_containing_data(row);
                    page.select_display(page.sections.data_to_display(row));
                    if !keep_selection {
                        page.list.selection.clear();
                        self.visual_mode = false;
                    }
                }
                let reveal_index = self.pending_page_reveal.as_ref().and_then(|pending| {
                    if page.descriptor.kind != pending.page_kind
                        || page.descriptor.id != pending.page_id
                    {
                        return None;
                    }
                    page.rows.iter().position(|row| match pending.row_kind {
                        state::RowKind::Song => {
                            row.song_id == pending.row_id || row.id == pending.row_id
                        }
                        state::RowKind::Album
                        | state::RowKind::Artist
                        | state::RowKind::Playlist => row.id == pending.row_id,
                    })
                });
                if let Some(index) = reveal_index {
                    self.pending_page_reveal = None;
                    page.sections.unfold_containing_data(index);
                    let display = page.sections.data_to_display(index);
                    page.select_display(display);
                    page.list.selection.clear();
                    reveal_display = Some(display);
                } else if !pending_cursor_applied && let Some(slot) = old_slot {
                    page.restore_focused_slot(&slot);
                }
                if page.list.selection.active() {
                    page.restore_selection_anchor(old_selection);
                }
                page.select_display(page.list.cursor);
                self.remember_page_folds();
                // `apply_folds` and the cursor/reveal unfolds above are the
                // final page projection for this payload; re-project the fold
                // animation onto it (a live refresh keeps in-flight folds,
                // an `unfold_containing_data` reveal glides instead of snaps).
                self.reconcile_page_fold_motion();
                self.follow_page(false);
                if let Some(display) = reveal_display {
                    self.land_page(display);
                }
                self.marks.signature = None;
                self.ensure_marks();
                if let Some((kind, id)) = self.page.as_ref().and_then(|page| {
                    matches!(page.descriptor.kind, PageKind::Album | PageKind::Artist)
                        .then(|| (page.descriptor.kind, page.descriptor.id.clone()))
                }) {
                    self.bridge.request_container_state(kind, id);
                }
            }
            Event::LoginRequired { offline_available } => {
                self.login = Some(Self::login_state(LoginMode::SignIn, offline_available));
            }
            Event::LoggedIn {
                server_url,
                username,
                offline,
            } => {
                // The daemon replays the stored auth event to every new UI
                // client, and again after every reconnect. That replay is not
                // an auth transition: the replayed `Header` for the same
                // identity lands first, while a real sign-in (or AddAccount)
                // always has the login form open. Treating the replay as a
                // transition wiped the in-flight startup load and issued a
                // duplicate `load_library` on every attach.
                let replay = self.login.is_none()
                    && self.header.as_ref().is_some_and(|header| {
                        header.server_url == server_url && header.username == username
                    });
                self.connection_offline = offline;
                self.login = None;
                if !replay {
                    self.reset_for_account();
                    self.header = Some(Header {
                        server_url,
                        username,
                        last_sync: None,
                    });
                    // Auth state is announced with a toast, not the empty-list
                    // banner: `self.error` is reserved for surface load
                    // failures.
                    self.push_toast(
                        if offline { "Offline mode" } else { "Logged in" }.to_string(),
                        None,
                    );
                    self.bridge.load_library(self.view.scope, self.view.order);
                    if !offline {
                        self.bridge.refresh_header();
                    }
                }
            }
            Event::LoggedOut => {
                self.reset_for_account();
                self.login = Some(Self::login_state(LoginMode::SignIn, false));
                self.header = None;
                self.push_toast("Logged out".to_string(), None);
            }
            Event::PlaylistSaved {
                name,
                offline,
                created,
                removed,
                moved,
                rows,
                playlist_id,
                cursor,
                error,
            } => {
                let failed = error.is_some();
                if !failed && !removed && rows > 0 {
                    self.paste_backup = None;
                    self.pending_playlist_cursor = None;
                }
                if failed
                    && self.clipboard_kind.is_none()
                    && self.clipboard_ids.is_empty()
                    && let Some((kind, ids)) = self.paste_backup.take()
                {
                    self.clipboard_kind = Some(kind);
                    self.clipboard_ids = ids;
                }
                let verb = if removed {
                    "remove from"
                } else if created {
                    "create"
                } else {
                    "update"
                };
                if let Some(error) = error {
                    self.push_toast(format!("Could not {verb} “{name}”: {error}"), None);
                } else if offline {
                    self.push_toast(format!("Saved “{name}” locally"), None);
                } else if created {
                    self.push_toast(format!("Created “{name}”"), None);
                } else if removed && rows > 0 {
                    self.push_toast(
                        format!(
                            "Deleted {rows} {} from “{name}”",
                            if rows == 1 { "row" } else { "rows" }
                        ),
                        None,
                    );
                } else if removed {
                    self.push_toast(format!("Removed from “{name}”"), None);
                } else if moved {
                    // Reordering is visible in the list; no toast to spam.
                } else if rows > 0 {
                    self.push_toast(
                        format!(
                            "Added {rows} {} to “{name}”",
                            if rows == 1 { "track" } else { "tracks" }
                        ),
                        None,
                    );
                } else {
                    self.push_toast(format!("Added to “{name}”"), None);
                }
                if failed {
                    return;
                }
                if self.page.is_none() && self.view.scope == Scope::Playlists {
                    self.reload();
                }
                // The backend refreshed the playlist's cached entries before
                // sending this event; reload an open playlist page so the rows
                // and count match what was just added or removed, and park the
                // cursor on the edited row for the reload.
                if let (Some(id), Some(row)) = (playlist_id, cursor)
                    && self.page.as_ref().is_some_and(|page| {
                        page.descriptor.kind == PageKind::Playlist && page.descriptor.id == id
                    })
                {
                    self.pending_playlist_cursor = Some((id, row, moved));
                }
                if self
                    .page
                    .as_ref()
                    .is_some_and(|page| page.descriptor.kind == PageKind::Playlist)
                {
                    self.reload_current_page();
                }
            }
            Event::PlaylistDeleted { id, name, error } => {
                if let Some(error) = error {
                    self.push_toast(format!("Could not delete playlist “{name}”: {error}"), None);
                } else {
                    self.push_toast(format!("Deleted playlist “{name}”"), None);
                    if self.page.as_ref().is_some_and(|page| {
                        page.descriptor.kind == PageKind::Playlist && page.descriptor.id == id
                    }) {
                        self.page = None;
                        self.page_fold_motion.clear();
                        self.pending_fold_follow = None;
                        self.travel.clear();
                    }
                    if self.view.scope == Scope::Playlists {
                        self.reload();
                    }
                }
            }
            Event::AccountRemoved { label, next } => {
                if next.is_some() {
                    self.reset_for_account();
                    self.login = None;
                    self.push_toast(format!("Removed {label}"), None);
                    self.bridge.refresh_header();
                    self.bridge.load_library(self.view.scope, self.view.order);
                } else {
                    self.reset_for_account();
                    self.login = Some(Self::login_state(LoginMode::SignIn, false));
                    self.header = None;
                    self.push_toast(format!("Removed {label}"), None);
                }
            }
            Event::AuthError(message) => {
                if let Some(login) = self.login.as_mut() {
                    login.busy = false;
                    login.error = Some(message.clone());
                }
                self.error = Some(message);
            }
            Event::Lyrics { song_id, document } => {
                crate::debug_log!(
                    "GPUI: lyrics {} lines synced={} source={}",
                    song_id,
                    document.lines.len(),
                    document.source
                );
                let new_song = self.lyrics.as_ref().map(|lyrics| lyrics.song_id.clone())
                    != Some(song_id.clone());
                self.lyrics = Some(LyricsState {
                    song_id,
                    synced: document.synced,
                    source: document.source,
                    lines: document
                        .lines
                        .into_iter()
                        .map(|line| (line.start_ms, line.value))
                        .collect(),
                });
                if new_song {
                    self.lyrics_window_start = 0;
                    self.lyrics_lines = Vec::new();
                    self.lyrics_layout = None;
                    self.release_lyrics_hold();
                    self.clock.tick();
                    self.lyrics_track_fade
                        .target(0.0, 0.0, anim::Curve::Standard, &self.clock);
                    self.lyrics_track_fade
                        .target(1.0, 300.0, anim::Curve::Decelerate, &self.clock);
                }
            }
            Event::Palette { cover_art, roles } => {
                let current = self
                    .player
                    .current()
                    .map(|track| track.cover_art.as_str())
                    .unwrap_or_default();
                if current == cover_art {
                    let next = palette::Palette::from_roles(&roles);
                    self.clock.tick();
                    self.palette_motion.set(next, &self.clock, true);
                }
            }
            Event::PaletteReset { cover_art } => {
                let current = self
                    .player
                    .current()
                    .map(|track| track.cover_art.as_str())
                    .unwrap_or_default();
                if current == cover_art {
                    self.clock.tick();
                    self.palette_motion.reset(&self.clock);
                }
            }
            Event::Queue {
                tracks: _,
                start: _,
            } => {
                // Retired in IPC v2: `QueueDelta::Reset` + `QueueRows` replace
                // the full queue payload.
                self.playback_error = None;
            }
            Event::Search {
                generation,
                query,
                rows,
                most_played,
            } => {
                if let Some(search) = self.search.as_mut()
                    && generation >= search.generation
                {
                    if search.editor.text != query {
                        return;
                    }
                    search.generation = generation;
                    let rows_changed = search.merge_rows(rows, most_played);
                    search.loading = false;
                    self.search_loading_since = None;
                    if !most_played && !search.editor.text.is_empty() && search.rows.is_empty() {
                        self.clock.tick();
                        self.search_denied_at = Some(self.clock.now);
                        self.search_denied_query = search.editor.text.clone();
                    }
                    if rows_changed {
                        search.scope_cursors = [0; 4];
                        search.selection.clear();
                        self.hovered_row = None;
                        crate::debug_log!(
                            "GPUI: search scopes songs={} albums={} artists={} playlists={}",
                            search.scope_count(0),
                            search.scope_count(1),
                            search.scope_count(2),
                            search.scope_count(3)
                        );
                        if search.scope_count(search.scope) == 0 {
                            for step in 0..4 {
                                let candidate = (search.scope + step) % 4;
                                if search.scope_count(candidate) > 0 {
                                    search.scope = candidate;
                                    break;
                                }
                            }
                        }
                        self.follow_search(false);
                    }
                }
            }
            Event::Error(message) => {
                if self.clipboard_kind.is_none()
                    && self.clipboard_ids.is_empty()
                    && let Some((kind, ids)) = self.paste_backup.take()
                {
                    self.clipboard_kind = Some(kind);
                    self.clipboard_ids = ids;
                }
                self.finish_sync();
                let reconcile = self
                    .page
                    .as_mut()
                    .filter(|page| page.container_downloading)
                    .map(|page| {
                        page.container_downloading = false;
                        (page.descriptor.kind, page.descriptor.id.clone())
                    });
                if let Some((kind, id)) = reconcile
                    && matches!(kind, PageKind::Album | PageKind::Artist)
                {
                    self.bridge.request_container_state(kind, id);
                }
                // A failed download/removal never sends `DownloadSettled`, so
                // roll the optimistic row marks back from the ledger.
                self.marks.inflight = false;
                self.marks.signature = None;
                self.ensure_marks();
                if let Some(search) = self.search.as_mut() {
                    search.loading = false;
                }
                self.view.loading = false;
                self.view.error = Some(message.clone());
                self.error = Some(message.clone());
                let lower = message.to_lowercase();
                let retry = if lower.contains("playback") {
                    self.last_play.as_ref().map(|_| RetryAction::Playback)
                } else if lower.contains("library")
                    || lower.contains("search")
                    || lower.contains("sync")
                {
                    Some(RetryAction::ReloadLibrary)
                } else {
                    None
                };
                self.push_toast(message, retry);
            }
        }
    }
}

impl AppRoot {
    /// Re-reads the download marks and any downloaded-catalog surface after a
    /// download mutation. Shared by the single-download settle event and the
    /// bulk download-format upgrade pass.
    fn refresh_download_surfaces(&mut self) {
        self.marks.signature = None;
        self.warm.clear();
        self.preloaded = false;
        self.ensure_marks();
        // The downloaded-catalog views gain or lose rows with the ledger, so
        // they must be rebuilt (marks alone cannot add a row that the
        // server-backed list never had). Other orders still re-request the
        // current library so the availability snapshot tracks the new ledger.
        if self.connection_offline || self.view.order_label() == crate::library::DOWNLOADED_ORDER {
            self.reload();
        } else {
            self.bridge.load_library(self.view.scope, self.view.order);
        }
        // The artist page filters its rows through the same catalog in offline
        // mode or on the `Downloaded` ordering, and every order carries the
        // fresh artist availability snapshot.
        if self
            .page
            .as_ref()
            .is_some_and(|page| page.descriptor.kind == PageKind::Artist)
        {
            self.reload_current_page();
        }
        if let Some((kind, id)) = self.page.as_ref().and_then(|page| {
            matches!(page.descriptor.kind, PageKind::Album | PageKind::Artist)
                .then(|| (page.descriptor.kind, page.descriptor.id.clone()))
        }) {
            if let Some(page) = self.page.as_mut() {
                page.container_downloading = false;
            }
            self.bridge.request_container_state(kind, id);
        }
    }

    pub(in crate::ui) fn login_state(mode: LoginMode, offline_available: bool) -> LoginState {
        LoginState {
            mode,
            auth: LoginAuth::Password,
            server: TextModal::new(),
            username: TextModal::new(),
            password: TextModal::new(),
            field: 0,
            busy: false,
            error: None,
            offline_available,
        }
    }

    /// Restores every session-scoped field to the value `AppRoot::new` starts
    /// with. This must stay exhaustive: a field left behind leaks the previous
    /// account's UI state into the next one. Fields that outlive a session
    /// (window size, palette motion, clocks, the bridge/player handles and all
    /// per-frame diagnostics) are intentionally untouched.
    fn reset_for_account(&mut self) {
        // The queue and transport belong to the core; an account switch makes
        // it replay a fresh state/queue rather than mutating the view here.
        self.state_seeded = false;
        self.player.reset_for_reconnect();
        self.current_cover.clear();
        self.playback_error = None;
        self.connection_offline = false;
        self.library_availability = crate::model::LibraryAvailability::ALL;
        self.artist_availability = crate::model::ArtistAvailability::ALL;
        self.eq_profile = None;
        // Playback settings are application-wide (the core republishes them);
        // they are not account state, so they outlive the reset.
        self.track_info = None;
        self.track_info_song.clear();
        self.settings_open = false;
        self.settings_cursor = 0;
        self.error = None;
        self.generation = 0;
        self.library_scroll = scroll_modal::ListScrollModal::new(
            scroll_modal::LIBRARY,
            header_height(SectionSurface::Library, self.visuals.fonts),
        );
        self.page_scroll_modal = scroll_modal::ListScrollModal::new(
            scroll_modal::ALBUM,
            header_height(SectionSurface::Page, self.visuals.fonts),
        );
        self.page_layout_mode = None;
        self.queue_scroll_modal = scroll_modal::ListScrollModal::new(
            scroll_modal::QUEUE,
            header_height(SectionSurface::Queue, self.visuals.fonts),
        );
        self.search_scroll = scroll_modal::ScrollModal::new(scroll_modal::SEARCH);
        self.view = ViewState::default();
        self.page = None;
        // `page_generation` is the highest accepted page-reply token from the
        // bridge. Stay monotonic: resetting it would let a delayed reply for
        // the previous account's page overwrite the new one.
        self.page_state_marker = None;
        self.travel.clear();
        self.search = None;
        self.search_open = false;
        self.search_loading_since = None;
        self.search_denied_at = None;
        self.search_denied_query.clear();
        self.search_anim = anim::Behavior::new(0.0);
        self.palette_cover = None;
        self.hovered_row = None;
        self.hovered_page = None;
        self.pending_page_reveal = None;
        self.queue_open = false;
        self.queue_list.cursor = 0;
        self.queue_list.selection.clear();
        self.queue_focus = None;
        self.queue_sections_prev = None;
        self.queue_folds.clear();
        self.library_folds.clear();
        self.page_folds.clear();
        self.library_fold_motion.clear();
        self.page_fold_motion.clear();
        self.queue_fold_motion.clear();
        self.pending_fold_follow = None;
        self.pending_library_focus = None;
        self.hovered_section = None;
        self.queue_anim = anim::Behavior::new(0.0);
        self.repeat = crate::player::Repeat::Off;
        self.clipboard_kind = None;
        self.clipboard_ids.clear();
        self.paste_backup = None;
        self.pending_playlist_cursor = None;
        self.visual_mode = false;
        self.last_player_index = 0;
        self.fullscreen = false;
        self.fullscreen_anim = anim::Behavior::new(0.0);
        self.fullscreen_focus = FullscreenFocus::Cover;
        self.fullscreen_album = None;
        self.fullscreen_album_requested = None;
        self.lyrics = None;
        self.lyrics_requested = None;
        self.lyrics_overlay = false;
        self.lyrics_overlay_wanted = false;
        self.lyrics_overlay_anim = anim::Behavior::new(0.0);
        self.lyrics_layout = None;
        self.lyrics_active_line = None;
        self.lyrics_window_start = 0;
        self.lyrics_lines = Vec::new();
        self.lyrics_shift = anim::Behavior::new(0.0);
        self.lyrics_track_fade = anim::Behavior::new(1.0);
        self.release_lyrics_hold();
        self.toasts.clear();
        self.hold_toast = None;
        self.mute_toast = None;
        self.mute_toast_level = None;
        self.transport_press = [None; 3];
        self.playback_key_hold = None;
        self.quit_armed_at = None;
        self.last_play = None;
        self.restored = false;
        self.header = None;
        self.notes = None;
        self.description = None;
        self.description_scroll = gpui::ScrollHandle::new();
        self.close_line_search();
        self.close_command_line();
        self.command_suggestions_generation = 0;
        self.line_search_snapshot = Vec::new();
        self.line_search_surfaces = Vec::new();
        self.pending_ipc.clear();
        self.alt.dismiss();
        self.alt_menu = None;
        self.alt_target = None;
        self.alt_anchor = None;
        self.alt_spawn = anim::Behavior::new(0.0);
        self.alt_held = false;
        self.alt_was_typing = false;
        self.marks = MarksState::default();
        self.warm.clear();
        self.preloaded = false;
        self.row_scales.borrow_mut().clear();
        self.image_cache_entries = 0;
        self.image_cache_bytes = 0;
        self.image_cache_hits = 0;
        self.image_cache_misses = 0;
        self.status_focus = None;
        self.syncing = false;
        self.sync_progress = 0.0;
        self.sync_fill = anim::Behavior::new(0.0);
        self.sync_spin_started = 0.0;
        self.sync_spin_offset = 0.0;
        self.sync_settle = anim::Behavior::new(0.0);
        self.topbar_scroll = gpui::ScrollHandle::new();
        self.topbar_info_scroll = gpui::ScrollHandle::new();
        self.topbar_marquee_started = std::time::Instant::now();
        self.topbar_manual_scroll = None;
        self.topbar_last_offset = 0.0;
        self.topbar_identity_width.set(0.0);
        self.topbar_identity_signature = 0;
        self.resize_last_size = None;
        self.resize_recenter = false;
    }
}

/// Whether a `RowsPatched` mark belongs to the open page's own header. The
/// header carries the container's favourite/rating, so only an Album patch may
/// land on an Album page and an Artist patch on an Artist page: comparing the
/// canonical [`PageKind`]/[`RowKind`] vocabularies prevents id collisions from
/// patching a page of another kind.
fn page_header_patch_matches(descriptor: &PageDescriptor, kind: RowKind, id: &str) -> bool {
    matches!(kind, RowKind::Album | RowKind::Artist)
        && descriptor.kind.item_kind() == kind.item_kind()
        && descriptor.id == id
}

/// Whether a backend notes reply belongs to the open page.
///
/// Album descriptions and artist biographies are cached in different tables
/// and carry unrelated provider ids, so the event says which kind its id names
/// (D-27): only the page's own kind may consume it. Playlist and radio pages
/// have no description profile at all.
fn notes_match_page(descriptor: &PageDescriptor, kind: crate::bridge::NotesKind, id: &str) -> bool {
    use crate::bridge::NotesKind;
    let expected = match descriptor.kind {
        PageKind::Album => NotesKind::Album,
        PageKind::Artist => NotesKind::Artist,
        PageKind::Playlist | PageKind::Radio => return false,
    };
    descriptor.id == id && kind == expected
}

#[cfg(test)]
mod tests {
    use super::{notes_match_page, page_header_patch_matches};
    use crate::bridge::NotesKind;
    use crate::model::{PageDescriptor, PageKind, RowKind};

    fn page(kind: PageKind, id: &str) -> PageDescriptor {
        PageDescriptor {
            kind,
            id: id.to_string(),
            radio_seed_kind: None,
        }
    }

    #[test]
    fn page_header_patch_matches_the_page_own_kind_only() {
        assert!(page_header_patch_matches(
            &page(PageKind::Album, "al1"),
            RowKind::Album,
            "al1"
        ));
        assert!(page_header_patch_matches(
            &page(PageKind::Artist, "ar1"),
            RowKind::Artist,
            "ar1"
        ));
        assert!(
            !page_header_patch_matches(&page(PageKind::Artist, "al1"), RowKind::Album, "al1"),
            "an Album patch must not touch an Artist page"
        );
        assert!(
            !page_header_patch_matches(&page(PageKind::Playlist, "p1"), RowKind::Playlist, "p1"),
            "playlist pages have no favourite/rating header"
        );
        assert!(
            !page_header_patch_matches(&page(PageKind::Album, "al1"), RowKind::Song, "al1"),
            "song rows never patch a container header"
        );
        assert!(
            !page_header_patch_matches(&page(PageKind::Album, "al1"), RowKind::Album, "al2"),
            "the id must belong to the open page"
        );
    }

    /// D-27: the notes payload carries its own kind, so an artist biography
    /// keyed by an artist id can never be shown through an album page (and
    /// vice versa) even when the id strings compare equal.
    #[test]
    fn notes_match_the_open_page_kind_and_id() {
        assert!(notes_match_page(
            &page(PageKind::Album, "al1"),
            NotesKind::Album,
            "al1"
        ));
        assert!(notes_match_page(
            &page(PageKind::Artist, "ar1"),
            NotesKind::Artist,
            "ar1"
        ));
        assert!(
            !notes_match_page(&page(PageKind::Artist, "al1"), NotesKind::Album, "al1"),
            "an album description must not land on an artist page"
        );
        assert!(
            !notes_match_page(&page(PageKind::Album, "al1"), NotesKind::Artist, "al1"),
            "an artist biography must not land on an album page"
        );
        assert!(
            !notes_match_page(&page(PageKind::Album, "al1"), NotesKind::Album, "al2"),
            "the id must belong to the open page"
        );
        assert!(
            !notes_match_page(&page(PageKind::Playlist, "p1"), NotesKind::Album, "p1"),
            "playlist pages have no notes profile"
        );
        assert!(
            !notes_match_page(&page(PageKind::Radio, "r1"), NotesKind::Album, "r1"),
            "radio pages have no notes profile"
        );
    }
}
