//! Album/artist/playlist/radio page view.

use super::super::*;
use crate::ui::widgets::row_box;

impl AppRoot {
    pub(in crate::ui) fn page_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let Some(page) = self.page.as_ref() else {
            return div().flex().flex_1().into_any_element();
        };
        let profile = page_profile::PageProfile::for_descriptor(&page.descriptor);
        let row_flags = profile.row_flags;
        let window = metrics::WindowLayout::new(self.win_w, self.win_h);
        let layout = window.page();
        // The page hero paints at hundreds of pixels: use the untouched
        // original art, never the row thumbnail or a resized display copy.
        let cover = if profile.collage {
            None
        } else {
            CoverRole::Hero.source(&page.header.cover_url, &page.header.cover_remote)
        };
        // The row thumbnail is already on disk: paint it immediately while
        // the untouched original decodes to the hero size.
        let cover_preview = if profile.collage {
            None
        } else {
            CoverRole::Row.source(&page.header.cover_url, &page.header.cover_remote)
        };

        if page.loading && page.rows.is_empty() {
            return self.page_state_view(page, "Loading…".into(), 15.0);
        }
        if let Some(error) = &page.error {
            return self.page_state_view(page, error.clone().into(), 13.0);
        }

        let count = page.rows.len();
        if count == 0 {
            // Artist pages name the active sub-scope and downloaded filter; every
            // other page kind keeps its static profile copy.
            let message = match page.artist_view {
                Some(view) => page_profile::artist_empty_text(
                    view,
                    page_profile::artist_downloaded_only(self.connection_offline, view),
                ),
                None => profile.empty_text,
            };
            return self.page_state_view(page, message.into(), 15.0);
        }

        let render_cover = |side: f32| -> gpui::AnyElement {
            if side <= 0.0 {
                return div().into_any_element();
            }
            if profile.collage {
                // Collage panes sit on the hero and must use the untouched
                // provider original, not the 320 px row thumbnail (which
                // visibly softens at this size).
                let sources = page
                    .header
                    .collage
                    .iter()
                    .enumerate()
                    .map(|(index, url)| {
                        CoverRole::Collage.source(
                            url,
                            page.header
                                .collage_remote
                                .get(index)
                                .map(String::as_str)
                                .unwrap_or_default(),
                        )
                    })
                    .collect();
                collage_art_from_sources(sources, side, self.image_cache.clone())
            } else {
                self.cover_view(
                    "page-hero",
                    0,
                    cover.clone(),
                    cover_preview.clone(),
                    side,
                    side,
                    1.0,
                    gpui::ObjectFit::Contain,
                    4.0,
                )
            }
            .into_any_element()
        };

