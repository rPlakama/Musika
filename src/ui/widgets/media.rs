//! Shared icon, cover and text/presentation helpers.

use super::super::*;
use gpui::SharedString;

const TRANSPORT_BUTTON_BOX_SCALE: f32 = 1.3;

/// Total horizontal width occupied by [`transport_controls`].
pub(crate) fn transport_controls_width(unit: f32, play: f32, spacing: f32) -> f32 {
    2.0 * (unit * TRANSPORT_BUTTON_BOX_SCALE)
        + (play * TRANSPORT_BUTTON_BOX_SCALE)
        + 2.0 * spacing
}

/// Transport button corner radius: subtle 4% rounding.
pub(crate) fn play_button_radius(_playing: bool, box_size: f32) -> f32 {
    box_size * 0.04
}

fn transport_step_button(
    icon_name: &str,
    base: f32,
    scale: f32,
) -> gpui::AnyElement {
    let box_size = base * TRANSPORT_BUTTON_BOX_SCALE;
    let icon_size = base * 0.72 * scale;
    div()
        .flex_none()
        .size(px(box_size))
        .rounded(px(play_button_radius(false, box_size)))
        .bg(rgb(palette::surface_container_high()))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex_none()
                .size(px(icon_size))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(icon_name, icon_size, palette::on_surface())),
        )
        .into_any_element()
}

fn transport_play_button(
    icon_name: &str,
    base: f32,
    playing: bool,
    scale: f32,
) -> gpui::AnyElement {
    let box_size = base * TRANSPORT_BUTTON_BOX_SCALE;
    let icon_size = base * 0.66 * scale;
    // The play triangle's optical centre sits slightly right of its viewBox centre.
    let optical_pl = if playing { 0.0 } else { icon_size * 0.08 };
    div()
        .flex_none()
        .size(px(box_size))
        .rounded(px(play_button_radius(playing, box_size)))
        .bg(rgb(palette::primary()))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex_none()
                .pl(px(optical_pl))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(icon_name, icon_size, palette::on_primary())),
        )
        .into_any_element()
}

fn transport_loading_button(
    icon_name: &str,
    base: f32,
    scale: f32,
    degrees: f32,
) -> gpui::AnyElement {
    let box_size = base * TRANSPORT_BUTTON_BOX_SCALE;
    let icon_size = base * 0.66 * scale;
    div()
        .flex_none()
        .size(px(box_size))
        .rounded(px(play_button_radius(false, box_size)))
        .bg(rgb(palette::primary_container()))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex_none()
                .size(px(icon_size))
                .flex()
                .items_center()
                .justify_center()
                .child(icon_rotated(
                    icon_name,
                    icon_size,
                    palette::on_primary_container(),
                    degrees,
                )),
        )
        .into_any_element()
}

pub(crate) fn highlighted_text(
    text: &str,
    query: &str,
    color: u32,
    current: bool,
) -> gpui::AnyElement {
    let ranges = line_search::match_ranges(query, text);
    if ranges.is_empty() {
        return div()
            .text_color(rgb(color))
            .child(text.to_string())
            .into_any_element();
    }
    let (foreground, background) = if current {
        (palette::on_primary(), palette::primary())
    } else {
        (
            palette::on_primary_container(),
            palette::primary_container(),
        )
    };
    let highlight = HighlightStyle {
        color: Some(rgb(foreground).into()),
        background_color: Some(rgb(background).into()),
        ..Default::default()
    };
    StyledText::new(text.to_string())
        .with_highlights(ranges.into_iter().map(|range| (range, highlight)))
        .into_any_element()
}

pub(crate) fn loading_placeholder(index: usize, row_h: f32) -> gpui::AnyElement {
    let shade = if index.is_multiple_of(2) {
        palette::surface_container_high()
    } else {
        palette::surface_container_highest()
    };
    let muted = palette::surface_container_highest();
    div()
        .w_full()
        .h(px(row_h))
        .flex()
        .items_center()
        .px_1()
        .child(div().size(px(row_h * 0.78)).bg(rgb(shade)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .ml_3()
                .gap_2()
                .child(
                    div()
                        .w(relative(0.44))
                        .h(px((row_h * 0.18).max(6.0)))
                        .rounded_full()
                        .bg(rgb(muted)),
                )
                .child(
                    div()
                        .w(relative(0.26))
                        .h(px((row_h * 0.12).max(4.0)))
                        .rounded_full()
                        .bg(rgb(muted)),
                ),
        )
        .into_any_element()
}

pub(crate) fn loading_skeleton(row_h: f32, count: usize) -> gpui::AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .children((0..count).map(|index| loading_placeholder(index, row_h)))
        .with_animation(
            "loading-skeleton",
            Animation::new(std::time::Duration::from_millis(1200))
                .repeat()
                .with_easing(gpui::ease_in_out),
            |this, delta| {
                let pulse = 0.72 + (1.0 - (delta * 2.0 - 1.0).abs()) * 0.28;
                this.opacity(pulse)
            },
        )
        .into_any_element()
}

