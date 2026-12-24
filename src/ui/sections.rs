//! Shared section projection for every list surface.
//!
//! A list can paint section headers between groups of data rows. The
//! projection is kept as a compact span table (`G` sections, not one entry per
//! row) so a virtualized library with 100k rows never materializes a display
//! vector. Sections can be folded: their items disappear from the painted
//! list while the header stays, and the projection recomputes its offsets in
//! `O(G)`.
//!
//! The cursor/selection of a sectioned surface live in display space
//! (`0..display_len`), because headers are focusable rows. Data/playback
//! coordinates stay in data space and are reached through
//! [`SectionIndex::display_to_slot`].

use std::collections::HashSet;

use crate::model::{Section, SectionKind};

/// One section together with its precomputed display offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedSection {
    pub section: Section,
    pub header_display: usize,
    pub folded: bool,
    /// Number of hidden data rows in all earlier folded sections.
    pub hidden_before: usize,
    /// Whether the header can toggle its fold. The queue's active-track
    /// section stays visible and therefore must never fold.
    pub foldable: bool,
}

/// One painted row of a sectioned list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplaySlot<'a> {
    /// A focusable section header.
    Header {
        section_idx: usize,
        section: &'a Section,
        folded: bool,
    },
    /// A real data row, by its data index.
    Item(usize),
}

/// Label of the queue drawer's active-track section. It is the one
/// non-foldable section, and `toggle_queue_fold` shares this constant instead
/// of restating the string.
pub const QUEUE_ACTIVE_LABEL: &str = "Now Playing";
/// Label of the queue drawer's played-tracks section.
pub const QUEUE_PLAYED_LABEL: &str = "Played";
/// Label of the queue drawer's upcoming-tracks section.
pub const QUEUE_UP_NEXT_LABEL: &str = "Up Next";

/// Compact `O(G)` projection from data indices to painted display rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SectionIndex {
    data_len: usize,
    total_hidden: usize,
    entries: Vec<IndexedSection>,
}

impl SectionIndex {
    /// Build a projection from a section list. Malformed/stale lists (a zero
    /// count, non-increasing/overlapping starts, or a span past `data_len`)
    /// fall back to no sections at all: the surface then paints the data rows
    /// one-to-one instead of showing headers that disagree with the rows.
    pub fn new(data_len: usize, sections: Vec<Section>) -> Self {
        if sections.is_empty() {
            return Self {
                data_len,
                total_hidden: 0,
                entries: Vec::new(),
            };
        }
        let mut previous_start = None;
        let mut previous_end = None;
        let mut valid = true;
        for section in &sections {
            if section.count == 0 {
                valid = false;
                break;
            }
            if previous_start.is_some_and(|start| section.data_start <= start) {
                valid = false;
                break;
            }
            // Overlapping spans would place a header on top of an item slot.
            if previous_end.is_some_and(|end| section.data_start < end) {
                valid = false;
                break;
            }
            previous_start = Some(section.data_start);
            previous_end = section.data_start.checked_add(section.count);
        }
        if valid
            && !sections.last().is_some_and(|last| {
                last.data_start
                    .checked_add(last.count)
                    .is_some_and(|end| end <= data_len)
            })
        {
            valid = false;
        }
        if !valid {
            return Self {
                data_len,
                total_hidden: 0,
                entries: Vec::new(),
            };
        }
        let entries = sections
            .into_iter()
            .map(|section| IndexedSection {
                section,
                header_display: 0,
                folded: false,
                hidden_before: 0,
                foldable: true,
            })
            .collect();
        let mut index = Self {
            data_len,
            total_hidden: 0,
            entries,
        };
        index.recompute_offsets();
        index
    }

    /// Recompute every header position and hidden-row prefix in `O(G)`.
    fn recompute_offsets(&mut self) {
        let mut hidden = 0usize;
        for (index, entry) in self.entries.iter_mut().enumerate() {
            entry.hidden_before = hidden;
            entry.header_display = entry
                .section
                .data_start
                .saturating_sub(hidden)
                .saturating_add(index);
            if entry.folded {
                hidden = hidden.saturating_add(entry.section.count);
            }
        }
        self.total_hidden = hidden;
    }

    pub fn data_len(&self) -> usize {
        self.data_len
    }

    /// Number of rows `uniform_list` paints (visible items plus headers).
    pub fn display_len(&self) -> usize {
        self.data_len
            .saturating_sub(self.total_hidden)
            .saturating_add(self.entries.len())
    }

    /// Number of painted data rows (headers excluded) inside
    /// `disp_lo..=disp_hi`. `O(log G)` via the visible-item prefix, so the
    /// visual-selection badge does not materialize the range every frame.
    pub fn items_in_display_range(&self, disp_lo: usize, disp_hi: usize) -> usize {
        let display_len = self.display_len();
        if display_len == 0 || disp_lo > disp_hi {
            return 0;
        }
        let lo = disp_lo.min(display_len - 1);
        let hi = disp_hi.min(display_len - 1);
        if lo > hi {
            return 0;
        }
        self.visible_items_before(hi.saturating_add(1)) - self.visible_items_before(lo)
    }

