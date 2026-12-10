// Musika — a keyboard-driven music player.
// Copyright (C) 2026 rPlakama <rPlakama@proton.me>
//
// This program is free software; you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation; either version 2 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program; if not, see <https://www.gnu.org/licenses/>.

//! Shared SQL normalizations and bucket math for library section headers
//! (GeneralMarkings).
//!
//! The library lists paint focusable, foldable headers above contiguous groups
//! of rows. A header is only correct when the `ORDER BY` sorts by exactly the
//! bucket the `GROUP BY` counts, so both sides are built from the fragments
//! here ([`alpha_rank`], [`year_expr`], [`recent_expr`], [`tier_expr`]), and
//! the grouped counts are merged through [`SectionBucket`], whose derived
//! ordering is the section order every surface paints.

use std::cmp::Reverse;

use crate::model::{Section, SectionKind};

/// The `#` bucket's label: every initial that is not an ASCII letter
/// (digits, punctuation, non-ASCII initials) shares it.
const HASH: &str = "#";

/// Unknown-value labels; the caller passes the column-appropriate letter one
/// to [`sections_from_buckets`].
pub(crate) const UNKNOWN_ARTIST: &str = "Unknown Artist";
pub(crate) const UNKNOWN_ALBUM: &str = "Unknown Album";
pub(crate) const UNKNOWN_TITLE: &str = "Unknown Title";
pub(crate) const UNKNOWN_PLAYLIST: &str = "Unknown Playlist";

/// The unknown-value labels of the non-letter buckets.
const UNKNOWN_YEAR: &str = "Unknown Year";
const UNKNOWN_DATE: &str = "Unknown Date";

/// English month names for the `Recent` date headers (`YYYY-MM` -> `Month YYYY`).
const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Tier labels, `0` = `20+`. The en dash matches the plan's copy.
const TIER_LABELS: [&str; 5] = [
    "20+ Albums",
    "10–19 Albums",
    "5–9 Albums",
    "2–4 Albums",
    "1 Album",
];

/// SQL rank prefix for every alphabetical `ORDER BY`: `0` for a non-empty
/// initial that is not `A..Z` (the `#` bucket), `1` for an ASCII letter and
/// `2` for an empty/NULL value (the `Unknown` bucket).
///
/// SQLite's `upper()` folds ASCII only, so non-ASCII initials (`É`, `Ö`)
/// stay in `#`, matching [`letter_bucket`].
pub(crate) fn alpha_rank(column: &str) -> String {
    format!(
        "CASE WHEN {column} IS NULL OR ltrim({column}) = '' THEN 2 \
         WHEN upper(substr(ltrim({column}), 1, 1)) BETWEEN 'A' AND 'Z' THEN 1 \
         ELSE 0 END"
    )
}

/// SQL bucket key for every alphabetical `GROUP BY`: the upper-cased first
/// ASCII letter, or `''` for every non-letter initial (the `#` bucket, whose
/// [`alpha_rank`] separates it from the empty/NULL `Unknown` bucket).
pub(crate) fn letter_key(column: &str) -> String {
    format!(
        "CASE WHEN upper(substr(ltrim({column}), 1, 1)) BETWEEN 'A' AND 'Z' \
         THEN upper(substr(ltrim({column}), 1, 1)) ELSE '' END"
    )
}

/// SQL `ORDER BY` key and alphabetical tie-breaker: the value with leading
/// spaces trimmed, compared case-insensitively. Ranks keep `#`, `A..Z` and
/// `Unknown` contiguous; this orders the rows inside each bucket.
pub(crate) fn nocase_ltrim(column: &str) -> String {
    format!("ltrim(COALESCE({column}, '')) COLLATE NOCASE")
}

/// SQL year normalization shared by the `Year` `ORDER BY` and `GROUP BY`:
/// `NULL` and non-positive years both become `NULL`, so they merge into
/// `Unknown Year` instead of splitting it.
pub(crate) fn year_expr(column: &str) -> String {
    format!("CASE WHEN {column} IS NULL OR {column} <= 0 THEN NULL ELSE {column} END")
}

/// Effective disc for ordering/grouping: an untagged or non-positive disc
/// number belongs to Disc 1, exactly like the album page headers.
pub(crate) fn effective_disc(disc: Option<i32>) -> i32 {
    disc.filter(|disc| *disc > 0).unwrap_or(1)
}

/// SQL twin of [`effective_disc`] for one column/expression.
pub(crate) fn effective_disc_sql(column: &str) -> String {
    format!("CASE WHEN {column} IS NULL OR {column} <= 0 THEN 1 ELSE {column} END")
}