pub(crate) fn cover_path(url: &str) -> Option<std::path::PathBuf> {
    COVERS
        .get_or_init(|| std::sync::Mutex::new(covers::CoverStore::new(768)))
        .lock()
        .ok()?
        .row_path(url)
}

/// A cover that may still be only on the provider's stream. Local cache hits
/// use a resolved `file://` path; cold caches fall back to the authenticated
/// `getCoverArt` URL, which GPUI can stream through [`remote_images`].
#[derive(Clone, Debug)]
pub(crate) enum CoverSource {
    Path(std::path::PathBuf),
    Remote(String),
    /// A cached file with a provider URL to try when it does not load.
    Fallback {
        path: std::path::PathBuf,
        remote: String,
    },
}

impl CoverSource {
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Path(path) => path.display().to_string(),
            Self::Remote(url) => url.clone(),
            Self::Fallback { path, remote } => format!("{}|{remote}", path.display()),
        }
    }

    pub(crate) fn resource(&self) -> gpui::Resource {
        match self {
            Self::Path(path) | Self::Fallback { path, .. } => path.clone().into(),
            Self::Remote(url) => gpui::Resource::Uri(gpui::SharedUri::from(url.clone())),
        }
    }

    /// The provider URL to try when a cached file cannot be decoded.
    pub(crate) fn remote_resource(&self) -> Option<gpui::Resource> {
        let url = match self {
            Self::Remote(url) => url,
            Self::Fallback { remote, .. } => remote,
            Self::Path(_) => return None,
        };
        Some(gpui::Resource::Uri(gpui::SharedUri::from(url.clone())))
    }

    /// Attaches the provider URL as a load-time fallback for a cached path.
    ///
    /// A source that is already remote keeps its URL: the fallback is only
    /// meaningful for a local file that can fail to decode.
    pub(crate) fn with_remote_fallback(self, remote: &str) -> Self {
        let Some(remote) = remote_cover(remote) else {
            return self;
        };
        match self {
            Self::Path(path) => Self::Fallback { path, remote },
            other @ (Self::Remote(_) | Self::Fallback { .. }) => other,
        }
    }
}

/// The role a cover surface plays. `Row` intentionally uses the 320 px
/// thumbnail; hero/collage/fullscreen surfaces must use the provider original.
/// Keeping the choice in one enum prevents a surface from silently picking the
/// cheaper source at a large size (the playlist low-resolution regression).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoverRole {
    Row,
    Hero,
    Collage,
}

impl CoverRole {
    pub(crate) fn source(self, url: &str, remote: &str) -> Option<CoverSource> {
        match self {
            Self::Row => cover_source_with_remote(url, remote),
            Self::Hero | Self::Collage => full_cover_source_with_remote(url, remote),
        }
    }
}

/// Temporary diagnostic switch: make every cover surface resolve no source,
/// so the UI paints placeholders and never decodes/uploads cover pixels.
/// Used by the UI memory harness to separate cover cost from row/list cost.
fn covers_disabled() -> bool {
    static DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DISABLED.get_or_init(|| std::env::var("MUSIKA_UI_NO_COVERS").is_ok_and(|value| value == "1"))
}

pub(crate) fn remote_cover(url: &str) -> Option<String> {
    let url = url.trim();
    (url.starts_with("http://") || url.starts_with("https://")).then(|| url.to_string())
}

pub(crate) fn cover_source(url: &str) -> Option<CoverSource> {
    if covers_disabled() {
        return None;
    }
    if let Some(remote) = remote_cover(url) {
        return Some(CoverSource::Remote(remote));
    }
    cover_path(url).map(CoverSource::Path)
}

/// Resolves a cover URL with a provider URL as the fallback for a local file
/// that is missing or fails to load.
pub(crate) fn cover_source_with_remote(url: &str, remote: &str) -> Option<CoverSource> {
    if covers_disabled() {
        return None;
    }
    match cover_source(url) {
        Some(source) => Some(source.with_remote_fallback(remote)),
        None => remote_cover(remote).map(CoverSource::Remote),
    }
}

