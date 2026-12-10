//! GeneralMarkings Segment 2: section SQL/bucket normalization for every
//! library scope × order.
//!
//! The fixture is deliberately hostile: `#` initials, case-mixed letters,
//! non-ASCII initials, empty/NULL artist/album/title/name, NULL/0/valid years,
//! valid/empty/malformed `created` months, stale `album_count` values and a
//! downloaded subset. Each matrix row then asserts the painted sections, their
//! contiguity and — by mapping every window row id back to its expected label
//! — that the header boundaries cover exactly the rows `window()` returns.

use super::common::*;
use crate::model::Section;
use crate::rows::SurfaceSections;

/// One row of the scope × order matrix: the painted `(label, count)` sections.
struct SurfaceCase {
    surface: &'static str,
    order: &'static str,
    offline: bool,
    expected: &'static [(&'static str, usize)],
}

const CASES: &[SurfaceCase] = &[
    // Albums, online.
    SurfaceCase {
        surface: "albums",
        order: "Artist",
        offline: false,
        expected: &[("#", 3), ("A", 3), ("Z", 1), ("Unknown Artist", 3)],
    },
    SurfaceCase {
        surface: "albums",
        order: "Name",
        offline: false,
        expected: &[
            ("#", 2),
            ("A", 2),
            ("B", 1),
            ("C", 1),
            ("F", 1),
            ("N", 1),
            ("Z", 1),
            ("Unknown Album", 1),
        ],
    },
    SurfaceCase {
        surface: "albums",
        order: "Year",
        offline: false,
        expected: &[("2026", 4), ("2024", 2), ("Unknown Year", 4)],
    },
    SurfaceCase {
        surface: "albums",
        order: "Recent",
        offline: false,
        expected: &[
            ("December 2026", 2),
            ("January 2026", 1),
            ("December 2025", 1),
            ("June 2024", 1),
            ("Unknown Date", 5),
        ],
    },
    SurfaceCase {
        surface: "albums",
        order: "Downloaded",
        offline: false,
        expected: &[("#", 2), ("A", 3), ("Z", 1), ("Unknown Artist", 1)],
    },
    // Albums, offline (the same downloaded album ids, every order).
    SurfaceCase {
        surface: "albums",
        order: "Artist",
        offline: true,
        expected: &[("#", 2), ("A", 3), ("Z", 1), ("Unknown Artist", 1)],
    },
    SurfaceCase {
        surface: "albums",
        order: "Name",
        offline: true,
        expected: &[
            ("#", 2),
            ("A", 1),
            ("B", 1),
            ("C", 1),
            ("Z", 1),
            ("Unknown Album", 1),
        ],
    },
    SurfaceCase {
        surface: "albums",
        order: "Year",
        offline: true,
        expected: &[("2026", 3), ("2024", 2), ("Unknown Year", 2)],
    },
    SurfaceCase {
        surface: "albums",
        order: "Recent",
        offline: true,
        expected: &[
            ("December 2026", 2),
            ("January 2026", 1),
            ("June 2024", 1),
            ("Unknown Date", 3),
        ],
    },
    // Songs, online.
    SurfaceCase {
        surface: "songs",
        order: "Artist",
        offline: false,
        expected: &[("#", 3), ("A", 4), ("Z", 1), ("Unknown Artist", 3)],
    },
    SurfaceCase {
        surface: "songs",
        order: "Name",
        offline: false,
        expected: &[
            ("#", 2),
            ("A", 3),
            ("B", 1),
            ("C", 1),
            ("F", 1),
            ("N", 1),
            ("Z", 1),
            ("Unknown Title", 1),
        ],
    },
    SurfaceCase {
        surface: "songs",
        order: "Year",
        offline: false,
        expected: &[("2026", 5), ("2024", 2), ("Unknown Year", 4)],
    },
    SurfaceCase {
        surface: "songs",
        order: "Recent",
        offline: false,
        expected: &[
            ("December 2026", 3),
            ("January 2026", 1),
            ("December 2025", 1),
            ("June 2024", 1),
            ("Unknown Date", 5),
        ],
    },
    SurfaceCase {
        surface: "songs",
        order: "Downloaded",
        offline: false,
        expected: &[("#", 2), ("A", 3), ("Z", 1), ("Unknown Artist", 1)],
    },
    // Songs, offline.
    SurfaceCase {
        surface: "songs",
        order: "Artist",
        offline: true,
        expected: &[("#", 2), ("A", 3), ("Z", 1), ("Unknown Artist", 1)],
    },
    SurfaceCase {
        surface: "songs",
        order: "Name",
        offline: true,
        expected: &[("#", 2), ("A", 2), ("C", 1), ("Z", 1), ("Unknown Title", 1)],
    },
    SurfaceCase {
        surface: "songs",
        order: "Year",
        offline: true,
        expected: &[("2026", 3), ("2024", 2), ("Unknown Year", 2)],
    },
    SurfaceCase {
        surface: "songs",
        order: "Recent",
        offline: true,
        expected: &[
            ("December 2026", 2),
            ("January 2026", 1),
            ("June 2024", 1),
            ("Unknown Date", 3),
        ],
    },
    // Artists, online.
    SurfaceCase {
        surface: "artists",
        order: "Name",
        offline: false,
        expected: &[
            ("#", 2),
            ("A", 1),
            ("B", 1),
            ("C", 1),
            ("D", 1),
            ("E", 1),
            ("F", 1),
            ("Unknown Artist", 1),
        ],
    },
    SurfaceCase {
        surface: "artists",
        order: "Albums",
        offline: false,
        expected: &[
            ("20+ Albums", 1),
            ("10–19 Albums", 2),
            ("5–9 Albums", 1),
            ("2–4 Albums", 2),
            ("1 Album", 3),
        ],
    },
    SurfaceCase {
        surface: "artists",
        order: "Downloaded",
        offline: false,
        expected: &[("#", 1), ("A", 1), ("B", 1), ("C", 1), ("E", 1), ("F", 1)],
    },
    // Artists, offline. `Albums` now counts downloaded albums, not
    // `album_count` (a1 is "20+" online but one downloaded album; a2 is "10–19"
    // online but two downloaded albums; a4 is "2–4" online but has no download).
    SurfaceCase {
        surface: "artists",
        order: "Name",
        offline: true,
        expected: &[("#", 1), ("A", 1), ("B", 1), ("C", 1), ("E", 1), ("F", 1)],
    },
    SurfaceCase {
        surface: "artists",
        order: "Albums",
        offline: true,
        expected: &[("2–4 Albums", 1), ("1 Album", 5)],
    },
];

