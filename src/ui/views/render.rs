//! Root render composition.

use super::super::*;

impl Render for AppRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame_started = std::time::Instant::now();
        self.frames = self.frames.wrapping_add(1);
        self.sync_queue_cursor();
        let viewport = window.viewport_size();
        let viewport_w = f32::from(viewport.width);
        let viewport_h = f32::from(viewport.height);
        let previous_size = self.resize_last_size;
        self.win_w = viewport_w;
        self.win_h = viewport_h;
        self.scale_factor = window.scale_factor();
        perf::set_window_active(window.is_window_active());
        perf::set_transport_active(
            self.player.state() == crate::player::State::Playing
                || self.player.is_loading()
                || self.player.is_retrying(),
        );
        if self.awaiting_core {
            // Startup could not reach the core: keep a minimal retry surface
            // up until the supervisor reports `Connected` (it retries in the
            // background, so the window appears immediately either way).
            self.focus.focus(window);
            return self
                .core_waiting_view(self.image_cache.clone())
                .into_any_element();
        }
        if !self.activation_observed {
            self.activation_observed = true;
            cx.observe_window_activation(window, |this, window, cx| {
                perf::set_window_active(window.is_window_active());
                if !window.is_window_active() {
                    // A keyboard grab can swallow the key-up; drop the pending
                    // hold so it cannot jump on the next tap.
                    this.cancel_playback_hold();
                }
                this.refresh_lyrics_overlay();
                cx.notify();
            })
            .detach();
        }
        self.refresh_lyrics_overlay();
        if self.trace && self.frames.is_multiple_of(120) {
            crate::debug_log!("GPUI trace: frame {}", self.frames);
        }
        self.clock.tick();
        // RetractAnim: record the painted row counts the lists are about to be
        // handed, apply a fold follow deferred until the post-fold layout has
        // been measured, and advance the per-surface fold animations. The view
        // tree below reads the animated fold state.
        self.note_fold_measurements();
        self.apply_pending_fold_follow();
        self.drive_fold_motion(window);
        // Cover images are finite: anything nothing asked for in the last two
        // frames (a page we just left, a closed overlay) is unloaded here, so a
        // travel session holds one screen's covers instead of every cover it
        // ever showed.
        self.image_cache
            .update(cx, |cache, cx| cache.begin_frame(window, cx));
        // Page entries are virtual: only the open page exists. Drop the render
        // state keyed by the page just left as soon as the page identity moves,
        // so a travel session keeps one page's worth of row/cover bookkeeping.
        let page_moved = crate::ui::app::navigation::needs_page_prune(
            self.page_state_marker,
            self.page_generation,
            self.page.is_some(),
        );
        if page_moved {
            // Release the retired page's covers *before* the new page is laid
            // out and paints its own hero. Without this the outgoing hero
            // texture and the incoming one can occupy the sprite atlas at the
            // same time, and the renderer's texture pool keeps the extra atlas
            // allocation even after the old image is evicted. Warm slots
            // survive, so an album/artist bounce reuses its heroes.
            self.image_cache
                .update(cx, |cache, cx| cache.purge_retired(window, cx));
        }
        if page_moved {
            self.page_state_marker = Some((self.page_generation, self.page.is_some()));
            self.prune_page_state();
            // Cover decodes allocate multi-megabyte source buffers; without a
            // trim glibc keeps that page-change high-water in its arenas even
            // after the retired textures are gone.
            crate::linux::malloc_trim();
            // The released page's covers are unloaded on the next frame. Ask
            // for that frame explicitly: otherwise the window can go idle right
            // after the navigation and hold the retired page's covers until the
            // user happens to touch the UI again.
            request_frame(window, "cover-release");
        }
        let resized = previous_size.is_some_and(|(width, height)| {
            (width - viewport_w).abs() > 0.5 || (height - viewport_h).abs() > 0.5
        });
        self.resize_last_size = Some((viewport_w, viewport_h));
        let recenter = resize_recenter_now(resized, &mut self.resize_recenter);
        if resized {
            // The list lays the new viewport out during this frame; re-center
            // on the next available frame instead of after a fixed delay.
            // Bypass the unfocused frame gate: a resize is a one-shot layout
            // settlement that must still run when a tiled WM resizes an
            // unfocused window.
            perf::request_frame(window, "resize");
        }
        #[cfg(debug_assertions)]
        {
            let image_load_us = self.image_cache.read(cx).stats().load_us;
            self.frame_hud.observe(self.clock.dt);
            self.frame_hud.observe_image_load(image_load_us);
        }
        palette::publish(self.palette_motion.value(&self.clock));
        if !self.palette_motion.settled(&self.clock) {
            request_frame(window, "palette");
        }
        // Cover identity first: the palette follows the identity's stable
        // cover-art id, so same-album track changes do not reset it.
        self.refresh_current_cover();
        // `changed()` only starts the crossfade; keep the frame chain alive for
        // its 120 ms window so the new cover reaches full opacity.
        if self.current_cover.fade_active() {
            request_frame(window, "cover-fade");
        }
        self.sync_palette();
        let playback_index = self.player.index();
        if playback_index != self.last_player_index {
            self.last_player_index = playback_index;
            if self.queue_open {
                self.land_queue_data(playback_index);
            }
        }
        self.refresh_lyrics_emphasis();
        self.sync_lyrics_layout(window);
        if self.exiting.is_none()
            && let Some(ms) = self.quit_after_ms
            && self.clock.now * 1000.0 >= ms as f64
        {
            self.exiting = Some(self.clock.now);
        }
        if self.login.is_some() {
            self.pending_ipc.clear();
            // Keyboard remains the primary login path, but the fields/button
            // also carry mouse listeners. Keep the form inside the root key
            // handler: returning the bare view here would bypass both
            // `track_focus` and `on_key_down`, leaving the fields uneditable.
            self.focus.focus(window);
            let login = div()
                .image_cache(self.image_cache.clone())
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::on_key_down))
                .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
                .size_full()
                .child(self.login_view(window, &*cx));
            #[cfg(debug_assertions)]
            let login = if debug::hud_enabled() {
                login.child(self.frame_hud.view())
            } else {
                login
            };
            return login.into_any_element();
        }
        // A-02: IPC/`:` commands are executed from a deferred task after this
        // frame finishes, never from inside `render`, so they cannot mutate the
        // view while it is being composed.
        self.schedule_pending_ipc_drain(window, cx);
        let progress = self.search_anim.target(
            if self.search_open { 1.0 } else { 0.0 },
            anim::STANDARD_MS,
            if self.search_open {
                anim::Curve::Decelerate
            } else {
                anim::Curve::Accelerate
            },
            &self.clock,
        );
        if self.search.is_some() && !self.search_open && progress <= 0.001 {
            self.search = None;
        }
        if self.search.is_some() && !self.search_anim.settled(&self.clock) {
            request_frame(window, "search-anim");
        }
        if self.search.as_ref().is_some_and(|search| search.loading)
            || self.search_denied_opacity() > 0.0
        {
            request_frame(window, "search-loading");
        }
        let line_progress = self.line_search_anim.target(
            if self.line_search.open { 1.0 } else { 0.0 },
            anim::STANDARD_MS,
            if self.line_search.open {
                anim::Curve::Decelerate
            } else {
                anim::Curve::Accelerate
            },
            &self.clock,
        );
        if !self.line_search_anim.settled(&self.clock) || self.line_search_denied_opacity() > 0.0 {
            request_frame(window, "line-search");
        }
        let line_overlay = (self.line_search.open || line_progress > 0.001)
            .then(|| self.line_search_overlay(window, line_progress));
        let command_progress = self.command_line_anim.target(
            self.command_line.animation_target(),
            anim::STANDARD_MS,
            self.command_line.anim_curve(),
            &self.clock,
        );
        if !self.command_line_anim.settled(&self.clock)
            || self.command_line.denied_opacity(self.clock.now) > 0.0
        {
            request_frame(window, "command-line");
        }
        let command_overlay = (self.command_line.is_open() || command_progress > 0.001)
            .then(|| self.command_line_overlay(window, command_progress));
        self.animate_alt(if self.alt.armed { 1.0 } else { 0.0 });
        let alt_progress = self.alt_spawn.value(&self.clock);
        if !self.alt_spawn.settled(&self.clock) {
            request_frame(window, "alt");
        }
        if !self.alt.armed && alt_progress <= 0.001 {
            self.alt_menu = None;
            self.alt_target = None;
        }
        let alt_overlay =
            (self.alt.armed || alt_progress > 0.001).then(|| self.alt_overlay(alt_progress));
        let queue_progress = self.queue_anim.target(
            if self.queue_open { 1.0 } else { 0.0 },
            anim::EMPHASIZED_MS,
            if self.queue_open {
                anim::Curve::Decelerate
            } else {
                anim::Curve::Accelerate
            },
            &self.clock,
        );
        if !self.queue_anim.settled(&self.clock) {
            request_frame(window, "queue");
        }
        let fullscreen_progress = self.fullscreen_anim.target(
            if self.fullscreen { 1.0 } else { 0.0 },
            anim::EMPHASIZED_MS,
            if self.fullscreen {
                anim::Curve::Decelerate
            } else {
                anim::Curve::Accelerate
            },
            &self.clock,
        );
        if !self.fullscreen_anim.settled(&self.clock) {
            request_frame(window, "fullscreen");
        }
        if self.fullscreen {
            self.request_current_lyrics();
            self.ensure_marks();
            self.refresh_fullscreen_album_state();
        }
        let lyrics_overlay_progress = self.lyrics_overlay_anim.target(
            if self.lyrics_overlay { 1.0 } else { 0.0 },
            anim::QUICK_MS,
            anim::Curve::Standard,
            &self.clock,
        );
        if !self.lyrics_overlay_anim.settled(&self.clock) {
            request_frame(window, "lyrics-overlay");
        }
        let fullscreen_overlay = (self.fullscreen || fullscreen_progress > 0.001)
            .then(|| self.fullscreen_overlay(fullscreen_progress, window, cx));
        let exit_overlay = self.exiting.map(|started| {
            let progress = (((self.clock.now - started) / 0.200) as f32).clamp(0.0, 1.0);
            self.exit_overlay(progress)
        });
        self.toasts
            .retain(|toast| self.clock.now - toast.created_at < anim::TOAST_TTL_S);
        // A toast animates only while it pops in and while it fades out at the
        // end of its TTL; the long static hold in between is a timer, not a
        // vsync spin (so an idle Home with a toast on screen still sleeps).
        let toast_entrance_s = f64::from(anim::TOAST_IN_MS) / 1000.0;
        let mut toast_wake: Option<f64> = None;
        let mut toast_animating = false;
        for toast in &self.toasts {
            let age = self.clock.now - toast.created_at;
            let remaining = anim::TOAST_TTL_S - age;
            if age < toast_entrance_s || remaining <= anim::TOAST_FADE_OUT_S {
                toast_animating = true;
            } else {
                let delay = remaining - anim::TOAST_FADE_OUT_S;
                toast_wake = Some(toast_wake.map_or(delay, |current: f64| current.min(delay)));
            }
        }
        if toast_animating {
            request_frame(window, "toast");
        } else if let Some(delay) = toast_wake
            && perf::frames_wanted(window.is_window_active())
        {
            wake_after(cx, std::time::Duration::from_secs_f64(delay.max(0.001)));
        }
        // The held-key counter refreshes itself on every repeat; its TTL is the
        // only authority on when it goes away, so a lost key-up cannot strand it.
        // It runs on `CLOCK_MONOTONIC` like the hold, because `clock.now` only
        // advances while frames render and an idle window would expire it at once.
        let now_ns = crate::linux::monotonic_ns();
        let mut hold_wake = None;
        if let Some(hold) = self.hold_toast.as_ref() {
            if hold.expired(now_ns) {
                self.hold_toast = None;
            } else {
                hold_wake = Some(std::time::Duration::from_nanos(
                    super::super::HOLD_TOAST_TTL_NS.saturating_sub(now_ns - hold.at_ns),
                ));
            }
        }
        if let Some(delay) = hold_wake
            && perf::frames_wanted(window.is_window_active())
        {
            // The bubble is static after its pop-in; wake once at its TTL.
            wake_after(cx, delay);
        }
        // Sticky mute bubble: no TTL, so it repaints only while popping in.
        if self.mute_toast.as_ref().is_some_and(|mute| {
            self.clock.now - mute.created_at < f64::from(anim::TOAST_IN_MS / 1000.0)
        }) {
            request_frame(window, "mute-toast");
        }
        let reconnect_banner = self.reconnecting.clone().map(|notice| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .px_4()
                .py_1()
                .bg(rgb(palette::tertiary_container()))
                .text_size(px(self.visuals.fonts.label_medium))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(palette::on_tertiary_container()))
                .child(spinning_icon(
                    "reconnect-spin",
                    0,
                    "loading-loop.svg",
                    13.0,
                    palette::on_tertiary_container(),
                ))
                .child(notice)
                .into_any_element()
        });
        let toast_overlay =
            (!self.toasts.is_empty() || self.hold_toast.is_some() || self.mute_toast.is_some())
                .then(|| self.toast_overlay(&*cx));
        let queue_overlay = (self.queue_open || queue_progress > 0.001)
            .then(|| self.queue_overlay(&*cx, queue_progress));
        let overlay = self
            .search
            .as_ref()
            .map(|search| self.search_overlay(window, &*cx, search, progress));
        let description_overlay = self.description_overlay(&*cx);
        let settings_overlay = self.settings_overlay(&*cx);
        if let Some(started) = self.exiting {
            request_frame(window, "exiting");
            if self.clock.now - started >= 0.200 {
                self.bridge.shutdown_core();
                window.remove_window();
            }
        }
        if self.page.is_some() {
            self.ensure_page_metrics();
            self.ensure_marks();
        }
        if self.queue_open {
            self.ensure_queue_metrics();
        }
        self.ensure_library_window();
        if recenter {
            self.recenter_after_resize();
        }
        if !self.preloaded && self.view.rows.count > 0 && self.view.scope != Scope::Playlists {
            self.preloaded = true;
            let start_scope = self.view.scope;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(350))
                    .await;
                _ = this.update(cx, |this, _| {
                    for scope in Scope::ALL {
                        if scope != start_scope && scope != Scope::Playlists {
                            this.bridge.preload_library(scope, 0);
                        }
                    }
                });
            })
            .detach();
        }
        let queue_sections = self.queue_sections();
        let page_following = self
            .page
            .as_ref()
            .is_some_and(|page| self.page_scroll_modal.apply(&page.sections, self.clock.now));
        let following = self
            .library_scroll
            .apply(&self.view.sections, self.clock.now)
            | page_following
            | self
                .queue_scroll_modal
                .apply(&queue_sections, self.clock.now)
            | self.search_scroll.apply(self.clock.now);
        if following {
            request_frame(window, "follow");
        }
        if let Some(delay) = self.refresh_topbar_marquee(window) {
            // The top-bar title is in its initial pause; a timer wakes it for
            // the loop instead of burning vsync frames during the hold.
            wake_after(cx, delay);
        }
        let top = self.top_bar(&*cx);
        let body = if self.page.is_some() {
            self.page_view(&*cx).into_any_element()
        } else {
            self.list(&*cx, window).into_any_element()
        };
        if self.row_scales.borrow().values().any(|emphasis| {
            !emphasis.cover.settled(&self.clock) || !emphasis.text.settled(&self.clock)
        }) || !self.library_hover_fill.settled(&self.clock)
            || !self.page_hover_fill.settled(&self.clock)
        {
            request_frame(window, "row-emphasis");
        }
        if !self.lyrics_shift.settled(&self.clock)
            || !self.lyrics_track_fade.settled(&self.clock)
            || self
                .lyrics_line_opacity
                .values()
                .any(|value| !value.settled(&self.clock))
            || self
                .lyrics_line_emphasis
                .values()
                .any(|value| !value.settled(&self.clock))
            || self
                .lyrics_line_color
                .values()
                .any(|color| !color.settled(&self.clock))
        {
            request_frame(window, "lyrics-behaviors");
        }
        if self.player.state() == crate::player::State::Playing {
            let position = self.player.position_now();
            let duration = self
                .player
                .current()
                .map(|track| track.duration as f64)
                .unwrap_or(0.0);
            let next_lyric_ms = if self.fullscreen || self.lyrics_overlay {
                self.lyrics.as_ref().filter(|l| l.synced).and_then(|l| {
                    let pos_ms = (position * 1000.0) as i64;
                    l.lines
                        .iter()
                        .filter_map(|(ts, _)| *ts)
                        .find(|&ts| ts > pos_ms)
                })
            } else {
                None
            };
            let delay = next_playing_wake_delay(position, duration, self.win_w, next_lyric_ms);
            wake_after(cx, delay);
        }
        if self.player.is_loading() || self.player.is_retrying() {
            request_frame(window, "loading");
        }
        if self.syncing
            || !self.sync_settle.settled(&self.clock)
            || !self.sync_fill.settled(&self.clock)
        {
            request_frame(window, "sync");
        }
        let status = self.player_bar(window);
        #[cfg(debug_assertions)]
        let frame_hud = if debug::hud_enabled() {
            self.frame_hud.view()
        } else {
            div().into_any_element()
        };
        let root = div()
            .track_focus(&self.focus)
            .key_context(root_key_context(
                self.command_line.is_open(),
                self.line_search.open,
                self.search.is_some() && self.search_open,
                self.settings_open,
                self.description.is_some(),
            ))
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::on_move_down))
            .on_action(cx.listener(Self::on_move_up))
            .on_action(cx.listener(Self::on_top))
            .on_action(cx.listener(Self::on_bottom))
            .on_action(cx.listener(Self::on_scope_next))
            .on_action(cx.listener(Self::on_scope_prev))
            .on_action(cx.listener(Self::on_order_next))
            .on_action(cx.listener(Self::on_order_prev))
            .on_action(cx.listener(Self::on_refresh))
            .on_action(cx.listener(Self::on_enter))
            .on_action(cx.listener(Self::on_visual))
            .on_action(cx.listener(Self::on_search))
            .on_action(cx.listener(Self::on_insert_mode))
            .on_action(cx.listener(Self::on_line_search))
            .on_action(cx.listener(Self::on_lyrics_overlay))
            .on_action(cx.listener(Self::on_home))
            .on_action(cx.listener(Self::on_search_scope_next))
            .on_action(cx.listener(Self::on_search_scope_prev))
            .on_action(cx.listener(Self::on_play_pause))
            .on_action(cx.listener(Self::on_queue_toggle))
            .on_action(cx.listener(Self::on_repeat_cycle))
            .on_action(cx.listener(Self::on_normalization_cycle))
            .on_action(cx.listener(Self::on_eq_cycle))
            .on_action(cx.listener(Self::on_settings_overlay))
            .on_action(cx.listener(Self::on_toggle_fullscreen))
            .on_action(cx.listener(Self::on_queue_remove))
            .on_action(cx.listener(Self::on_delete_row))
            .on_action(cx.listener(Self::on_yank))
            .on_action(cx.listener(Self::on_yank_row))
            .on_action(cx.listener(Self::on_paste_below))
            .on_action(cx.listener(Self::on_paste_above))
            .on_action(cx.listener(Self::on_queue_up))
            .on_action(cx.listener(Self::on_queue_down))
            .on_action(cx.listener(Self::on_mute))
            .on_action(cx.listener(Self::on_next_track))
            .on_action(cx.listener(Self::on_prev_track))
            .on_action(cx.listener(Self::on_search_next))
            .on_action(cx.listener(Self::on_search_prev))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(Self::on_key_up))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .on_action(cx.listener(Self::on_visual_all))
            .on_action(cx.listener(Self::on_page_down))
            .on_action(cx.listener(Self::on_page_up))
            .on_action(cx.listener(Self::on_back))
            .on_action(cx.listener(Self::on_prev_place))
            .on_action(cx.listener(Self::on_next_place))
            // One bounded cover cache for the whole tree: every descendant
            // `img()` (page hero, fullscreen art, player-bar cover, collages)
            // resolves through it instead of gpui's retain-forever asset cache.
            .image_cache(self.image_cache.clone())
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(palette::background()))
            .font_family("Overused Grotesk Roman")
            .text_color(rgb(palette::on_surface()))
            .child(top)
            .child(body)
            .child(status)
            .child(match fullscreen_overlay {
                Some(o) => o.into_any_element(),
                None => div().into_any_element(),
            })
            .child(self.lyrics_overlay_element(lyrics_overlay_progress, cx))
            .child(match queue_overlay {
                Some(o) => o.into_any_element(),
                None => div().into_any_element(),
            })
            .child(match description_overlay {
                Some(o) => o.into_any_element(),
                None => div().into_any_element(),
            })
            .child(match settings_overlay {
                Some(o) => o,
                None => div().into_any_element(),
            })
            .child(match line_overlay {
                Some(o) => o.into_any_element(),
                None => div().into_any_element(),
            })
            .child(match command_overlay {
                Some(o) => o.into_any_element(),
                None => div().into_any_element(),
            })
            .child(match reconnect_banner {
                Some(o) => o,
                None => div().into_any_element(),
            })
            .child(match toast_overlay {
                Some(o) => o.into_any_element(),
                None => div().into_any_element(),
            })
            .child(match exit_overlay {
                Some(o) => o.into_any_element(),
                None => div().into_any_element(),
            })
            .child(match overlay {
                Some(o) => o.into_any_element(),
                None => div().into_any_element(),
            })
            .child(match alt_overlay {
                Some(o) => o,
                None => div().into_any_element(),
            });
        {
            let cache = self.image_cache.read(cx);
            self.image_cache_entries = cache.len();
            self.image_cache_bytes = cache.used_bytes();
            let stats = cache.stats();
            self.image_cache_hits = stats.hits;
            self.image_cache_misses = stats.misses;
        }
        perf::record_frame(frame_started, &*self);
        #[cfg(debug_assertions)]
        let root = root.child(frame_hud);
        root.into_any_element()
    }
}

