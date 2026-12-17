use super::*;

#[cfg(test)]
mod fullscreen_focus_tests {
    use super::FullscreenFocus;

    #[test]
    fn tab_cycles_cover_title_and_lyrics() {
        assert_eq!(FullscreenFocus::Cover.next(), FullscreenFocus::Title);
        assert_eq!(FullscreenFocus::Title.next(), FullscreenFocus::Lyrics);
        assert_eq!(FullscreenFocus::Lyrics.next(), FullscreenFocus::Cover);
        assert_eq!(FullscreenFocus::Cover.prev(), FullscreenFocus::Lyrics);
        assert_eq!(FullscreenFocus::Lyrics.prev(), FullscreenFocus::Title);
        assert_eq!(FullscreenFocus::Title.prev(), FullscreenFocus::Cover);
    }
}

#[cfg(test)]
mod contextual_bar_tests {
    use super::*;
    use crate::ui::widgets::media::cover_source;
    use crate::ui::widgets::media::remote_cover;

    fn page_state(
        kind: PageKind,
        starred: bool,
        cached: bool,
        downloading: bool,
    ) -> PageBarState<'static> {
        PageBarState {
            kind,
            id: "id",
            title: "",
            subtitle: "",
            meta: "",
            rating: 0,
            starred,
            cached,
            downloading,
            radio_seed_kind: None,
        }
    }

    #[test]
    fn contexts_pick_the_right_action_matrix() {
        use TopBarAction::*;
        assert_eq!(
            topbar_actions_for(SuperiorMode::Home, None),
            vec![Sync, Normalization]
        );
        assert_eq!(
            topbar_actions_for(SuperiorMode::Playlist, None),
            vec![Normalization]
        );
        assert_eq!(
            topbar_actions_for(SuperiorMode::Radio, None),
            vec![Tool, Normalization]
        );

        let neutral = page_state(PageKind::Album, false, false, false);
        assert_eq!(
            topbar_actions_for(SuperiorMode::Album, Some(&neutral)),
            vec![Tool, Normalization]
        );
        let favorite = page_state(PageKind::Album, true, false, false);
        assert_eq!(
            topbar_actions_for(SuperiorMode::Album, Some(&favorite)),
            vec![Favorite, Tool, Normalization]
        );
        let cached = page_state(PageKind::Album, false, true, false);
        assert_eq!(
            topbar_actions_for(SuperiorMode::Album, Some(&cached)),
            vec![Download, Tool, Normalization]
        );
        let both = page_state(PageKind::Album, true, true, false);
        assert_eq!(
            topbar_actions_for(SuperiorMode::Album, Some(&both)),
            vec![Favorite, Download, Normalization]
        );

        assert_eq!(
            topbar_actions_for(SuperiorMode::Artist, Some(&neutral)),
            vec![Tool, Normalization]
        );
        assert_eq!(
            topbar_actions_for(SuperiorMode::Artist, Some(&favorite)),
            vec![Favorite, Tool, Normalization]
        );
        assert_eq!(
            topbar_actions_for(SuperiorMode::Artist, Some(&cached)),
            vec![Download, Tool, Normalization]
        );
        assert_eq!(
            topbar_actions_for(SuperiorMode::Artist, Some(&both)),
            vec![Favorite, Download, Tool, Normalization]
        );
        assert!(page_tool_visible(&neutral));
        assert!(page_tool_visible(&favorite));
        assert!(page_tool_visible(&cached));
        assert!(!page_tool_visible(&both));
        let downloading = page_state(PageKind::Album, false, true, true);
        assert!(topbar_actions_for(SuperiorMode::Album, Some(&downloading)).contains(&Download));
    }

    #[test]
    fn page_kinds_map_to_contexts() {
        use PageKind;
        assert_eq!(SuperiorMode::from_page(None), SuperiorMode::Home);
        for (kind, mode) in [
            (PageKind::Album, SuperiorMode::Album),
            (PageKind::Artist, SuperiorMode::Artist),
            (PageKind::Playlist, SuperiorMode::Playlist),
            (PageKind::Radio, SuperiorMode::Radio),
        ] {
            let page = PageState::new(PageDescriptor::new(kind, "id"));
            assert_eq!(SuperiorMode::from_page(Some(&page)), mode);
        }
    }

    #[test]
    fn stars_fill_only_the_rating() {
        assert_eq!(AppRoot::star_glyphs(0), [false; 5]);
        assert_eq!(AppRoot::star_glyphs(3), [true, true, true, false, false]);
        assert_eq!(AppRoot::star_glyphs(5), [true; 5]);
        assert_eq!(AppRoot::star_glyphs(9), [true; 5]);
    }

    #[test]
    fn tab_wraps_through_the_action_order() {
        let album = [4, 5, 3];
        assert_eq!(next_tab_slot(&album, None, false), Some(4));
        assert_eq!(next_tab_slot(&album, Some(4), false), Some(5));
        assert_eq!(next_tab_slot(&album, Some(5), false), Some(3));
        assert_eq!(next_tab_slot(&album, Some(3), false), None);
        assert_eq!(next_tab_slot(&album, None, true), Some(3));
        assert_eq!(next_tab_slot(&album, Some(3), true), Some(5));
        assert_eq!(next_tab_slot(&album, Some(5), true), Some(4));
        assert_eq!(next_tab_slot(&album, Some(4), true), None);
        assert_eq!(next_tab_slot(&[], None, false), None);
    }

    #[test]
    fn album_counts_are_pluralized() {
        assert_eq!(crate::bridge::albums_label(0), "0 albums");
        assert_eq!(crate::bridge::albums_label(1), "1 album");
        assert_eq!(crate::bridge::albums_label(4), "4 albums");
    }

    #[test]
    fn remote_covers_are_a_cover_source() {
        assert!(matches!(
            cover_source("https://navidrome.example/rest/getCoverArt.view?id=x"),
            Some(CoverSource::Remote(_))
        ));
        assert!(cover_source("").is_none());
        assert!(remote_cover("http://example.test/a.jpg").is_some());
    }

    #[test]
    fn cached_cover_keeps_its_provider_fallback() {
        let source = CoverSource::Path(std::path::PathBuf::from("/tmp/cover.jpg"))
            .with_remote_fallback("https://provider.test/rest/getCoverArt?id=x");
        match source {
            CoverSource::Fallback { path, remote } => {
                assert_eq!(path, std::path::PathBuf::from("/tmp/cover.jpg"));
                assert_eq!(remote, "https://provider.test/rest/getCoverArt?id=x");
            }
            CoverSource::Path(_) | CoverSource::Remote(_) => {
                panic!("expected a cached path with a remote fallback")
            }
        }

        let source = CoverSource::Remote("https://cache.test/cover.jpg".into())
            .with_remote_fallback("https://provider.test/rest/getCoverArt?id=x");
        assert!(matches!(
            source,
            CoverSource::Remote(url) if url == "https://cache.test/cover.jpg"
        ));
    }

    #[test]
    fn alt_actions_are_thirty_percent_faster() {
        assert!((anim::ALT_MS - anim::EMPHASIZED_MS * 0.7).abs() < f32::EPSILON);
        assert!((anim::ALT_MS - 168.0).abs() < 0.001);
    }
    fn test_search_row(id: &str, title: &str) -> Row {
        Row {
            item: crate::model::ItemMeta {
                id: id.to_string(),
                title: title.to_string(),
                cover_url: String::new(),
                cover_remote: String::new(),
                album_id: String::new(),
            },
            kind: RowKind::Song,
            subtitle: String::new(),
            meta: String::new(),
            track: String::new(),
            disc_number: None,
            song_id: id.to_string(),
            starred: false,
            rating: 0,
        }
    }

    fn test_search_state(rows: Vec<Row>) -> SearchState {
        SearchState {
            editor: TextModal::new(),
            rows,
            most_played: false,
            scope: 0,
            scope_cursors: [2, 0, 0, 0],
            selection: state::Selection::default(),
            generation: 1,
            loading: false,
            typing: true,
        }
    }

    #[test]
    fn identical_search_payload_keeps_rows_and_cursor() {
        let rows = vec![test_search_row("a", "A"), test_search_row("b", "B")];
        let mut state = test_search_state(rows.clone());
        assert!(!state.merge_rows(rows.clone(), false));
        assert_eq!(state.rows, rows);
        assert_eq!(state.scope_cursors, [2, 0, 0, 0]);
    }

    #[test]
    fn search_payload_only_replaces_changed_rows() {
        let first = test_search_row("a", "A");
        let second = test_search_row("b", "B");
        let replacement = test_search_row("c", "C");
        let mut state = test_search_state(vec![first.clone(), second]);
        assert!(state.merge_rows(vec![first.clone(), replacement.clone()], false));
        assert_eq!(state.rows, vec![first, replacement]);

        assert!(state.merge_rows(vec![test_search_row("a", "A")], false));
        assert_eq!(state.rows.len(), 1);
        assert!(state.merge_rows(Vec::new(), true));
        assert!(state.most_played);
        assert!(state.rows.is_empty());
    }
}