    /// Number of section headers painted before `display_idx`.
    pub fn headers_before(&self, display_idx: usize) -> usize {
        self.entries
            .partition_point(|entry| entry.header_display < display_idx)
    }

    /// Whether `display_idx` paints a section header.
    pub fn is_header(&self, display_idx: usize) -> bool {
        let p = self.headers_before(display_idx);
        self.entries
            .get(p)
            .is_some_and(|entry| entry.header_display == display_idx)
    }

    /// Painted data rows before `display_idx`. Every painted row is either a
    /// header or an item, so the count is the index minus the headers before it.
    fn visible_items_before(&self, display_idx: usize) -> usize {
        display_idx.saturating_sub(self.headers_before(display_idx))
    }

    /// Number of sections in the projection.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "only the section projection tests read this count"
        )
    )]
    pub fn section_count(&self) -> usize {
        self.entries.len()
    }

    /// Vertical pixel offset of `display_idx` when headers are `header_h` tall
    /// and data rows are `row_h` tall.
    pub fn y_offset(&self, display_idx: usize, row_h: f32, header_h: f32) -> f32 {
        let headers = self.headers_before(display_idx);
        let items = display_idx.saturating_sub(headers);
        headers as f32 * header_h + items as f32 * row_h
    }

    /// Height of the single slot at `display_idx`.
    pub fn slot_height(&self, display_idx: usize, row_h: f32, header_h: f32) -> f32 {
        if self.is_header(display_idx) {
            header_h
        } else {
            row_h
        }
    }

    /// Total painted content height of all visible headers and items.
    pub fn total_height(&self, row_h: f32, header_h: f32) -> f32 {
        let headers = self.entries.len();
        let items = self.display_len().saturating_sub(headers);
        headers as f32 * header_h + items as f32 * row_h
    }

    /// Map a vertical pixel offset `y` to `(display_idx, offset_in_item)`.
    pub fn index_at_y(&self, y: f32, row_h: f32, header_h: f32) -> (usize, f32) {
        let count = self.display_len();
        if count == 0 || y <= 0.0 {
            return (0, 0.0);
        }
        let mut lo = 0usize;
        let mut hi = count;
        while lo + 1 < hi {
            let mid = lo + (hi - lo) / 2;
            if self.y_offset(mid, row_h, header_h) <= y {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let top = self.y_offset(lo, row_h, header_h);
        (lo, (y - top).max(0.0))
    }

    /// Section index and section containing `data_idx`, or `None` for a row
    /// outside every section span (leading rows, gaps between sections, or past
    /// the data end). `O(log G)` via `partition_point`.
    ///
    /// Fold state is irrelevant here: a hidden row still belongs to its
    /// section, so callers can map a painted item back to its section for the
    /// unfold reveal.
    pub fn section_for_data(&self, data_idx: usize) -> Option<(usize, &Section)> {
        if data_idx >= self.data_len {
            return None;
        }
        let idx = self
            .entries
            .partition_point(|entry| entry.section.data_start <= data_idx)
            .checked_sub(1)?;
        let entry = self.entries.get(idx)?;
        let end = entry.section.data_start.saturating_add(entry.section.count);
        (data_idx < end).then_some((idx, &entry.section))
    }

    /// Data index → display index. A hidden item maps to its folded header so
    /// callers that only need a visible anchor (scroll memory, reveal) land on
    /// the fold instead of a row that is not painted.
    pub fn data_to_display(&self, data_idx: usize) -> usize {
        if self.data_len == 0 {
            return 0;
        }
        let data_idx = data_idx.min(self.data_len - 1);
        let p = self
            .entries
            .partition_point(|entry| entry.section.data_start <= data_idx);
        if p == 0 {
            return data_idx;
        }
        let entry = &self.entries[p - 1];
        let section_end = entry.section.data_start.saturating_add(entry.section.count);
        if entry.folded && data_idx < section_end {
            return entry.header_display;
        }
        let hidden_so_far =
            entry.hidden_before + if entry.folded { entry.section.count } else { 0 };
        data_idx.saturating_sub(hidden_so_far).saturating_add(p)
    }

    /// Painted display endpoints `(first, last)` of one section's items, or
    /// `None` when the index is missing.
    ///
    /// The caller must unfold the section first: a folded section's items are
    /// not painted, so both endpoints collapse onto its header. This is the
    /// visual span body for a whole-section selection (plan §2.1).
    pub fn section_display_endpoints(&self, section_idx: usize) -> Option<(usize, usize)> {
        let entry = self.entries.get(section_idx)?;
        let count = entry.section.count;
        if count == 0 {
            return None;
        }
        let first = entry.section.data_start;
        Some((
            self.data_to_display(first),
            self.data_to_display(first.saturating_add(count - 1)),
        ))
    }

    /// Display index → painted slot, `None` past the end.
    pub fn display_to_slot(&self, display_idx: usize) -> Option<DisplaySlot<'_>> {
        if display_idx >= self.display_len() {
            return None;
        }
        let p = self
            .entries
            .partition_point(|entry| entry.header_display <= display_idx);
        if p == 0 {
            return Some(DisplaySlot::Item(display_idx));
        }
        let entry = &self.entries[p - 1];
        if display_idx == entry.header_display {
            return Some(DisplaySlot::Header {
                section_idx: p - 1,
                section: &entry.section,
                folded: entry.folded,
            });
        }
        let hidden_so_far =
            entry.hidden_before + if entry.folded { entry.section.count } else { 0 };
        Some(DisplaySlot::Item(
            display_idx.saturating_sub(p).saturating_add(hidden_so_far),
        ))
    }

    /// First data index painted at or after `display_idx`; folded headers are
    /// skipped. Used to keep window fetches tied to visible items.
    fn first_data_at_or_after(&self, display_idx: usize) -> Option<usize> {
        let mut index = display_idx;
        while index < self.display_len() {
            match self.display_to_slot(index)? {
                DisplaySlot::Item(data_idx) => return Some(data_idx),
                DisplaySlot::Header {
                    section, folded, ..
                } => {
                    if !folded {
                        return Some(section.data_start);
                    }
                }
            }
            index += 1;
        }
        None
    }

    /// Last data index painted at or before `display_idx`; folded headers are
    /// skipped.
    fn last_data_at_or_before(&self, display_idx: usize) -> Option<usize> {
        let mut index = display_idx.min(self.display_len().checked_sub(1)?);
        loop {
            match self.display_to_slot(index)? {
                DisplaySlot::Item(data_idx) => return Some(data_idx),
                DisplaySlot::Header {
                    section, folded, ..
                } => {
                    if !folded {
                        return section.data_start.checked_sub(1);
                    }
                }
            }
            if index == 0 {
                return None;
            }
            index -= 1;
        }
    }

    /// Data range covered by the painted display window `disp_lo..=disp_hi`.
    /// Folded headers are skipped; a window made only of folded headers
    /// returns `None` (nothing to fetch). The window reader uses
    /// [`Self::data_clusters_for_display`] when a fold can split the window.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the section-index tests call this helper")
    )]
    pub fn data_range_for_display(&self, disp_lo: usize, disp_hi: usize) -> Option<(usize, usize)> {
        if self.data_len == 0 {
            return None;
        }
        let display_len = self.display_len();
        if display_len == 0 || disp_lo >= display_len {
            return None;
        }
        let hi = disp_hi.min(display_len - 1);
        if disp_lo > hi {
            return None;
        }
        let lo = self.first_data_at_or_after(disp_lo)?;
        let hi = self.last_data_at_or_before(hi)?;
        (lo <= hi).then_some((lo, hi))
    }

    /// Contiguous data clusters painted by the display window. A folded
    /// section splits the window into separate clusters (its hidden items are
    /// not painted), so the window reader can fetch each visible cluster
    /// independently instead of one huge raw span.
    pub fn data_clusters_for_display(&self, disp_lo: usize, disp_hi: usize) -> Vec<(usize, usize)> {
        let display_len = self.display_len();
        if display_len == 0 {
            return Vec::new();
        }
        let lo = disp_lo.min(display_len - 1);
        let hi = disp_hi.min(display_len - 1);
        if lo > hi {
            return Vec::new();
        }
        let mut clusters: Vec<(usize, usize)> = Vec::new();
        let mut current: Option<(usize, usize)> = None;
        for display_idx in lo..=hi {
            match self.display_to_slot(display_idx) {
                Some(DisplaySlot::Item(data_idx)) => {
                    push_cluster(&mut clusters, &mut current, data_idx, data_idx);
                }
                Some(DisplaySlot::Header {
                    section, folded, ..
                }) => {
                    if folded {
                        if let Some(cluster) = current.take() {
                            clusters.push(cluster);
                        }
                    } else {
                        // The header itself has no data; following items extend
                        // the cluster only when they are painted in the window.
                        push_cluster(
                            &mut clusters,
                            &mut current,
                            section.data_start,
                            section.data_start,
                        );
                    }
                }
                None => break,
            }
        }
        if let Some(cluster) = current {
            clusters.push(cluster);
        }
        clusters
    }

    /// Scroll target for a display-space cursor. The cursor is already the
    /// painted row, so the target is the cursor itself (clamped).
    pub fn display_scroll_target(&self, cursor: usize) -> usize {
        if self.display_len() == 0 {
            0
        } else {
            cursor.min(self.display_len() - 1)
        }
    }

    /// The sections in painted order.
    pub fn iter(&self) -> impl Iterator<Item = &Section> {
        self.entries.iter().map(|entry| &entry.section)
    }

    pub fn section(&self, section_idx: usize) -> Option<&Section> {
        self.entries.get(section_idx).map(|entry| &entry.section)
    }

    pub fn is_folded(&self, section_idx: usize) -> bool {
        self.entries
            .get(section_idx)
            .is_some_and(|entry| entry.folded)
    }

    /// Whether one section's header may toggle its fold.
    pub fn is_foldable(&self, section_idx: usize) -> bool {
        self.entries
            .get(section_idx)
            .is_some_and(|entry| entry.foldable)
    }

    /// Toggle one section's fold state. Returns true when the index exists and
    /// the section is foldable.
    pub fn toggle_fold(&mut self, section_idx: usize) -> bool {
        if !self.is_foldable(section_idx) {
            return false;
        }
        let Some(entry) = self.entries.get_mut(section_idx) else {
            return false;
        };
        entry.folded = !entry.folded;
        self.recompute_offsets();
        true
    }

    /// Set one section's fold state. Returns true when the state changed.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "fold API used by tests and the optional keybindings"
        )
    )]
    pub fn set_folded(&mut self, section_idx: usize, folded: bool) -> bool {
        if !self.is_foldable(section_idx) {
            return false;
        }
        let Some(entry) = self.entries.get_mut(section_idx) else {
            return false;
        };
        if entry.folded == folded {
            return false;
        }
        entry.folded = folded;
        self.recompute_offsets();
        true
    }

    /// Unfold the section that contains `data_idx`. Returns true when a folded
    /// section was opened; already-unfolded/unsectioned rows are a no-op.
    pub fn unfold_containing_data(&mut self, data_idx: usize) -> bool {
        let Some(section_idx) = self
            .section_for_data(data_idx)
            .map(|(section_idx, _)| section_idx)
        else {
            return false;
        };
        let Some(entry) = self.entries.get_mut(section_idx) else {
            return false;
        };
        if !entry.folded {
            return false;
        }
        entry.folded = false;
        self.recompute_offsets();
        true
    }

    /// Apply a persisted label set (session fold memory). Returns true when a
    /// section's state changed.
    pub fn apply_folded_labels(&mut self, folded: &HashSet<String>) -> bool {
        let mut changed = false;
        for entry in &mut self.entries {
            let wanted = entry.foldable && folded.contains(&entry.section.label);
            if entry.folded != wanted {
                entry.folded = wanted;
                changed = true;
            }
        }
        if changed {
            self.recompute_offsets();
        }
        changed
    }

    pub fn folded_labels(&self) -> HashSet<String> {
        self.entries
            .iter()
            .filter(|entry| entry.folded)
            .map(|entry| entry.section.label.clone())
            .collect()
    }

    /// Display index of the first section with this label.
    pub fn header_display_for_label(&self, label: &str) -> Option<usize> {
        self.entries
            .iter()
            .find(|entry| entry.section.label == label)
            .map(|entry| entry.header_display)
    }

    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "fold API used by tests and the optional keybindings"
        )
    )]
    pub fn section_index_for_label(&self, label: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.section.label == label)
    }

    /// `Played` / `Now Playing` / `Up Next` projection for the queue drawer.
    /// `O(1)` in the queue length: at most three sections are built.
    pub fn queue(len: usize, current: usize) -> Self {
        if len == 0 {
            return Self::default();
        }
        let current = current.min(len - 1);
        let mut sections = Vec::with_capacity(3);
        if current > 0 {
            sections.push(Section {
                label: QUEUE_PLAYED_LABEL.to_string(),
                kind: SectionKind::Queue,
                data_start: 0,
                count: current,
            });
        }
        sections.push(Section {
            label: QUEUE_ACTIVE_LABEL.to_string(),
            kind: SectionKind::Queue,
            data_start: current,
            count: 1,
        });
        if current + 1 < len {
            sections.push(Section {
                label: QUEUE_UP_NEXT_LABEL.to_string(),
                kind: SectionKind::Queue,
                data_start: current + 1,
                count: len - current - 1,
            });
        }
        let mut index = Self::new(len, sections);
        // The active track must always stay visible, so its section is never
        // foldable (the header renders without the disclosure affordance).
        for entry in &mut index.entries {
            if entry.section.label == QUEUE_ACTIVE_LABEL {
                entry.foldable = false;
            }
        }
        index
    }
}

