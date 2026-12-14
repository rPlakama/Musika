//! Queue drawer view.

use super::super::*;
use crate::ui::widgets::row_box;

/// `AppRoot::hovered_row` is one plain `Option<usize>` shared by every list
/// surface, so raw paint indices bleed between queue/search/library. Queue
/// indices are tagged into the top bits; library rows keep plain indices and
/// can therefore never equal a queue hover (and vice versa). The tag is local
/// to this module: every comparison against it happens here.
const QUEUE_HOVER_TAG: usize = 1 << (usize::BITS - 4);

fn queue_hover_id(index: usize) -> usize {
    QUEUE_HOVER_TAG | index
}

/// Drawer header position label. An empty queue must read `0 / 0`; the plain
/// `current + 1` formula painted the off-by-one `1 / 0`.
fn queue_position_label(current: usize, count: usize) -> String {
    let position = if count == 0 {
        0
    } else {
        current.saturating_add(1)
    };
    format!("{position} / {count}")
}

impl AppRoot {
    pub(in crate::ui) fn queue_overlay(
        &self,
        cx: &Context<Self>,
        progress: f32,
    ) -> gpui::AnyElement {
        let count = self.player.len();
        let current = self.player.index();
        let sections = self.queue_sections();
        let cursor = self.queue_list.cursor;
        let scroll = self.queue_scroll_modal.handle.clone();
        let content_h = sections.total_height(
            self.queue_scroll_modal.row_h,
            self.queue_scroll_modal.header_h,
        );
        let ellipsis = empty_space_ellipsis_overlay(
            self.queue_scroll_modal.viewport_height(),
            content_h,
            -self.queue_scroll_modal.current_y(&sections),
        );
        let position = queue_position_label(current, count);
        let shapes = self.visuals.shapes;
        let fonts = self.visuals.fonts;
        div()
            .id("queue-backdrop")
            .absolute()
            .inset_0()
            .size_full()
            .flex()
            .justify_end()
            .bg(palette::scrim_alpha(0.35 * progress))
            .opacity(progress)
            // The drawer is modal: neither clicks nor wheel deltas may reach
            // the page under the scrim.
            .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                div()
                    .h_full()
                    .w(relative(0.36))
                    .flex()
                    .flex_col()
                    .rounded_l(px(shapes.extra_large))
                    .overflow_hidden()
                    .bg(rgb(palette::surface_container_low()))
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px_5()
                            .pt_5()
                            .pb_3()
                            .child(
                                div()
                                    .text_size(px(fonts.title_large))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(palette::on_surface()))
                                    .child("Queue"),
                            )
                            .child(
                                div()
                                    .px_3()
                                    .py_1()
                                    .rounded_full()
                                    .bg(rgb(palette::surface_container_high()))
                                    .text_size(px(fonts.label_medium))
                                    .text_color(rgb(palette::on_surface_variant()))
                                    .child(position),
                            ),
                    )
                    .child(
                        if count == 0 {
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap_1()
                                .px_5()
                                .child(
                                    div()
                                        .text_size(px(fonts.body_medium))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(palette::on_surface()))
                                        .child("Queue is empty"),
                                )
                                .child(
                                    div()
                                        .text_size(px(fonts.label_medium))
                                        .text_color(rgb(palette::on_surface_variant()))
                                        .child("Press Enter on any track to play"),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .relative()
                                .flex_1()
                                .w_full()
                                .min_h_0()
                                .px_2()
                                .on_scroll_wheel(cx.listener(|this, _, _, _| {
                                    this.queue_scroll_modal.on_wheel();
                                    // A wheel gesture cancels the animated follow, including a
                                    // fold follow still waiting for its post-prepaint frame.
                                    this.pending_fold_follow = None;
                                }))
                                .child(
                                    list(
                                        scroll,
                                        cx.processor(move |this, display_index: usize, _window, cx| {
                                        let queue = this.player.queue_snapshot();
                                        let row_h = this.queue_scroll_modal.row_h;
                                        let row_geometry = row_box(SectionSurface::Queue, row_h);
                                        let fonts = this.visuals.fonts;
                                        let Some(display_slot) =
                                            sections.display_to_slot(display_index)
                                        else {
                                            return div().into_any_element();
                                        };
                                        let index = match display_slot {
                                            DisplaySlot::Header {
                                                section_idx,
                                                section,
                                                ..
                                            } => {
                                                let selected =
                                                    display_index == this.queue_list.cursor;
                                                let hovered = this.hovered_section
                                                    == Some((SectionSurface::Queue, display_index));
                                                let header =
                                                    section_header_row(SectionHeaderPaint {
                                                        section_idx,
                                                        section,
                                                        fold_progress: this
                                                            .queue_fold_motion
                                                            .fold_progress(
                                                                &section.label,
                                                                &this.clock,
                                                            ),
                                                        // A fold retracts the
                                                        // headers painted below
                                                        // it like the data rows.
                                                        settle: this
                                                            .queue_fold_motion
                                                            .settle_state(
                                                                display_index,
                                                                row_h,
                                                                &this.clock,
                                                            ),
                                                        foldable: sections.is_foldable(section_idx),
                                                        selected,
                                                        hovered,
                                                        hover_fill: palette::surface_container_high(
                                                        ),
                                                        surface: SectionSurface::Queue,
                                                        fonts,
                                                    });
                                                return header
                                                    .on_hover(cx.listener(
                                                        move |this, hovered: &bool, _, cx| {
                                                            if *hovered {
                                                                this.hovered_section = Some((
                                                                    SectionSurface::Queue,
                                                                    display_index,
                                                                ));
                                                            } else if this.hovered_section
                                                                == Some((
                                                                    SectionSurface::Queue,
                                                                    display_index,
                                                                ))
                                                            {
                                                                this.hovered_section = None;
                                                            }
                                                            cx.notify();
                                                        },
                                                    ))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.select_queue_display(
                                                                display_index,
                                                            );
                                                            this.toggle_queue_fold(
                                                                section_idx,
                                                                false,
                                                            );
                                                            cx.notify();
                                                        },
                                                    ))
                                                    .into_any_element();
                                            }
                                            DisplaySlot::Item(index) => index,
                                        };
                                        let Some(track) = queue.get(index) else {
                                            return div().into_any_element();
                                        };
                                        let title = track.title.clone();
                                        let artist = track.artist.clone();
                                        let cover = cover_source_with_remote(
                                            &track.cover_url,
                                            &track.cover_remote,
                                        )
                                        .map(std::sync::Arc::new);
                                        let active = display_index == cursor;
                                        let selected = active
                                            || this
                                                .queue_list
                                                .selection
                                                .contains(cursor, display_index);
                                        let playing = index == this.player.index();
                                        let pending =
                                            this.marks.pending(&track.id, &track.album_id);
                                        let downloaded =
                                            this.marks.downloaded(&track.id, &track.album_id);
                                        let hovered =
                                            this.hovered_row == Some(queue_hover_id(index));
                                        let active = selected || hovered;
                                        let (scale, text_scale) =
                                            this.row_emphasis(LineSurface::Queue, 0, index, active);
                                        let emphasis = this.visuals.row_text_emphasis(text_scale);
                                        let cover_scale = this.visuals.row_cover_scale(scale);
                                        let fonts = this.visuals.fonts;
                                        let marks = row_mark_icons(
                                            index,
                                            "retained-queue-download-pending",
                                            "retained-queue-download",
                                            "retained-queue-favorite",
                                            RowMarks {
                                                downloaded,
                                                downloading: pending,
                                                favorite: track.favorite,
                                            },
                                        );
                                        // Fold reveal/settle is painted inside
                                        // the fixed row box; the outer height
                                        // must keep matching the stride.
                                        let transform = row_fold_transform(
                                            &this.queue_fold_motion,
                                            &sections,
                                            index,
                                            display_index,
                                            row_h,
                                            &this.clock,
                                        );
                                        fold_row_children(
                                            div()
                                                .id(gpui::ElementId::named_usize(
                                                    if selected {
                                                        "queue-row-selected"
                                                    } else {
                                                        "queue-row"
                                                    },
                                                    index,
                                                ))
                                                .flex()
                                                .w_full()
                                                .items_center()
                                                .gap_2()
                                                .h(px(row_geometry.height))
                                                .px_3()
                                                .rounded(px(visuals::Shapes::squircle_radius(
                                                    row_geometry.height,
                                                )))
                                                .cursor_pointer()
                                                .when(selected, |this| {
                                                    this.bg(rgb(palette::secondary_container()))
                                                })
                                                .when(hovered && !selected, |this| {
                                                    this.bg(rgb(palette::surface_container_high()))
                                                })
                                                .on_hover(cx.listener(
                                                    move |this, hovered: &bool, _, cx| {
                                                        if *hovered {
                                                            this.hovered_row =
                                                                Some(queue_hover_id(index));
                                                        } else if this.hovered_row
                                                            == Some(queue_hover_id(index))
                                                        {
                                                            this.hovered_row = None;
                                                        }
                                                        cx.notify();
                                                    },
                                                ))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this.visual_mode {
                                                        this.queue_list.selection.clear();
                                                    }
                                                    this.select_queue_display(display_index);
                                                    this.player.jump(index);
                                                    cx.notify();
                                                })),
                                            transform,
                                            {
                                                let mut content = Vec::with_capacity(3);
                                                let cover_side = this.queue_scroll_modal.row_h
                                                    * OVERLAY_ROW_COVER_RATIO;
                                                content.push(
                                                    CoverImage::new(
                                                        "retained-cover-queue",
                                                        index,
                                                        cover,
                                                        this.image_cache.clone(),
                                                        cover_side,
                                                        cover_side,
                                                        cover_scale,
                                                        gpui::ObjectFit::Contain,
                                                        visuals::Shapes::squircle_radius(
                                                            cover_side,
                                                        ),
                                                    )
                                                    .into_any_element(),
                                                );
                                                content.push(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .min_w_0()
                                                        .flex_1()
                                                        .h(px(this.queue_scroll_modal.row_h))
                                                        .child(RetainedText::new(
                                                            "retained-text-queue",
                                                            index,
                                                            title.clone().into(),
                                                            artist.clone().into(),
                                                            this.line_search
                                                                .query()
                                                                .to_string()
                                                                .into(),
                                                            this.line_search_current(
                                                                LineSurface::Queue,
                                                                index,
                                                            ),
                                                            active,
                                                            fonts.queue_title * emphasis,
                                                            fonts.queue_meta * emphasis,
                                                            this.queue_scroll_modal.row_h,
                                                            if selected {
                                                                palette::on_secondary_container()
                                                            } else if playing {
                                                                palette::primary()
                                                            } else {
                                                                palette::on_surface()
                                                            },
                                                            if selected {
                                                                palette::on_secondary_container()
                                                            } else {
                                                                palette::on_surface_variant()
                                                            },
                                                            true,
                                                        ))
                                                        .into_any_element(),
                                                );
                                                content.extend(marks);
                                                content
                                            },
                                        )
                                        .into_any_element()
                                    }),
                                )
                                .pt(px(8.0))
                                .pb(px(8.0))
                                .h_full()
                                .w_full(),
                                )
                                .children(ellipsis)
                                .into_any_element()
                        },
                    )
                    .child(
                        div()
                            .px_5()
                            .py_3()
                            .text_size(px(fonts.label_small))
                            .text_color(rgb(palette::on_surface_variant()))
                            .child(
                                "Enter jumps · d d removes · Ctrl-Shift-J/K reorders · q closes",
                            ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{QUEUE_HOVER_TAG, queue_hover_id, queue_position_label};

    #[test]
    fn empty_queue_header_reads_zero_of_zero() {
        assert_eq!(queue_position_label(0, 0), "0 / 0");
    }

    #[test]
    fn queue_header_is_one_based_for_a_playing_row() {
        assert_eq!(queue_position_label(0, 3), "1 / 3");
        assert_eq!(queue_position_label(2, 3), "3 / 3");
    }

    #[test]
    fn queue_hover_ids_cannot_collide_with_plain_paint_indices() {
        for index in [0, 1, 17, 9999] {
            assert_ne!(queue_hover_id(index), index);
        }
        assert_eq!(queue_hover_id(0), QUEUE_HOVER_TAG);
        assert_ne!(queue_hover_id(0), queue_hover_id(1));
    }
}