#[cfg(test)]
mod reading_tests {
    use crate::ui::app::actions::description_offset;

    #[test]
    fn description_offsets_clamp_to_the_content_range() {
        assert_eq!(description_offset(0.0, 22.0, 100.0), 22.0);
        assert_eq!(description_offset(90.0, 22.0, 100.0), 100.0);
        assert_eq!(description_offset(10.0, -22.0, 100.0), 0.0);
        // A reader whose body fits the panel has no scroll range at all.
        assert_eq!(description_offset(0.0, 22.0, -3.0), 0.0);
        assert_eq!(description_offset(0.0, f32::MAX, 140.0), 140.0);
        assert_eq!(description_offset(42.0, -f32::MAX, 140.0), 0.0);
    }
}

#[cfg(test)]
mod hold_tests {
    use crate::ui::app::shell::hold_message;
    use crate::ui::{HOLD_STALE_NS, HOLD_STEP, HOLD_TOAST_TTL_NS, HoldKind, HoldToast, KeyHold};

    fn message(hold: KeyHold, volume: f64) -> String {
        hold_message(hold, volume).0
    }

    #[test]
    fn a_first_press_starts_a_hold() {
        let hold = KeyHold::record(None, '.', 1_000_000_000);
        assert_eq!(hold.kind, HoldKind::Seek);
        assert_eq!(hold.count, 1);
        assert_eq!(hold.delta, HOLD_STEP);
    }

    #[test]
    fn repeats_fold_into_one_hold() {
        let first = KeyHold::record(None, '.', 1_000_000_000);
        let second = KeyHold::record(Some(first), '.', 1_030_000_000);
        let third = KeyHold::record(Some(second), '.', 1_060_000_000);
        assert_eq!(second.count, 2);
        assert_eq!(third.count, 3);
        assert_eq!(third.delta, 3.0 * HOLD_STEP);
    }