/// The expected section label of one fixture album, for `order`. Filtering
/// never changes a row's bucket, so online and offline share this table.
fn album_label(order: &str, id: &str) -> &'static str {
    match order {
        "Artist" | "Downloaded" => match id {
            "al1" | "al2" | "al10" => "A",
            "al3" | "al6" | "al8" => "#",
            "al7" => "Z",
            "al4" | "al5" | "al9" => "Unknown Artist",
            other => panic!("no album Artist label for {other}"),
        },
        "Name" => match id {
            "al1" | "al9" => "A",
            "al2" => "B",
            "al10" => "C",
            "al8" => "F",
            "al4" => "N",
            "al7" => "Z",
            "al3" | "al6" => "#",
            "al5" => "Unknown Album",
            other => panic!("no album Name label for {other}"),
        },
        "Year" => match id {
            "al1" | "al5" | "al8" | "al10" => "2026",
            "al2" | "al6" => "2024",
            "al3" | "al4" | "al7" | "al9" => "Unknown Year",
            other => panic!("no album Year label for {other}"),
        },
        "Recent" => match id {
            "al1" | "al10" => "December 2026",
            "al6" => "January 2026",
            "al8" => "December 2025",
            "al2" => "June 2024",
            "al3" | "al4" | "al5" | "al7" | "al9" => "Unknown Date",
            other => panic!("no album Recent label for {other}"),
        },
        other => panic!("no album order {other}"),
    }
}