/// SQL `Recent` normalization: `NULL` for a missing/unparsable `created`
/// timestamp, else the trimmed value. `''`, malformed timestamps and `NULL`
/// therefore merge into `Unknown Date` in both `ORDER BY` and `GROUP BY`.
pub(crate) fn recent_expr(column: &str) -> String {
    let trimmed = format!("trim({column})");
    format!("CASE WHEN strftime('%Y-%m', {trimmed}) IS NULL THEN NULL ELSE {trimmed} END")
}

/// The `YYYY-MM` month of [`recent_expr`] (`NULL` for unknown dates), the
/// `Recent` `GROUP BY` key. Months sort descending with `NULL` last.
pub(crate) fn recent_month_expr(column: &str) -> String {
    format!("strftime('%Y-%m', {})", recent_expr(column))
}

/// SQL album-count tier: `0` for `20+` down to `4` for `1 Album`, clamping
/// missing/non-positive counts into the `1 Album` bucket so
/// `sum(section.count) == total` holds even for a stale `album_count`.
pub(crate) fn tier_expr(column: &str) -> String {
    let count = format!("COALESCE({column}, 0)");
    format!(
        "CASE WHEN {count} >= 20 THEN 0 WHEN {count} >= 10 THEN 1 \
         WHEN {count} >= 5 THEN 2 WHEN {count} >= 2 THEN 3 ELSE 4 END"
    )
}

/// The tier of an album count, the in-memory twin of [`tier_expr`].
pub(crate) fn tier(count: i64) -> u8 {
    if count >= 20 {
        0
    } else if count >= 10 {
        1
    } else if count >= 5 {
        2
    } else if count >= 2 {
        3
    } else {
        4
    }
}

/// The painted label of an album-count tier.
pub(crate) fn tier_label(tier: u8) -> &'static str {
    match tier {
        0 => TIER_LABELS[0],
        1 => TIER_LABELS[1],
        2 => TIER_LABELS[2],
        3 => TIER_LABELS[3],
        _ => TIER_LABELS[4],
    }
}

/// `YYYY-MM` (the `strftime('%Y-%m', …)` group key) as `December 2026`.
/// Falls back to the raw key if it ever is not a month.
pub(crate) fn month_label(month: &str) -> String {
    let fallback = || month.to_string();
    let Some((year, number)) = month.split_once('-') else {
        return fallback();
    };
    let Ok(number) = number.parse::<u32>() else {
        return fallback();
    };
    let Some(index) = number.checked_sub(1) else {
        return fallback();
    };
    match MONTH_NAMES.get(index as usize) {
        Some(name) => format!("{name} {year}"),
        None => fallback(),
    }
}

/// The in-memory twin of [`nocase_ltrim`] for sorting rows in RAM: leading
/// spaces trimmed and ASCII case folded, matching SQLite's `NOCASE`
/// collation for ASCII names.
pub(crate) fn nocase_ltrim_key(value: &str) -> String {
    value.trim_start_matches(' ').to_ascii_lowercase()
}

/// The in-memory twin of the alphabetical `GROUP BY`
/// ([`alpha_rank`] + [`letter_key`]) for grouping rows already in hand (the
/// playlist list). Leading spaces are trimmed and only ASCII letters count as
/// initials, exactly like the SQL.
pub(crate) fn letter_bucket(name: &str) -> SectionBucket {
    let trimmed = name.trim_start_matches(' ');
    let Some(first) = trimmed.chars().next() else {
        return SectionBucket::Letter {
            rank: 2,
            key: String::new(),
        };
    };
    if first.is_ascii_alphabetic() {
        SectionBucket::Letter {
            rank: 1,
            key: first.to_ascii_uppercase().to_string(),
        }
    } else {
        SectionBucket::Letter {
            rank: 0,
            key: String::new(),
        }
    }
}

/// The ordering key of one section, so `BTreeMap<SectionBucket, usize>`
/// sorts sections exactly like the SQL `ORDER BY`: `#` before `A..Z` before
/// `Unknown`, years and months descending with the unknown bucket last, and
/// album tiers ascending (`20+` first).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SectionBucket {
    /// An alphabetical bucket: `rank` is [`alpha_rank`]'s value, `key` the
    /// [`letter_key`] (empty for `#` and the unknown bucket).
    Letter {
        rank: u8,
        key: String,
    },
    /// A year, newest first (`Reverse` keeps the derived ordering descending).
    Year(Reverse<i64>),
    YearUnknown,
    /// A `YYYY-MM` month, newest first.
    Month(Reverse<String>),
    MonthUnknown,
    /// An album-count tier, `0` = `20+ Albums`.
    Tier(u8),
}

