//! Library list, rows and selected-row rendering.

use super::super::*;
use crate::ui::widgets::row_box;

impl AppRoot {
    /// Shared Material 3 Expressive destination header for the main library
    /// and artist pages: bold headline title, tonal status/order chips, and
    /// selection count pill.
    pub(in crate::ui) fn destination_header_bar(
        &self,
        title: &str,
        hint: &str,
        order: &str,
        selection_count: usize,
    ) -> gpui::Div {
        let fonts = self.visuals.fonts;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .h(px(72.0))
            .px_2()
            .child(
                div()
                    .flex_none()
                    .text_size(px(fonts.headline))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(rgb(palette::on_surface()))
                    .child(title.to_string()),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_shrink()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(fonts.label_medium))
                    .text_color(rgb(palette::on_surface_variant()))
                    .child(hint.to_string()),
            )
            .when(self.connection_offline, |this| {
                this.child(
                    div()
                        .flex_none()
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .bg(rgb(palette::tertiary_container()))
                        .text_size(px(fonts.label_medium))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(palette::on_tertiary_container()))
                        .child("Offline · downloads only"),
                )
            })
            .child(div().flex_1().min_w_0())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .flex_shrink()
                    .overflow_hidden()
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .bg(rgb(palette::surface_container_high()))
                    .child(
                        div().flex_none().child(icon(
                            "outline-shuffle.svg",
                            14.0,
                            palette::on_surface_variant(),
                        )),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(fonts.label_medium))
                            .text_color(rgb(palette::on_surface_variant()))
                            .child(order.to_string()),
                    ),
            )
            .when(selection_count > 0, |this| {
                this.child(
                    div()
                        .flex_none()
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .bg(rgb(palette::primary()))
                        .text_size(px(fonts.label_medium))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(palette::on_primary()))
                        .child(selection_count.to_string()),
                )
            })
    }

    pub(in crate::ui) fn list(&self, cx: &Context<Self>, window: &Window) -> impl IntoElement {
        let title = self.view.scope.label();
        let hint = "(Shift-J/K) cycle filter";
        let order = format!("Shift-H / Shift-L  /  {}", self.view.order_label());
        let selection_count = self.view.selection_item_count();
        let header = self.destination_header_bar(title, hint, &order, selection_count);

        if self.view.rows.is_empty() {
            if self.view.loading {
                perf::request_frame(window, "library-loading");
                return div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .px(px(12.0))
                    .child(header)
                    .child(loading_skeleton(self.library_scroll.row_h, 8));
            }
            let shapes = self.visuals.shapes;
            let fonts = self.visuals.fonts;
            let body = if let Some(error) = &self.error {
                div()
                    .px_4()
                    .py_3()
                    .rounded(px(shapes.medium))
                    .bg(rgb(palette::error_container()))
                    .text_size(px(fonts.body_medium))
                    .text_color(rgb(palette::on_error_container()))
                    .child(error.clone())
            } else {
                div()
                    .text_size(px(fonts.body_medium))
                    .text_color(rgb(palette::on_surface_variant()))
                    .child("Nothing here")
            };
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .px(px(12.0))
                .child(header)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .child(body),
                );
        }

        let scroll = self.library_scroll.handle.clone();
        let content_h = self
            .view
            .sections
            .total_height(self.library_scroll.row_h, self.library_scroll.header_h);
        let ellipsis = empty_space_ellipsis_overlay(
            self.library_scroll.viewport_height(),
            content_h,
            -self.library_scroll.current_y(&self.view.sections),
        );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .px(px(12.0))
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .on_scroll_wheel(cx.listener(|this, _, _, _| {
                        this.library_scroll.on_wheel();
                        // A wheel gesture cancels the animated follow, including a
                        // fold follow still waiting for its post-prepaint frame.
                        this.pending_fold_follow = None;
                    }))
                    .child(
                        list(
                            scroll,
                            cx.processor(move |this, display_index: usize, window, cx| {
                                let row_h = this.library_scroll.row_h;
                                let fonts = this.visuals.fonts;
                                let line_query: gpui::SharedString =
                                    this.line_search.query().to_string().into();
                                let Some(display_slot) = this.view.display_slot(display_index)
                                else {
                                    return div().into_any_element();
                                };
                                let index = match display_slot {
                                    DisplaySlot::Header {
                                        section_idx,
                                        section,
                                        ..
                                    } => {
                                        let selected = display_index == this.view.list.cursor;
                                        let hovered = this.hovered_section
                                            == Some((SectionSurface::Library, display_index));
                                        let hover_fill = row_hover_fill(
                                            &this.library_hover_fill,
                                            &this.clock,
                                            display_index,
                                            selected,
                                            hovered,
                                        );
                                        let header = section_header_row(SectionHeaderPaint {
                                            section_idx,
                                            section,
                                            fold_progress: this
                                                .library_fold_motion
                                                .fold_progress(&section.label, &this.clock),
                                            // A fold retracts the headers painted
                                            // below it exactly like the data rows.
                                            settle: this.library_fold_motion.settle_state(
                                                display_index,
                                                row_h,
                                                &this.clock,
                                            ),
                                            foldable: true,
                                            selected,
                                            hovered,
                                            hover_fill,
                                            surface: SectionSurface::Library,
                                            fonts,
                                        });
                                        return header
                                            .on_hover(cx.listener(
                                                move |this, hovered: &bool, _, cx| {
                                                    target_row_hover_fill(
                                                        &mut this.library_hover_fill,
                                                        &this.clock,
                                                        display_index,
                                                        selected,
                                                        *hovered,
                                                    );
                                                    if *hovered {
                                                        this.hovered_section = Some((
                                                            SectionSurface::Library,
                                                            display_index,
                                                        ));
                                                    } else if this.hovered_section
                                                        == Some((
                                                            SectionSurface::Library,
                                                            display_index,
                                                        ))
                                                    {
                                                        this.hovered_section = None;
                                                    }
                                                    cx.notify();
                                                },
                                            ))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.select_library_display(display_index);
                                                this.toggle_library_fold(section_idx, false);
                                                cx.notify();
                                            }))
                                            .into_any_element();
                                    }
                                    DisplaySlot::Item(index) => index,
                                };
                                let selected = display_index == this.view.list.cursor
                                    || this
                                        .view
                                        .list
                                        .selection
                                        .contains(this.view.list.cursor, display_index);
                                let hovered = this.hovered_row == Some(index);
                                let transform = row_fold_transform(
                                    &this.library_fold_motion,
                                    &this.view.sections,
                                    index,
                                    display_index,
                                    row_h,
                                    &this.clock,
                                );
                                let Some(row) = this.view.rows.get(index) else {
                                    // RowWindow blank slot: a waving grey placeholder
                                    // until the live window lands. It reveals with
                                    // its section like a loaded row, so holes never
                                    // pop ahead of the rows around them.
                                    perf::request_frame(window, "library-window-hole");
                                    let row_box_h = row_box(SectionSurface::Library, row_h).height;
                                    return fold_row(
                                        div()
                                            .id(index)
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .h(px(row_box_h))
                                            .px_2()
                                            .rounded(px(visuals::Shapes::squircle_radius(
                                                row_box_h,
                                            )))
                                            .bg(rgb(if selected {
                                                palette::secondary_container()
                                            } else {
                                                palette::surface()
                                            })),
                                        transform,
                                        loading_placeholder(index, row_h),
                                    )
                                    .into_any_element();
                                };
                                let (scale, text_scale) = this.row_emphasis(
                                    LineSurface::Library,
                                    this.view.scope as usize,
                                    index,
                                    selected,
                                );
                                let cover_scale = this.visuals.row_cover_scale(scale);
                                let emphasis = this.visuals.row_text_emphasis(text_scale);
                                let hover_fill = row_hover_fill(
                                    &this.library_hover_fill,
                                    &this.clock,
                                    index,
                                    selected,
                                    hovered,
                                );
                                let row_box_h = row_box(SectionSurface::Library, row_h).height;
                                fold_row(
                                    div()
                                        .id(gpui::ElementId::named_usize(
                                            if selected {
                                                "library-row-selected"
                                            } else {
                                                "library-row"
                                            },
                                            index,
                                        ))
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .h(px(row_box_h))
                                        .px_2()
                                        .rounded(px(visuals::Shapes::squircle_radius(row_box_h)))
                                        .bg(row_bg_color(selected, hover_fill))
                                        .cursor_pointer()
                                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                            target_row_hover_fill(
                                                &mut this.library_hover_fill,
                                                &this.clock,
                                                index,
                                                selected,
                                                *hovered,
                                            );
                                            if *hovered {
                                                this.hovered_row = Some(index);
                                            } else if this.hovered_row == Some(index) {
                                                this.hovered_row = None;
                                            }
                                            cx.notify();
                                        }))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_library_display(display_index);
                                            cx.notify();
                                        })),
                                    transform,
                                    this.row_content(
                                        row,
                                        this.view.cover(index),
                                        &line_query,
                                        RowPaint {
                                            flags: LIBRARY_ROW_FLAGS,
                                            surface: LineSurface::Library,
                                            index,
                                            selected,
                                            height: row_h,
                                            cover_scale,
                                            emphasis,
                                        },
                                    ),
                                )
                                .into_any_element()
                            }),
                        )
                        .pt(px(8.0))
                        .pb(px(8.0))
                        .h_full()
                        .w_full(),
                    )
                    .children(ellipsis),
            )
    }

    /// One row body for every list surface. The data lives in `Row`; the
    /// surface supplies the flags that decide which cells are materialized.
    /// The cover is resolved by the row window/page payload, and `query` is
    /// hoisted to one `SharedString` per frame (not one per row).
    pub(in crate::ui) fn row_content(
        &self,
        row: &state::Row,
        cover: Option<&std::sync::Arc<CoverSource>>,
        query: &gpui::SharedString,
        paint: RowPaint,
    ) -> gpui::Div {
        let emphasis = paint.emphasis;
        let fonts = self.visuals.fonts;
        let current = self.line_search_current(paint.surface, paint.index);
        let mut body = div().flex().items_center().min_w_0().flex_1();
        if paint.flags.show_cover {
            let id_name = match paint.surface {
                LineSurface::Library => "retained-cover-library",
                LineSurface::Page => "retained-cover-page",
                LineSurface::Search
                | LineSurface::Queue
                | LineSurface::Lyrics
                | LineSurface::Status => "retained-cover",
            };
            let cover_side = paint.height * ROW_COVER_RATIO;
            body = body.child(div().mr_3().child(CoverImage::new(
                id_name,
                paint.index,
                cover.cloned(),
                self.image_cache.clone(),
                cover_side,
                cover_side,
                paint.cover_scale,
                gpui::ObjectFit::Contain,
                visuals::Shapes::squircle_radius(cover_side),
            )));
        }
        let id_name = match paint.surface {
            LineSurface::Library => "retained-text-library",
            LineSurface::Page => "retained-text-page",
            LineSurface::Search
            | LineSurface::Queue
            | LineSurface::Lyrics
            | LineSurface::Status => "retained-text",
        };
        let (title_color, subtitle_color) = if paint.selected {
            (
                palette::on_secondary_container(),
                palette::on_secondary_container(),
            )
        } else {
            (palette::on_surface(), palette::on_surface_variant())
        };
        let cells = div()
            .flex()
            .flex_col()
            .min_w_0()
            .flex_1()
            .overflow_hidden()
            .child(div().h(px(paint.height)).w_full().child(RetainedText::new(
                id_name,
                paint.index,
                row.title.clone().into(),
                row.subtitle.clone().into(),
                query.clone(),
                current,
                paint.selected,
                fonts.row_title(paint.flags.compact) * emphasis,
                fonts.row_subtitle(paint.flags.compact) * emphasis,
                paint.height,
                title_color,
                subtitle_color,
                paint.flags.compact,
            )));
        body = body.child(cells);
        let downloaded = self.marks.downloaded(&row.song_id, &row.album_id);
        let downloading = self.marks.pending_row(row);
        let mut trailing = div().flex().items_center().gap_2();
        if paint.flags.show_length && !row.meta.is_empty() {
            trailing = trailing.child(
                div()
                    .text_size(px(fonts.row_meta * emphasis))
                    .text_color(rgb(subtitle_color))
                    .child(highlighted_text(
                        &row.meta,
                        self.line_search.query(),
                        subtitle_color,
                        current,
                    )),
            );
        }
        for mark in row_mark_icons(
            paint.index,
            "retained-download-pending",
            "retained-download-mark",
            "retained-star-mark",
            RowMarks {
                downloaded,
                downloading,
                favorite: row.starred,
            },
        ) {
            trailing = trailing.child(mark);
        }
        if row.rating > 0 {
            trailing = trailing.child(
                div()
                    .text_size(px(fonts.row_rating))
                    .text_color(rgb(palette::primary()))
                    .child(row.rating.to_string()),
            );
        }
        body.child(trailing).into_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_bg_color_treats_hover_fill_as_opaque_rgb() {
        let mut clock = anim::Clock::new();
        clock.now = 0.0;
        let behavior = anim::ColorBehavior::new(row_base_fill(0));

        // Non-hovered rows share the calm single M3 `surface` fill (no zebra striping).
        let even_fill = row_hover_fill(&behavior, &clock, 0, false, false);
        let even_bg = row_bg_color(false, even_fill);
        assert_eq!(even_bg, rgb(palette::surface()));
        assert!((even_bg.a - 1.0).abs() < f32::EPSILON);

        let odd_fill = row_hover_fill(&behavior, &clock, 1, false, false);
        let odd_bg = row_bg_color(false, odd_fill);
        assert_eq!(odd_bg, rgb(palette::surface()));
        assert!((odd_bg.a - 1.0).abs() < f32::EPSILON);
        assert_eq!(even_bg, odd_bg);

        // Hovered unselected row uses the animated hover color as opaque RGB.
        let mut hovered_behavior = anim::ColorBehavior::new(row_base_fill(0));
        target_row_hover_fill(&mut hovered_behavior, &clock, 0, false, true);
        clock.now = 1.0;
        let hover_fill = row_hover_fill(&hovered_behavior, &clock, 0, false, true);
        let hover_bg = row_bg_color(false, hover_fill);
        assert_eq!(hover_bg, rgb(palette::surface_container_high()));
        assert!((hover_bg.a - 1.0).abs() < f32::EPSILON);

        // Selected row always uses secondary_container as opaque RGB.
        let selected_bg = row_bg_color(true, hover_fill);
        assert_eq!(selected_bg, rgb(palette::secondary_container()));
        assert!((selected_bg.a - 1.0).abs() < f32::EPSILON);
    }
}