    #[test]
    fn alternating_the_pair_keeps_counting() {
        // Spamming `,` and `.` must fold into one bubble instead of restarting,
        // and the pair nets out while the count still adds up.
        let hold = ['.', ',', '.', ',', '.', '.']
            .into_iter()
            .enumerate()
            .fold(None, |previous, (step, key)| {
                Some(KeyHold::record(
                    previous,
                    key,
                    1_000_000_000 + step as u64 * 40_000_000,
                ))
            })
            .expect("fold");
        assert_eq!(hold.kind, HoldKind::Seek);
        assert_eq!(hold.count, 6);
        // four `.` (+20 s) against two `,` (-10 s).
        assert_eq!(hold.delta, 2.0 * HOLD_STEP);
        assert_eq!(message(hold, 0.0), "Seek forward x6 (+10 s)");
    }

    #[test]
    fn a_net_zero_spam_still_reports_its_count() {
        let hold = ['.', ',']
            .into_iter()
            .enumerate()
            .fold(None, |previous, (step, key)| {
                Some(KeyHold::record(
                    previous,
                    key,
                    1_000_000_000 + step as u64 * 40_000_000,
                ))
            })
            .expect("fold");
        assert_eq!(hold.count, 2);
        assert_eq!(hold.delta, 0.0);
        assert_eq!(message(hold, 0.0), "Seek x2 (0 s)");
    }

    #[test]
    fn the_other_family_restarts_the_hold() {
        let hold = KeyHold::record(None, ',', 1_000_000_000);
        let next = KeyHold::record(Some(hold), '+', 1_030_000_000);
        assert_eq!(next.kind, HoldKind::Volume);
        assert_eq!(next.count, 1);
        assert_eq!(next.delta, HOLD_STEP);
    }

    #[test]
    fn a_stale_hold_restarts_instead_of_jumping() {
        // A key-up that never arrived must not turn the next tap into a big jump.
        let hold = KeyHold::record(None, '.', 1_000_000_000);
        let stale = KeyHold::record(Some(hold), '.', 1_000_000_000 + HOLD_STALE_NS);
        assert_eq!(stale.count, 1);
        let fresh = KeyHold::record(Some(hold), '.', 1_000_000_000 + HOLD_STALE_NS - 1);
        assert_eq!(fresh.count, 2);
    }

    #[test]
    fn the_first_auto_repeat_after_the_delay_still_counts() {
        // X11/Wayland wait ~660 ms before the first repeat; it must increment
        // the hold rather than restart it.
        let first = KeyHold::record(None, '.', 1_000_000_000);
        let repeat = KeyHold::record(Some(first), '.', 1_000_000_000 + 660_000_000);
        assert_eq!(repeat.count, 2);
    }

    #[test]
    fn the_bubble_outlives_the_auto_repeat_delay_but_not_forever() {
        // The TTL must cover the press -> first repeat gap (~660 ms) or the
        // bubble blinks, and must still expire after a lost key-up.
        let hold = HoldToast::new("Seek forward (+5 s)".to_string(), None, 1_000_000_000);
        assert!(!hold.expired(1_000_000_000));
        assert!(!hold.expired(1_000_000_000 + 660_000_000));
        assert!(hold.expired(1_000_000_000 + HOLD_TOAST_TTL_NS));
    }

    #[test]
    fn the_bubble_counts_repeats_and_the_distance() {
        let press = |key: char, count: u32| {
            let mut hold = KeyHold::record(None, key, 1_000_000_000);
            for step in 1..count {
                hold = KeyHold::record(
                    Some(hold),
                    key,
                    1_000_000_000 + u64::from(step) * 30_000_000,
                );
            }
            hold
        };
        assert_eq!(message(press('.', 1), 0.0), "Seek forward (+5 s)");
        assert_eq!(message(press('.', 3), 0.0), "Seek forward x3 (+15 s)");
        assert_eq!(message(press(',', 2), 0.0), "Seek back x2 (-10 s)");
    }

    #[test]
    fn the_bubble_reports_the_clamped_level_and_its_chevron() {
        let press = |key: char, count: u32| {
            let mut hold = KeyHold::record(None, key, 1_000_000_000);
            for step in 1..count {
                hold = KeyHold::record(
                    Some(hold),
                    key,
                    1_000_000_000 + u64::from(step) * 30_000_000,
                );
            }
            hold
        };
        assert_eq!(message(press('+', 1), 90.0), "Volume up (95%)");
        assert_eq!(message(press('+', 2), 90.0), "Volume up x2 (100%)");
        assert_eq!(message(press('-', 3), 10.0), "Volume down x3 (0%)");
        let (_, icon) = hold_message(press('+', 1), 90.0);
        assert_eq!(icon, Some("up-fill.svg"));
        let (_, icon) = hold_message(press('-', 1), 90.0);
        assert_eq!(icon, Some("down-fill.svg"));
        let (_, icon) = hold_message(press('.', 1), 90.0);
        assert_eq!(icon, None);
    }
}

#[cfg(test)]
mod ipc_toast_tests {
    use super::*;

    #[test]
    fn ipc_echo_names_the_canonical_command() {
        assert_eq!(AppRoot::ipc_toast_text("volume_up"), "IPC · volume_up");
        assert_eq!(
            AppRoot::ipc_toast_text("playlist add selected; \"Mix\""),
            "IPC · playlist add selected; \"Mix\""
        );
        assert_eq!(
            AppRoot::ipc_toast_text("playlist add queue; \"Mix\""),
            "IPC · playlist add queue; \"Mix\""
        );
    }

