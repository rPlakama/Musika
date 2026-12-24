//! One scroll engine for every list surface.
//!
//! legacy UI has a single `ScrollContent` plus `ScrollProfiles`; hosts only supply a
//! model, a row delegate and profile variables. GPUI used to carry a copy of
//! target/follow/metrics per surface. This module is that one engine.

use std::ops::Range;

use gpui::{UniformListScrollHandle, point, px};

use crate::ui::metrics;
use crate::ui::sections::SectionIndex;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollProfile {
    pub row_ratio: f32,
    pub nominal_row_h: f32,
    pub min_row_h: f32,
    /// Absolute ceiling for the adaptively/space-filled row height. Once the
    /// rows hit this, the rest of the viewport is decorative empty space.
    pub max_row_h: f32,
    pub follow_ms: f32,
    /// Whether the row height adapts to the measured viewport. Fixed-height
    /// surfaces (search) keep the nominal stride.
    pub adaptive: bool,
}

pub const LIBRARY: ScrollProfile = ScrollProfile {
    row_ratio: 0.105,
    nominal_row_h: 58.0,
    min_row_h: metrics::MIN_ROW_HEIGHT,
    max_row_h: 84.0,
    follow_ms: 300.0,
    adaptive: true,
};
/// Text-only page rows (album tracklists without covers): compact height
/// sized around two lines of text without oversized vertical margins.
pub const ALBUM: ScrollProfile = ScrollProfile {
    row_ratio: 0.06,
    nominal_row_h: 42.0,
    min_row_h: metrics::MIN_ROW_HEIGHT,
    max_row_h: 52.0,
    follow_ms: 300.0,
    adaptive: true,
};
/// Page rows with cover art (artist, playlist, radio): card-like presence
/// with a tighter ceiling so rows do not grow oversized margins.
pub const PAGE_COVER: ScrollProfile = ScrollProfile {
    row_ratio: 0.085,
    nominal_row_h: 54.0,
    min_row_h: metrics::MIN_ROW_HEIGHT,
    max_row_h: 84.0,
    follow_ms: 300.0,
    adaptive: true,
};
/// Search rows are fixed at 56 px inside the overlay; `row_h` starts there
/// and must not be fed through `adaptive_row` (that made keyboard follow
/// target a different stride than the painted rows).
pub const SEARCH: ScrollProfile = ScrollProfile {
    row_ratio: 0.12,
    nominal_row_h: 56.0,
    min_row_h: metrics::MIN_ROW_HEIGHT,
    max_row_h: 56.0,
    follow_ms: 300.0,
    adaptive: false,
};
pub const QUEUE: ScrollProfile = ScrollProfile {
    row_ratio: 0.10,
    nominal_row_h: 56.0,
    min_row_h: metrics::MIN_ROW_HEIGHT,
    max_row_h: 84.0,
    follow_ms: 300.0,
    adaptive: true,
};

#[derive(Default, Clone, Copy)]
pub struct ScrollFollow {
    pub from: f32,
    pub to: f32,
    pub started: f64,
    pub duration: f32,
    pub active: bool,
}

impl ScrollFollow {
    pub fn start(&mut self, from: f32, to: f32, now: f64, duration: f32) {
        self.from = from;
        self.to = to;
        self.started = now;
        self.duration = duration;
        self.active = true;
    }
}

pub struct ScrollModal {
    pub handle: UniformListScrollHandle,
    pub follow: ScrollFollow,
    pub row_h: f32,
    pub row_ref: Option<f32>,
    pub profile: ScrollProfile,
    /// Row count the bound `uniform_list` was last laid out for, recorded by
    /// [`Self::note_measured`]. Its cached item size is only valid for this
    /// count.
    pub last_measured_count: Option<usize>,
}

impl ScrollModal {
    pub fn new(profile: ScrollProfile) -> Self {
        Self {
            handle: UniformListScrollHandle::new(),
            follow: ScrollFollow::default(),
            row_h: profile.nominal_row_h,
            row_ref: None,
            profile,
            last_measured_count: None,
        }
    }