impl AppRoot {
    /// Record the painted row count each scroll surface hands its
    /// `uniform_list` this frame.
    ///
    /// [`scroll_modal::ScrollModal`] only trusts its cached prepaint stride
    /// when the current count matches the count it was measured for, so a fold
    /// (which changes `display_len()` before the list re-measures) cannot derive
    /// a bogus row height.
    fn note_fold_measurements(&mut self) {
        let library_len = self.view.display_len();
        let page_len = self.page.as_ref().map_or(0, state::PageState::display_len);
        let queue_len = self.queue_sections().display_len();
        self.library_scroll.sync_count(library_len);
        self.page_scroll_modal.sync_count(page_len);
        self.queue_scroll_modal.sync_count(queue_len);
    }

    /// Apply a fold follow once the post-fold `uniform_list` layout has
    /// necessarily been measured (the toggle frame plus one prepaint).
    fn apply_pending_fold_follow(&mut self) {
        let Some((surface, armed)) = self.pending_fold_follow else {
            return;
        };
        if !fold_follow_due(self.frames, armed) {
            return;
        }
        self.pending_fold_follow = None;
        match surface {
            FoldSurface::Library => self.follow_library(true),
            FoldSurface::Page => self.follow_page(true),
            FoldSurface::Queue => self.follow_queue(true),
        }
    }

