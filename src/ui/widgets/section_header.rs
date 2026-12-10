//! Shared focusable section header row for every list surface.
//!
//! GPUI's `uniform_list` measures item 0 and paints every item at that
//! height, so each surface's header must match its row box exactly. Headers
//! are real cursor targets: the views attach hover/click handlers, and the
//! widget paints the selected/hovered/folded state.

use gpui::{Div, Stateful, div, prelude::*, px, rgb};

use crate::model::{Section, SectionKind};
use crate::ui::metrics;
use crate::ui::palette;
use crate::ui::row_bg_color;
use crate::ui::visuals::Fonts;
use crate::ui::widgets::media::{icon, icon_rotated};

/// Which list surface paints the header. Decides the exact outer box and the
/// element id namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SectionSurface {
    Page,
    Library,
    Queue,
}

impl SectionSurface {
    fn id_name(self) -> &'static str {
        match self {
            Self::Page => "page-section-header",
            Self::Library => "library-section-header",
            Self::Queue => "queue-section-header",
        }
    }
}

/// The outer box every row of a sectioned surface paints. `uniform_list`
/// measures item 0 to derive the stride, so headers and data rows must be
/// built from this one definition.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RowBox {
    pub height: f32,
    pub margin_top: f32,
}

pub(crate) fn row_box(surface: SectionSurface, row_h: f32) -> RowBox {
    match surface {
        SectionSurface::Page => RowBox {
            height: (row_h - 2.0).max(metrics::MIN_ROW_HEIGHT - 2.0),
            margin_top: 1.0,
        },
        SectionSurface::Library | SectionSurface::Queue => RowBox {
            height: row_h,
            margin_top: 0.0,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct HeaderGeometry {
    height: f32,
    margin_top: f32,
    padding_x: f32,
    padding_bottom: f32,
}

fn header_geometry(surface: SectionSurface, row_h: f32) -> HeaderGeometry {
    let box_ = row_box(surface, row_h);
    let (padding_x, padding_bottom) = match surface {
        SectionSurface::Page => (12.0, 6.0),
        SectionSurface::Library => (4.0, 8.0),
        SectionSurface::Queue => (12.0, 8.0),
    };
    HeaderGeometry {
        height: box_.height,
        margin_top: box_.margin_top,
        padding_x,
        padding_bottom,
    }
}

/// Everything a view knows about one painted header.
#[derive(Clone, Copy)]
pub(crate) struct SectionHeaderPaint<'a> {
    pub section_idx: usize,
    pub section: &'a Section,
    pub folded: bool,
    /// Whether this header may toggle its fold (the queue's active-track
    /// section is permanent and never shows the disclosure affordance).
    pub foldable: bool,
    pub selected: bool,
    pub hovered: bool,
    pub hover_fill: u32,
    pub row_h: f32,
    pub surface: SectionSurface,
    pub fonts: Fonts,
}

/// A focusable section separator matching its surface's row geometry.
pub(crate) fn section_header_row(paint: SectionHeaderPaint<'_>) -> Stateful<Div> {
    let geometry = header_geometry(paint.surface, paint.row_h);
    let label_color = if paint.selected {
        palette::on_secondary_container()
    } else {
        palette::on_surface_variant()
    };
    let mut row = div()
        .id(gpui::ElementId::named_usize(
            paint.surface.id_name(),
            paint.section_idx,
        ))
        .w_full()
        .flex()
        .items_end()
        .h(px(geometry.height))
        .px(px(geometry.padding_x))
        .pb(px(geometry.padding_bottom))
        .rounded_sm()
        .when(paint.foldable, |row| row.cursor_pointer())
        .when(paint.selected, |row| {
            row.bg(rgb(palette::secondary_container()))
        })
        .when(paint.hovered && !paint.selected, |row| {
            row.bg(row_bg_color(false, paint.hover_fill))
        })
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(10.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(paint.foldable, |slot| {
                            slot.child(icon_rotated(
                                "down-fill.svg",
                                10.0,
                                label_color,
                                if paint.folded { -90.0 } else { 0.0 },
                            ))
                        }),
                )
                .when(paint.section.kind == SectionKind::Disc, |row| {
                    row.child(icon("album.svg", 14.0, label_color))
                })
                .child(
                    div()
                        .text_size(px(paint.fonts.section_label))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(label_color))
                        .child(paint.section.label.clone()),
                )
                .when(paint.folded, |row| {
                    row.child(
                        div()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded_sm()
                            .bg(rgb(palette::surface_container_high()))
                            .text_size(px(paint.fonts.section_count))
                            .text_color(rgb(palette::on_surface_variant()))
                            .child("Folded"),
                    )
                })
                .child(div().flex_1().h(px(1.0)).bg(rgb(if paint.selected {
                    palette::on_secondary_container()
                } else {
                    palette::outline_variant()
                })))
                .child(
                    div()
                        .text_size(px(paint.fonts.section_count))
                        .text_color(rgb(label_color))
                        .child(paint.section.count.to_string()),
                ),
        );
    if geometry.margin_top > 0.0 {
        row = row.mt(px(geometry.margin_top));
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_match_their_surface_row_box() {
        let page = header_geometry(SectionSurface::Page, 64.0);
        let page_box = row_box(SectionSurface::Page, 64.0);
        assert_eq!(page.height, 62.0);
        assert_eq!(page.margin_top, 1.0);
        assert_eq!(
            (page_box.height, page_box.margin_top),
            (page.height, page.margin_top)
        );
        assert_eq!(page.padding_x, 12.0);
        assert_eq!(page.padding_bottom, 6.0);

        let library = header_geometry(SectionSurface::Library, 96.0);
        let library_box = row_box(SectionSurface::Library, 96.0);
        assert_eq!(library.height, 96.0);
        assert_eq!(library.margin_top, 0.0);
        assert_eq!(
            (library_box.height, library_box.margin_top),
            (library.height, library.margin_top)
        );
        assert_eq!(library.padding_x, 4.0);
        assert_eq!(library.padding_bottom, 8.0);

        let queue = header_geometry(SectionSurface::Queue, 56.0);
        let queue_box = row_box(SectionSurface::Queue, 56.0);
        assert_eq!(queue.height, 56.0);
        assert_eq!(queue.margin_top, 0.0);
        assert_eq!(
            (queue_box.height, queue_box.margin_top),
            (queue.height, queue.margin_top)
        );
        assert_eq!(queue.padding_x, 12.0);
        assert_eq!(queue.padding_bottom, 8.0);
    }

    #[test]
    fn page_headers_never_shrink_below_the_shared_row_floor() {
        let geometry = header_geometry(SectionSurface::Page, metrics::MIN_ROW_HEIGHT);
        assert_eq!(geometry.height, metrics::MIN_ROW_HEIGHT - 2.0);
        assert_eq!(
            row_box(SectionSurface::Page, metrics::MIN_ROW_HEIGHT).height,
            geometry.height
        );
    }

    #[test]
    fn surfaces_use_distinct_element_ids() {
        let ids = [
            SectionSurface::Page.id_name(),
            SectionSurface::Library.id_name(),
            SectionSurface::Queue.id_name(),
        ];
        let mut unique = ids.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ids.len());
    }
}