    /// Record that the bound list was just laid out for `count` rows.
    ///
    /// `uniform_list` caches the measured item size during prepaint; surfaces
    /// call this once per frame with the row count they handed the list. Until
    /// that count changes, [`Self::measured_row_h`] and [`Self::target_y`] may
    /// trust the cached measurement. A fold changes `display_len()` before the
    /// list re-measures, so the recorded count goes stale and targeting falls
    /// back to `self.row_h` plus a computed max offset instead of dividing the
    /// pre-fold content height by the post-fold count.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
    )]
    pub fn note_measured(&mut self, count: usize) {
        self.last_measured_count = Some(count);
    }

    /// Whether the cached item size belongs to `count` painted rows.
    fn measurement_is_fresh(&self, count: usize) -> bool {
        self.last_measured_count == Some(count)
    }

    pub fn viewport_height(&self) -> f32 {
        let height = self.handle.0.borrow().base_handle.bounds().size.height;
        let height = f32::from(height);
        if height > 0.0 { height } else { 600.0 }
    }

    fn viewport(&self) -> f32 {
        self.viewport_height()
    }

    /// The logical row height taffy asked for is rounded per item by the
    /// uniform list's layout. Read the measured content back so targeting uses
    /// the same stride the rows are painted at.
    fn measured_row_h(&self, count: usize) -> f32 {
        if count == 0 {
            return self.row_h;
        }
        // The cached item size is from the previous prepaint. Only trust it
        // when it was measured for this exact row count: a fold changes the
        // count before the list re-measures, and the old content height divided
        // by the new count would derive a bogus stride for one frame.
        if !self.measurement_is_fresh(count) {
            return self.row_h;
        }
        let content_h = self
            .handle
            .0
            .borrow()
            .last_item_size
            .map(|size| f32::from(size.contents.height))
            .unwrap_or(0.0);
        if content_h > 0.0 {
            let measured = content_h / count as f32;
            // The content height is from the previous prepaint. On a scope
            // switch the count can change before the list re-measures; only
            // trust the measurement when it is plausibly this profile's row.
            if (measured / self.row_h - 1.0).abs() <= 0.15 {
                return measured;
            }
        }
        self.row_h
    }

    /// Painted centre of one row, using the same measured stride as follow.
    pub fn row_center(&self, index: usize, count: usize) -> Option<(f32, f32)> {
        let state = self.handle.0.borrow();
        let bounds = state.base_handle.bounds();
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        let row_h = self.measured_row_h(count);
        let offset = f32::from(state.base_handle.offset().y);
        Some((
            f32::from(bounds.origin.x) + width * 0.5,
            f32::from(bounds.origin.y) + index as f32 * row_h + row_h * 0.5 + offset,
        ))
    }

    pub fn target_y(&self, count: usize, cursor: usize) -> f32 {
        let viewport = self.viewport();
        let row_h = self.measured_row_h(count);
        if self.measurement_is_fresh(count) {
            let actual_max = f32::from(self.handle.0.borrow().base_handle.max_offset().height);
            if actual_max > 0.0 {
                return target_y_max(row_h, cursor, viewport, actual_max);
            }
        }
        // Stale measurement: the handle's max offset still describes the
        // pre-fold content height, so derive the ceiling from the current
        // count and stride instead.
        target_y(row_h, count, cursor, viewport)
    }

    pub fn start(&mut self, count: usize, cursor: usize, animated: bool, now: f64) {
        let target = self.target_y(count, cursor);
        let current = -f32::from(self.handle.0.borrow().base_handle.offset().y);
        let moved = (target - current).abs() > 0.5;
        let duration = if animated && moved {
            self.profile.follow_ms / 1000.0
        } else {
            0.0
        };
        self.follow.start(current, target, now, duration);
        if !animated && count > 0 {
            self.handle
                .scroll_to_item_strict(cursor.min(count - 1), gpui::ScrollStrategy::Center);
        }
    }

    pub fn apply(&mut self, now: f64) -> bool {
        if !self.follow.active {
            return false;
        }
        let y = if self.follow.duration <= 0.0 {
            self.follow.active = false;
            self.follow.to
        } else {
            let progress = (((now - self.follow.started) / self.follow.duration as f64) as f32)
                .clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - progress).powi(3);
            let y = self.follow.from + (self.follow.to - self.follow.from) * eased;
            if progress >= 1.0 {
                self.follow.active = false;
            }
            y
        };
        self.set_offset_now(y);
        self.follow.active
    }

    pub fn set_offset_now(&self, target: f32) {
        self.handle
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.0), px(-target)));
    }

    /// Capture the first stable viewport once, then use the legacy UI profile ratio.
    /// Returns true when the row height changed.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
    )]
    pub fn ensure_metrics(&mut self, viewport: f32) -> bool {
        self.ensure_metrics_ref(viewport)
    }

    /// Like [`Self::ensure_metrics_ref`], but lets a short list grow toward
    /// the free space below its last row. Growth stops at the profile ceiling
    /// (`max_row_h`); remaining viewport space is for the decorative
    /// empty-space ellipsis instead of giant rows/covers.
    pub fn ensure_metrics_for_rows(&mut self, reference: f32, count: usize) -> bool {
        let Some(next) =
            adaptive_row_height_for_rows(self.profile, reference, self.viewport_height(), count)
        else {
            return false;
        };
        self.row_ref.get_or_insert(reference);
        if (next - self.row_h).abs() >= 0.5 {
            self.row_h = next;
            true
        } else {
            false
        }
    }

    /// Drops the captured baseline so a layout-mode change can recapture the
    /// row height against the new viewport instead of keeping the old floor.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
    )]
    pub fn reset_metrics(&mut self) {
        self.row_ref = None;
        self.row_h = self.profile.nominal_row_h;
        // The cached item size belongs to the retired layout.
        self.last_measured_count = None;
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
    )]
    pub fn ensure_metrics_ref(&mut self, reference: f32) -> bool {
        self.ensure_metrics_for_rows(reference, 0)
    }

    pub fn on_wheel(&mut self) {
        self.follow.active = false;
        self.handle.0.borrow_mut().deferred_scroll_to_item = None;
    }
}