    /// Once-per-frame fold animation maintenance, and the one place the
    /// `"section-fold"` frame chain is requested: a fold arms a deferred
    /// follow, so the chain must outlive the animation for that follow to
    /// arrive. All three stores are advanced (never short-circuited) so every
    /// finished one-shot is dropped even while another surface animates.
    fn drive_fold_motion(&mut self, window: &Window) {
        let animating = self.library_fold_motion.advance(&self.clock)
            | self.page_fold_motion.advance(&self.clock)
            | self.queue_fold_motion.advance(&self.clock);
        if animating || self.pending_fold_follow.is_some() {
            request_frame(window, "section-fold");
        }
    }
}

/// Frames a deferred fold follow waits before it re-targets the viewport: the
/// toggle frame plus one prepaint, so the post-fold row count has been laid out.
const FOLD_FOLLOW_FRAMES: u64 = 2;

/// Whether a follow armed on `armed_frame` may run on `frame`.
///
/// `render` bumps the frame counter before the previous frame's element tree
/// has necessarily been prepainted, so the follow waits two frames: the toggle
/// frame and one full layout pass of the post-fold list.
fn fold_follow_due(frame: u64, armed_frame: u64) -> bool {
    frame.wrapping_sub(armed_frame) >= FOLD_FOLLOW_FRAMES
}