    #[test]
    fn audio_mode_commands_use_their_dedicated_toast() {
        assert!(AppRoot::ipc_state_has_dedicated_toast("normalize album"));
        assert!(!AppRoot::ipc_state_has_dedicated_toast("volume_up"));
        assert!(!AppRoot::ipc_state_has_dedicated_toast(
            "playlist add queue; \"Mix\""
        ));
    }
}

mod fullscreen_identity_tests {
    use crate::ui::views::fullscreen::identity_widths;

    #[test]
    fn short_title_and_artist_stay_adjacent() {
        // Both fit their natural width: the artist starts right after the
        // title instead of at the far edge.
        let (title, artist) = identity_widths(1000.0, 200.0, 120.0, 80.0);
        assert_eq!((title, artist), (200.0, 120.0));
    }

    #[test]
    fn long_title_is_capped_so_the_artist_still_fits() {
        let (title, artist) = identity_widths(1000.0, 2000.0, 120.0, 80.0);
        assert_eq!(artist, 120.0);
        assert_eq!(title, 1000.0 - 80.0 - 120.0 - 8.0);
        assert!(title + artist + 80.0 + 8.0 <= 1000.0);
    }

    #[test]
    fn long_artist_is_capped_before_the_title() {
        let (title, artist) = identity_widths(1000.0, 200.0, 2000.0, 80.0);
        assert_eq!(title, 200.0);
        assert!(artist <= (1000.0 - 80.0) * 0.34 + 1e-4);
        assert!(artist >= 70.0);
    }

    #[test]
    fn missing_artist_returns_no_artist_slot() {
        let (title, artist) = identity_widths(1000.0, 400.0, 0.0, 40.0);
        assert_eq!((title, artist), (400.0, 0.0));
    }

    #[test]
    fn narrow_details_still_fit_the_identity() {
        // The fullscreen details block keeps a 360 px floor at the minimum
        // window. Both lines must fit the block before the row clips.
        let (title, artist) = identity_widths(360.0, 2000.0, 2000.0, 40.0);
        assert!(title >= 120.0);
        assert!(artist >= 70.0);
        assert!(title + artist + 40.0 + 8.0 <= 360.0 + 1e-4);
    }
}

#[cfg(test)]
mod fold_motion_wiring_tests {
    use super::*;
    use crate::model::{Section, SectionKind};

    fn section(label: &str, data_start: usize, count: usize) -> Section {
        Section {
            label: label.to_string(),
            kind: SectionKind::Letter,
            data_start,
            count,
        }
    }

    fn sections() -> SectionIndex {
        SectionIndex::new(4, vec![section("A", 0, 2), section("B", 2, 2)])
    }

    fn motion() -> anim::FoldMotionState<()> {
        anim::FoldMotionState::new(visuals::Motion::default())
    }

    #[test]
    fn settled_rows_paint_with_no_fold_transform() {
        let clock = anim::Clock::new();
        let index = sections();
        let motion = motion();
        for data_idx in 0..index.data_len() {
            let display_idx = index.data_to_display(data_idx);
            assert_eq!(
                row_fold_transform(&motion, &index, data_idx, display_idx, 50.0, &clock),
                None,
                "data row {data_idx} paints with no wrapper until a fold animates"
            );
        }
        // Rows outside every section span never compose a transform either.
        assert_eq!(
            row_fold_transform(&motion, &index, 99, 99, 50.0, &clock),
            None
        );
    }

    #[test]
    fn a_fold_settles_only_the_rows_below_its_header() {
        let mut clock = anim::Clock::new();
        let sections = sections();
        let mut motion = motion();
        motion.seed((), &sections);
        let mut folded = sections.clone();
        assert!(folded.toggle_fold(0));
        assert!(motion.on_toggle(0, &folded, &clock));
        // Mid-fold: the rows painted below the folded "A" header are pulled up
        // into place (offset > 0 means "starts lower, glides up").
        clock.now = 0.02;
        let (opacity, offset) = row_fold_transform(&motion, &folded, 2, 2, 50.0, &clock)
            .expect("a row below the just-folded header is settling");
        assert!(opacity < 1.0, "it fades in: {opacity}");
        assert!(offset > 0.0, "it starts below its resting slot: {offset}");
        // The settle is a one-shot: after the fold beat the row is settled.
        clock.now = 1.0;
        assert_eq!(
            row_fold_transform(&motion, &folded, 2, 2, 50.0, &clock),
            None
        );
    }

