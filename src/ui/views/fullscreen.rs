//! Fullscreen view, lyrics pane and transport controls.

use super::super::*;

/// Gap between the parts of the identity line (title, artist, repeat) and
/// between the metadata block and the transport row.
const PLAYER_ROW_GAP: f32 = 8.0;
/// Room between the metadata text and its focus hairline.
const UNDERLINE_GAP: f32 = 6.0;

impl AppRoot {
    pub(in crate::ui) fn lyric_line_elements(
        &self,
        layout: &lyrics_layout::LyricsLayout,
        lines: &[(Option<i64>, String)],
        synced: bool,
    ) -> Vec<gpui::AnyElement> {
        layout
            .rows
            .iter()
            .map(|row| {
                let is_active = synced && row.active;
                let emphasis = self
                    .lyrics_line_emphasis
                    .get(&row.index)
                    .map(|anim| anim.value(&self.clock))
                    .unwrap_or(1.0);
                let color = self
                    .lyrics_line_color
                    .get(&row.index)
                    .map(|anim| anim.value(&self.clock))
                    .unwrap_or_else(|| {
                        if is_active {
                            palette::on_surface()
                        } else {
                            palette::on_surface_variant()
                        }
                    });
                let opacity = self
                    .lyrics_line_opacity
                    .get(&row.index)
                    .map(|anim| anim.value(&self.clock))
                    .unwrap_or(1.0);
                let text = lines
                    .get(row.index)
                    .map(|(_, text)| text.clone())
                    .unwrap_or_default();
                div()
                    .w(px(layout.width))
                    .min_w_0()
                    .h(px(row.height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(layout.base_size * emphasis))
                    .line_height(px(layout.text_height * emphasis))
                    .text_color(rgb(color))
                    .text_center()
                    .whitespace_normal()
                    .opacity(opacity)
                    .child(div().w_full().text_center().whitespace_normal().child(text))
                    .into_any_element()
            })
            .collect()
    }

    pub(in crate::ui) fn lyrics_overlay_element(
        &self,
        progress: f32,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        if !self.lyrics_overlay && progress <= 0.001 {
            return div().into_any_element();
        }
        let Some(lyrics) = self.lyrics.as_ref() else {
            return div().into_any_element();
        };
        let Some(layout) = self.lyrics_layout.as_ref() else {
            return div().into_any_element();
        };
        div()
            .absolute()
            .inset_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(palette::scrim_alpha(
                self.visuals.motion.lyrics_scrim * progress,
            ))
            .opacity(progress.clamp(0.0, 1.0))
            .on_scroll_wheel(cx.listener(Self::on_lyrics_wheel))
            // The keybind insight is chrome: it must stay put while the lyric
            // column glides, so it lives outside the shifted child.
            .child(
                div()
                    .absolute()
                    .top(px(14.0))
                    .left_0()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(rgb(palette::surface_container_high()))
                            .text_size(px(self.visuals.fonts.label_medium))
                            .text_color(rgb(palette::on_surface_variant()))
                            .child(format!(
                                "Lyrics · {} · j/k scroll · ? closes",
                                lyrics.source
                            )),
                    ),
            )
            .child(
                div()
                    .w(relative(0.72))
                    .max_w(px(720.0))
                    .h_full()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(layout.gap))
                    .opacity(self.lyrics_track_fade.value(&self.clock))
                    .relative()
                    .top(px(self.lyrics_shift.value(&self.clock)))
                    .children(self.lyric_line_elements(layout, &lyrics.lines, lyrics.synced)),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn fullscreen_overlay(
        &self,
        progress: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let track = self.player.current();
        let has_track = track.is_some();
        let (title, artist, cover) = match track {
            // Identity-cached full source: a same-album track change reuses
            // the exact same cover (no re-resolve, no reload, no refade).
            Some(track) => (
                track.title.clone(),
                track.artist.clone(),
                self.current_cover.full(),
            ),
            None => ("No track playing".to_string(), String::new(), None),
        };
        let cover_fade = self.current_cover.fade_id("fullscreen", cover.as_ref());
        let title_size = (metrics::font_size("headline", self.win_h)
            * metrics::width_scale(self.win_w))
        .clamp(18.0, 32.0);
        // The shell is window-driven. The cover and the identity/transport
        // block therefore keep exactly the same geometry whether lyrics are
        // loading, present or absent. This is what makes the cover static.
        let layout = metrics::FullscreenMetrics::new(self.win_w, self.win_h);
        let details_width = layout.details_width;
        let repeat_visible = self.repeat != crate::player::Repeat::Off;
        let repeat_text = repeat_label(self.repeat);
        let repeat_width = if repeat_visible {
            line_width(window, repeat_text, 12.0, 500.0) + 16.0 + PLAYER_ROW_GAP
        } else {
            0.0
        };
        let (title_width, artist_width) = identity_widths(
            details_width,
            line_width(window, &title, title_size, 700.0),
            if artist.is_empty() {
                0.0
            } else {
                line_width(window, &artist, 12.0, 400.0)
            },
            repeat_width,
        );
        // Natural widths for the identity line: the title is sized to its text
        // (capped to the details budget) so the artist sits immediately after
        // it instead of being pinned to the right edge; the repeat insight
        // follows the artist.
        let metadata_width = (title_width
            + if artist.is_empty() {
                0.0
            } else {
                PLAYER_ROW_GAP + artist_width
            }
            + repeat_width)
            .min(details_width);
        // The same predicate that blocks Tab in `on_tab` gates the focus
        // chrome: while the lyrics overlay owns the keyboard, the player
        // underneath must not advertise a focused pane.
        let focus_chrome = self.fullscreen_focus_walk_available();
        let cover_focus = focus_chrome && self.fullscreen_focus == FullscreenFocus::Cover;
        let title_focus = focus_chrome && self.fullscreen_focus == FullscreenFocus::Title;
        let lyrics_focus = focus_chrome && self.fullscreen_focus == FullscreenFocus::Lyrics;
        let cover_anchor_slot = self.fullscreen_anchors.clone();
        let title_anchor_slot = self.fullscreen_anchors.clone();
        let position = self.player.position_now();
        let duration = self.player.duration();
        let progress_ratio = if duration > 0.0 {
            (position / duration).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let volume = self.player.volume();
        let muted = self.player.muted();
        let lyrics = self.lyrics.as_ref();
        // Borrow the lyrics document instead of cloning every line each frame:
        // the layout cache already guarantees the per-frame work is bounded.
        let lines: &[(Option<i64>, String)] = match lyrics {
            Some(lyrics) => lyrics.lines.as_slice(),
            None => &[],
        };
        let lyrics_label = match (has_track, lyrics) {
            (false, _) => "No lyrics".to_string(),
            (true, Some(lyrics)) if lyrics.lines.is_empty() => "No lyrics".to_string(),
            (true, Some(lyrics)) if lyrics_focus => {
                format!("Lyrics · {} · j/k scroll", lyrics.source)
            }
            (true, Some(lyrics)) => format!("Lyrics · {}", lyrics.source),
            (true, None) => "Loading lyrics…".to_string(),
        };
        let lyrics_synced = lyrics.is_some_and(|lyrics| lyrics.synced);
        let lyric_gap = self
            .lyrics_layout
            .as_ref()
            .map(|layout| layout.gap)
            .unwrap_or(12.0);
        let lyric_children = self
            .lyrics_layout
            .as_ref()
            .map(|layout| self.lyric_line_elements(layout, lines, lyrics_synced))
            .unwrap_or_default();
        let focus = self.visuals.focus;
        let underline_fade = focus.line_fade.min(metadata_width * 0.25);
        let ring_radius = visuals::Shapes::cover_radius(layout.cover_side) + focus.ring_inset;
        // The floating lyrics overlay is a focused view of the same document;
        // fade the inline column out with the scrim so the two lyric columns
        // never ghost through each other. The cover/player column and the
        // shell geometry stay put.
        let inline_lyrics_opacity = self.lyrics_track_fade.value(&self.clock)
            * (1.0 - self.lyrics_overlay_anim.value(&self.clock).clamp(0.0, 1.0));

        // One transport row for the identity/transport group. The group sits
        // under the cover in the split shell; without a lyrics column the
        // whole group is anchored to the bottom instead.
        let transport_row = || {
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(transport_controls(
                    self.player.state(),
                    self.player.is_loading() || self.player.is_retrying(),
                    self.stream_loading_angle(),
                    [
                        self.transport_scale(0),
                        self.transport_scale(1),
                        self.transport_scale(2),
                    ],
                    22.0,
                    28.0,
                    4.0,
                ))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(self.visuals.fonts.label_medium))
                        .text_color(rgb(palette::on_surface_variant()))
                        .child(format_time(position)),
                )
                .child(
                    progress_bar(progress_ratio, self.seek_preview(), 6.0)
                        .flex_1()
                        .min_w(px(80.0)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(self.visuals.fonts.label_medium))
                        .text_color(rgb(palette::on_surface_variant()))
                        .child(format_time(duration)),
                )
                // Volume insight, greyed out while the output is muted (same
                // rule as the bottom player bar). Narrow details drop it
                // instead of squeezing the seek bar.
                .when(layout.volume_visible(), |this| {
                    this.child(
                        div()
                            .w(relative(0.12))
                            .min_w(px(64.0))
                            .max_w(px(160.0))
                            .flex_none()
                            .child(volume_meter(volume, muted)),
                    )
                })
        };

        div()
            .id("fullscreen-backdrop")
            .absolute()
            .inset_0()
            .size_full()
            .opacity(progress)
            .bg(rgb(palette::background()))
            // The player is a full-window modal: its opaque backdrop still has
            // to claim clicks and wheel deltas, otherwise the library/page
            // hitboxes painted underneath keep receiving them (U-24).
            .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .flex()
            .flex_row()
            .p(px(layout.padding))
            .gap(px(layout.gap))
            // Left column: cover plus the identity/transport group. In the
            // split shell the group sits directly under the cover; without a
            // lyrics column the group anchors to the bottom and the cover
            // stage above it takes the remaining height.
            .child(
                div()
                    .w(px(layout.left_width))
                    .h_full()
                    .flex_none()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(layout.gap))
                    .child(
                        // In the split shell the cover occupies its own fixed
                        // square; without a lyrics column the stage takes the
                        // remaining height and centres the same square above
                        // the bottom identity/transport group.
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(layout.split(), |this| {
                                this.flex_none().h(px(layout.cover_side))
                            })
                            .when(!layout.split(), |this| this.flex_1().min_h_0())
                            .child(
                                // The focus ring is an absolute sibling of the
                                // cover: drawing it never changes the cover's
                                // layout or position.
                                div()
                                    .relative()
                                    .flex_none()
                                    .w(px(layout.cover_side))
                                    .h(px(layout.cover_side))
                                    .child(
                                        div()
                                            .size_full()
                                            .on_children_prepainted(move |bounds, _, _| {
                                                if let Some(bounds) = bounds.first() {
                                                    let x = f32::from(bounds.origin.x)
                                                        + f32::from(bounds.size.width) * 0.5;
                                                    let y = f32::from(bounds.origin.y)
                                                        + f32::from(bounds.size.height) * 0.5;
                                                    cover_anchor_slot.borrow_mut().cover =
                                                        Some((x, y));
                                                }
                                            })
                                            .child(self.cover_view_fading(
                                                "fullscreen-cover",
                                                0,
                                                cover,
                                                self.current_cover.thumb(),
                                                layout.cover_side,
                                                layout.cover_side,
                                                gpui::ObjectFit::Contain,
                                                cover_fade,
                                            )),
                                    )
                                    .when(cover_focus, |this| {
                                        this.child(focus_ring(
                                            focus.ring_inset,
                                            ring_radius,
                                            focus.ring_alpha,
                                        ))
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .w(px(details_width))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(PLAYER_ROW_GAP))
                            .child(
                                // Metadata line: title, artist and repeat sit
                                // on one baseline. The focus hairline lives
                                // under the measured text width, not around a
                                // box, and the row keeps the Alt anchor.
                                div()
                                    .w(px(metadata_width))
                                    .relative()
                                    .pb(px(UNDERLINE_GAP))
                                    .child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .gap(px(PLAYER_ROW_GAP))
                                            .overflow_hidden()
                                            .on_children_prepainted(move |bounds, _, _| {
                                                if let Some(first) = bounds.first() {
                                                    let mut left = f32::from(first.origin.x);
                                                    let mut right =
                                                        left + f32::from(first.size.width);
                                                    let mut top = f32::from(first.origin.y);
                                                    let mut bottom =
                                                        top + f32::from(first.size.height);
                                                    for bounds in bounds.iter().skip(1) {
                                                        left = left.min(f32::from(bounds.origin.x));
                                                        right = right.max(
                                                            f32::from(bounds.origin.x)
                                                                + f32::from(bounds.size.width),
                                                        );
                                                        top = top.min(f32::from(bounds.origin.y));
                                                        bottom = bottom.max(
                                                            f32::from(bounds.origin.y)
                                                                + f32::from(bounds.size.height),
                                                        );
                                                    }
                                                    title_anchor_slot.borrow_mut().title = Some((
                                                        (left + right) * 0.5,
                                                        (top + bottom) * 0.5,
                                                    ));
                                                }
                                            })
                                            .child(
                                                // Sized to the shaped title: a
                                                // shorter name leaves the
                                                // artist right after it.
                                                div()
                                                    .w(px(title_width))
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .child(MarqueeText::new(
                                                        "fullscreen-title",
                                                        0,
                                                        title,
                                                        title_size,
                                                        700.0,
                                                        palette::on_surface(),
                                                    )),
                                            )
                                            .when(!artist.is_empty(), |this| {
                                                this.child(
                                                    // The artist rides the
                                                    // title line so the block
                                                    // loses a whole row of
                                                    // height.
                                                    div()
                                                        .w(px(artist_width))
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .child(MarqueeText::new(
                                                            "fullscreen-artist",
                                                            0,
                                                            artist,
                                                            12.0,
                                                            400.0,
                                                            palette::on_surface_variant(),
                                                        )),
                                                )
                                            })
                                            .when(repeat_visible, |this| {
                                                // Repeat pill: matches the bottom player bar.
                                                this.child(
                                                    div()
                                                        .flex_none()
                                                        .px_2()
                                                        .py(px(1.0))
                                                        .rounded_full()
                                                        .bg(rgb(palette::secondary_container()))
                                                        .text_size(px(self
                                                            .visuals
                                                            .fonts
                                                            .label_medium))
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(rgb(
                                                            palette::on_secondary_container(),
                                                        ))
                                                        .child(repeat_text),
                                                )
                                            }),
                                    )
                                    .when(title_focus, |this| {
                                        this.child(focus_underline(
                                            underline_fade,
                                            focus.line_thickness,
                                            focus.line_alpha,
                                        ))
                                    }),
                            )
                            // In the split shell the identity and transport sit
                            // under the cover. Without a lyrics column the
                            // whole details block is at the bottom of this
                            // column instead (the cover stage above takes the
                            // remaining height).
                            .child(transport_row()),
                    ),
            )
            // Right column: the lyrics shell is always present when the
            // window has room for it. Absent/loading lyrics show their status
            // label here, so the cover never jumps when a document arrives.
            .when(layout.split(), |this| {
                this.child(
                    div()
                        .flex_1()
                        .h_full()
                        .min_w_0()
                        .relative()
                        .overflow_hidden()
                        .opacity(inline_lyrics_opacity)
                        .on_scroll_wheel(cx.listener(Self::on_lyrics_wheel))
                        .child(
                            div()
                                .absolute()
                                .top(px(6.0))
                                .left_0()
                                .w_full()
                                .flex()
                                .justify_center()
                                .child(
                                    // Compact label: the focus hairline is
                                    // exactly as wide as the insight, not the
                                    // whole pane.
                                    div()
                                        .relative()
                                        .pb(px(4.0))
                                        .text_size(px(self.visuals.fonts.label_medium))
                                        .text_color(rgb(palette::on_surface_variant()))
                                        .child(lyrics_label)
                                        .when(lyrics_focus, |this| {
                                            this.child(focus_underline(
                                                focus.line_fade,
                                                focus.line_thickness,
                                                focus.line_alpha,
                                            ))
                                        }),
                                ),
                        )
                        // The follow glide moves only the lyric column
                        // inside the pane: the label and its hairline stay
                        // put.
                        .child(
                            div()
                                .w_full()
                                .h_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(lyric_gap))
                                .relative()
                                .top(px(self.lyrics_shift.value(&self.clock)))
                                .children(lyric_children),
                        ),
                )
            })
    }
}