impl AppRoot {
    /// Minimal full-window surface shown when the core was not reachable at
    /// startup; `UiUpdate::Connected` clears `awaiting_core` and the real UI
    /// takes over.
    fn core_waiting_view(
        &self,
        image_cache: gpui::Entity<image_cache::BoundedImageCache>,
    ) -> gpui::AnyElement {
        let detail = self
            .reconnecting
            .clone()
            .unwrap_or_else(|| "Waiting for the core daemon…".to_string());
        let fonts = self.visuals.fonts;
        div()
            .image_cache(image_cache)
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .bg(rgb(palette::background()))
            .text_color(rgb(palette::on_surface()))
            .child(spinning_icon(
                "core-waiting-spin",
                0,
                "loading-loop.svg",
                28.0,
                palette::primary(),
            ))
            .child(
                div()
                    .text_size(px(fonts.title_large))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Waiting for the core daemon"),
            )
            .child(
                div()
                    .text_size(px(fonts.body_medium))
                    .text_color(rgb(palette::on_surface_variant()))
                    .child(detail),
            )
            .into_any_element()
    }
}

/// Requests the next frame only while the window is focused.
///
/// A hidden window has nothing visible to animate, so pausing the frame chain
/// there keeps an unfocused UI at zero CPU. The activation observer notifies the
/// root on focus-in, which resumes every animation from its wall-clock phase.
pub(in crate::ui) fn request_frame(window: &gpui::Window, site: &'static str) {
    if perf::frames_wanted(window.is_window_active()) {
        perf::request_frame(window, site);
    }
}