/// The expected section label of one fixture song, for `order`.
fn song_label(order: &str, id: &str) -> &'static str {
    match order {
        "Artist" | "Downloaded" => match id {
            "s1" | "s2" | "s10" | "s11" => "A",
            "s3" | "s6" | "s8" => "#",
            "s7" => "Z",
            "s4" | "s5" | "s9" => "Unknown Artist",
            other => panic!("no song Artist label for {other}"),
        },
        "Name" => match id {
            "s1" | "s2" | "s10" => "A",
            "s9" => "B",
            "s11" => "C",
            "s8" => "F",
            "s4" => "N",
            "s7" => "Z",
            "s3" | "s6" => "#",
            "s5" => "Unknown Title",
            other => panic!("no song Name label for {other}"),
        },
        "Year" => match id {
            "s1" | "s5" | "s8" | "s10" | "s11" => "2026",
            "s2" | "s6" => "2024",
            "s3" | "s4" | "s7" | "s9" => "Unknown Year",
            other => panic!("no song Year label for {other}"),
        },
        "Recent" => match id {
            "s1" | "s10" | "s11" => "December 2026",
            "s6" => "January 2026",
            "s8" => "December 2025",
            "s2" => "June 2024",
            "s3" | "s4" | "s5" | "s7" | "s9" => "Unknown Date",
            other => panic!("no song Recent label for {other}"),
        },
        other => panic!("no song order {other}"),
    }
}

/// The expected section label of one fixture artist, for the alphabetical and
/// online album-count orders.
fn artist_label(order: &str, id: &str) -> &'static str {
    match order {
        "Name" | "Downloaded" => match id {
            "a1" => "A",
            "a2" => "B",
            "a3" => "C",
            "a4" => "D",
            "a5" => "E",
            "a6" => "F",
            "a7" | "a8" => "#",
            "a9" => "Unknown Artist",
            other => panic!("no artist Name label for {other}"),
        },
        "Albums" => match id {
            "a1" => "20+ Albums",
            "a2" | "a8" => "10–19 Albums",
            "a3" => "5–9 Albums",
            "a4" | "a7" => "2–4 Albums",
            "a5" | "a6" | "a9" => "1 Album",
            other => panic!("no artist Albums label for {other}"),
        },
        other => panic!("no artist order {other}"),
    }
}

/// The expected section label of one downloaded artist under
/// `Artists → Albums`: the tier of its downloaded album count.
fn artist_album_offline_label(id: &str) -> &'static str {
    match id {
        "a2" => "2–4 Albums",
        "a1" | "a3" | "a5" | "a6" | "a7" => "1 Album",
        other => panic!("no offline artist album label for {other}"),
    }
}