    #[test]
    fn a_fold_settles_the_headers_below_it_and_expires_with_the_beat() {
        let mut clock = anim::Clock::new();
        let sections = sections();
        let mut fold_motion = motion();
        fold_motion.seed((), &sections);
        let mut folded = sections.clone();
        assert!(folded.toggle_fold(0));
        assert!(fold_motion.on_toggle(0, &folded, &clock));

        let folded_header = folded
            .header_display_for_label("A")
            .expect("the folded section keeps its header");
        let below_header = folded
            .header_display_for_label("B")
            .expect("B's header is painted below the collapsed section");
        assert!(below_header > folded_header);

        // A settled projection paints every header unwrapped: no settle entry
        // exists, so the view passes `None` into `SectionHeaderPaint`.
        let mut settled = motion();
        settled.seed((), &folded);
        assert_eq!(settled.settle_state(below_header, 50.0, &clock), None);
        assert_eq!(settled.settle_state(folded_header, 50.0, &clock), None);

        // At the toggle instant the header below the folded section starts
        // lower and faded (same channel as the data rows).
        let (opacity, offset) = fold_motion
            .settle_state(below_header, 50.0, &clock)
            .expect("the header below the just-folded section settles");
        assert!(opacity < 1.0, "it fades in: {opacity}");
        assert!(offset > 0.0, "it starts below its resting slot: {offset}");
        // The folded header itself, and every header at/above it, never move.
        assert_eq!(fold_motion.settle_state(folded_header, 50.0, &clock), None);

        // It eases toward rest over the fold beat ...
        clock.now = 0.08;
        let (mid_opacity, mid_offset) = fold_motion
            .settle_state(below_header, 50.0, &clock)
            .expect("still settling mid-beat");
        assert!(
            mid_opacity > opacity && mid_opacity < 1.0,
            "the opacity eases toward one: {mid_opacity}"
        );
        assert!(
            mid_offset > 0.0 && mid_offset < offset,
            "the offset eases toward zero: {mid_offset}"
        );
        // ... and the one-shot expires with the fold beat, so the header paints
        // its unwrapped tree again.
        clock.now = 1.0;
        assert_eq!(fold_motion.settle_state(below_header, 50.0, &clock), None);
    }

    #[test]
    fn an_unfold_reveals_its_children_in_staggered_order() {
        let mut clock = anim::Clock::new();
        let mut folded = sections();
        assert!(folded.toggle_fold(0));
        let mut motion = motion();
        motion.seed((), &folded);
        assert_eq!(
            motion.fold_progress("A", &clock),
            1.0,
            "seeded settled folded"
        );

        let mut unfolded = folded.clone();
        assert!(unfolded.toggle_fold(0));
        assert!(motion.on_toggle(0, &unfolded, &clock));
        clock.now = 0.02;
        let first = row_fold_transform(&motion, &unfolded, 0, 1, 50.0, &clock)
            .expect("the first row of the unfolding section reveals");
        let second = row_fold_transform(&motion, &unfolded, 1, 2, 50.0, &clock)
            .expect("the second row of the unfolding section reveals");
        assert!(
            first.0 >= second.0,
            "the reveal is staggered by row: {first:?} vs {second:?}"
        );
        assert!(
            first.1 < 0.0,
            "a revealing row slides down into place: {first:?}"
        );
        assert!(
            row_fold_transform(&motion, &unfolded, 2, 4, 50.0, &clock).is_none(),
            "rows in other sections are not part of A's reveal"
        );
    }

    #[test]
    fn fold_progress_only_animates_the_toggled_section() {
        let mut clock = anim::Clock::new();
        let mut motion = motion();
        // Seed the unfolded projection, then toggle through a reconcile on the
        // same surface identity: that is the live-projection path.
        motion.seed((), &sections());
        let mut folded = sections();
        assert!(folded.toggle_fold(1));
        motion.reconcile((), &folded, &clock);
        clock.now = 0.08;
        let a = motion.fold_progress("A", &clock);
        let b = motion.fold_progress("B", &clock);
        assert_eq!(a, 0.0, "the untouched section stays unfolded");
        assert!(b > 0.0 && b < 1.0, "the toggled section is mid-fold: {b}");
        // Unknown labels read settled unfolded; the view can ask for any
        // header without a lookup of its own.
        assert_eq!(motion.fold_progress("missing", &clock), 0.0);
    }
}

#[cfg(test)]
mod scroll_memory_key_tests {
    use super::page_key;
    use crate::ui::state::{ArtistScope, ArtistView};
    use crate::ui::{PageDescriptor, PageKind};

    #[test]
    fn scroll_memory_keys_are_scoped_to_the_artist_view() {
        let artist = PageDescriptor::new(PageKind::Artist, "ar");
        let albums_year = Some(ArtistView::default());
        let albums_name = Some(ArtistView::new(ArtistScope::Albums, 1));
        let songs_year = Some(ArtistView::new(ArtistScope::Songs, 0));
        assert_eq!(
            page_key(&artist, albums_year),
            page_key(&artist.clone(), albums_year)
        );
        assert_ne!(
            page_key(&artist, albums_year),
            page_key(&artist.clone(), albums_name),
            "the order is part of the artist scroll key"
        );
        assert_ne!(
            page_key(&artist, albums_year),
            page_key(&artist.clone(), songs_year),
            "the sub-scope is part of the artist scroll key"
        );
        // Non-artist pages keep the pre-R2 key, so their scroll memory stays
        // compatible with earlier sessions.
        let album = PageDescriptor::new(PageKind::Album, "al");
        assert_eq!(page_key(&album, None), "album:al");
    }
}

#[cfg(test)]
mod shift_routing_tests {
    use super::app::actions::{ShiftAxis, ShiftOverlays, ShiftRoute, ShiftTarget, shift_target};
    use crate::ui::state::{ArtistScope, ArtistView};
    use crate::ui::{PageKind, Scope};

    fn artist_route() -> ShiftRoute {
        ShiftRoute {
            page_kind: Some(PageKind::Artist),
            artist_view: Some(ArtistView::default()),
            ..ShiftRoute::default()
        }
    }

    fn route_for(kind: PageKind) -> ShiftRoute {
        ShiftRoute {
            page_kind: Some(kind),
            ..ShiftRoute::default()
        }
    }

