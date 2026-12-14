//! Description, toast, exit, Alt-board and prompt-bar overlays.

use super::super::text_modal::TextBoxStyle;
use super::super::*;
use crate::ui::app::actions::SettingsCategory;

impl AppRoot {
    pub(in crate::ui) fn description_overlay(
        &self,
        cx: &Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let description = self.description.as_ref()?;
        let shapes = self.visuals.shapes;
        let fonts = self.visuals.fonts;
        let max_h = (self.win_h - 64.0).max(200.0);
        Some(
            div()
                .id("description-scrim")
                .absolute()
                .inset_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(palette::scrim_alpha(0.50))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.description = None;
                    cx.notify();
                }))
                // The reader owns the wheel: the page behind it must not
                // scroll while the note body is being read.
                .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .child(
                    div()
                        .id("description-card")
                        .w(relative(0.72))
                        .max_w(px(720.0))
                        .max_h(px(max_h))
                        .rounded(px(shapes.extra_large))
                        .bg(rgb(palette::surface_container_high()))
                        .shadow_lg()
                        .p_6()
                        .flex()
                        .flex_col()
                        .gap_3()
                        // Only the scrim closes the reader: clicks inside the
                        // card must not bubble out to the backdrop.
                        .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                        .child(
                            div()
                                .text_size(px(fonts.title_large))
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(rgb(palette::on_surface()))
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(description.title.clone()),
                        )
                        .when(!description.subtitle.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_size(px(fonts.label_medium))
                                    .text_color(rgb(palette::on_surface_variant()))
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(description.subtitle.clone()),
                            )
                        })
                        .child(
                            div()
                                .id("description-body")
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.description_scroll)
                                .text_size(px(fonts.body_medium))
                                .text_color(rgb(palette::on_surface()))
                                .whitespace_normal()
                                .child(description.body.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(fonts.label_small))
                                .text_color(rgb(palette::on_surface_variant()))
                                .child("j/k scroll · Ctrl-D/U page · gg/G ends · Esc/Q close"),
                        ),
                ),
        )
        .map(|overlay| overlay.into_any_element())
    }

    pub(in crate::ui) fn settings_overlay(&self, cx: &Context<Self>) -> Option<gpui::AnyElement> {
        if !self.settings_open {
            return None;
        }
        let rows = self.settings_actions();
        let shapes = self.visuals.shapes;
        let fonts = self.visuals.fonts;
        // The panel is taller than a short window: bound it to the viewport
        // (minus the window margins) and let the list scroll instead of
        // painting past the bottom edge.
        let max_h = (self.win_h - 48.0).max(160.0);
        let mut panel = div()
            .id("settings-panel")
            .w(px(460.0))
            .max_w(relative(1.0))
            .max_h(px(max_h))
            .overflow_y_scroll()
            .rounded(px(shapes.extra_large))
            .bg(rgb(palette::surface_container_high()))
            .shadow_lg()
            .p_6()
            .flex()
            .flex_col()
            .gap_1()
            .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .track_scroll(&self.settings_scroll)
            .child(
                div()
                    .text_size(px(fonts.title_large))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(palette::on_surface()))
                    .child("Settings"),
            )
            .child(
                div()
                    .pb_2()
                    .text_size(px(fonts.label_medium))
                    .text_color(rgb(palette::on_surface_variant()))
                    .child("j/k move · Enter change · Esc close"),
            );
        let mut previous_category = None;
        for (index, (label, value, action)) in rows.iter().enumerate() {
            let category = action.category();
            if category != previous_category {
                if let Some(category) = category {
                    panel = panel.child(settings_category_heading(
                        category,
                        fonts.settings_category,
                    ));
                }
                previous_category = category;
            }
            let selected = index == self.settings_cursor;
            let row_h = fonts.body_medium * 1.25 + 16.0;
            panel = panel.child(
                div()
                    .id(("settings-row", index))
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded(px(visuals::Shapes::squircle_radius(row_h)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .when(selected, |row| {
                        row.bg(rgb(palette::secondary_container()))
                    })
                    .when(!selected, |row| {
                        row.hover(|style| style.bg(rgb(palette::surface_container_highest())))
                    })
                    // Mouse parity with the keyboard: a click selects the row
                    // and applies it (same handler as Enter).
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settings_cursor = index;
                        this.on_enter(&Enter, window, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(fonts.body_medium))
                            .text_color(rgb(if selected {
                                palette::on_secondary_container()
                            } else {
                                palette::on_surface()
                            }))
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(fonts.label_medium))
                            .text_color(rgb(if selected {
                                palette::on_secondary_container()
                            } else {
                                palette::on_surface_variant()
                            }))
                            .child(value.clone()),
                    ),
            );
        }
        Some(
            div()
                .id("settings-scrim")
                .absolute()
                .inset_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(palette::scrim_alpha(0.35))
                // A modal scrim: a click outside the panel dismisses, and the
                // wheel never reaches the surface beneath.
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings_open = false;
                    cx.notify();
                }))
                .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .child(panel)
                .into_any_element(),
        )
    }

    /// Row height that sets the Alt cross's scale. List surfaces use their
    /// actual measured row; the top-status/fullscreen surfaces use the bar
    /// height because they have no rows of their own.
    fn alt_row_height(&self) -> f32 {
        if self.fullscreen || self.status_focus.is_some() {
            return metrics::TopBarMetrics::new(self.win_h).bar_h;
        }
        if self.search_open && self.search.is_some() {
            return 56.0;
        }
        if self.queue_open {
            return self.queue_scroll_modal.row_h;
        }
        if self.page.is_some() {
            return self.page_scroll_modal.row_h;
        }
        self.library_scroll.row_h
    }

    pub(in crate::ui) fn alt_overlay(&self, progress: f32) -> gpui::AnyElement {
        let (Some(menu), Some((ax, ay))) = (self.alt_menu.as_ref(), self.alt_anchor) else {
            return div().into_any_element();
        };
        let board_metrics = metrics::alt_board_metrics(self.alt_row_height(), progress);
        let frame_side = board_metrics.frame_side;
        let slot_side = board_metrics.slot_side;
        let box_side = slot_side;
        let page_h = (self.win_h - 120.0).max(1.0);
        // The board is anchored at the focused item but may slide inside the
        // safe window area: topbar/status anchors often sit too close to an
        // edge for a full-size board to stay centred there.
        let wall_gap = 10.0;
        let board_x = (ax - frame_side * 0.5)
            .clamp(wall_gap, (self.win_w - frame_side - wall_gap).max(wall_gap));
        let board_y =
            (ay - frame_side * 0.5).clamp(wall_gap, (page_h - frame_side + wall_gap).max(wall_gap));
        let mut board = div()
            .absolute()
            .left(px(board_x))
            .top(px(board_y))
            .w(px(frame_side))
            .h(px(frame_side))
            .opacity(progress);
        let center = (frame_side - box_side) * 0.5;
        for direction in Direction::ALL {
            let Some(slot) = menu.slot(direction) else {
                continue;
            };
            let aimed = self.alt.aimed == Some(direction);
            let size = if aimed {
                slot_side * 1.30
            } else {
                board_metrics.tile_side
            };
            let (cx, cy) = match direction {
                Direction::North => (center + box_side * 0.5, box_side * 0.5),
                Direction::South => (center + box_side * 0.5, frame_side - box_side * 0.5),
                Direction::West => (box_side * 0.5, center + box_side * 0.5),
                Direction::East => (frame_side - box_side * 0.5, center + box_side * 0.5),
            };
            let index = self.alt.action_index[direction.index()];
            let label = slot.active_label(index).to_string();
            let icon_name = slot.active_icon(index).to_string();
            let disabled = slot.disabled;
            let bg = if disabled {
                palette::surface_container_low()
            } else if aimed {
                palette::primary_container()
            } else {
                palette::surface_container_high()
            };
            let fg = if disabled {
                palette::outline_variant()
            } else if aimed {
                palette::on_primary_container()
            } else {
                palette::on_surface_variant()
            };
            let opacity = if disabled {
                0.7
            } else if self.alt.aimed.is_some() && !aimed {
                0.55
            } else {
                1.0
            };
            let left = cx - size * 0.5;
            let top = cy - size * 0.5;
            let tile_radius = if aimed {
                self.visuals.shapes.large
            } else {
                self.visuals.shapes.medium
            };
            let mut tile = div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(size))
                .h(px(size))
                .rounded(px(tile_radius))
                .when(aimed, |this| {
                    this.border_1().border_color(rgb(palette::primary()))
                })
                .bg(rgb(bg))
                .opacity(opacity)
                .flex()
                .items_center()
                .justify_center();
            if icon_name.is_empty() {
                tile = tile.child(
                    div()
                        .text_size(px((slot_side * 0.55).max(9.0)))
                        .text_color(rgb(fg))
                        .child(label),
                );
            } else {
                tile = tile.child(icon(&icon_name, size * 0.55, fg));
            }
            if direction == Direction::South && slot.is_rating_slot() {
                tile = tile.child(
                    div()
                        .absolute()
                        .right(px(size * 0.07))
                        .bottom(px(size * 0.05))
                        .text_size(px((size * 0.28).max(9.0)))
                        .text_color(rgb(palette::primary()))
                        .child(self.alt.rating_value.to_string()),
                );
            }
            board = board.child(tile);
        }
        let marker = slot_side * 0.5;
        board = board.child(
            div()
                .absolute()
                .left(px(frame_side * 0.5 - marker * 0.5))
                .top(px(frame_side * 0.5 - marker * 0.5))
                .child(icon(
                    "arrow-move-20-regular.svg",
                    marker,
                    palette::primary(),
                ))
                .opacity(if self.alt.aimed.is_none() { 1.0 } else { 0.6 }),
        );
        board.into_any_element()
    }

    pub(in crate::ui) fn line_search_denied_opacity(&self) -> f32 {
        anim::denied_opacity(self.line_search_denied_at, self.clock.now)
    }

    pub(in crate::ui) fn line_search_field(
        &self,
        window: &gpui::Window,
        bar_h: f32,
        width: f32,
    ) -> gpui::AnyElement {
        self.line_search.editor.render(
            window,
            TextBoxStyle {
                placeholder: "Search this surface",
                text_size: (bar_h * 0.34).max(13.0),
                caret_h: (bar_h * 0.44).max(16.0),
                max_width: width,
                caret: true,
                mask: false,
            },
        )
    }

    pub(in crate::ui) fn line_search_overlay(
        &self,
        window: &gpui::Window,
        progress: f32,
    ) -> gpui::Div {
        let counter = match (
            self.line_search.current_hit(),
            self.line_search.candidates.len(),
        ) {
            (Some(_), count) if count > 0 => {
                format!("[{}/{}]", self.line_search.index.unwrap_or(0) + 1, count)
            }
            _ => String::new(),
        };
        let bar_h = (self.win_h * 0.07).max(40.0);
        let field_w = (self.win_w * 0.738).max(1.0);
        let denied = self.line_search_denied_opacity();
        div()
            .absolute()
            .inset_0()
            .size_full()
            .bg(palette::scrim_alpha(0.50 * progress))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(-(1.0 - progress) * bar_h))
                    .h(px(bar_h))
                    .rounded_t(px(self.visuals.shapes.extra_large))
                    .bg(rgb(palette::surface_container_high()))
                    .px(px(self.win_w * 0.04))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px((bar_h * 0.42).max(16.0)))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(rgb(palette::primary()))
                            .child("/"),
                    )
                    .child(self.line_search_field(window, bar_h, field_w))
                    .child(
                        div()
                            .text_size(px((bar_h * 0.30).max(12.0)))
                            .text_color(rgb(palette::on_surface_variant()))
                            .child(counter),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(2.0))
                            .rounded_full()
                            .bg(rgb(palette::error()))
                            .opacity(denied),
                    ),
            )
    }

    pub(in crate::ui) fn command_line_field(
        &self,
        window: &gpui::Window,
        bar_h: f32,
        width: f32,
    ) -> gpui::AnyElement {
        self.command_line.editor.render(
            window,
            TextBoxStyle {
                placeholder: "Type a command…",
                text_size: (bar_h * 0.34).max(13.0),
                caret_h: (bar_h * 0.44).max(16.0),
                max_width: width,
                caret: true,
                mask: false,
            },
        )
    }

    pub(in crate::ui) fn command_line_overlay(
        &self,
        window: &gpui::Window,
        progress: f32,
    ) -> gpui::Div {
        let bar_h = (self.win_h * 0.07).max(40.0);
        let field_w = (self.win_w * 0.55).max(1.0);
        let row_h = (bar_h * 0.62).max(28.0);
        let shapes = self.visuals.shapes;
        let suggestions: Vec<_> = self
            .command_line
            .visible_suggestions()
            .map(|(index, suggestion)| {
                let selected = index == self.command_line.selected;
                div()
                    .h(px(row_h))
                    .px(px(self.win_w * 0.04))
                    .rounded(px(visuals::Shapes::squircle_radius(row_h)))
                    .flex()
                    .items_center()
                    .gap(px(bar_h * 0.12))
                    .bg(if selected {
                        rgb(palette::secondary_container())
                    } else {
                        rgb(palette::surface_container())
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px((row_h * 0.44).max(13.0)))
                            .text_color(if selected {
                                rgb(palette::on_secondary_container())
                            } else {
                                rgb(palette::on_surface())
                            })
                            .child(suggestion.label.clone()),
                    )
                    .child(
                        div()
                            .max_w(px(self.win_w * 0.48))
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px((row_h * 0.38).max(12.0)))
                            .text_color(if selected {
                                rgb(palette::on_secondary_container())
                            } else {
                                rgb(palette::on_surface_variant())
                            })
                            .child(suggestion.description.clone()),
                    )
            })
            .collect();
        let list_h = row_h * suggestions.len() as f32;
        let denied = self.command_line.denied_opacity(self.clock.now);
        div()
            .absolute()
            .inset_0()
            .size_full()
            .bg(palette::scrim_alpha(0.50 * progress))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(bar_h))
                    .h(px(list_h))
                    .rounded_t(px(shapes.large))
                    .overflow_hidden()
                    .bg(rgb(palette::surface_container()))
                    .opacity(if progress > 0.0 { progress } else { 0.0 })
                    .flex()
                    .flex_col()
                    .children(suggestions),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(-(1.0 - progress) * bar_h))
                    .h(px(bar_h))
                    .when(list_h <= 0.0, |this| {
                        this.rounded_t(px(shapes.extra_large))
                    })
                    .bg(rgb(palette::surface_container_high()))
                    .px(px(self.win_w * 0.04))
                    .flex()
                    .items_center()
                    .gap(px(bar_h * 0.08))
                    .child(
                        div()
                            .text_size(px((bar_h * 0.42).max(16.0)))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(rgb(palette::primary()))
                            .child(":"),
                    )
                    .child(self.command_line_field(window, bar_h, field_w))
                    .child(
                        div()
                            .text_size(px((bar_h * 0.28).max(12.0)))
                            .text_color(if self.command_line.denied_text.is_empty() {
                                rgb(palette::on_surface_variant())
                            } else {
                                rgb(palette::error())
                            })
                            .child(if self.command_line.denied_text.is_empty() {
                                format!("[{}]", self.command_line.mode_label())
                            } else {
                                self.command_line.denied_text.clone()
                            }),
                    )
                    .child(
                        div()
                            .text_size(px((bar_h * 0.24).max(11.0)))
                            .text_color(rgb(palette::on_surface_variant()))
                            .child("Tab complete"),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(2.0))
                            .rounded_full()
                            .bg(rgb(palette::error()))
                            .opacity(denied),
                    ),
            )
    }

    pub(in crate::ui) fn exit_overlay(&self, progress: f32) -> gpui::Div {
        let letters = ["B", "y", "e", "!"];
        div()
            .absolute()
            .inset_0()
            .opacity(progress)
            .flex()
            .items_center()
            .justify_center()
            .bg(palette::scrim_alpha(0.68))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .children(letters.into_iter().map(|letter| {
                        let scale = 0.6 + 0.4 * anim::Curve::ExpressiveFastSpatial.sample(progress);
                        div()
                            .text_size(px(72.0 * scale))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(rgb(palette::on_surface()))
                            .opacity(progress)
                            .child(letter)
                    })),
            )
    }

    pub(in crate::ui) fn toast_overlay(&self, cx: &Context<Self>) -> gpui::Div {
        div()
            .absolute()
            .bottom(px(88.0))
            .right(px(16.0))
            .flex()
            .flex_col()
            .items_end()
            .gap_2()
            .children(self.toasts.iter().enumerate().map(|(index, toast)| {
                let age = (self.clock.now - toast.created_at) as f32;
                // Pop in with a slight bezier overshoot; the fade-out at the
                // end of the lifetime stays a plain fade.
                let (fade, rise) = anim::toast_entrance(age);
                let fade_out = ((anim::TOAST_TTL_S - f64::from(age)) / anim::TOAST_FADE_OUT_S)
                    .clamp(0.0, 1.0) as f32;
                let opacity = fade * fade_out;
                // Each retry button needs its own element id: a shared static
                // id would route every click to the first toast in the stack.
                self.toast_bubble(
                    &toast.message,
                    None,
                    opacity,
                    rise,
                    toast.retry.map(|retry| (retry, index)),
                    cx,
                )
            }))
            .when_some(self.hold_toast.as_ref(), |this, hold| {
                this.child(self.toast_bubble(&hold.message, hold.icon, 1.0, 0.0, None, cx))
            })
            .when_some(self.mute_toast.as_ref(), |this, mute| {
                let age = (self.clock.now - mute.created_at) as f32;
                let (fade, rise) = anim::toast_entrance(age);
                this.child(self.toast_bubble(&mute.message, None, fade, rise, None, cx))
            })
    }

    /// One toast card. Shared by the queued toasts, the held-key counter and the
    /// sticky mute bubble so they all read as the same surface. `rise` is the
    /// entrance offset below the resting position (0 when not animating) and
    /// `retry` carries the action plus a per-stack element id seed.
    fn toast_bubble(
        &self,
        message: &str,
        icon_name: Option<&str>,
        opacity: f32,
        rise: f32,
        retry: Option<(RetryAction, usize)>,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let shapes = self.visuals.shapes;
        let fonts = self.visuals.fonts;
        div()
            .relative()
            .top(px(rise))
            .max_w(px(320.0))
            .max_h(px(150.0))
            .px_4()
            .py_3()
            .rounded(px(shapes.small))
            .bg(rgb(palette::inverse_surface()))
            .shadow_lg()
            .opacity(opacity)
            .flex()
            .items_center()
            .gap_3()
            .when_some(icon_name, |this, name| {
                this.child(icon(name, 16.0, palette::on_inverse_surface()))
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .text_size(px(fonts.label_medium))
                    .text_color(rgb(palette::on_inverse_surface()))
                    .whitespace_normal()
                    .child(message.to_string()),
            )
            .when_some(retry, |this, (retry, retry_id)| {
                this.child(
                    div()
                        .id(("toast-retry", retry_id))
                        .px_2()
                        .py_1()
                        .rounded_full()
                        .text_size(px(fonts.label_medium))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(palette::inverse_primary()))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.retry(retry);
                            cx.notify();
                        }))
                        .child("Retry"),
                )
            })
    }

    pub(in crate::ui) fn login_view(&self, window: &gpui::Window, cx: &Context<Self>) -> gpui::Div {
        #[expect(
            clippy::expect_used,
            reason = "the render path calls login_view only inside `if self.login.is_some()`"
        )]
        let login = self.login.as_ref().expect("login view");
        let auth = login.auth;
        // API-key mode hides the Username field: the server resolves the
        // account from the key through `tokenInfo`.
        let mut fields: Vec<(&str, &TextModal, usize, bool)> =
            vec![("Server URL", &login.server, 0, false)];
        if auth == LoginAuth::Password {
            fields.push(("Username", &login.username, 1, false));
        }
        fields.push((
            if auth == LoginAuth::Password {
                "Password"
            } else {
                "API key"
            },
            &login.password,
            2,
            true,
        ));
        let hint = if login.mode == LoginMode::AddAccount {
            match auth {
                LoginAuth::Password => "Tab moves · Enter adds account · F3 API key · Esc cancels",
                LoginAuth::ApiKey => "Tab moves · Enter adds account · F3 password · Esc cancels",
            }
        } else {
            match auth {
                LoginAuth::Password if login.offline_available => {
                    "Tab moves · Enter logs in · F2 offline · F3 API key"
                }
                LoginAuth::Password => "Tab moves · Enter logs in · F3 API key",
                LoginAuth::ApiKey => {
                    "Enter logs in with the key · Tab moves · F3 password · Key from Navidrome → Settings → Players & API keys"
                }
            }
        };
        // Bare `relative(0.224)` collapsed to an unusable sliver on narrow
        // windows; clamp the form to a real minimum (and a sensible maximum
        // on very wide ones), then derive the text width from that column.
        let panel_w = (self.win_w * 0.26).clamp(300.0, 420.0);
        let field_w = (panel_w - 32.0).max(1.0);
        let shapes = self.visuals.shapes;
        let fonts = self.visuals.fonts;
        div()
            .size_full()
            .bg(rgb(palette::background()))
            .text_color(rgb(palette::on_surface()))
            .font_family("Overused Grotesk Roman")
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                // Short windows: the form is taller than the viewport, so the
                // centered column lives in its own bounded scroll surface
                // instead of being clipped at both ends.
                div()
                    .id("login-scroll")
                    .max_h(relative(1.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_shrink_0()
                            .w(px(panel_w))
                            .min_w(px(260.0))
                            .gap_4()
                            .child(
                                div()
                                    .text_size(px(fonts.headline))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(rgb(palette::primary()))
                                    .text_center()
                                    .child("MUSIKA"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap_1()
                                    .p_1()
                                    .w_full()
                                    .rounded_full()
                                    .bg(rgb(palette::surface_container_high()))
                                    .children(
                                        [
                                            (LoginAuth::Password, "Password"),
                                            (LoginAuth::ApiKey, "API key"),
                                        ]
                                        .into_iter()
                                        .map(|(mode, label)| {
                                            let active = auth == mode;
                                            div()
                                                .id((
                                                    "login-auth",
                                                    if mode == LoginAuth::ApiKey {
                                                        1usize
                                                    } else {
                                                        0usize
                                                    },
                                                ))
                                                .flex_1()
                                                .h(px(36.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .rounded_full()
                                                .when(active, |this| {
                                                    this.bg(rgb(palette::secondary_container()))
                                                        .text_color(rgb(
                                                            palette::on_secondary_container(),
                                                        ))
                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                })
                                                .when(!active, |this| {
                                                    this.text_color(rgb(
                                                        palette::on_surface_variant(),
                                                    ))
                                                    .hover(|style| {
                                                        style.bg(rgb(
                                                            palette::surface_container_highest(),
                                                        ))
                                                    })
                                                })
                                                .text_size(px(fonts.label_medium))
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.set_login_auth(mode);
                                                    cx.notify();
                                                }))
                                                .child(label)
                                        }),
                                    ),
                            )
                            .children(fields.into_iter().map(|(label, input, index, mask)| {
                                let active = login.field == index;
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .px_1()
                                            .text_size(px(fonts.label_medium))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(if active {
                                                palette::primary()
                                            } else {
                                                palette::on_surface_variant()
                                            }))
                                            .child(label),
                                    )
                                    .child(
                                        div()
                                            .id(("login-field", index))
                                            .h(px(48.0))
                                            .px_4()
                                            .flex()
                                            .items_center()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .rounded(px(shapes.medium))
                                            .border_1()
                                            .border_color(rgb(if active {
                                                palette::primary()
                                            } else {
                                                palette::outline_variant()
                                            }))
                                            .bg(rgb(palette::surface_container_highest()))
                                            // Mouse parity: a click moves the focused
                                            // field (Tab still walks them; the caret
                                            // stays at the field's text end).
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let Some(login) = this.login.as_mut() else {
                                                    return;
                                                };
                                                login.field = index;
                                                cx.notify();
                                            }))
                                            .child(input.render(
                                                window,
                                                TextBoxStyle {
                                                    placeholder: label,
                                                    text_size: fonts.body_medium,
                                                    caret_h: 20.0,
                                                    max_width: field_w,
                                                    caret: active,
                                                    mask,
                                                },
                                            )),
                                    )
                            }))
                            .child(
                                div()
                                    .id("login-submit")
                                    .h(px(48.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap_2()
                                    .rounded_full()
                                    .bg(rgb(palette::primary()))
                                    .text_size(px(fonts.body_medium))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(palette::on_primary()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.login_submit(cx);
                                    }))
                                    .when(login.busy, |this| {
                                        this.child(spinning_icon(
                                            "login-busy-spin",
                                            0,
                                            "loading-loop.svg",
                                            16.0,
                                            palette::on_primary(),
                                        ))
                                    })
                                    .child(if login.busy {
                                        "Working…"
                                    } else if login.mode == LoginMode::AddAccount {
                                        "Add account"
                                    } else {
                                        "Log in"
                                    }),
                            )
                            .child(
                                div()
                                    .min_h(px(44.0))
                                    .w_full()
                                    .px_3()
                                    .py_2()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(shapes.medium))
                                    .when(login.error.is_some(), |this| {
                                        this.bg(rgb(palette::error_container()))
                                    })
                                    .text_size(px(fonts.label_medium))
                                    .text_color(rgb(if login.error.is_some() {
                                        palette::on_error_container()
                                    } else {
                                        palette::on_surface_variant()
                                    }))
                                    .text_center()
                                    .whitespace_normal()
                                    .child(login.error.clone().unwrap_or_else(|| hint.to_string())),
                            ),
                    ),
            )
    }
}

/// Compact non-selectable heading for one settings category.
fn settings_category_heading(category: SettingsCategory, font_size: f32) -> gpui::Div {
    div()
        .w_full()
        .pt(px(12.0))
        .pb(px(4.0))
        .px_3()
        .text_size(px(font_size))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(palette::primary()))
        .child(category.label())
}