/// The seeded scope-matrix fixture: 9 artists, 10 albums, 11 songs and the
/// download ledger subset the offline/downloaded cases rely on.
async fn seeded_dbs() -> Dbs {
    let library = library_pool().await;
    let media = media_pool().await;
    let download = download_pool().await;
    sqlx::raw_sql(
        "INSERT INTO artists (id, name, album_count) VALUES
             ('a1', 'ALPHA', 20),
             ('a2', 'beta', 10),
             ('a3', 'Charlie', 5),
             ('a4', 'delta', 2),
             ('a5', 'Echo', 1),
             ('a6', 'Foxtrot', 0),
             ('a7', '123 Band', 2),
             ('a8', 'Étoiles', 10),
             ('a9', '', 1);
         INSERT INTO albums (id, artist_id, name, artist, year, created, song_count) VALUES
             ('al1', 'a1', 'ALPHA Album', 'ALPHA', 2026, '2026-12-01T00:00:00Z', 2),
             ('al2', 'a2', 'beta Album', 'Amber', 2024, '2024-06-15T00:00:00Z', 1),
             ('al3', 'a3', 'Été', 'Étoiles', NULL, '', 1),
             ('al4', 'a4', 'No Artist Album', NULL, 0, 'garbage', 1),
             ('al5', 'a5', '', '', 2026, NULL, 1),
             ('al6', 'a6', '123 Album', '123 Band', 2024, '2026-01-02T00:00:00Z', 1),
             ('al7', 'a7', 'Zulu', 'Zed', NULL, NULL, 1),
             ('al8', 'a8', 'Foxtrot Album', 'Étoiles', 2026, '2025-12-15T00:00:00Z', 1),
             ('al9', 'a9', 'alpha Two', '', 0, '', 1),
             ('al10', 'a2', 'Camera Obscura', 'Amber', 2026, '2026-12-31T10:00:00Z', 1);
         INSERT INTO songs
             (id, album_id, artist_id, title, artist, album, track, disc_number, year, created)
         VALUES
             ('s1', 'al1', 'a1', 'ALPHA Song', 'ALPHA', 'ALPHA Album', 1, 1, 2026,
              '2026-12-01T00:00:00Z'),
             ('s2', 'al2', 'a2', 'alpha tune', 'Amber', 'beta Album', 1, 1, 2024,
              '2024-06-15T00:00:00Z'),
             ('s3', 'al3', 'a3', 'Été Song', 'Étoiles', 'Été', 1, 1, NULL, ''),
             ('s4', 'al4', 'a4', 'No Artist Song', NULL, 'No Artist Album', 1, 1, 0,
              'garbage'),
             ('s5', 'al5', 'a5', '', '', '', 1, 1, 2026, NULL),
             ('s6', 'al6', 'a6', '123 Song', '123 Band', '123 Album', 1, 1, 2024,
              '2026-01-02T00:00:00Z'),
             ('s7', 'al7', 'a7', 'Zulu Song', 'Zed', 'Zulu', 1, 1, NULL, NULL),
             ('s8', 'al8', 'a8', 'Foxtrot Song', 'Étoiles', 'Foxtrot Album', 1, 1, 2026,
              '2025-12-15T00:00:00Z'),
             ('s9', 'al9', 'a9', 'beta Song', '', 'alpha Two', 1, 1, 0, ''),
             ('s10', 'al1', 'a1', 'ALPHA Song Two', 'ALPHA', 'ALPHA Album', 2, 1, 2026,
              '2026-12-01T00:00:00Z'),
             ('s11', 'al10', 'a2', 'Camera Song', 'Amber', 'Camera Obscura', 1, 1, 2026,
              '2026-12-31T10:00:00Z');",
    )
    .execute(&library)
    .await
    .unwrap();
    // Downloaded subset: al1/al2/al10/al3/al5/al6/al7 and songs
    // s1/s2/s3/s5/s6/s7/s11.
    for id in ["s1", "s2", "s3", "s5", "s6", "s7", "s11"] {
        crate::download::set_state(&download, id, crate::download::DONE, None)
            .await
            .unwrap();
    }
    dbs_with_download(&library, &media, &download)
}