    #[test]
    fn shift_hjkl_on_an_artist_page_only_changes_the_artist_view() {
        let route = artist_route();
        // `Shift-J`/`Shift-K` switch sub-scope and reset that scope's order.
        assert_eq!(
            shift_target(&route, ShiftAxis::Scope, true),
            ShiftTarget::Artist(ArtistView::new(ArtistScope::Songs, 0))
        );
        assert_eq!(
            shift_target(&route, ShiftAxis::Scope, false),
            ShiftTarget::Artist(ArtistView::new(ArtistScope::Songs, 0))
        );
        // `Shift-L`/`Shift-H` cycle the active scope's order.
        assert_eq!(
            shift_target(&route, ShiftAxis::Order, true),
            ShiftTarget::Artist(ArtistView::new(ArtistScope::Albums, 1))
        );
        assert_eq!(
            shift_target(&route, ShiftAxis::Order, false),
            ShiftTarget::Artist(ArtistView::new(
                ArtistScope::Albums,
                crate::library::ARTIST_ALBUM_ORDERS.len() - 1
            ))
        );
        // The decision never names the library surface, whatever its scope is.
        for scope in Scope::ALL {
            let route = ShiftRoute {
                library_scope: scope,
                ..artist_route()
            };
            for axis in [ShiftAxis::Scope, ShiftAxis::Order] {
                for next in [true, false] {
                    assert!(
                        matches!(shift_target(&route, axis, next), ShiftTarget::Artist(_)),
                        "artist page {axis:?} next={next} must not touch the library view"
                    );
                }
            }
        }
    }

    #[test]
    fn artist_sub_scope_switch_starts_at_that_scopes_default_order() {
        let songs = ShiftRoute {
            artist_view: Some(ArtistView::new(ArtistScope::Songs, 3)),
            ..artist_route()
        };
        assert_eq!(
            shift_target(&songs, ShiftAxis::Scope, true),
            ShiftTarget::Artist(ArtistView::new(ArtistScope::Albums, 0)),
            "switching back to Albums resets to the default Year order"
        );
        assert_eq!(
            shift_target(&songs, ShiftAxis::Scope, false),
            ShiftTarget::Artist(ArtistView::new(ArtistScope::Albums, 0))
        );
        // Order cycling inside Songs wraps the song vocabulary.
        assert_eq!(
            shift_target(&songs, ShiftAxis::Order, true),
            ShiftTarget::Artist(ArtistView::new(ArtistScope::Songs, 4))
        );
        assert_eq!(
            shift_target(&songs, ShiftAxis::Order, false),
            ShiftTarget::Artist(ArtistView::new(ArtistScope::Songs, 2))
        );
    }

    #[test]
    fn non_artist_pages_are_safe_noops() {
        for kind in [PageKind::Album, PageKind::Playlist, PageKind::Radio] {
            let route = route_for(kind);
            for axis in [ShiftAxis::Scope, ShiftAxis::Order] {
                for next in [true, false] {
                    assert_eq!(
                        shift_target(&route, axis, next),
                        ShiftTarget::Ignore,
                        "{kind:?} {axis:?} next={next} must not mutate the hidden library"
                    );
                }
            }
        }
        // A page that claims to be an artist but carries no view (defensive:
        // `PageState` always sets one) must not panic or fall through to the
        // library either.
        let viewless = route_for(PageKind::Artist);
        assert_eq!(
            shift_target(&viewless, ShiftAxis::Order, true),
            ShiftTarget::Ignore
        );
    }

    #[test]
    fn closed_search_regression_does_not_steal_shift_hjkl() {
        // `on_back` closes the overlay but keeps the cached search rows: the
        // old `self.search.is_some()` guard then hijacked Shift-H/L.
        let route = ShiftRoute {
            search_open: false,
            search_loaded: true,
            ..ShiftRoute::default()
        };
        assert_eq!(
            shift_target(&route, ShiftAxis::Order, true),
            ShiftTarget::LibraryOrder(true)
        );
        assert_eq!(
            shift_target(&route, ShiftAxis::Order, false),
            ShiftTarget::LibraryOrder(false)
        );
        assert_eq!(
            shift_target(&route, ShiftAxis::Scope, true),
            ShiftTarget::LibraryScope(Scope::Songs)
        );
        // On an open page it must reach the page, not the cached search.
        let page = ShiftRoute {
            search_open: false,
            search_loaded: true,
            ..artist_route()
        };
        assert_eq!(
            shift_target(&page, ShiftAxis::Order, true),
            ShiftTarget::Artist(ArtistView::new(ArtistScope::Albums, 1))
        );
    }

    #[test]
    fn open_search_owns_the_order_axis() {
        let route = ShiftRoute {
            search_open: true,
            search_loaded: true,
            ..ShiftRoute::default()
        };
        assert_eq!(
            shift_target(&route, ShiftAxis::Order, true),
            ShiftTarget::SearchScope(1)
        );
        assert_eq!(
            shift_target(&route, ShiftAxis::Order, false),
            ShiftTarget::SearchScope(-1)
        );
        assert_eq!(
            shift_target(&route, ShiftAxis::Scope, true),
            ShiftTarget::Ignore,
            "the search has no sub-scope axis for these keys"
        );
        assert_eq!(
            shift_target(&route, ShiftAxis::Scope, false),
            ShiftTarget::Ignore
        );
        // A search that was never loaded falls through to the surface below.
        let empty = ShiftRoute {
            search_open: true,
            search_loaded: false,
            ..ShiftRoute::default()
        };
        assert_eq!(
            shift_target(&empty, ShiftAxis::Order, true),
            ShiftTarget::LibraryOrder(true)
        );
    }