thread_local! {
    /// Deadline of the one pending idle wake-up for the root's timer-backed
    /// static holds, so they coalesce onto a single timer.
    static WAKE_DUE: std::cell::Cell<Option<std::time::Instant>> =
        const { std::cell::Cell::new(None) };
}

/// Repaints after `delay` without keeping the vsync loop alive in between.
///
/// For states that are visually static for a while (a toast's TTL hold, a
/// marquee initial pause) one timer replaces a per-frame repaint chain. Requests
/// coalesce onto the earliest deadline; when the timer fires it ticks the clock
/// and notifies the root, which re-schedules whatever is still static.
pub(in crate::ui) fn wake_after(cx: &Context<AppRoot>, delay: std::time::Duration) {
    let delay = delay.max(std::time::Duration::from_millis(1));
    let due = std::time::Instant::now() + delay;
    let already_armed = WAKE_DUE.with(|slot| {
        if slot
            .get()
            .is_some_and(|armed| armed <= due + std::time::Duration::from_millis(20))
        {
            true
        } else {
            slot.set(Some(due));
            false
        }
    });
    if already_armed {
        return;
    }
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(delay).await;
        WAKE_DUE.with(|slot| {
            if slot.get() == Some(due) {
                slot.set(None);
            }
        });
        _ = this.update(cx, |this, cx| {
            this.clock.tick();
            cx.notify();
        });
    })
    .detach();
}