/// The shared matrix assertion: exact painted labels/counts, contiguity, and
/// every row a section covers having that section's expected label.
async fn assert_sections(
    dbs: &Dbs,
    case: &SurfaceCase,
    label_of: impl Fn(&str) -> &'static str,
) -> SurfaceSections {
    let context = format!(
        "{} / {} / offline={}",
        case.surface, case.order, case.offline
    );
    let surface = crate::rows::count_and_sections(dbs, case.surface, "", case.order, case.offline)
        .await
        .unwrap();
    let painted: Vec<(&str, usize)> = surface
        .sections
        .iter()
        .map(|section| (section.label.as_str(), section.count))
        .collect();
    assert_eq!(painted, case.expected, "{context}: painted sections");
    let expected_total: usize = case.expected.iter().map(|(_, count)| count).sum();
    assert_eq!(surface.total, expected_total, "{context}: total");

    let mut data_start = 0;
    for section in &surface.sections {
        assert!(section.count > 0, "{context}: empty section {section:?}");
        assert_eq!(section.data_start, data_start, "{context}: contiguity");
        data_start += section.count;
    }
    assert_eq!(data_start, surface.total, "{context}: sections cover total");

    // The headers must split exactly the rows `window()` returns: every row
    // inside a section paints that section's label from the fixture table.
    for section in &surface.sections {
        let rows = crate::rows::window(
            dbs,
            case.surface,
            "",
            case.order,
            section.data_start,
            section.count,
            case.offline,
        )
        .await
        .unwrap();
        assert_eq!(
            rows.len(),
            section.count,
            "{context}: window at {} len",
            section.data_start
        );
        for row in rows {
            assert_eq!(
                label_of(&row.id),
                section.label,
                "{context}: row {} is covered by section {} at {}",
                row.id,
                section.label,
                section.data_start
            );
        }
    }

    // One window of `total` rows is the whole list, in order.
    let all = crate::rows::window(
        dbs,
        case.surface,
        "",
        case.order,
        0,
        surface.total.max(1),
        case.offline,
    )
    .await
    .unwrap();
    assert_eq!(all.len(), surface.total, "{context}: full window");
    surface
}

#[tokio::test]
async fn every_scope_order_is_bucketed_online_and_offline() {
    let dbs = seeded_dbs().await;
    for case in CASES {
        match case.surface {
            "albums" => {
                let order = case.order;
                assert_sections(&dbs, case, |id| album_label(order, id)).await;
            }
            "songs" => {
                let order = case.order;
                assert_sections(&dbs, case, |id| song_label(order, id)).await;
            }
            "artists" if case.offline && case.order == "Albums" => {
                assert_sections(&dbs, case, artist_album_offline_label).await;
            }
            "artists" => {
                let order = case.order;
                assert_sections(&dbs, case, |id| artist_label(order, id)).await;
            }
            other => panic!("unknown surface {other}"),
        }
    }
}

/// The offline `Artists → Albums` list is a counted sort: the materialized
/// list (and therefore the tier sections) follows downloaded album counts, not
/// the server's `album_count` snapshot.
#[tokio::test]
async fn offline_artist_albums_sort_by_downloaded_counts() {
    let dbs = seeded_dbs().await;
    let songs = crate::download::downloaded_song_ids(&dbs).await.unwrap();
    let ids: Vec<String> = songs.iter().cloned().collect();
    let (_, downloaded_counts) = crate::library::downloaded_owners(&dbs.library, &ids)
        .await
        .unwrap();
    let artists = crate::library::artists_for_albums_filtered(&dbs.library, &downloaded_counts)
        .await
        .unwrap();
    let ids: Vec<&str> = artists.iter().map(|artist| artist.id.as_str()).collect();
    assert_eq!(ids, ["a2", "a7", "a1", "a3", "a5", "a6"]);
    assert_eq!(downloaded_counts.get("a2"), Some(&2));
    // a1 says 20 albums online but only one of them is downloaded; the list
    // keeps the server count on the row and the section follows the downloads.
    assert!(artists.iter().any(|artist| artist.id == "a1"
        && artist.album_count == 20
        && downloaded_counts.get("a1") == Some(&1)));
    assert!(
        !downloaded_counts.contains_key("a4"),
        "an artist without downloads is not listable offline"
    );
}

// ---------------------------------------------------------------------------
// Shared bucket/label helpers
// ---------------------------------------------------------------------------