        match layout.mode {
            metrics::PageMode::Stacked => div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .w_full()
                .child(
                    div()
                        .absolute()
                        .top(px(layout.margin_y))
                        .left(px(layout.margin_x))
                        .right(px(layout.margin_x))
                        .h(px(layout.hero_art))
                        .flex()
                        .justify_center()
                        .overflow_hidden()
                        .child(render_cover(layout.hero_art)),
                )
                .child(div().w_full().h(px(layout.header_h)))
                .child(
                    div()
                        .flex_1()
                        .w_full()
                        .min_h_0()
                        .px(px(layout.margin_x))
                        .child(self.page_rows(cx, row_flags, layout.list_pad)),
                )
                .into_any_element(),
            metrics::PageMode::Split => div()
                .flex()
                .flex_row()
                .flex_1()
                .w_full()
                .min_h_0()
                .gap(px(layout.gap))
                .px(px(layout.margin_x))
                .py(px(layout.margin_y))
                .child(
                    div()
                        .w(px(layout.cover_w))
                        .h_full()
                        .flex()
                        // The cover is a page anchor, not a floating tile: it
                        // starts on the same top edge as the row list.
                        .items_start()
                        .justify_center()
                        .overflow_hidden()
                        .child(render_cover(layout.cover_art())),
                )
                .child(
                    div()
                        .w(px(layout.list_w))
                        .min_w_0()
                        .h_full()
                        .child(self.page_rows(cx, row_flags, layout.list_pad)),
                )
                .into_any_element(),
            metrics::PageMode::RowsOnly => div()
                .flex_1()
                .w_full()
                .min_h_0()
                .px(px(layout.margin_x))
                .child(self.page_rows(cx, row_flags, layout.list_pad))
                .into_any_element(),
        }
    }

    /// A page's centered status block (`loading`, `error`, empty rows). Artist
    /// pages keep the filter strip visible above it so a failed or
    /// downloaded-empty view still shows the `Shift-J/K` sub-scope and
    /// `Shift-H/L` order hints; every other page kind paints exactly the same
    /// element it did before the strip existed.
    fn page_state_view(
        &self,
        page: &PageState,
        message: gpui::SharedString,
        text_size: f32,
    ) -> gpui::AnyElement {
        let is_artist = page.descriptor.kind == PageKind::Artist;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .when(is_artist, |this| this.child(self.artist_filter_bar(page)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_size(px(text_size))
                    .text_color(rgb(palette::on_surface_variant()))
                    .child(message),
            )
            .into_any_element()
    }

    /// The artist page's filter/order strip, mirroring the main library strip
    /// (`views/library.rs::list`): the active sub-scope (`Shift-J/K`), the
    /// offline badge, the selection count and the order pill (`Shift-H/L`).
    fn artist_filter_bar(&self, page: &PageState) -> impl IntoElement {
        let labels = page_profile::artist_filter_labels(page.artist_view.unwrap_or_default());
        let selection_count = self.page_selection_data(false).len();
        let offline = self.connection_offline;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .w_full()
            .h(px(72.0))
            .px_2()
            .child(
                div()
                    .text_size(px(26.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(labels.scope),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(palette::on_surface_variant()))
                    .child(labels.scope_hint),
            )
            .when(offline, |this| {
                this.child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded_full()
                        .bg(rgb(palette::tertiary_container()))
                        .text_size(px(11.0))
                        .text_color(rgb(palette::on_tertiary_container()))
                        .child("Offline · downloads only"),
                )
            })
            .child(div().flex_1())
            .child(icon(
                "outline-shuffle.svg",
                14.0,
                palette::on_surface_variant(),
            ))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(palette::on_surface_variant()))
                    .child(labels.order),
            )
            .when(selection_count > 0, |this| {
                this.child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded_full()
                        .bg(rgb(palette::primary()))
                        .text_size(px(11.0))
                        .text_color(rgb(palette::on_primary()))
                        .child(selection_count.to_string()),
                )
            })
    }

    /// The one page row list. Stacked and split modes only change its parent;
    /// the uniform list id, scroll handle and row builder stay identical.
    fn page_rows(
        &self,
        cx: &Context<Self>,
        row_flags: page_profile::RowFlags,
        list_pad: f32,
    ) -> impl IntoElement {
        let scroll = self.page_scroll_modal.handle.clone();
        let ellipsis = self.page.as_ref().and_then(|page| {
            let content_h = page.sections.total_height(
                self.page_scroll_modal.row_h,
                self.page_scroll_modal.header_h,
            );
            empty_space_ellipsis_overlay(
                self.page_scroll_modal.viewport_height(),
                content_h,
                -self.page_scroll_modal.current_y(&page.sections),
            )
        });
        let list = div()
            .relative()
            .h_full()
            .w_full()
            .on_scroll_wheel(cx.listener(|this, _, _, _| {
                this.page_scroll_modal.on_wheel();
                // A wheel gesture cancels the animated follow, including a fold
                // follow still waiting for its post-prepaint frame.
                this.pending_fold_follow = None;
            }))
            .child(
                list(
                    scroll,
                    cx.processor(move |this, display_index: usize, _window, cx| {
                        let row_h = this.page_scroll_modal.row_h;
                        let fonts = this.visuals.fonts;
                        let line_query: gpui::SharedString =
                            this.line_search.query().to_string().into();
                        let Some(page) = this.page.as_ref() else {
                            return div().into_any_element();
                        };
                        let Some(display_slot) = page.display_slot(display_index) else {
                            return div().into_any_element();
                        };
                    let index = match display_slot {
                        DisplaySlot::Header {
                            section_idx,
                            section,
                            ..
                        } => {
                            let selected = display_index == page.list.cursor;
                            let hovered =
                                this.hovered_section == Some((SectionSurface::Page, display_index));
                            let hover_fill = row_hover_fill(
                                &this.page_hover_fill,
                                &this.clock,
                                display_index,
                                selected,
                                hovered,
                            );
                            let header = section_header_row(SectionHeaderPaint {
                                section_idx,
                                section,
                                fold_progress: this
                                    .page_fold_motion
                                    .fold_progress(&section.label, &this.clock),
                                // A fold retracts the headers painted below
                                // it exactly like the data rows.
                                settle: this.page_fold_motion.settle_state(
                                    display_index,
                                    row_h,
                                    &this.clock,
                                ),
                                foldable: true,
                                selected,
                                hovered,
                                hover_fill,
                                surface: SectionSurface::Page,
                                fonts,
                            });
                            return header
                                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                    target_row_hover_fill(
                                        &mut this.page_hover_fill,
                                        &this.clock,
                                        display_index,
                                        selected,
                                        *hovered,
                                    );
                                    if *hovered {
                                        this.hovered_section =
                                            Some((SectionSurface::Page, display_index));
                                    } else if this.hovered_section
                                        == Some((SectionSurface::Page, display_index))
                                    {
                                        this.hovered_section = None;
                                    }
                                    cx.notify();
                                }))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.status_focus = None;
                                    this.select_page_display(display_index);
                                    this.toggle_page_fold(section_idx, false);
                                    cx.notify();
                                }))
                                .into_any_element();
                        }
                        DisplaySlot::Item(index) => index,
                    };
                    let Some(row) = page.rows.get(index) else {
                        return div().into_any_element();
                    };
                    let selected = display_index == page.list.cursor
                        || page
                            .list
                            .selection
                            .contains(page.list.cursor, display_index);
                    let cover = page.cover(index);
                    let hovered = this.hovered_page == Some(index);
                    let hover_fill = row_hover_fill(
                        &this.page_hover_fill,
                        &this.clock,
                        index,
                        selected,
                        hovered,
                    );
                    let (scale, text_scale) = this.row_emphasis(
                        LineSurface::Page,
                        this.page_generation as usize,
                        index,
                        selected,
                    );
                    let cover_scale = this.visuals.row_cover_scale(scale);
                    let emphasis = this.visuals.row_text_emphasis(text_scale);
                    let box_ = row_box(SectionSurface::Page, row_h);
                    // Fold reveal/settle is painted inside the fixed row box;
                    // the outer height/margin must keep matching the
                    // `uniform_list` stride.
                    let transform = row_fold_transform(
                        &this.page_fold_motion,
                        &page.sections,
                        index,
                        display_index,
                        row_h,
                        &this.clock,
                    );
                    fold_row(
                        div()
                            .id(gpui::ElementId::named_usize(
                                if selected {
                                    "page-row-selected"
                                } else {
                                    "page-row"
                                },
                                index,
                            ))
                            .w_full()
                            .flex()
                            .items_center()
                            .h(px(box_.height))
                            .mt(px(box_.margin_top))
                            .px_3()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(row_bg_color(selected, hover_fill))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                target_row_hover_fill(
                                    &mut this.page_hover_fill,
                                    &this.clock,
                                    index,
                                    selected,
                                    *hovered,
                                );
                                if *hovered {
                                    this.hovered_page = Some(index);
                                } else if this.hovered_page == Some(index) {
                                    this.hovered_page = None;
                                }
                                cx.notify();
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.status_focus = None;
                                this.select_page_display(display_index);
                                this.follow_page(true);
                                this.activate_page_cursor();
                                cx.notify();
                            })),
                        transform,
                        this.row_content(
                            row,
                            cover,
                            &line_query,
                            RowPaint {
                                flags: row_flags,
                                surface: LineSurface::Page,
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
                .pt(px(list_pad))
                .pb(px(list_pad))
                .h_full()
                .w_full(),
            )
            .children(ellipsis);

        let Some(page) = self.page.as_ref() else {
            return list.into_any_element();
        };
        if page.descriptor.kind != PageKind::Artist {
            return list.into_any_element();
        }
        // Artist pages paint the filter strip above the row list. The list keeps
        // `.flex_1().min_h_0()` inside a full-height column, so the scroll
        // handle measures exactly the list viewport: the strip height is not
        // part of it.
        div()
            .flex()
            .flex_col()
            .h_full()
            .w_full()
            .child(self.artist_filter_bar(page))
            .child(list.flex_1().min_h_0())
            .into_any_element()
    }
}
