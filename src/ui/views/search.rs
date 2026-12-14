//! Floating search overlay and fields.

use super::super::text_modal::TextBoxStyle;
use super::super::*;

/// Search rows are fixed-height in the floating panel. The scroll engine
/// must use this same stride; adapting it to the window height made keyboard
/// follow target 46/98 px rows while the list actually painted 56 px rows.
const SEARCH_ROW_H: f32 = 56.0;

/// `AppRoot::hovered_row` is one plain `Option<usize>` shared by every list
/// surface, so raw paint indices bleed between search/queue/library. Search
/// indices are tagged into the top bits (a different region than the queue's
/// tag); library rows keep plain indices and cannot equal a search hover.
const SEARCH_HOVER_TAG: usize = 2 << (usize::BITS - 4);

fn search_hover_id(index: usize) -> usize {
    SEARCH_HOVER_TAG | index
}

/// Nominal height of the floating panel: field, scope chips, the fixed
/// five-row list, the "Most Played" caption and the footer. On short windows
/// the panel is anchored 14% from the top, so its nominal height can run off
/// the bottom: clamp it to the space below the anchor.
fn search_panel_height(win_h: f32) -> f32 {
    let nominal = 54.0
        + 12.0
        + 34.0
        + 10.0
        + 24.0
        + SEARCH_ROW_H * state::SEARCH_VISIBLE_ROWS as f32
        + 36.0
        + 32.0;
    nominal.min((win_h * 0.86 - 16.0).max(240.0))
}

/// Copy for the empty result area. The initial most-played view has no query
/// yet can still be empty, so "Nothing played yet" is its own state instead of
/// being collapsed into a no-match search.
fn search_empty_label(query_empty: bool) -> &'static str {
    if query_empty {
        "Nothing played yet"
    } else {
        "No Results"
    }
}

impl AppRoot {
    pub(in crate::ui) fn search_loading_visible(&self, search: &SearchState) -> bool {
        search.loading
            && self
                .search_loading_since
                .is_some_and(|started| self.clock.now - started >= 0.06)
    }

    pub(in crate::ui) fn search_field(
        &self,
        window: &gpui::Window,
        search: &SearchState,
        height: f32,
        denied: f32,
        width: f32,
    ) -> gpui::AnyElement {
        let field = div()
            .h(px(height))
            .w_full()
            .rounded(px(self.visuals.shapes.small))
            .when(denied > 0.0 || search.typing, |this| {
                this.border_1().border_color(rgb(if denied > 0.0 {
                    palette::error()
                } else {
                    palette::primary()
                }))
            })
            .bg(rgb(palette::surface_container_highest()))
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .min_w_0()
            .overflow_hidden()
            .child(icon(
                "search-right-1505-svgrepo-com.svg",
                height * 0.40,
                if search.typing {
                    palette::primary()
                } else {
                    palette::on_surface_variant()
                },
            ))
            .child(search.editor.render(
                window,
                TextBoxStyle {
                    placeholder: "Search artists, albums, songs",
                    text_size: height * 0.32,
                    caret_h: height * 0.42,
                    max_width: width,
                    caret: search.typing,
                    mask: false,
                },
            ));
        field.into_any_element()
    }