#[test]
fn month_labels_spell_the_month_and_fall_back_to_the_raw_key() {
    assert_eq!(crate::sections::month_label("2026-12"), "December 2026");
    assert_eq!(crate::sections::month_label("2024-01"), "January 2024");
    assert_eq!(crate::sections::month_label("1999-09"), "September 1999");
    // Malformed group keys never panic; they paint the raw key.
    assert_eq!(crate::sections::month_label("garbage"), "garbage");
    assert_eq!(crate::sections::month_label("2026-00"), "2026-00");
    assert_eq!(crate::sections::month_label("2026-13"), "2026-13");
    assert_eq!(crate::sections::month_label("2026-1-1"), "2026-1-1");
}

#[test]
fn letter_buckets_match_the_sql_rank_and_key() {
    use crate::sections::{SectionBucket, letter_bucket};
    let letter = |rank: u8, key: &str| SectionBucket::Letter {
        rank,
        key: key.to_string(),
    };
    assert_eq!(letter_bucket("  alpha"), letter(1, "A"));
    assert_eq!(letter_bucket("beta"), letter(1, "B"));
    assert_eq!(letter_bucket("Étoiles"), letter(0, ""));
    assert_eq!(letter_bucket("123 Band"), letter(0, ""));
    assert_eq!(
        letter_bucket("   "),
        letter(2, ""),
        "only-space names join the unknown bucket"
    );
    assert_eq!(letter_bucket(""), letter(2, ""));
    // Leading spaces are trimmed like SQL `ltrim`, but not trailing ones.
    assert_eq!(letter_bucket(" a"), letter(1, "A"));
    assert_eq!(letter_bucket(" a "), letter(1, "A"));
}

#[test]
fn bucket_ordering_paints_hash_letters_unknown_then_descending_dates() {
    use crate::sections::{SectionBucket, UNKNOWN_ARTIST, sections_from_buckets};
    use std::cmp::Reverse;

    let painted = |sections: Vec<Section>| -> Vec<(String, usize, usize)> {
        sections
            .into_iter()
            .map(|section| (section.label, section.data_start, section.count))
            .collect()
    };

    let mut letters = std::collections::BTreeMap::new();
    letters.insert(
        SectionBucket::Letter {
            rank: 1,
            key: "B".to_string(),
        },
        2,
    );
    letters.insert(
        SectionBucket::Letter {
            rank: 0,
            key: String::new(),
        },
        1,
    );
    letters.insert(
        SectionBucket::Letter {
            rank: 1,
            key: "A".to_string(),
        },
        3,
    );
    letters.insert(
        SectionBucket::Letter {
            rank: 2,
            key: String::new(),
        },
        1,
    );
    assert_eq!(
        painted(sections_from_buckets(letters, UNKNOWN_ARTIST)),
        [
            ("#".to_string(), 0, 1),
            ("A".to_string(), 1, 3),
            ("B".to_string(), 4, 2),
            ("Unknown Artist".to_string(), 6, 1),
        ]
    );

    let mut years = std::collections::BTreeMap::new();
    years.insert(SectionBucket::Year(Reverse(2024)), 2);
    years.insert(SectionBucket::Year(Reverse(2026)), 1);
    years.insert(SectionBucket::YearUnknown, 3);
    assert_eq!(
        painted(sections_from_buckets(years, "")),
        [
            ("2026".to_string(), 0, 1),
            ("2024".to_string(), 1, 2),
            ("Unknown Year".to_string(), 3, 3),
        ]
    );

    let mut months = std::collections::BTreeMap::new();
    months.insert(SectionBucket::Month(Reverse("2024-06".to_string())), 2);
    months.insert(SectionBucket::Month(Reverse("2026-12".to_string())), 1);
    months.insert(SectionBucket::MonthUnknown, 4);
    assert_eq!(
        painted(sections_from_buckets(months, "")),
        [
            ("December 2026".to_string(), 0, 1),
            ("June 2024".to_string(), 1, 2),
            ("Unknown Date".to_string(), 3, 4),
        ]
    );

    let mut tiers = std::collections::BTreeMap::new();
    tiers.insert(SectionBucket::Tier(4), 2);
    tiers.insert(SectionBucket::Tier(0), 1);
    assert_eq!(
        painted(sections_from_buckets(tiers, "")),
        [
            ("20+ Albums".to_string(), 0, 1),
            ("1 Album".to_string(), 1, 2),
        ]
    );
}