/// Minimum delay until playback visibly changes: next whole-second clock tick,
/// next progress-bar pixel advance, or next synced lyric line (when visible).
fn next_playing_wake_delay(
    position: f64,
    duration: f64,
    bar_width: f32,
    next_lyric_ms: Option<i64>,
) -> std::time::Duration {
    let pos = position.max(0.0);
    let mut delay_s = (1.0 - pos.fract()).clamp(0.01, 1.0);
    if duration > 0.0 && bar_width > 1.0 {
        let px_step_s = duration / f64::from(bar_width);
        delay_s = delay_s.min(px_step_s.max(0.016));
    }
    if let Some(next_ms) = next_lyric_ms {
        let pos_ms = (pos * 1000.0) as i64;
        if next_ms > pos_ms {
            let lyric_s = (next_ms - pos_ms) as f64 / 1000.0;
            delay_s = delay_s.min(lyric_s.max(0.005));
        }
    }
    std::time::Duration::from_secs_f64(delay_s.clamp(0.005, 1.0))
}

/// One-frame resize settlement: returns `true` on the first stable frame after
/// a width/height change, so the view can re-center with the new layout.
///
/// `pending` is set on a resize frame (a follow-up frame is requested by the
/// caller) and cleared when that stable frame is rendered. Bursts of resize
/// events coalesce onto the last one.
pub(in crate::ui) fn resize_recenter_now(resized: bool, pending: &mut bool) -> bool {
    if resized {
        *pending = true;
        false
    } else {
        std::mem::take(pending)
    }
}