fn adaptive_row_height_for_rows(
    profile: ScrollProfile,
    reference: f32,
    viewport_h: f32,
    count: usize,
) -> Option<f32> {
    if reference <= 0.0 || !profile.adaptive {
        return None;
    }
    let max_row_h = profile.max_row_h.max(profile.min_row_h);
    let base = metrics::adaptive_row(reference, profile.row_ratio, profile.nominal_row_h)
        .round()
        .max(profile.min_row_h)
        .min(max_row_h);
    let next = if count > 0 {
        let usable = (viewport_h - 24.0).max(1.0);
        base.max(usable / count as f32).ceil().min(max_row_h)
    } else {
        base
    };
    Some(next)
}

/// Variable-height scroll modal backed by `gpui::ListState` for sectioned lists
/// whose section headers size dynamically to their content.
pub struct ListScrollModal {
    pub handle: gpui::ListState,
    pub follow: ScrollFollow,
    pub row_h: f32,
    pub header_h: f32,
    pub row_ref: Option<f32>,
    pub profile: ScrollProfile,
    pub last_len: usize,
    pub last_row_h: f32,
    pub last_header_h: f32,
}

impl ListScrollModal {
    pub fn new(profile: ScrollProfile, header_h: f32) -> Self {
        Self {
            handle: gpui::ListState::new(0, gpui::ListAlignment::Top, px(240.0)),
            follow: ScrollFollow::default(),
            row_h: profile.nominal_row_h,
            header_h,
            row_ref: None,
            profile,
            last_len: 0,
            last_row_h: profile.nominal_row_h,
            last_header_h: header_h,
        }
    }

    pub fn set_profile(&mut self, profile: ScrollProfile) -> bool {
        if self.profile == profile {
            return false;
        }
        self.profile = profile;
        self.reset_metrics();
        true
    }

    pub fn sync_count(&mut self, count: usize) {
        if count != self.last_len
            || (self.row_h - self.last_row_h).abs() >= 0.5
            || (self.header_h - self.last_header_h).abs() >= 0.5
        {
            let prev_top = self.handle.logical_scroll_top();
            self.handle.splice(0..self.last_len, count);
            if count > 0 {
                self.handle.scroll_to(gpui::ListOffset {
                    item_ix: prev_top.item_ix.min(count - 1),
                    offset_in_item: prev_top.offset_in_item,
                });
            }
            self.last_len = count;
            self.last_row_h = self.row_h;
            self.last_header_h = self.header_h;
        }
    }

    pub fn viewport_height(&self) -> f32 {
        let height = f32::from(self.handle.viewport_bounds().size.height);
        if height > 0.0 { height } else { 600.0 }
    }

    pub fn current_y(&self, sections: &SectionIndex) -> f32 {
        let top = self.handle.logical_scroll_top();
        sections.y_offset(top.item_ix, self.row_h, self.header_h) + f32::from(top.offset_in_item)
    }

