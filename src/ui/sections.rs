//! Shared section projection for every list surface.
//!
//! A list can paint non-selectable headers between groups of data rows. The
//! projection is kept as a compact span table (`G` sections, not one entry per
//! row) so a virtualized library with 100k rows never materializes a display
//! vector. `data_idx` remains the only cursor/selection/playback coordinate;
//! `display_idx` only ever names a painted row (header or item).

use crate::model::{Section, SectionKind};

/// One section together with the display index of its header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedSection {
    pub section: Section,
    pub header_display: usize,
}

/// One painted row of a sectioned list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplaySlot<'a> {
    /// A non-selectable section header.
    Header(&'a Section),
    /// A real data row, by its data index.
    Item(usize),
}

/// Compact `O(G)` projection from data indices to painted display rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SectionIndex {
    data_len: usize,
    entries: Vec<IndexedSection>,
}

impl SectionIndex {
    /// Build a projection from a section list. Malformed/stale lists (a zero
    /// count, non-increasing starts, or a span past `data_len`) fall back to
    /// no sections at all: the surface then paints the data rows one-to-one
    /// instead of showing headers that disagree with the rows.
    pub fn new(data_len: usize, sections: Vec<Section>) -> Self {
        if sections.is_empty() {
            return Self {
                data_len,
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
                entries: Vec::new(),
            };
        }
        let entries = sections
            .into_iter()
            .enumerate()
            .map(|(index, section)| IndexedSection {
                header_display: section.data_start + index,
                section,
            })
            .collect();
        Self { data_len, entries }
    }

    pub fn data_len(&self) -> usize {
        self.data_len
    }

    /// Number of rows `uniform_list` paints (items plus headers).
    pub fn display_len(&self) -> usize {
        self.data_len + self.entries.len()
    }

    /// Data index → display index.
    pub fn data_to_display(&self, data_idx: usize) -> usize {
        data_idx
            + self
                .entries
                .partition_point(|entry| entry.section.data_start <= data_idx)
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
            Some(DisplaySlot::Header(&entry.section))
        } else {
            Some(DisplaySlot::Item(display_idx - p))
        }
    }

    /// Data range covered by the painted display window `disp_lo..=disp_hi`.
    /// Header-only windows return `None` when they have no item before them.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by the library windowing segment")
    )]
    pub fn data_range_for_display(&self, disp_lo: usize, disp_hi: usize) -> Option<(usize, usize)> {
        if self.data_len == 0 {
            return None;
        }
        let lo = match self.display_to_slot(disp_lo)? {
            DisplaySlot::Header(section) => section.data_start,
            DisplaySlot::Item(data_idx) => data_idx,
        };
        let hi = match self.display_to_slot(disp_hi.min(self.display_len() - 1))? {
            DisplaySlot::Header(section) => section.data_start.checked_sub(1)?,
            DisplaySlot::Item(data_idx) => data_idx,
        };
        let lo = lo.min(self.data_len - 1);
        let hi = hi.min(self.data_len - 1);
        (lo <= hi).then_some((lo, hi))
    }

    /// Scroll target for a data cursor. At the head of a sectioned list the
    /// leading header is kept visible instead of centering the first item
    /// below it.
    pub fn display_scroll_target(&self, cursor: usize) -> usize {
        if cursor == 0
            && let Some(DisplaySlot::Header(_)) = self.display_to_slot(0)
        {
            return 0;
        }
        self.data_to_display(cursor)
    }

    /// The sections in painted order.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by the library and queue segments")
    )]
    pub fn iter(&self) -> impl Iterator<Item = &Section> {
        self.entries.iter().map(|entry| &entry.section)
    }

    /// `Played` / `Now Playing` / `Up Next` projection for the queue drawer.
    /// `O(1)` in the queue length: at most three sections are built.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "consumed by the queue drawer segment")
    )]
    pub fn queue(len: usize, current: usize) -> Self {
        if len == 0 {
            return Self::default();
        }
        let current = current.min(len - 1);
        let mut sections = Vec::with_capacity(3);
        if current > 0 {
            sections.push(Section {
                label: "Played".to_string(),
                kind: SectionKind::Queue,
                data_start: 0,
                count: current,
            });
        }
        sections.push(Section {
            label: "Now Playing".to_string(),
            kind: SectionKind::Queue,
            data_start: current,
            count: 1,
        });
        if current + 1 < len {
            sections.push(Section {
                label: "Up Next".to_string(),
                kind: SectionKind::Queue,
                data_start: current + 1,
                count: len - current - 1,
            });
        }
        Self::new(len, sections)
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

    #[test]
    fn empty_index_is_the_identity() {
        let index = SectionIndex::new(0, Vec::new());
        assert_eq!(index.display_len(), 0);
        assert_eq!(index.data_to_display(0), 0);
        assert_eq!(index.display_to_slot(0), None);
        assert_eq!(index.data_range_for_display(0, 0), None);
        assert_eq!(index.display_scroll_target(0), 0);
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
        assert_eq!(
            (0..index.display_len())
                .map(|display| index.display_to_slot(display))
                .collect::<Vec<_>>(),
            vec![
                Some(DisplaySlot::Header(&section("A", 0, 2))),
                Some(DisplaySlot::Item(0)),
                Some(DisplaySlot::Item(1)),
                Some(DisplaySlot::Header(&section("B", 2, 4))),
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
        assert_eq!(
            index.display_to_slot(2),
            Some(DisplaySlot::Header(&section("A", 2, 2)))
        );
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
        assert_eq!(
            index.display_to_slot(6),
            Some(DisplaySlot::Header(&section("B", 5, 2)))
        );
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
    fn data_range_for_display_maps_headers_and_items() {
        let index = SectionIndex::new(6, vec![section("A", 0, 2), section("B", 2, 4)]);
        assert_eq!(index.data_range_for_display(0, 0), None);
        assert_eq!(index.data_range_for_display(0, 2), Some((0, 1)));
        assert_eq!(index.data_range_for_display(3, 5), Some((2, 3)));
        // A window ending on a header stops at the item before it.
        assert_eq!(index.data_range_for_display(2, 3), Some((1, 1)));
        assert_eq!(index.data_range_for_display(3, 3), None);
        assert_eq!(index.data_range_for_display(99, 99), None);
    }

    #[test]
    fn scroll_target_keeps_a_leading_header_visible() {
        let index = SectionIndex::new(4, vec![section("A", 0, 4)]);
        assert_eq!(index.display_scroll_target(0), 0);
        assert_eq!(index.display_scroll_target(1), 2);
        // No leading header: the cursor row itself is the target.
        let index = SectionIndex::new(4, Vec::new());
        assert_eq!(index.display_scroll_target(0), 0);
        assert_eq!(index.display_scroll_target(3), 3);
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
}