/// The root key context for one frame.
///
/// Each overlay surface owns a context so the `main` key map (the only set of
/// `KeyBinding`s the app registers) cannot dispatch underneath it; `input.rs`
/// handles an isolated context's own keys from the raw key stream. The
/// command-line/line-search/search contexts already existed; U-24 adds the
/// settings panel and the description reader, which used to fall through to
/// `"main"` (j/k moved the hidden list, space toggled playback, Tab walked the
/// top bar). The priority mirrors the paint order: the surfaces later in the
/// root's child list own the keyboard.
fn root_key_context(
    command_line_open: bool,
    line_search_open: bool,
    search_open: bool,
    settings_open: bool,
    description_open: bool,
) -> &'static str {
    if command_line_open {
        "command-line"
    } else if line_search_open {
        "line-search"
    } else if search_open {
        "search"
    } else if settings_open {
        "settings"
    } else if description_open {
        "description"
    } else {
        "main"
    }
}

#[cfg(test)]
mod tests {
    use super::{
        fold_follow_due, next_playing_wake_delay, resize_recenter_now, root_key_context,
    };

    #[test]
    fn settings_and_description_modals_own_the_key_context() {
        // The two U-24 modals no longer resolve the main key map.
        assert_eq!(
            root_key_context(false, false, false, true, false),
            "settings"
        );
        assert_eq!(
            root_key_context(false, false, false, false, true),
            "description"
        );
        assert_eq!(root_key_context(false, false, false, false, false), "main");
        // The search/command surfaces are painted above the modals and keep
        // their existing context priority.
        assert_eq!(root_key_context(false, false, true, true, true), "search");
        assert_eq!(
            root_key_context(true, false, false, true, false),
            "command-line"
        );
        // Both modals open at once: the later-painted settings panel wins.
        assert_eq!(
            root_key_context(false, false, false, true, true),
            "settings"
        );
    }