    pub fn max_offset(&self, sections: &SectionIndex) -> f32 {
        (sections.total_height(self.row_h, self.header_h) - self.viewport_height()).max(0.0)
    }

    pub fn set_offset_now(&self, sections: &SectionIndex, target: f32) {
        let count = sections.display_len();
        if count == 0 {
            return;
        }
        let target = target.clamp(0.0, self.max_offset(sections));
        let (item_ix, offset_in_item) = sections.index_at_y(target, self.row_h, self.header_h);
        self.handle.scroll_to(gpui::ListOffset {
            item_ix,
            offset_in_item: px(offset_in_item),
        });
    }

    pub fn target_y(&self, sections: &SectionIndex, cursor: usize) -> f32 {
        let count = sections.display_len();
        if count == 0 {
            return 0.0;
        }
        let cursor = cursor.min(count - 1);
        let viewport = self.viewport_height();
        let item_top = sections.y_offset(cursor, self.row_h, self.header_h);
        let item_h = sections.slot_height(cursor, self.row_h, self.header_h);
        let center = item_top + item_h * 0.5;
        let max_y = self.max_offset(sections);
        (center - viewport * 0.5).clamp(0.0, max_y)
    }

    pub fn start(&mut self, sections: &SectionIndex, cursor: usize, animated: bool, now: f64) {
        let count = sections.display_len();
        self.sync_count(count);
        let target = self.target_y(sections, cursor);
        let current = self.current_y(sections);
        let moved = (target - current).abs() > 0.5;
        let duration = if animated && moved {
            self.profile.follow_ms / 1000.0
        } else {
            0.0
        };
        self.follow.start(current, target, now, duration);
        if !animated && count > 0 {
            self.set_offset_now(sections, target);
        }
    }

    pub fn apply(&mut self, sections: &SectionIndex, now: f64) -> bool {
        if !self.follow.active {
            return false;
        }
        let y = if self.follow.duration <= 0.0 {
            self.follow.active = false;
            self.follow.to
        } else {
            let progress = (((now - self.follow.started) / self.follow.duration as f64) as f32)
                .clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - progress).powi(3);
            let y = self.follow.from + (self.follow.to - self.follow.from) * eased;
            if progress >= 1.0 {
                self.follow.active = false;
            }
            y
        };
        self.set_offset_now(sections, y);
        self.follow.active
    }

    pub fn land(&mut self, sections: &SectionIndex, cursor: usize) -> usize {
        let count = sections.display_len();
        self.sync_count(count);
        let cursor = if count == 0 { 0 } else { cursor.min(count - 1) };
        self.follow.active = false;
        let target = self.target_y(sections, cursor);
        self.set_offset_now(sections, target);
        cursor
    }

    pub fn visible_range(&self, sections: &SectionIndex) -> Range<usize> {
        let count = sections.display_len();
        if count == 0 || self.row_h <= 0.0 {
            return 0..0;
        }
        let viewport = f32::from(self.handle.viewport_bounds().size.height);
        if viewport <= 0.0 {
            return 0..count;
        }
        let top_y = self.current_y(sections).max(0.0);
        let (first, _) = sections.index_at_y(top_y, self.row_h, self.header_h);
        let (last_hit, _) = sections.index_at_y(top_y + viewport, self.row_h, self.header_h);
        let first = first.min(count - 1);
        let last = (last_hit + 1).max(first + 1).min(count);
        first..last
    }

    pub fn row_center(&self, sections: &SectionIndex, index: usize) -> Option<(f32, f32)> {
        if let Some(bounds) = self.handle.bounds_for_item(index) {
            return Some((
                f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5,
                f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5,
            ));
        }
        let bounds = self.handle.viewport_bounds();
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        let item_top = sections.y_offset(index, self.row_h, self.header_h);
        let item_h = sections.slot_height(index, self.row_h, self.header_h);
        let scroll_y = self.current_y(sections);
        Some((
            f32::from(bounds.origin.x) + width * 0.5,
            f32::from(bounds.origin.y) + item_top + item_h * 0.5 - scroll_y,
        ))
    }

    pub fn ensure_metrics_for_rows(&mut self, reference: f32, count: usize) -> bool {
        let Some(next) =
            adaptive_row_height_for_rows(self.profile, reference, self.viewport_height(), count)
        else {
            return false;
        };
        self.row_ref.get_or_insert(reference);
        if (next - self.row_h).abs() >= 0.5 {
            self.row_h = next;
            true
        } else {
            false
        }
    }

    pub fn reset_metrics(&mut self) {
        self.row_ref = None;
        self.row_h = self.profile.nominal_row_h;
    }

    pub fn on_wheel(&mut self) {
        self.follow.active = false;
    }
}

