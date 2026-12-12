//! Decorative filler for list surfaces whose rows stop before the viewport.
//!
//! The rows are capped by [`crate::ui::scroll_modal::ScrollProfile::max_row_h`]
//! instead of stretching to fill an entire tall window. A quiet, floating
//! ellipsis marks the leftover space: it reads as "the list continues/ends
//! here" without pretending to be a row, and it never takes pointer input.

use std::ops::Range;

use gpui::{
    AnyElement, App, Bounds, Pixels, Point, UniformListDecoration, Window, div, prelude::*, px, rgb,
};

use crate::ui::palette;

/// Minimum remaining height that reads as intentional empty space. Smaller
/// gaps are ordinary list padding and stay unmarked.
pub(crate) const MIN_FREE_HEIGHT: f32 = 32.0;
const DOT_SMALL: f32 = 6.0;
const DOT_LARGE: f32 = 9.0;
const DOT_GAP: f32 = 13.0;
const DOT_ALPHA: f32 = 0.30;

/// A floating ellipsis for the free space below a short list.
pub(crate) fn empty_space_ellipsis() -> EmptySpaceEllipsis {
    EmptySpaceEllipsis
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct EmptySpaceEllipsis;

/// Vertical origin of the dot band inside the viewport. `None` when the rows
/// already fill the list closely enough that there is nothing to mark.
fn ellipsis_top(viewport_h: f32, content_h: f32, band_h: f32) -> Option<f32> {
    let free = viewport_h - content_h;
    if free < MIN_FREE_HEIGHT {
        return None;
    }
    Some(content_h + free * 0.55 - band_h * 0.5)
}

fn dot(side: f32, y_offset: f32) -> impl IntoElement {
    div()
        .flex_none()
        .size(px(side))
        .rounded_full()
        .bg(rgb(palette::on_surface_variant()))
        .when(y_offset != 0.0, |dot| dot.mt(px(y_offset)))
}

fn ellipsis_band(top: f32) -> gpui::Div {
    div()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .top(px(top))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(DOT_GAP))
        .opacity(DOT_ALPHA)
        // A tiny stagger reads as "floating" rather than as a loading indicator.
        .child(dot(DOT_SMALL, 2.0))
        .child(dot(DOT_LARGE, 0.0))
        .child(dot(DOT_SMALL, 1.0))
}

/// Floating ellipsis overlay for variable-height `gpui::list` surfaces.
pub(crate) fn empty_space_ellipsis_overlay(
    viewport_h: f32,
    content_h: f32,
    scroll_offset_y: f32,
) -> Option<AnyElement> {
    if viewport_h <= 0.0 {
        return None;
    }
    let top = ellipsis_top(viewport_h, content_h, DOT_LARGE)?;
    let top = (top + scroll_offset_y).clamp(0.0, (viewport_h - DOT_LARGE).max(0.0));
    Some(ellipsis_band(top).into_any_element())
}

impl UniformListDecoration for EmptySpaceEllipsis {
    fn compute(
        &self,
        _visible_range: Range<usize>,
        bounds: Bounds<Pixels>,
        scroll_offset: Point<Pixels>,
        item_height: Pixels,
        item_count: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        let viewport_h = f32::from(bounds.size.height);
        let content_h = f32::from(item_height) * item_count as f32;
        let Some(top) = ellipsis_top(viewport_h, content_h, DOT_LARGE) else {
            return div().into_any_element();
        };
        // Only short lists are un-scrollable in practice; keep the offset in
        // the formula anyway so a fractional stride cannot lift the marker
        // above the final row.
        let top = (top + f32::from(scroll_offset.y)).clamp(0.0, (viewport_h - DOT_LARGE).max(0.0));
        div()
            .relative()
            .w(bounds.size.width)
            .h(bounds.size.height)
            .child(ellipsis_band(top))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ellipsis_is_only_drawn_for_real_empty_space() {
        // Any visible gap counts, but a couple of pixels of list padding do not.
        assert_eq!(ellipsis_top(600.0, 580.0, DOT_LARGE), None);
        assert_eq!(ellipsis_top(600.0, 568.0, DOT_LARGE), Some(581.1));
        assert_eq!(ellipsis_top(600.0, 400.0, DOT_LARGE), Some(505.5));
    }

    #[test]
    fn ellipsis_floats_below_the_last_row() {
        let content_h = 180.0;
        let top = ellipsis_top(600.0, content_h, DOT_LARGE).expect("empty space");
        assert!(top > content_h);
        assert!(top + DOT_LARGE < 600.0);
    }
}