    pub(in crate::ui) fn search_result_row(
        &self,
        cx: &Context<Self>,
        row: &Row,
        paint: SearchRowPaint,
    ) -> gpui::AnyElement {
        let SearchRowPaint {
            scope,
            index,
            row_h,
            selected,
            hovered,
            scale,
            text_scale,
        } = paint;
        let fonts = self.visuals.fonts;
        let emphasis = self.visuals.search_text_emphasis(text_scale);
        let cover_scale = self.visuals.search_cover_scale(scale);
        let cover =
            cover_source_with_remote(&row.cover_url, &row.cover_remote).map(std::sync::Arc::new);
        let cover_side = row_h * OVERLAY_ROW_COVER_RATIO;
        div()
            .id(("search-row", index))
            .flex()
            .w_full()
            .items_center()
            .gap_3()
            .h(px(row_h))
            .px_3()
            .rounded(px(visuals::Shapes::squircle_radius(row_h)))
            .cursor_pointer()
            .when(selected, |this| this.bg(rgb(palette::primary_container())))
            .when(hovered && !selected, |this| {
                this.bg(rgb(palette::surface_container_high()))
            })
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hovered_row = Some(search_hover_id(index));
                } else if this.hovered_row == Some(search_hover_id(index)) {
                    this.hovered_row = None;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(search) = this.search.as_mut() {
                    search.scope = scope;
                    search.scope_cursors[scope] = index;
                }
                this.activate_search_result(cx);
            }))
            .child(CoverImage::new(
                "retained-cover-search",
                index,
                cover,
                self.image_cache.clone(),
                cover_side,
                cover_side,
                cover_scale,
                gpui::ObjectFit::Contain,
                visuals::Shapes::squircle_radius(cover_side),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_1()
                    .h(px(row_h))
                    .child(RetainedText::new(
                        "retained-text-search",
                        index,
                        row.title.clone().into(),
                        row.subtitle.clone().into(),
                        "".into(),
                        false,
                        selected,
                        fonts.search_title * emphasis,
                        fonts.search_subtitle * emphasis,
                        row_h,
                        if selected {
                            palette::on_primary_container()
                        } else {
                            palette::on_surface()
                        },
                        if selected {
                            palette::on_primary_container()
                        } else {
                            palette::on_surface_variant()
                        },
                        true,
                    )),
            )
            .child(
                div()
                    .text_size(px(fonts.search_meta * emphasis))
                    .text_color(rgb(if selected {
                        palette::on_primary_container()
                    } else {
                        palette::on_surface_variant()
                    }))
                    .whitespace_nowrap()
                    .child(row.meta.clone()),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn search_overlay(
        &self,
        window: &gpui::Window,
        cx: &Context<Self>,
        search: &SearchState,
        progress: f32,
    ) -> gpui::AnyElement {
        let row_h = SEARCH_ROW_H;
        let field_h = 54.0;
        let panel_w = (self.win_w * 0.60).clamp(360.0, 680.0);
        // Short windows: clamp the panel below its top anchor; the result area
        // is flex_1 + overflow_hidden, so the list clips and keeps scrolling
        // instead of painting outside the window.
        let panel_h = search_panel_height(self.win_h);
        let denied = self.search_denied_opacity();
        let loading = self.search_loading_visible(search);
        let query_empty = search.editor.text.is_empty();
        let scoped = search.scoped();
        // Keep settled rows visible while the next payload is in flight; the
        // skeleton is only for the first empty search, not every keystroke.
        let show_skeleton = loading && search.rows.is_empty();
        // The empty most-played view (no query, nothing played/downloaded yet)
        // must render its message: requiring a non-empty query made `nothing`
        // permanently false and painted a blank list instead.
        let nothing = !show_skeleton && scoped.is_empty();
        let selection_count = search.selection.count(search.cursor());
        let footer = if selection_count > 0 {
            format!(
                "{} selected · Shift-J/K extend · v clear · Alt actions · ↵ open",
                selection_count
            )
        } else if search.typing {
            "Type to filter · Ctrl-N/P rows · ⇥ scope · ↵ open · esc normal".to_string()
        } else {
            "j/k rows · Ctrl-N/P scroll · v visual · shift-J/K extend · i type · esc close"
                .to_string()
        };

        let result_area: gpui::AnyElement = if show_skeleton {
            loading_skeleton(row_h, state::SEARCH_VISIBLE_ROWS)
        } else if nothing {
            div()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(14.0))
                .text_color(rgb(palette::on_surface_variant()))
                .child(search_empty_label(query_empty))
                .into_any_element()
        } else {
            let scroll = self.search_scroll.handle.clone();
            let scope = search.scope;
            uniform_list(
                "search-results",
                search.scope_count(scope),
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    let mut items = Vec::with_capacity(range.len());
                    let Some(search) = this.search.as_ref() else {
                        return items;
                    };
                    let rows = search.scoped();
                    let cursor = search.cursor();
                    for index in range {
                        let Some(row) = rows.get(index) else { break };
                        let selected = index == cursor || search.selection.contains(cursor, index);
                        let hovered = this.hovered_row == Some(search_hover_id(index));
                        let active = selected || hovered;
                        let (scale, text_scale) =
                            this.row_emphasis(LineSurface::Search, scope, index, active);
                        items.push(this.search_result_row(
                            cx,
                            row,
                            SearchRowPaint {
                                scope,
                                index,
                                row_h,
                                selected,
                                hovered,
                                scale,
                                text_scale,
                            },
                        ));
                    }
                    items
                }),
            )
            .with_decoration(empty_space_ellipsis())
            .h(px(row_h * state::SEARCH_VISIBLE_ROWS as f32))
            .w_full()
            .track_scroll(scroll)
            .into_any_element()
        };

        let shapes = self.visuals.shapes;
        let fonts = self.visuals.fonts;
        let scopes = (0..4)
            .map(|scope| {
                let active = scope == search.scope;
                let count = search.scope_count(scope);
                div()
                    .id(("search-scope", scope))
                    .flex_1()
                    .min_w_0()
                    .h(px(30.0))
                    .px_2()
                    .rounded(px(shapes.small))
                    .overflow_hidden()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(fonts.label_small))
                    .when(active, |this| {
                        this.font_weight(gpui::FontWeight::MEDIUM)
                            .bg(rgb(palette::secondary_container()))
                            .text_color(rgb(palette::on_secondary_container()))
                    })
                    .when(!active, |this| {
                        this.bg(rgb(palette::surface_container()))
                            .text_color(rgb(palette::on_surface_variant()))
                            .hover(|style| style.bg(rgb(palette::surface_container_highest())))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(search) = this.search.as_mut() {
                            search.scope_cursors[search.scope] = search.cursor();
                            search.scope = scope;
                            search.scope_cursors[scope] = search.scope_cursors[scope]
                                .min(search.scope_count(scope).saturating_sub(1));
                            search.selection.clear();
                        }
                        this.follow_search(false);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(format!("{} {count}", search_scope_label(scope))),
                    )
            })
            .collect::<Vec<_>>();

        div()
            .id("search-backdrop")
            .absolute()
            .inset_0()
            .size_full()
            .flex()
            .justify_center()
            .bg(palette::scrim_alpha(0.50 * progress))
            .opacity(progress)
            .on_click(cx.listener(|this, _, _, cx| {
                this.search_open = false;
                cx.notify();
            }))
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                div()
                    .id("search-panel")
                    .absolute()
                    .top(px(self.win_h * 0.14))
                    .w(px(panel_w))
                    .h(px(panel_h))
                    .rounded(px(shapes.medium))
                    .bg(rgb(palette::surface_container_high()))
                    .shadow_lg()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                    .child(self.search_field(
                        window,
                        search,
                        field_h,
                        denied,
                        (panel_w - 76.0 - field_h * 0.40).max(1.0),
                    ))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .h(px(30.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .children(scopes),
                    )
                    .when(query_empty, |this| {
                        this.child(
                            div()
                                .h(px(22.0))
                                .px_1()
                                .flex()
                                .items_center()
                                .text_size(px(fonts.label_medium))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(palette::on_surface_variant()))
                                .child("Most Played"),
                        )
                    })
                    .child(
                        div()
                            .id("search-results-area")
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            // A manual wheel cancels the keyboard follow
                            // animation, and the modal swallows the delta so
                            // the page behind never scrolls (the empty
                            // most-played state has no list of its own).
                            .on_scroll_wheel(cx.listener(|this, _, _, cx| {
                                this.search_scroll.on_wheel();
                                cx.stop_propagation();
                            }))
                            .child(result_area),
                    )
                    .child(
                        div()
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(fonts.label_small))
                            .text_color(rgb(palette::on_surface_variant()))
                            .child(footer),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SEARCH_HOVER_TAG, SEARCH_ROW_H, search_empty_label, search_hover_id, search_panel_height,
    };
    use crate::model::SEARCH_VISIBLE_ROWS;

    #[test]
    fn short_windows_clamp_the_search_panel() {
        let nominal = 54.0
            + 12.0
            + 34.0
            + 10.0
            + 24.0
            + SEARCH_ROW_H * SEARCH_VISIBLE_ROWS as f32
            + 36.0
            + 32.0;
        assert_eq!(search_panel_height(1080.0), nominal);
        // A 400 px-tall window: 344 px minus the 16 px bottom margin.
        assert_eq!(search_panel_height(400.0), 400.0 * 0.86 - 16.0);
        assert!(search_panel_height(400.0) < nominal);
        // Degenerate windows keep a usable floor instead of going negative.
        assert_eq!(search_panel_height(0.0), 240.0);
    }

    #[test]
    fn empty_most_played_view_has_its_own_label() {
        assert_eq!(search_empty_label(true), "Nothing played yet");
        assert_eq!(search_empty_label(false), "No Results");
    }

    #[test]
    fn search_hover_ids_cannot_collide_with_plain_paint_indices() {
        for index in [0, 1, 17, 9999] {
            assert_ne!(search_hover_id(index), index);
        }
        assert_eq!(search_hover_id(0), SEARCH_HOVER_TAG);
        assert_ne!(search_hover_id(0), search_hover_id(1));
    }
}