    #[test]
    fn a_fold_follow_waits_for_the_post_fold_layout() {
        // Armed on the toggle frame: the same frame and the next one are too
        // early, because the post-fold list has not been laid out yet.
        assert!(!fold_follow_due(10, 10));
        assert!(!fold_follow_due(11, 10));
        // One prepaint later the measured stride exists: follow now.
        assert!(fold_follow_due(12, 10));
        assert!(fold_follow_due(13, 10));
        // The frame counter wraps; the wait must still be exact, not latched.
        assert!(!fold_follow_due(0, u64::MAX));
        assert!(fold_follow_due(1, u64::MAX));
    }

    #[test]
    fn resize_settles_on_the_next_stable_frame() {
        let mut pending = false;
        // Resize frame: arm, do not re-center yet.
        assert!(!resize_recenter_now(true, &mut pending));
        assert!(pending);
        // Next stable frame: re-center exactly once.
        assert!(resize_recenter_now(false, &mut pending));
        assert!(!pending);
        assert!(!resize_recenter_now(false, &mut pending));
    }

    #[test]
    fn resize_burst_coalesces() {
        let mut pending = false;
        assert!(!resize_recenter_now(true, &mut pending));
        assert!(!resize_recenter_now(true, &mut pending));
        assert!(!resize_recenter_now(true, &mut pending));
        assert!(resize_recenter_now(false, &mut pending));
        assert!(!resize_recenter_now(false, &mut pending));
    }

    #[test]
    fn playing_wake_delay_paces_to_earliest_visible_change() {
        // 200 s track across 1000 px -> 200 ms per pixel, sooner than next 1 s tick.
        let px_paced = next_playing_wake_delay(10.0, 200.0, 1000.0, None);
        assert_eq!(px_paced.as_millis(), 200);
        // Near a second boundary (0.95 s), clock tick wins over 200 ms pixel step.
        let tick_paced = next_playing_wake_delay(10.95, 200.0, 1000.0, None);
        assert!((45..=55).contains(&tick_paced.as_millis()));
        // Upcoming synced lyric timestamp in 30 ms wins over both.
        let lyric_paced = next_playing_wake_delay(10.0, 200.0, 1000.0, Some(10_030));
        assert_eq!(lyric_paced.as_millis(), 30);
    }
}