fn push_cluster(
    clusters: &mut Vec<(usize, usize)>,
    current: &mut Option<(usize, usize)>,
    lo: usize,
    hi: usize,
) {
    if lo > hi {
        return;
    }
    match *current {
        Some((start, end)) if lo <= end.saturating_add(1) => {
            *current = Some((start, end.max(hi)));
        }
        Some((start, end)) => {
            clusters.push((start, end));
            *current = Some((lo, hi));
        }
        None => *current = Some((lo, hi)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(label: &str, start: usize, count: usize) -> Section {
        Section {
            label: label.to_string(),
            kind: SectionKind::Letter,
            data_start: start,
            count,
        }
    }

    fn labels(index: &SectionIndex) -> Vec<&str> {
        index.iter().map(|section| section.label.as_str()).collect()
    }

    fn header(section_idx: usize, section: &Section, folded: bool) -> DisplaySlot<'_> {
        DisplaySlot::Header {
            section_idx,
            section,
            folded,
        }
    }

    #[test]
    fn empty_index_is_the_identity() {
        let index = SectionIndex::new(0, Vec::new());
        assert_eq!(index.display_len(), 0);
        assert_eq!(index.data_to_display(0), 0);
        assert_eq!(index.display_to_slot(0), None);
        assert_eq!(index.data_range_for_display(0, 0), None);
        assert_eq!(index.display_scroll_target(0), 0);
        assert_eq!(index.section_count(), 0);
    }

    #[test]
    fn sections_insert_one_header_before_each_group() {
        let index = SectionIndex::new(6, vec![section("A", 0, 2), section("B", 2, 4)]);
        assert_eq!(index.display_len(), 8);
        assert_eq!(index.data_to_display(0), 1);
        assert_eq!(index.data_to_display(1), 2);
        assert_eq!(index.data_to_display(2), 4);
        assert_eq!(index.data_to_display(5), 7);
        assert_eq!(labels(&index), vec!["A", "B"]);
        let a = section("A", 0, 2);
        let b = section("B", 2, 4);
        assert_eq!(
            (0..index.display_len())
                .map(|display| index.display_to_slot(display))
                .collect::<Vec<_>>(),
            vec![
                Some(header(0, &a, false)),
                Some(DisplaySlot::Item(0)),
                Some(DisplaySlot::Item(1)),
                Some(header(1, &b, false)),
                Some(DisplaySlot::Item(2)),
                Some(DisplaySlot::Item(3)),
                Some(DisplaySlot::Item(4)),
                Some(DisplaySlot::Item(5)),
            ]
        );
    }

    #[test]
    fn leading_and_trailing_unsectioned_rows_keep_identity_slots() {
        // 2 leading items, then a 2-row section, then 1 trailing item.
        let index = SectionIndex::new(5, vec![section("A", 2, 2)]);
        assert_eq!(index.display_len(), 6);
        assert_eq!(index.display_to_slot(0), Some(DisplaySlot::Item(0)));
        assert_eq!(index.display_to_slot(1), Some(DisplaySlot::Item(1)));
        let a = section("A", 2, 2);
        assert_eq!(index.display_to_slot(2), Some(header(0, &a, false)));
        assert_eq!(index.display_to_slot(3), Some(DisplaySlot::Item(2)));
        assert_eq!(index.display_to_slot(4), Some(DisplaySlot::Item(3)));
        assert_eq!(index.display_to_slot(5), Some(DisplaySlot::Item(4)));
        assert_eq!(index.data_to_display(0), 0);
        assert_eq!(index.data_to_display(2), 3);
        assert_eq!(index.data_to_display(4), 5);
    }

    #[test]
    fn gaps_between_sections_stay_addressable() {
        // Section A covers 0..2, items 2..5 are unsectioned, then section B.
        let index = SectionIndex::new(7, vec![section("A", 0, 2), section("B", 5, 2)]);
        assert_eq!(index.display_len(), 9);
        for data_idx in 0..7 {
            let display_idx = index.data_to_display(data_idx);
            assert_eq!(
                index.display_to_slot(display_idx),
                Some(DisplaySlot::Item(data_idx)),
                "data {data_idx} -> display {display_idx}"
            );
        }
        assert_eq!(index.display_to_slot(3), Some(DisplaySlot::Item(2)));
        let b = section("B", 5, 2);
        assert_eq!(index.display_to_slot(6), Some(header(1, &b, false)));
    }

    #[test]
    fn malformed_sections_fall_back_to_the_identity() {
        for sections in [
            vec![section("A", 0, 0)],
            vec![section("A", 3, 2), section("B", 3, 1)],
            vec![section("A", 0, 4), section("B", 2, 1)],
            vec![section("A", 5, 5)],
        ] {
            let index = SectionIndex::new(4, sections);
            assert!(index.iter().next().is_none());
            assert_eq!(index.display_len(), 4);
            assert_eq!(index.data_to_display(3), 3);
            assert_eq!(index.display_to_slot(3), Some(DisplaySlot::Item(3)));
        }
    }

    #[test]
    fn folding_hides_items_and_keeps_headers_focusable() {
        let mut index = SectionIndex::new(6, vec![section("A", 0, 2), section("B", 2, 4)]);
        assert!(index.toggle_fold(0));
        assert_eq!(index.display_len(), 6);
        let a = section("A", 0, 2);
        let b = section("B", 2, 4);
        assert_eq!(
            (0..index.display_len())
                .map(|display| index.display_to_slot(display))
                .collect::<Vec<_>>(),
            vec![
                Some(header(0, &a, true)),
                Some(header(1, &b, false)),
                Some(DisplaySlot::Item(2)),
                Some(DisplaySlot::Item(3)),
                Some(DisplaySlot::Item(4)),
                Some(DisplaySlot::Item(5)),
            ]
        );
        // Hidden items map back to their folded header.
        assert_eq!(index.data_to_display(0), 0);
        assert_eq!(index.data_to_display(1), 0);
        assert_eq!(index.data_to_display(2), 2);
        // A window made only of the folded header has no items to fetch.
        assert_eq!(index.data_range_for_display(0, 0), None);
        assert_eq!(index.data_range_for_display(0, 2), Some((2, 2)));
        // Unfold restores the original projection.
        assert!(index.toggle_fold(0));
        assert_eq!(index.display_len(), 8);
        assert_eq!(index.data_to_display(1), 2);
    }

    #[test]
    fn folding_middle_and_last_sections_shifts_later_offsets() {
        let mut index = SectionIndex::new(
            9,
            vec![section("A", 0, 3), section("B", 3, 3), section("C", 6, 3)],
        );
        assert!(index.toggle_fold(1));
        let a = section("A", 0, 3);
        let b = section("B", 3, 3);
        let c = section("C", 6, 3);
        assert_eq!(index.display_len(), 9);
        assert_eq!(
            (0..index.display_len())
                .map(|display| index.display_to_slot(display))
                .collect::<Vec<_>>(),
            vec![
                Some(header(0, &a, false)),
                Some(DisplaySlot::Item(0)),
                Some(DisplaySlot::Item(1)),
                Some(DisplaySlot::Item(2)),
                Some(header(1, &b, true)),
                Some(header(2, &c, false)),
                Some(DisplaySlot::Item(6)),
                Some(DisplaySlot::Item(7)),
                Some(DisplaySlot::Item(8)),
            ]
        );
        assert_eq!(index.data_to_display(4), 4);
        assert_eq!(index.data_to_display(6), 6);
        assert_eq!(index.data_range_for_display(4, 4), None);
        assert_eq!(index.data_range_for_display(4, 6), Some((6, 6)));

        assert!(index.toggle_fold(2));
        assert_eq!(index.display_len(), 6);
        assert_eq!(index.data_range_for_display(0, 5), Some((0, 2)));
    }

    #[test]
    fn folding_every_section_leaves_only_headers() {
        let mut index = SectionIndex::new(
            9,
            vec![section("A", 0, 3), section("B", 3, 3), section("C", 6, 3)],
        );
        for section_idx in 0..3 {
            assert!(index.set_folded(section_idx, true));
        }
        assert_eq!(index.display_len(), 3);
        for display in 0..3 {
            assert!(matches!(
                index.display_to_slot(display),
                Some(DisplaySlot::Header { folded: true, .. })
            ));
        }
        assert_eq!(index.data_range_for_display(0, 2), None);
        for section_idx in 0..3 {
            assert!(index.set_folded(section_idx, false));
        }
        assert_eq!(index.display_len(), 12);
    }

    #[test]
    fn unfold_containing_data_only_opens_the_owning_section() {
        let mut index = SectionIndex::new(6, vec![section("A", 0, 2), section("B", 2, 4)]);
        index.set_folded(0, true);
        index.set_folded(1, true);
        assert!(index.unfold_containing_data(3));
        assert!(!index.is_folded(1));
        assert!(index.is_folded(0));
        assert!(!index.unfold_containing_data(3));
        assert!(!index.unfold_containing_data(99));
        assert!(index.unfold_containing_data(1));
        assert!(!index.is_folded(0) && !index.is_folded(1));
    }

    #[test]
    fn folded_label_round_trip_and_header_lookup() {
        let mut index = SectionIndex::new(6, vec![section("A", 0, 2), section("B", 2, 4)]);
        index.set_folded(1, true);
        let labels = index.folded_labels();
        assert_eq!(labels, HashSet::from(["B".to_string()]));
        assert_eq!(index.header_display_for_label("B"), Some(3));
        assert_eq!(index.header_display_for_label("nope"), None);
        assert_eq!(index.section_index_for_label("B"), Some(1));

        let mut fresh = SectionIndex::new(6, vec![section("A", 0, 2), section("B", 2, 4)]);
        assert!(fresh.apply_folded_labels(&labels));
        assert!(fresh.is_folded(1));
        assert!(!fresh.apply_folded_labels(&labels));
    }

    #[test]
    fn section_display_endpoints_span_an_unfolded_section() {
        let mut index = SectionIndex::new(
            9,
            vec![section("A", 0, 3), section("B", 3, 3), section("C", 6, 3)],
        );
        // hA i0 i1 i2 hB i3 i4 i5 hC i6 i7 i8
        assert_eq!(index.section_display_endpoints(0), Some((1, 3)));
        assert_eq!(index.section_display_endpoints(1), Some((5, 7)));
        assert_eq!(index.section_display_endpoints(2), Some((9, 11)));
        assert_eq!(index.section_display_endpoints(3), None);
        assert_eq!(SectionIndex::default().section_display_endpoints(0), None);

        // A still-folded section paints only its header, so callers must
        // unfold before selecting the span; the two endpoints then collapse.
        index.set_folded(1, true);
        assert_eq!(index.section_display_endpoints(1), Some((4, 4)));
        index.set_folded(1, false);
        assert_eq!(index.section_display_endpoints(1), Some((5, 7)));
    }

    #[test]
    fn section_display_endpoints_skip_leading_and_folded_offsets() {
        // Rows 0..2 are folded away, rows 2..4 lead A, then A itself.
        let mut index = SectionIndex::new(7, vec![section("Z", 0, 2), section("A", 4, 3)]);
        index.set_folded(0, true);
        // hZ i2 i3 hA i4 i5 i6: A's items paint directly after its header.
        assert_eq!(index.section_display_endpoints(1), Some((4, 6)));
    }

    #[test]
    fn data_range_skips_folded_endpoints_and_spans_visible_items() {
        let mut index = SectionIndex::new(
            9,
            vec![section("A", 0, 3), section("B", 3, 3), section("C", 6, 3)],
        );
        index.set_folded(1, true);
        // A window from the folded B header to C's first item.
        assert_eq!(index.data_range_for_display(4, 6), Some((6, 6)));
        // A window ending on a folded header returns the last visible item.
        assert_eq!(index.data_range_for_display(0, 4), Some((0, 2)));
        // A window entirely past the end.
        assert_eq!(index.data_range_for_display(99, 99), None);
    }

    #[test]
    fn display_clusters_split_at_a_folded_section() {
        let mut index = SectionIndex::new(
            9,
            vec![section("A", 0, 3), section("B", 3, 3), section("C", 6, 3)],
        );
        index.set_folded(1, true);
        // hA0 i0=1 i1=2 i2=3 hB4 hC5 i6=6 i7=7 i8=8
        assert_eq!(index.data_clusters_for_display(0, 8), vec![(0, 2), (6, 8)]);
        // A window that only paints the folded header has no data to fetch.
        assert!(index.data_clusters_for_display(4, 4).is_empty());
        // An unfolded header alone contributes only its first item, not the
        // whole section (the window may end on the header).
        assert_eq!(index.data_clusters_for_display(5, 5), vec![(6, 6)]);
        assert_eq!(index.data_clusters_for_display(5, 6), vec![(6, 6)]);
    }

    #[test]
    fn scroll_target_is_the_display_cursor() {
        let index = SectionIndex::new(4, vec![section("A", 0, 4)]);
        assert_eq!(index.display_scroll_target(0), 0);
        assert_eq!(index.display_scroll_target(2), 2);
        assert_eq!(index.display_scroll_target(99), 4);
        assert_eq!(SectionIndex::default().display_scroll_target(9), 0);
    }

    #[test]
    fn queue_sections_cover_head_middle_and_tail() {
        assert!(SectionIndex::queue(0, 0).iter().next().is_none());

        let head = SectionIndex::queue(3, 0);
        assert_eq!(labels(&head), vec!["Now Playing", "Up Next"]);
        assert_eq!(head.display_len(), 5);

        let middle = SectionIndex::queue(5, 2);
        assert_eq!(labels(&middle), vec!["Played", "Now Playing", "Up Next"]);
        assert_eq!(middle.iter().map(|section| section.count).sum::<usize>(), 5);
        assert_eq!(middle.display_len(), 8);

        let tail = SectionIndex::queue(3, 2);
        assert_eq!(labels(&tail), vec!["Played", "Now Playing"]);
        assert_eq!(tail.iter().map(|section| section.count).sum::<usize>(), 3);

        // Out-of-range current values clamp to the last row.
        let clamped = SectionIndex::queue(2, 99);
        assert_eq!(labels(&clamped), vec!["Played", "Now Playing"]);
    }

    #[test]
    fn display_slots_round_trip_every_data_row() {
        let index = SectionIndex::new(
            9,
            vec![section("A", 0, 3), section("B", 3, 3), section("C", 6, 3)],
        );
        for data_idx in 0..9 {
            let display_idx = index.data_to_display(data_idx);
            assert_eq!(
                index.display_to_slot(display_idx),
                Some(DisplaySlot::Item(data_idx))
            );
        }
        assert_eq!(index.display_to_slot(index.display_len()), None);
    }

    /// Brute-force the painted item count of a display range through
    /// `display_to_slot`, so the O(log G) prefix helper is pinned to it.
    fn brute_items_in_range(index: &SectionIndex, lo: usize, hi: usize) -> usize {
        (lo..=hi)
            .filter(|display| matches!(index.display_to_slot(*display), Some(DisplaySlot::Item(_))))
            .count()
    }

    #[test]
    fn items_in_display_range_matches_the_slots() {
        let mut index = SectionIndex::new(
            10,
            vec![section("A", 0, 2), section("B", 4, 3), section("C", 7, 3)],
        );
        for folded in [vec![], vec!["B"], vec!["A", "C"], vec!["A", "B", "C"]] {
            let mut labels = HashSet::new();
            labels.extend(folded.into_iter().map(str::to_string));
            index.apply_folded_labels(&labels);
            let display_len = index.display_len();
            assert_eq!(
                index.items_in_display_range(0, display_len.saturating_sub(1)),
                10 - index.total_hidden,
                "the full range counts every painted item"
            );
            for lo in 0..display_len {
                for hi in lo..display_len {
                    assert_eq!(
                        index.items_in_display_range(lo, hi),
                        brute_items_in_range(&index, lo, hi),
                        "range {lo}..={hi} with folds {labels:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn section_for_data_resolves_interior_rows_and_boundaries() {
        let index = SectionIndex::new(6, vec![section("A", 0, 2), section("B", 2, 4)]);
        let a = section("A", 0, 2);
        let b = section("B", 2, 4);
        // First section starts at data 0, so its first row is also a boundary.
        assert_eq!(index.section_for_data(0), Some((0, &a)));
        assert_eq!(index.section_for_data(1), Some((0, &a)));
        assert_eq!(index.section_for_data(2), Some((1, &b)));
        assert_eq!(index.section_for_data(5), Some((1, &b)));
    }

    #[test]
    fn section_for_data_returns_none_for_gaps_and_out_of_bounds() {
        // Leading rows 0..2, section A 2..4, gap at 4, section B 5..7.
        let mut index = SectionIndex::new(7, vec![section("A", 2, 2), section("B", 5, 2)]);
        let a = section("A", 2, 2);
        let b = section("B", 5, 2);
        assert_eq!(index.section_for_data(0), None);
        assert_eq!(index.section_for_data(1), None);
        assert_eq!(index.section_for_data(2), Some((0, &a)));
        assert_eq!(index.section_for_data(3), Some((0, &a)));
        assert_eq!(index.section_for_data(4), None);
        assert_eq!(index.section_for_data(5), Some((1, &b)));
        assert_eq!(index.section_for_data(6), Some((1, &b)));
        // Past the data end, even at usize::MAX.
        assert_eq!(index.section_for_data(7), None);
        assert_eq!(index.section_for_data(usize::MAX), None);
        // Folded sections still own their hidden rows.
        assert!(index.toggle_fold(1));
        assert_eq!(index.section_for_data(6), Some((1, &b)));

        // No sections and no rows are the identity projection.
        assert_eq!(SectionIndex::new(6, Vec::new()).section_for_data(3), None);
        assert_eq!(SectionIndex::default().section_for_data(0), None);
    }

    #[test]
    fn the_queue_active_track_is_not_foldable() {
        let mut index = SectionIndex::queue(4, 1);
        assert_eq!(labels(&index), vec!["Played", "Now Playing", "Up Next"]);
        assert!(index.is_foldable(0));
        assert!(
            !index.is_foldable(1),
            "the active track section is protected"
        );
        assert!(index.is_foldable(2));
        assert!(
            !index.toggle_fold(1),
            "toggling the active section is refused"
        );
        assert!(!index.set_folded(1, true));
        assert!(!index.apply_folded_labels(&HashSet::from(["Now Playing".to_string()])));
        // The labels simply do not exist on the active section: nothing folded.
        assert_eq!(index.folded_labels(), HashSet::new());
        assert!(index.toggle_fold(2));
        assert_eq!(
            index.folded_labels(),
            HashSet::from(["Up Next".to_string()])
        );
        // The per-section toggle can fold the neighbours but never the
        // active track.
        assert!(!index.is_folded(1));
        assert!(index.is_folded(2), "Up Next was folded above");
        assert!(index.set_folded(0, true), "Played can fold");
        assert!(!index.set_folded(1, true), "Now Playing never folds");
        assert!(index.set_folded(0, false));
        assert!(index.set_folded(2, false));
        assert_eq!(index.folded_labels(), HashSet::new());
    }
}