/// Row range visible at `offset` for a fixed-height list. A zero viewport
/// means layout is not ready yet: return the whole model (legacy UI's first-open
/// fallback) so the first `/` is not starved to zero candidates.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
)]
pub fn visible_index_range(offset: f32, viewport: f32, row_h: f32, count: usize) -> Range<usize> {
    if count == 0 || row_h <= 0.0 {
        return 0..0;
    }
    if viewport <= 0.0 {
        return 0..count;
    }
    let first = (offset.max(0.0) / row_h).floor() as usize;
    let last = ((offset.max(0.0) + viewport) / row_h).ceil() as usize;
    let first = first.min(count.saturating_sub(1));
    let last = last.max(first + 1).min(count);
    first..last
}

pub fn target_y(row_h: f32, count: usize, cursor: usize, viewport: f32) -> f32 {
    let max = (count as f32 * row_h - viewport).max(0.0);
    target_y_max(row_h, cursor, viewport, max)
}

/// Use the scroll handle's real max offset, not a recomputed content height.
/// This is what keeps the cursor pinned at the last row: the centre formula
/// clamps to the actual list end instead of an estimated end.
pub fn target_y_max(row_h: f32, cursor: usize, viewport: f32, max: f32) -> f32 {
    let center = cursor as f32 * row_h + row_h * 0.5 - viewport * 0.5;
    center.clamp(0.0, max.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_target_centers_and_clamps() {
        assert_eq!(target_y(50.0, 100, 50, 500.0), 50.0 * 50.0 + 25.0 - 250.0);
        assert_eq!(target_y(50.0, 10, 0, 500.0), 0.0);
        assert_eq!(target_y(50.0, 10, 9, 500.0), 0.0);
    }

    #[test]
    fn visible_range_tracks_top_middle_and_bottom() {
        assert_eq!(visible_index_range(0.0, 500.0, 50.0, 100), 0..10);
        assert_eq!(visible_index_range(250.0, 500.0, 50.0, 100), 5..15);
        assert_eq!(visible_index_range(4750.0, 500.0, 50.0, 100), 95..100);
        assert_eq!(visible_index_range(0.0, 0.0, 50.0, 100), 0..100);
        assert_eq!(visible_index_range(10.0, 500.0, 50.0, 0), 0..0);
    }

    #[test]
    fn actual_max_keeps_bottom_pinned() {
        // Cursor last two rows with a real max offset: both stay at the end.
        assert_eq!(target_y_max(74.0, 569, 702.0, 41705.6), 41705.6);
        assert_eq!(target_y_max(74.0, 568, 702.0, 41705.6), 41705.6);
    }

    #[test]
    fn profiles_stay_within_bounds() {
        assert!((LIBRARY.row_ratio - 0.105).abs() < f32::EPSILON);
        assert!((ALBUM.row_ratio - 0.06).abs() < f32::EPSILON);
        assert!((ALBUM.nominal_row_h - 42.0).abs() < f32::EPSILON);
        assert!((ALBUM.max_row_h - 52.0).abs() < f32::EPSILON);
        assert!((PAGE_COVER.row_ratio - 0.085).abs() < f32::EPSILON);
        assert!((QUEUE.row_ratio - 0.10).abs() < f32::EPSILON);
        assert_eq!(LIBRARY.follow_ms, 300.0);
        for profile in [LIBRARY, ALBUM, PAGE_COVER, SEARCH, QUEUE] {
            assert_eq!(profile.min_row_h, metrics::MIN_ROW_HEIGHT);
            assert!(profile.max_row_h >= profile.nominal_row_h);
            assert!(profile.max_row_h >= profile.min_row_h);
        }
    }

    #[test]
    fn row_floor_is_the_raised_shared_minimum() {
        // A profile whose adaptive target and 82% floor both fall below the
        // absolute floor must still land on the shared 30 px minimum.
        let profile = ScrollProfile {
            row_ratio: 0.001,
            nominal_row_h: 1.0,
            min_row_h: metrics::MIN_ROW_HEIGHT,
            max_row_h: 64.0,
            follow_ms: 0.0,
            adaptive: true,
        };
        let mut modal = ScrollModal::new(profile);
        assert_eq!(modal.row_h, 1.0);
        assert!(modal.ensure_metrics(10.0));
        assert_eq!(modal.row_h, metrics::MIN_ROW_HEIGHT);
    }

    #[test]
    fn short_lists_fill_only_up_to_the_row_height_cap() {
        // Five page rows grow to the page ceiling, then stop: the
        // remaining viewport is left for the empty-space ellipsis.
        let mut page = ScrollModal::new(ALBUM);
        assert!(page.ensure_metrics_for_rows(400.0, 5));
        assert_eq!(page.row_h, ALBUM.max_row_h);
        assert!(page.row_h * 5.0 < 600.0 - 24.0);

        // Many rows keep the adaptive base.
        let mut crowded = ScrollModal::new(ALBUM);
        crowded.ensure_metrics_for_rows(400.0, 100);
        // The 82% baseline floor still wins over the tiny per-row share.
        assert_eq!(crowded.row_h, (ALBUM.nominal_row_h * 0.82).round());

        // Library and queue have their own ceilings; a short list never
        // exceeds them just to fill the viewport.
        let mut library = ScrollModal::new(LIBRARY);
        library.ensure_metrics_for_rows(800.0, 3);
        assert_eq!(library.row_h, LIBRARY.max_row_h);

        let mut queue = ScrollModal::new(QUEUE);
        queue.ensure_metrics_for_rows(800.0, 1);
        assert_eq!(
            queue.row_h,
            (QUEUE.nominal_row_h * 4.0).min(QUEUE.max_row_h)
        );
    }

    #[test]
    fn tall_viewports_do_not_scale_rows_past_their_ceiling() {
        let mut page = ScrollModal::new(ALBUM);
        page.ensure_metrics_for_rows(2400.0, 100);
        assert_eq!(page.row_h, ALBUM.max_row_h);

        let mut library = ScrollModal::new(LIBRARY);
        library.ensure_metrics_for_rows(2400.0, 100);
        assert_eq!(library.row_h, LIBRARY.max_row_h);
    }

    #[test]
    fn metrics_respect_profile_ratio() {
        let mut modal = ScrollModal::new(LIBRARY);
        let changed = modal.ensure_metrics(1000.0);
        assert!(changed);
        assert_eq!(modal.row_ref, Some(1000.0));
        assert_eq!(modal.row_h, LIBRARY.max_row_h);
    }
}

#[cfg(test)]
mod fixed_metrics_tests {
    use super::{SEARCH, ScrollModal};

    #[test]
    fn fixed_search_rows_are_not_adapted_to_the_window() {
        let mut modal = ScrollModal::new(SEARCH);
        assert_eq!(modal.row_h, 56.0);
        assert!(!modal.ensure_metrics(800.0));
        assert_eq!(modal.row_h, 56.0);
    }
}

#[cfg(test)]
mod stale_measurement_tests {
    use gpui::{ItemSize, px, size};

    use super::*;

    /// Install the cached prepaint measurement the bound `uniform_list` would
    /// hold after laying out rows of `row_h` height.
    fn set_measurement(modal: &ScrollModal, row_h: f32, count: usize) {
        let content_h = row_h * count as f32;
        modal.handle.0.borrow_mut().last_item_size = Some(ItemSize {
            item: size(px(400.0), px(row_h)),
            contents: size(px(400.0), px(content_h)),
        });
    }

    #[test]
    fn a_fresh_measurement_pins_the_painted_stride() {
        let mut modal = ScrollModal::new(LIBRARY);
        modal.row_h = 74.0;
        set_measurement(&modal, 75.0, 60);
        modal.note_measured(60);

        assert_eq!(modal.last_measured_count, Some(60));
        // The uniform list paints 75 px rows (one px off the logical row_h).
        assert_eq!(modal.measured_row_h(60), 75.0);
        // 60 rows * 75 - 600 px viewport (no real window): the last row clamps
        // to the measured content end.
        assert_eq!(modal.target_y(60, 59), 60.0 * 75.0 - 600.0);
    }

    #[test]
    fn a_stale_measurement_after_a_small_fold_is_ignored() {
        let mut modal = ScrollModal::new(LIBRARY);
        modal.row_h = 74.0;
        // Pre-fold layout: 100 rows at 74 px.
        set_measurement(&modal, 74.0, 100);
        modal.note_measured(100);
        assert_eq!(modal.measured_row_h(100), 74.0);

        // Folding five rows changes the count by 5% before the list repaints.
        // The stale content height divided by 95 is 77.9 px — still inside the
        // profile's ±15% plausibility window, so only the count match can
        // reject it.
        let stale_stride = 74.0 * 100.0 / 95.0;
        assert!((stale_stride / modal.row_h - 1.0).abs() <= 0.15);
        assert_eq!(modal.measured_row_h(95), 74.0);
        // ...and target_y must use count * row_h, not the stale handle max.
        assert_eq!(modal.target_y(95, 94), 95.0 * 74.0 - 600.0);

        // Once the post-fold layout is recorded the measured stride is trusted
        // again.
        set_measurement(&modal, 75.0, 95);
        modal.note_measured(95);
        assert_eq!(modal.measured_row_h(95), 75.0);
        assert_eq!(modal.target_y(95, 94), 95.0 * 75.0 - 600.0);
    }

    #[test]
    fn a_large_count_change_ignores_the_pre_fold_measurement() {
        let mut modal = ScrollModal::new(LIBRARY);
        modal.row_h = 58.0;
        // Pre-fold layout: 100 rows at 58 px, then a fold removes 40% of the
        // rows. The stale content height divided by 60 is 96.7 px (67% over
        // row_h), which the profile's plausibility guard already rejects — and
        // the count mismatch rejects it before that check even runs.
        set_measurement(&modal, 58.0, 100);
        modal.note_measured(100);
        assert_eq!(modal.measured_row_h(60), 58.0);
        assert_eq!(modal.target_y(60, 59), 60.0 * 58.0 - 600.0);

        // Even a wrongly-recorded count cannot make an implausible stride
        // trusted: the ±15% profile guard stays in force.
        modal.note_measured(60);
        assert_eq!(modal.measured_row_h(60), 58.0);
        assert_eq!(modal.target_y(60, 59), 60.0 * 58.0 - 600.0);
    }

    #[test]
    fn resetting_metrics_invalidates_the_measurement() {
        let mut modal = ScrollModal::new(LIBRARY);
        modal.row_h = 74.0;
        set_measurement(&modal, 74.0, 100);
        modal.note_measured(100);
        assert!(modal.measurement_is_fresh(100));
        modal.reset_metrics();
        assert_eq!(modal.last_measured_count, None);
        assert!(!modal.measurement_is_fresh(100));
        assert_eq!(modal.measured_row_h(100), LIBRARY.nominal_row_h);
    }

    #[test]
    fn list_scroll_modal_accounts_for_compact_section_headers() {
        use crate::model::{Section, SectionKind};

        let sections = SectionIndex::new(
            10,
            vec![
                Section {
                    label: "2026".into(),
                    kind: SectionKind::Year,
                    data_start: 0,
                    count: 4,
                },
                Section {
                    label: "2025".into(),
                    kind: SectionKind::Year,
                    data_start: 4,
                    count: 6,
                },
            ],
        );
        let row_h = 80.0;
        let header_h = 30.0;

        // 2 headers (30 px each) + 10 rows (80 px each) = 860 px total.
        assert_eq!(sections.total_height(row_h, header_h), 860.0);
        // Header 0 at y = 0, item 0 at y = 30, header 1 at y = 350, item 4 at y = 380.
        assert_eq!(sections.y_offset(0, row_h, header_h), 0.0);
        assert_eq!(sections.y_offset(1, row_h, header_h), 30.0);
        assert_eq!(sections.y_offset(5, row_h, header_h), 350.0);
        assert_eq!(sections.y_offset(6, row_h, header_h), 380.0);
        assert_eq!(sections.index_at_y(355.0, row_h, header_h), (5, 5.0));
        assert_eq!(sections.index_at_y(385.0, row_h, header_h), (6, 5.0));

        let mut modal = ListScrollModal::new(LIBRARY, header_h);
        modal.row_h = row_h;
        // Centering item 6 (top 380, height 80 -> center 420) in a 600 px viewport -> y = 120.
        assert_eq!(modal.target_y(&sections, 6), 120.0);
        // Last item clamps to total_height - viewport = 260.
        assert_eq!(modal.target_y(&sections, 11), 260.0);
    }
}