    #[test]
    fn every_overlay_blocks_shift_hjkl() {
        let overlays = [
            (
                "login",
                ShiftOverlays {
                    login: true,
                    ..ShiftOverlays::default()
                },
            ),
            (
                "settings",
                ShiftOverlays {
                    settings: true,
                    ..ShiftOverlays::default()
                },
            ),
            (
                "description",
                ShiftOverlays {
                    description: true,
                    ..ShiftOverlays::default()
                },
            ),
            (
                "command line",
                ShiftOverlays {
                    command_line: true,
                    ..ShiftOverlays::default()
                },
            ),
            (
                "line search",
                ShiftOverlays {
                    line_search: true,
                    ..ShiftOverlays::default()
                },
            ),
            (
                "lyrics overlay",
                ShiftOverlays {
                    lyrics: true,
                    ..ShiftOverlays::default()
                },
            ),
            (
                "fullscreen",
                ShiftOverlays {
                    fullscreen: true,
                    ..ShiftOverlays::default()
                },
            ),
            (
                "queue",
                ShiftOverlays {
                    queue: true,
                    ..ShiftOverlays::default()
                },
            ),
        ];
        for (name, overlays) in overlays {
            // Guard even when a page/search sits behind the overlay.
            let route = ShiftRoute {
                overlays,
                search_open: true,
                search_loaded: true,
                ..artist_route()
            };
            for axis in [ShiftAxis::Scope, ShiftAxis::Order] {
                for next in [true, false] {
                    assert_eq!(
                        shift_target(&route, axis, next),
                        ShiftTarget::Ignore,
                        "{name} must swallow {axis:?} next={next}"
                    );
                }
            }
        }
    }

    #[test]
    fn artist_order_cycling_skips_downloaded_when_the_scope_has_no_downloads() {
        use crate::model::ArtistAvailability;

        let index = |orders: &[&str], label: &str| {
            orders
                .iter()
                .position(|order| *order == label)
                .expect("order label")
        };
        let albums_recent = ArtistView::new(
            ArtistScope::Albums,
            index(&crate::library::ARTIST_ALBUM_ORDERS, "Recent"),
        );
        let albums_route = |view, availability| ShiftRoute {
            artist_availability: availability,
            ..ShiftRoute {
                page_kind: Some(PageKind::Artist),
                artist_view: Some(view),
                ..ShiftRoute::default()
            }
        };
        let unavailable_albums = ArtistAvailability {
            albums: false,
            songs: true,
        };
        assert_eq!(
            shift_target(
                &albums_route(albums_recent, unavailable_albums),
                ShiftAxis::Order,
                true
            ),
            ShiftTarget::Artist(ArtistView::new(ArtistScope::Albums, 0)),
            "Recent -> Year wraps past unavailable Downloaded"
        );
        assert_eq!(
            shift_target(
                &albums_route(ArtistView::new(ArtistScope::Albums, 0), unavailable_albums),
                ShiftAxis::Order,
                false
            ),
            ShiftTarget::Artist(albums_recent),
            "Year -> Recent skips Downloaded in reverse too"
        );
        assert_eq!(
            shift_target(
                &albums_route(albums_recent, ArtistAvailability::ALL),
                ShiftAxis::Order,
                true
            ),
            ShiftTarget::Artist(ArtistView::new(ArtistScope::Albums, 3)),
            "an available album scope keeps the full wrap"
        );

        // Availability is per sub-scope: Songs keeps Downloaded even when
        // Albums has no downloaded rows.
        let songs_recent = ArtistView::new(
            ArtistScope::Songs,
            index(&crate::library::ARTIST_SONG_ORDERS, "Recent"),
        );
        let songs_route = |availability| ShiftRoute {
            artist_availability: availability,
            ..ShiftRoute {
                page_kind: Some(PageKind::Artist),
                artist_view: Some(songs_recent),
                ..ShiftRoute::default()
            }
        };
        assert_eq!(
            shift_target(&songs_route(unavailable_albums), ShiftAxis::Order, true),
            ShiftTarget::Artist(ArtistView::new(
                ArtistScope::Songs,
                crate::library::ARTIST_SONG_ORDERS.len() - 1
            ))
        );
        let unavailable_songs = ArtistAvailability {
            albums: true,
            songs: false,
        };
        assert_eq!(
            shift_target(&songs_route(unavailable_songs), ShiftAxis::Order, true),
            ShiftTarget::Artist(ArtistView::new(ArtistScope::Songs, 0)),
            "Songs Recent -> Album wraps past unavailable Downloaded"
        );
    }

    #[test]
    fn home_shift_walks_the_library_scope_and_order() {
        let route = ShiftRoute {
            library_scope: Scope::Artists,
            ..ShiftRoute::default()
        };
        assert_eq!(
            shift_target(&route, ShiftAxis::Scope, true),
            ShiftTarget::LibraryScope(Scope::Playlists)
        );
        assert_eq!(
            shift_target(&route, ShiftAxis::Scope, false),
            ShiftTarget::LibraryScope(Scope::Songs)
        );
        assert_eq!(
            shift_target(&route, ShiftAxis::Order, true),
            ShiftTarget::LibraryOrder(true)
        );
        assert_eq!(
            shift_target(&route, ShiftAxis::Order, false),
            ShiftTarget::LibraryOrder(false)
        );
    }
}

#[cfg(test)]
mod artist_filter_strip_tests {
    use crate::ui::page_profile;
    use crate::ui::state::{ArtistScope, ArtistView};