fn focus_ink(alpha: f32) -> gpui::Hsla {
    gpui::Hsla::from(rgb(palette::primary())).opacity(alpha)
}

/// The cover focus ring: a 1px primary hairline floating `inset` px outside
/// the art. It is positioned absolutely so toggling focus cannot shift the
/// cover or its neighbours.
fn focus_ring(inset: f32, radius: f32, alpha: f32) -> gpui::Div {
    div()
        .absolute()
        .top(px(-inset))
        .left(px(-inset))
        .right(px(-inset))
        .bottom(px(-inset))
        .rounded(px(radius))
        .border_1()
        .border_color(focus_ink(alpha))
}

/// The focus hairline shared by the metadata line and the lyrics insight.
/// The ends fade to transparent so the focus mark never reads as a border.
fn focus_underline(fade: f32, thickness: f32, alpha: f32) -> gpui::Div {
    let solid = focus_ink(alpha);
    let clear = focus_ink(0.0);
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(px(thickness))
        .flex()
        .child(
            div()
                .w(px(fade))
                .h_full()
                .flex_none()
                .bg(gpui::linear_gradient(
                    90.0,
                    gpui::linear_color_stop(clear, 0.0),
                    gpui::linear_color_stop(solid, 1.0),
                )),
        )
        .child(div().flex_1().h_full().bg(solid))
        .child(
            div()
                .w(px(fade))
                .h_full()
                .flex_none()
                .bg(gpui::linear_gradient(
                    90.0,
                    gpui::linear_color_stop(solid, 0.0),
                    gpui::linear_color_stop(clear, 1.0),
                )),
        )
}

/// Sizes for the fullscreen identity line.
///
/// The title is shaped to its text and then capped so the artist sits right
/// after it while the repeat insight still fits. The artist is capped
/// independently; both fall back to a minimum so a very narrow details block
/// still shows something before the row clips.
pub(in crate::ui) fn identity_widths(
    inner: f32,
    title: f32,
    artist: f32,
    reserved: f32,
) -> (f32, f32) {
    if artist <= 0.0 {
        return (title.min((inner - reserved).max(120.0)), 0.0);
    }
    let artist = artist.min(((inner - reserved) * 0.34).clamp(70.0, 240.0));
    let title = title.min((inner - reserved - artist - PLAYER_ROW_GAP).max(120.0));
    (title, artist)
}