#[test]
fn sections_from_buckets_skip_empty_buckets_and_accumulate_starts() {
    use crate::sections::{SectionBucket, UNKNOWN_ALBUM, sections_from_buckets};
    let sections = sections_from_buckets(
        [
            (
                SectionBucket::Letter {
                    rank: 0,
                    key: String::new(),
                },
                0,
            ),
            (
                SectionBucket::Letter {
                    rank: 1,
                    key: "A".to_string(),
                },
                2,
            ),
            (
                SectionBucket::Letter {
                    rank: 1,
                    key: "B".to_string(),
                },
                0,
            ),
            (
                SectionBucket::Letter {
                    rank: 2,
                    key: String::new(),
                },
                0,
            ),
        ],
        UNKNOWN_ALBUM,
    );
    assert_eq!(
        sections
            .iter()
            .map(|section| (section.label.as_str(), section.data_start, section.count))
            .collect::<Vec<_>>(),
        [("A", 0, 2)]
    );
    assert_eq!(
        sections[0].kind,
        crate::model::SectionKind::Letter,
        "letter buckets paint letter headers"
    );
}

#[test]
fn album_tiers_clamp_stale_counts_into_one_album() {
    use crate::sections::{tier, tier_label};
    for (count, expected, label) in [
        (-1, 4, "1 Album"),
        (0, 4, "1 Album"),
        (1, 4, "1 Album"),
        (2, 3, "2–4 Albums"),
        (4, 3, "2–4 Albums"),
        (5, 2, "5–9 Albums"),
        (9, 2, "5–9 Albums"),
        (10, 1, "10–19 Albums"),
        (19, 1, "10–19 Albums"),
        (20, 0, "20+ Albums"),
        (500, 0, "20+ Albums"),
    ] {
        assert_eq!(tier(count), expected, "tier of {count}");
        assert_eq!(tier_label(expected), label);
    }
}