/// [`full_cover_source`] with the provider URL as the fallback when the local
/// original is missing or cannot be decoded.
///
/// A URL that is already remote is a *row-sized* streaming variant (the bridge
/// resolves missing covers to the provider's 320 px art); a hero must not paint
/// that shortened copy when the provider's original URL is available, so the
/// explicit `remote` URL wins there.
pub(crate) fn full_cover_source_with_remote(url: &str, remote: &str) -> Option<CoverSource> {
    if covers_disabled() {
        return None;
    }
    match cover_path_full(url) {
        Some(path) => Some(CoverSource::Path(path).with_remote_fallback(remote)),
        None => remote_cover(remote)
            .or_else(|| remote_cover(url))
            .map(CoverSource::Remote),
    }
}

/// The untouched file for a local cover URL (`None` for remote/missing ones).
fn cover_path_full(url: &str) -> Option<std::path::PathBuf> {
    COVERS
        .get_or_init(|| std::sync::Mutex::new(covers::CoverStore::new(768)))
        .lock()
        .ok()?
        .original_path(url)
}

/// Resolve a batch of row covers while holding the shared cover store once.
///
/// `Row` values keep their provider URLs; the resolved [`CoverSource`] is built
/// when the row window/page payload is installed, not per frame.
pub(crate) fn cover_sources<'a, I>(rows: I) -> Vec<Option<std::sync::Arc<CoverSource>>>
where
    I: Iterator<Item = (&'a str, &'a str)>,
{
    if covers_disabled() {
        return rows.map(|_| None).collect();
    }
    let mut store = COVERS
        .get_or_init(|| std::sync::Mutex::new(covers::CoverStore::new(768)))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    rows.map(|(url, remote)| {
        let source = match store.row_path(url) {
            Some(path) => Some(CoverSource::Path(path).with_remote_fallback(remote)),
            None => remote_cover(remote).map(CoverSource::Remote),
        };
        source.map(std::sync::Arc::new)
    })
    .collect()
}

fn cached_icon(
    cell: &'static std::sync::OnceLock<SharedString>,
    name: &'static str,
) -> SharedString {
    cell.get_or_init(|| crate::assets::icon(name).into())
        .clone()
}

/// The marks a list row can carry.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct RowMarks {
    pub downloaded: bool,
    pub downloading: bool,
    pub favorite: bool,
}

/// The trailing mark icons for one row, in paint order: pending download,
/// downloaded, favourite. The caller supplies its per-surface id names so the
/// marks keep their own animation identity on each surface. The pending mark
/// spins: it is the same loading glyph as stream buffering, and a download in
/// flight should read as activity rather than as a static "downloaded" glyph.
pub(crate) fn row_mark_icons(
    index: usize,
    pending_id: &'static str,
    downloaded_id: &'static str,
    favorite_id: &'static str,
    marks: RowMarks,
) -> Vec<gpui::AnyElement> {
    let mut icons = Vec::with_capacity(3);
    if marks.downloading {
        icons.push(spinning_icon(
            pending_id,
            index,
            "loading-loop.svg",
            12.0,
            palette::primary(),
        ));
    } else if marks.downloaded {
        icons.push(
            RetainedIcon::new(
                downloaded_id,
                index,
                icon_downloaded(),
                12.0,
                palette::primary(),
            )
            .into_any_element(),
        );
    }
    if marks.favorite {
        icons.push(
            RetainedIcon::new(
                favorite_id,
                index,
                icon_favorite(),
                12.0,
                palette::tertiary(),
            )
            .into_any_element(),
        );
    }
    icons
}

/// Row mark: downloaded.
pub(crate) fn icon_downloaded() -> SharedString {
    static CELL: std::sync::OnceLock<SharedString> = std::sync::OnceLock::new();
    cached_icon(&CELL, "outline-download.svg")
}

/// Row mark: favourite.
pub(crate) fn icon_favorite() -> SharedString {
    static CELL: std::sync::OnceLock<SharedString> = std::sync::OnceLock::new();
    cached_icon(&CELL, "baseline-favorite.svg")
}