impl SectionBucket {
    /// The wire kind the header row paints.
    fn kind(&self) -> SectionKind {
        match self {
            Self::Letter { .. } => SectionKind::Letter,
            Self::Year(_) | Self::YearUnknown => SectionKind::Year,
            Self::Month(_) | Self::MonthUnknown => SectionKind::Date,
            Self::Tier(_) => SectionKind::Count,
        }
    }

    /// The header label. `letter_unknown` is the column-appropriate label
    /// (`Unknown Artist`, `Unknown Album`, …) used by the empty/NULL letter
    /// bucket.
    fn label(&self, letter_unknown: &str) -> String {
        match self {
            Self::Letter { rank, key } => match rank {
                0 => HASH.to_string(),
                1 => key.clone(),
                _ => letter_unknown.to_string(),
            },
            Self::Year(year) => year.0.to_string(),
            Self::YearUnknown => UNKNOWN_YEAR.to_string(),
            Self::Month(month) => month_label(&month.0),
            Self::MonthUnknown => UNKNOWN_DATE.to_string(),
            Self::Tier(tier) => tier_label(*tier).to_string(),
        }
    }
}

/// How one list column turns into section buckets. The projection is the two
/// TEXT expressions a grouped read selects (the second is empty for non-letter
/// groupings), so one decode path serves every kind.
#[derive(Debug, Clone, Copy)]
pub(crate) enum SectionGrouping {
    /// `#` / `A..Z` / `Unknown` over a name column.
    Letter {
        column: &'static str,
        unknown: &'static str,
    },
    /// `2026` … / `Unknown Year` over a year column.
    Year { column: &'static str },
    /// `December 2026` … / `Unknown Date` over a `created` column.
    Recent { column: &'static str },
    /// `20+ Albums` … / `1 Album` over an album-count column.
    Tier { column: &'static str },
}

impl SectionGrouping {
    /// The `SELECT`/`GROUP BY` key expressions, in select order.
    pub(crate) fn projection(self) -> String {
        match self {
            Self::Letter { column, .. } => {
                format!(
                    "CAST({} AS TEXT), {}",
                    alpha_rank(column),
                    letter_key(column)
                )
            }
            Self::Year { column } => format!("CAST({} AS TEXT), ''", year_expr(column)),
            Self::Recent { column } => format!("{}, ''", recent_month_expr(column)),
            Self::Tier { column } => format!("CAST({} AS TEXT), ''", tier_expr(column)),
        }
    }

    /// Merge the grouping's two group keys into its [`SectionBucket`].
    pub(crate) fn bucket(self, key: Option<&str>, letter: &str) -> SectionBucket {
        match self {
            Self::Letter { .. } => SectionBucket::Letter {
                rank: key.and_then(|value| value.parse::<u8>().ok()).unwrap_or(2),
                key: letter.to_string(),
            },
            Self::Year { .. } => key
                .and_then(|value| value.parse::<i64>().ok())
                .map_or(SectionBucket::YearUnknown, |year| {
                    SectionBucket::Year(Reverse(year))
                }),
            Self::Recent { .. } => key.map_or(SectionBucket::MonthUnknown, |month| {
                SectionBucket::Month(Reverse(month.to_string()))
            }),
            Self::Tier { .. } => {
                SectionBucket::Tier(key.and_then(|value| value.parse::<u8>().ok()).unwrap_or(4))
            }
        }
    }

    /// The label [`sections_from_buckets`] paints for the empty/NULL letter
    /// bucket (`''` for groupings that never build one).
    pub(crate) fn letter_unknown(self) -> &'static str {
        match self {
            Self::Letter { unknown, .. } => unknown,
            Self::Year { .. } | Self::Recent { .. } | Self::Tier { .. } => "",
        }
    }
}

/// Turn per-bucket row counts, already in [`SectionBucket`] order, into
/// contiguous sections: each section starts where the previous one ended and
/// `sum(count) == total`. Zero-count buckets (from partially merged chunk
/// reads) are skipped.
pub(crate) fn sections_from_buckets(
    buckets: impl IntoIterator<Item = (SectionBucket, usize)>,
    letter_unknown: &str,
) -> Vec<Section> {
    let mut sections = Vec::new();
    let mut data_start = 0usize;
    for (bucket, count) in buckets {
        if count == 0 {
            continue;
        }
        sections.push(Section {
            label: bucket.label(letter_unknown),
            kind: bucket.kind(),
            data_start,
            count,
        });
        data_start += count;
    }
    sections
}