// ---------------------------------------------------------------------------
// Playlists (media rows carry the same alphabetical buckets)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn playlist_sections_partition_the_visible_rows() {
    let _guard = lock_offline_catalog().await;
    crate::offline::clear_cache();
    let dbs = seeded_dbs().await;
    sqlx::raw_sql(
        "INSERT INTO playlist (id, source, name, song_count, duration, fetched_at) VALUES
             ('p0', 'subsonic', 'Empty', 0, 0, 0),
             ('p1', 'subsonic', 'Alpha Mix', 1, 0, 0),
             ('p2', 'subsonic', 'beta Mix', 1, 0, 0),
             ('p3', 'subsonic', '123 Mix', 1, 0, 0),
             ('p4', 'subsonic', '', 1, 0, 0),
             ('p5', 'subsonic', 'Étoiles Mix', 1, 0, 0),
             ('p6', 'subsonic', 'Zed Mix', 1, 0, 0);
         INSERT INTO playlist_song (playlist_id, position, song_id, title) VALUES
             ('p0', 0, 's1', 'First'),
             ('p1', 0, 's1', 'First'),
             ('p2', 0, 's4', 'Server only'),
             ('p3', 0, 's6', 'Downloaded'),
             ('p4', 0, 's5', 'Downloaded too'),
             ('p5', 0, 's3', 'Downloaded three'),
             ('p6', 0, 's8', 'Server only too');",
    )
    .execute(&dbs.playlist)
    .await
    .unwrap();

    let (rows, sections) = crate::playlists::list_with_sections(&dbs, false)
        .await
        .unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row.title.as_str())
            .collect::<Vec<_>>(),
        [
            "123 Mix",
            "Étoiles Mix",
            "Alpha Mix",
            "beta Mix",
            "Zed Mix",
            ""
        ]
    );
    assert_eq!(
        sections
            .iter()
            .map(|section| (section.label.as_str(), section.data_start, section.count))
            .collect::<Vec<_>>(),
        [
            ("#", 0, 2),
            ("A", 2, 1),
            ("B", 3, 1),
            ("Z", 4, 1),
            ("Unknown Playlist", 5, 1),
        ]
    );
    let playlist_label = |name: &str| match name {
        "123 Mix" | "Étoiles Mix" => "#",
        "Alpha Mix" => "A",
        "beta Mix" => "B",
        "Zed Mix" => "Z",
        _ => "Unknown Playlist",
    };
    for section in &sections {
        for row in &rows[section.data_start..section.data_start + section.count] {
            assert_eq!(
                playlist_label(&row.title),
                section.label,
                "playlist {} sits under {}",
                row.title,
                section.label
            );
        }
    }
    // The list-only wrapper returns exactly the same rows.
    assert_eq!(crate::playlists::list(&dbs).await.unwrap(), rows);

    // Downloaded-only: p2 (s4) and p6 (s8) are server-only, and the empty
    // playlist drops too when its only entry is not downloaded.
    let (rows, sections) = crate::playlists::list_with_sections(&dbs, true)
        .await
        .unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row.title.as_str())
            .collect::<Vec<_>>(),
        ["123 Mix", "Étoiles Mix", "Alpha Mix", ""]
    );
    assert_eq!(
        sections
            .iter()
            .map(|section| (section.label.as_str(), section.data_start, section.count))
            .collect::<Vec<_>>(),
        [("#", 0, 2), ("A", 2, 1), ("Unknown Playlist", 3, 1)]
    );
    assert_eq!(
        crate::playlists::list_filtered(&dbs, true).await.unwrap(),
        rows
    );
}

#[tokio::test]
async fn recent_sections_use_the_utc_month_key_and_stay_contiguous() {
    let library = library_pool().await;
    let media = media_pool().await;
    // SQLite's strftime normalizes an offset timestamp to UTC, while the raw
    // text keeps the provider's local date. A raw-timestamp ORDER BY would
    // interleave the January/December groups; leading with the month key keeps
    // them contiguous.
    sqlx::raw_sql(
        "INSERT INTO albums (id, name, artist, year, created, song_count, duration) VALUES
             ('a1', 'Jan UTC', 'A', 2026, '2026-01-15T00:00:00Z', 1, 1),
             ('a2', 'Dec offset', 'A', 2026, '2025-12-31T23:00:00-02:00', 1, 1),
             ('a3', 'Jan offset', 'A', 2026, '2026-01-01T00:30:00+02:00', 1, 1),
             ('a4', 'Dec UTC', 'A', 2025, '2025-12-15T00:00:00Z', 1, 1);",
    )
    .execute(&library)
    .await
    .unwrap();
    let dbs = dbs_with_media(&library, &media);
    let surface = crate::rows::count_and_sections(&dbs, "albums", "", "Recent", false)
        .await
        .unwrap();
    assert_eq!(
        surface
            .sections
            .iter()
            .map(|section| (section.label.as_str(), section.data_start, section.count))
            .collect::<Vec<_>>(),
        [("January 2026", 0, 2), ("December 2025", 2, 2)]
    );
    let rows = crate::rows::window(&dbs, "albums", "", "Recent", 0, 4, false)
        .await
        .unwrap();
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["a1", "a2", "a3", "a4"]
    );
    let month_of = |id: &str| match id {
        "a1" | "a2" => "January 2026",
        _ => "December 2025",
    };
    for section in &surface.sections {
        for row in &rows[section.data_start..section.data_start + section.count] {
            assert_eq!(month_of(&row.id), section.label);
        }
    }
}