/// Playlist/Radio mosaic: golden-ratio panes for any number of distinct
/// covers. Each pane paints through the shared [`CoverImage`] element, so a
/// cover repeated elsewhere in the UI uses the same decoded cache instance.
pub(crate) fn collage_art_from_sources(
    sources: Vec<Option<CoverSource>>,
    side: f32,
    cache: gpui::Entity<crate::ui::image_cache::BoundedImageCache>,
) -> gpui::AnyElement {
    use crate::ui::widgets::cover_image::CoverImage;

    let mut mosaic = div()
        .relative()
        .size(px(side))
        .overflow_hidden()
        .bg(rgb(palette::surface_container_high()));
    if sources.is_empty() {
        mosaic = mosaic.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px((side * 0.16).max(28.0)))
                .text_color(rgb(palette::on_surface_variant()))
                .child("♪"),
        );
        return mosaic.into_any_element();
    }

    for (index, (pane, source)) in collage::panes(side, sources.len())
        .into_iter()
        .zip(sources)
        .enumerate()
    {
        let content = match source {
            Some(source) => CoverImage::new(
                "collage-pane",
                index,
                Some(std::sync::Arc::new(source)),
                cache.clone(),
                pane.w,
                pane.h,
                1.0,
                gpui::ObjectFit::Cover,
                0.0,
            )
            .into_any_element(),
            None => div()
                .size_full()
                .bg(rgb(palette::surface_container_highest()))
                .into_any_element(),
        };
        mosaic = mosaic.child(
            div()
                .absolute()
                .left(px(pane.x))
                .top(px(pane.y))
                .w(px(pane.w))
                .h(px(pane.h))
                .overflow_hidden()
                .child(content),
        );
    }
    mosaic.into_any_element()
}

/// The scroll-memory key of one page. Artist pages carry their sub-scope and
/// order so switching `Albums/Year <- Albums/Name <- Songs/Year` never reuses
/// another view's remembered row; every other page kind has one key.
pub(crate) fn page_key(
    descriptor: &PageDescriptor,
    artist_view: Option<crate::model::ArtistView>,
) -> String {
    match artist_view {
        Some(view) => format!(
            "{}:{}:{}:{}",
            descriptor.kind.api_kind(),
            descriptor.id,
            view.scope.key(),
            view.order_label()
        ),
        None => format!("{}:{}", descriptor.kind.api_kind(), descriptor.id),
    }
}

pub(crate) fn format_time(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub(crate) fn repeat_label(repeat: crate::player::Repeat) -> &'static str {
    match repeat {
        crate::player::Repeat::Off => "off",
        crate::player::Repeat::One => "one",
        crate::player::Repeat::All => "all",
    }
}

pub(crate) fn icon(name: &str, size: f32, color: u32) -> gpui::AnyElement {
    let path = crate::assets::icon(name);
    svg()
        .path(path)
        .size(px(size))
        .text_color(rgb(color))
        .into_any_element()
}

/// A continuously rotating loading glyph.
///
/// The same `loading-loop.svg` is used for stream buffering and for a pending
/// download; the animation element requests its own redraws, so list rows, the
/// page-bar download chip and fullscreen marks spin without a manual clock
/// angle or a surface-specific frame request. `id_name`/`index` keep each
/// spinner's animation state distinct on its surface.
pub(crate) fn spinning_icon(
    id_name: &'static str,
    index: usize,
    name: &str,
    size: f32,
    color: u32,
) -> gpui::AnyElement {
    let path = crate::assets::icon(name);
    svg()
        .path(path)
        .size(px(size))
        .text_color(rgb(color))
        .with_animation(
            gpui::ElementId::named_usize(id_name, index),
            Animation::new(std::time::Duration::from_millis(900)).repeat(),
            |icon, delta| {
                icon.with_transformation(gpui::Transformation::rotate(gpui::radians(
                    delta * std::f32::consts::TAU,
                )))
            },
        )
        .into_any_element()
}

pub(crate) fn icon_rotated(name: &str, size: f32, color: u32, degrees: f32) -> gpui::AnyElement {
    let path = crate::assets::icon(name);
    svg()
        .path(path)
        .size(px(size))
        .text_color(rgb(color))
        .with_transformation(gpui::Transformation::rotate(gpui::radians(
            degrees.to_radians(),
        )))
        .into_any_element()
}