    /// Both scopes × every order vocabulary: the strip's title/hint/order pill
    /// come from the same `ArtistView` the Shift keys and payload use.
    #[test]
    fn filter_strip_labels_cover_every_scope_and_order() {
        for (scope, orders) in [
            (
                ArtistScope::Albums,
                &crate::library::ARTIST_ALBUM_ORDERS[..],
            ),
            (ArtistScope::Songs, &crate::library::ARTIST_SONG_ORDERS[..]),
        ] {
            for (index, expected) in orders.iter().enumerate() {
                let view = ArtistView::new(scope, index);
                let labels = page_profile::artist_filter_labels(view);
                assert_eq!(
                    labels.scope,
                    scope.label(),
                    "{scope:?}/{expected}: scope title"
                );
                assert_eq!(
                    labels.scope_hint, "(Shift-J/K) cycle filter",
                    "{scope:?}/{expected}: cycle hint"
                );
                assert_eq!(
                    labels.order,
                    format!("Shift-H / Shift-L  /  {expected}"),
                    "{scope:?}/{expected}: order pill"
                );
            }
        }
    }

    /// Both scopes × filtered/unfiltered: the empty state must name the active
    /// sub-scope and, when the downloaded filter is on, the filter itself.
    #[test]
    fn empty_copy_names_the_scope_and_the_downloaded_filter() {
        for (scope, plain, filtered) in [
            (
                ArtistScope::Albums,
                "No albums by this artist",
                "No downloaded albums by this artist",
            ),
            (
                ArtistScope::Songs,
                "No songs by this artist",
                "No downloaded songs by this artist",
            ),
        ] {
            for order in 0..crate::library::orders_for_artist_scope(scope).len() {
                let view = ArtistView::new(scope, order);
                assert_eq!(
                    page_profile::artist_empty_text(view, false),
                    plain,
                    "{scope:?} order {order}: unfiltered copy"
                );
                assert_eq!(
                    page_profile::artist_empty_text(view, true),
                    filtered,
                    "{scope:?} order {order}: downloaded copy"
                );
            }
        }
    }

    /// The strip's offline badge/copy and the backend payload share one filter
    /// predicate: offline filters every order, `Downloaded` filters online too.
    #[test]
    fn downloaded_filter_predicate_mirrors_the_payload() {
        let year = ArtistView::new(ArtistScope::Albums, 0);
        assert_eq!(year.order_label(), "Year");
        assert!(!page_profile::artist_downloaded_only(false, year));
        assert!(
            page_profile::artist_downloaded_only(true, year),
            "offline filters every order"
        );

        let downloaded_index = crate::library::ARTIST_ALBUM_ORDERS
            .iter()
            .position(|order| *order == crate::library::DOWNLOADED_ORDER)
            .expect("the album scope offers Downloaded");
        let downloaded = ArtistView::new(ArtistScope::Albums, downloaded_index);
        assert!(
            page_profile::artist_downloaded_only(false, downloaded),
            "the Downloaded order filters while online"
        );

        let songs_downloaded = ArtistView::new(
            ArtistScope::Songs,
            crate::library::ARTIST_SONG_ORDERS.len() - 1,
        );
        assert_eq!(
            songs_downloaded.order_label(),
            crate::library::DOWNLOADED_ORDER
        );
        assert!(page_profile::artist_downloaded_only(
            false,
            songs_downloaded
        ));
    }
}

#[cfg(test)]
mod artist_page_install_tests {
    use super::*;

    use crate::ui::state::{ArtistView, PageState};

    fn headers(page: &PageState) -> Vec<String> {
        page.sections
            .iter()
            .map(|section| section.label.clone())
            .collect()
    }

    /// Full-DB version of the state-level rebuild test (S5 keeps the synthetic
    /// one): the bridge ships the same single album row for a 1-album artist
    /// under `Year` and `Name` but different backend sections, and
    /// `install_payload` must rebuild the projection. The old early-return
    /// guard on equal rows left the `Year` header over a `Name` ordering.
    #[tokio::test]
    async fn one_album_year_to_name_rebuilds_the_payload_projection() {
        let dbs = crate::test::artist_page::one_album_artist_dbs().await;
        let descriptor = PageDescriptor::new(PageKind::Artist, "ar1");
        let year_view: ArtistView = crate::test::artist_page::album_view("Year");
        let name_view: ArtistView = crate::test::artist_page::album_view("Name");
        let year = crate::bridge::artist_page_data(&dbs, &descriptor, year_view, false)
            .await
            .expect("Year payload");
        let name = crate::bridge::artist_page_data(&dbs, &descriptor, name_view, false)
            .await
            .expect("Name payload");
        assert_eq!(
            year.rows, name.rows,
            "the 1-album artist ships the same row under both orders"
        );
        assert_ne!(
            year.sections, name.sections,
            "the payload identity that triggers the rebuild is the section spans"
        );

        let mut page = PageState::new_with_view(descriptor, Some(year_view));
        page.install_payload(year.header, year.rows, year.artist_view, year.sections);
        assert_eq!(headers(&page), ["2000"]);
        assert_eq!(page.display_len(), 2, "one row plus the Year header");

        page.install_payload(name.header, name.rows, name.artist_view, name.sections);
        assert_eq!(
            page.artist_view,
            Some(name_view),
            "the page adopts the new artist view"
        );
        assert_eq!(headers(&page), ["K"], "the projection rebuilt");
        assert_eq!(page.display_len(), 2, "one row plus the Name header");
    }
}