/// The three transport buttons every player surface shows. The play/pause
/// branch, the loading spinner and the shared glyph names live here once
/// instead of in each view; `scales` are the press animations.
pub(crate) fn transport_controls(
    state: crate::player::State,
    loading: bool,
    loading_angle: f32,
    scales: [f32; 3],
    unit: f32,
    play: f32,
    spacing: f32,
) -> gpui::AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(spacing))
        .child(transport_step_button(
            crate::assets::ICON_PREVIOUS,
            unit,
            scales[0],
        ))
        .child(if loading {
            transport_loading_button("loading-loop.svg", play, scales[1], loading_angle)
        } else {
            let playing = state == crate::player::State::Playing;
            transport_play_button(
                if playing {
                    crate::assets::ICON_PAUSE
                } else {
                    crate::assets::ICON_PLAY
                },
                play,
                playing,
                scales[1],
            )
        })
        .child(transport_step_button(
            crate::assets::ICON_NEXT,
            unit,
            scales[2],
        ))
        .into_any_element()
}

/// The playback progress bar, including the held-seek ghost band. The caller
/// positions/sizes the returned bar; `rounded` keeps the fullscreen strip's
/// pill shape while the bottom thin strip stays square.
pub(crate) fn progress_bar(
    progress: f32,
    ghost: Option<(f32, f32)>,
    height: f32,
    rounded: bool,
) -> gpui::Div {
    div()
        .relative()
        .w_full()
        .h(px(height))
        .bg(rgb(palette::surface_container_high()))
        .when(rounded, |this| this.rounded_full())
        .child(
            div()
                .h_full()
                .w(relative(progress))
                .bg(rgb(palette::primary()))
                .when(rounded, |this| this.rounded_full()),
        )
        .when_some(ghost, |this, (start, length)| {
            this.child(
                div()
                    .absolute()
                    .top_0()
                    .left(relative(start))
                    .h_full()
                    .w(relative(length))
                    .bg(rgb(palette::primary()))
                    .opacity(0.30)
                    .when(rounded, |this| this.rounded_full()),
            )
        })
}

/// The flat volume meter shared by the player bar and the fullscreen transport.
/// The caller sizes the returned bar (`.flex_1()` or a fixed width); the fill
/// keeps the current level visible in grey while the output is muted.
pub(crate) fn volume_meter(volume: f64, muted: bool) -> gpui::Div {
    div()
        .h(px(3.0))
        .min_w_0()
        .rounded_full()
        .overflow_hidden()
        .bg(rgb(palette::surface_container_high()))
        .child(
            div()
                .h_full()
                .w(relative((volume / 100.0).clamp(0.0, 1.0) as f32))
                .rounded_full()
                .bg(rgb(volume_fill_color(muted))),
        )
}

/// Fill colour of a volume meter: primary normally, dimmed grey while muted.
pub(crate) fn volume_fill_color(muted: bool) -> u32 {
    if muted {
        palette::outline()
    } else {
        palette::primary()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_cover_source_prefers_the_original_over_the_row_thumbnail() {
        let dir = std::env::temp_dir().join(format!(
            "musika-cover-source-{}-{}",
            std::process::id(),
            crate::consts::now_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let original = dir.join("cover.jpg");
        let thumb = dir.join("cover.thumb.jpg");
        std::fs::write(&original, b"original").unwrap();
        std::fs::write(&thumb, b"thumb").unwrap();
        let url = reqwest::Url::from_file_path(&original).unwrap().to_string();

        let full = full_cover_source_with_remote(&url, "").expect("full source");
        let CoverSource::Path(path) = full else {
            panic!("expected local original");
        };
        assert_eq!(path, original);

        let row = cover_source_with_remote(&url, "").expect("row source");
        let CoverSource::Path(path) = row else {
            panic!("expected local thumbnail");
        };
        assert_eq!(path, thumb);

        let collage = CoverRole::Collage.source(&url, "").expect("collage source");
        let CoverSource::Path(path) = collage else {
            panic!("expected local original for collage");
        };
        assert_eq!(path, original);
        let row_role = CoverRole::Row.source(&url, "").expect("row role");
        let CoverSource::Path(path) = row_role else {
            panic!("expected thumbnail for row role");
        };
        assert_eq!(path, thumb);

        _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn volume_meter_greys_out_while_muted() {
        assert_eq!(volume_fill_color(false), palette::primary());
        assert_eq!(volume_fill_color(true), palette::outline());
        assert_ne!(volume_fill_color(true), volume_fill_color(false));
    }

    #[test]
    fn play_button_uses_four_percent_corner_radius() {
        let box_size = 50.0;
        assert!((play_button_radius(false, box_size) - 2.0).abs() < 1e-6);
        assert!((play_button_radius(true, box_size) - 2.0).abs() < 1e-6);
    }
}
