//! Central visual tokens: typography and motion.
//!
//! Views should read sizes, durations and easing from here instead of carrying
//! their own literals. Changing the feel of every row then means editing this
//! file, not each surface.

use crate::ui::anim::{Curve, STANDARD_MS};

/// Primary UI typeface shared by every text surface and custom text element.
pub const FONT_FAMILY: &str = "Overused Grotesk Roman";

/// Base GPUI [`gpui::Font`] using [`FONT_FAMILY`].
pub fn ui_font() -> gpui::Font {
    gpui::font(FONT_FAMILY)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Visuals {
    pub fonts: Fonts,
    pub shapes: Shapes,
    pub motion: Motion,
    pub focus: FocusStyle,
}

/// Material 3 Expressive corner radius scale.
///
/// Every view and widget pulls radii from this single scale instead of
/// scattering ad-hoc `rounded_sm` / `rounded_md` / `px(4.0)` literals.
#[derive(Debug, Clone, Copy)]
pub struct Shapes {
    /// Subtle rounding (4px): progress tracks, compact indicators, debug HUD.
    pub extra_small: f32,
    /// Small containers (8px): row cover art, snackbars, compact chips.
    pub small: f32,
    /// Standard containers (12px): list/queue/search/settings rows, inputs, tiles.
    pub medium: f32,
    /// Prominent containers (16px): hero cover art, playing expressive button, cards.
    pub large: f32,
    /// Modal / sheet containers (28px): dialogs, side sheets, search modal, command bar.
    pub extra_large: f32,
}

impl Shapes {
    /// Corner ratio for segments without an explicit M3 shape token
    /// (list rows, section headers, and cover art surfaces).
    pub const SQUIRCLE_RATIO: f32 = 0.03;

    /// Reference thumbnail side (px) capping cover corner radius so large hero,
    /// collage, and fullscreen covers keep the same crisp radius as thumbs.
    const COVER_THUMB_CAP: f32 = 56.0;

    /// 3% squircle corner radius derived from a segment's shorter extent
    /// (side length for square covers, row height for full-width rows).
    pub fn squircle_radius(extent: f32) -> f32 {
        extent.max(0.0) * Self::SQUIRCLE_RATIO
    }

    /// Corner radius for every cover surface (thumbs, hero, collage, fullscreen),
    /// capped to the thumbnail scale so large covers match row/bar thumbs.
    pub fn cover_radius(side: f32) -> f32 {
        Self::squircle_radius(side.min(Self::COVER_THUMB_CAP))
    }
}

impl Default for Shapes {
    fn default() -> Self {
        Self {
            extra_small: 4.0,
            small: 8.0,
            medium: 12.0,
            large: 16.0,
            extra_large: 28.0,
        }
    }
}

impl Visuals {
    /// Cover multiplier for a row emphasis factor (0 = resting, 1 = active).
    pub fn row_cover_scale(&self, factor: f32) -> f32 {
        1.0 + factor * self.motion.row_cover_selected
    }

    /// Text multiplier for a row emphasis factor (0 = resting, 1 = active).
    pub fn row_text_emphasis(&self, factor: f32) -> f32 {
        1.0 + factor * self.motion.row_text_selected
    }

    pub fn search_cover_scale(&self, factor: f32) -> f32 {
        1.0 + factor * self.motion.search_cover_selected
    }

    pub fn search_text_emphasis(&self, factor: f32) -> f32 {
        1.0 + factor * self.motion.search_text_selected
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Fonts {
    pub row_title: f32,
    pub row_title_compact: f32,
    pub row_subtitle: f32,
    pub row_subtitle_compact: f32,
    pub row_meta: f32,
    pub row_rating: f32,
    pub queue_title: f32,
    pub queue_meta: f32,
    pub search_title: f32,
    pub search_subtitle: f32,
    pub search_meta: f32,
    /// Section header label (`A`, `Disc 1`, `Played`, …).
    pub section_label: f32,
    /// Muted item count trailing a section header.
    pub section_count: f32,
    /// Compact settings category heading.
    pub settings_category: f32,
    /// M3 destination headline (Library, Artist, Album).
    pub headline: f32,
    /// M3 modal / sheet title.
    pub title_large: f32,
    /// M3 body copy.
    pub body_medium: f32,
    /// M3 control & chip label.
    pub label_medium: f32,
    /// M3 compact caption / hint floor (never below 11px).
    pub label_small: f32,
}

impl Default for Fonts {
    fn default() -> Self {
        Self {
            row_title: 17.0,
            row_title_compact: 15.0,
            row_subtitle: 13.0,
            row_subtitle_compact: 12.0,
            row_meta: 12.0,
            row_rating: 11.0,
            queue_title: 14.0,
            queue_meta: 11.0,
            search_title: 15.0,
            search_subtitle: 12.0,
            search_meta: 12.0,
            section_label: 13.0,
            section_count: 12.0,
            settings_category: 12.0,
            headline: 28.0,
            title_large: 22.0,
            body_medium: 14.0,
            label_medium: 12.0,
            label_small: 11.0,
        }
    }
}

impl Fonts {
    pub fn row_title(&self, compact: bool) -> f32 {
        if compact {
            self.row_title_compact
        } else {
            self.row_title
        }
    }

    pub fn row_subtitle(&self, compact: bool) -> f32 {
        if compact {
            self.row_subtitle_compact
        } else {
            self.row_subtitle
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Motion {
    /// Cover scaling is immediate; text gets more time to settle.
    pub row_cover_ms: f32,
    pub row_text_ms: f32,
    pub row_curve: Curve,
    pub row_cover_selected: f32,
    pub row_text_selected: f32,
    pub search_cover_selected: f32,
    pub search_text_selected: f32,
    /// Fullscreen lyrics overlay backdrop. 50% stronger than the old 0.35.
    pub lyrics_scrim: f32,
    /// Spotify-like active-line size/gap settle: very quick.
    pub lyrics_line_ms: f32,
    /// Softer fade for unsung/neighbouring lines.
    pub lyrics_fade_ms: f32,
    /// Lyric-centering glide when the active line changes.
    pub lyrics_scroll_ms: f32,
    /// One section's header/fold settle. Mirrors `anim::STANDARD_MS`; the
    /// unfold reveal and the fold retraction both run for this long.
    pub section_fold_ms: f32,
    /// One row's staggered fade/slide when its section unfolds.
    pub section_reveal_ms: f32,
    /// Extra delay per revealed row (`REVEAL_STAGGER_CAP` rows at most).
    pub section_stagger_ms: f32,
    /// Maximum slide distance for a revealing (or retracting) row, in px.
    pub section_slide_px: f32,
}

impl Default for Motion {
    fn default() -> Self {
        let row_cover_ms = 140.0;
        Self {
            row_cover_ms,
            // Text settles slightly after the cover so glyphs do not pop ahead of art.
            row_text_ms: 200.0,
            row_curve: Curve::ExpressiveFastSpatial,
            row_cover_selected: 0.14,
            row_text_selected: 0.06,
            search_cover_selected: 0.08,
            search_text_selected: 0.06,
            lyrics_scrim: 0.525,
            lyrics_line_ms: 400.0,
            lyrics_fade_ms: 400.0,
            lyrics_scroll_ms: 300.0,
            // Folding a section and retracting the rows below it share the
            // standard motion beat; the child reveal runs slightly longer so
            // the staggered rows overlap instead of marching.
            section_fold_ms: STANDARD_MS,
            section_reveal_ms: 180.0,
            section_stagger_ms: 12.0,
            section_slide_px: 12.0,
        }
    }
}

/// Focus chrome for the fullscreen player.
///
/// The fullscreen design deliberately keeps selection quiet: a hairline ring
/// around the art and a fading underline under the focused metadata. Alphas
/// are translucent so the accent marks the focused surface without painting a
/// box around a whole pane.
#[derive(Debug, Clone, Copy)]
pub struct FocusStyle {
    /// Gap between the cover art and its focus ring.
    pub ring_inset: f32,
    /// Primary-colour opacity of the cover ring.
    pub ring_alpha: f32,
    /// Primary-colour opacity at the centre of the underline.
    pub line_alpha: f32,
    pub line_thickness: f32,
    /// Width of the transparent-to-solid fade at each underline end.
    pub line_fade: f32,
}

impl Default for FocusStyle {
    fn default() -> Self {
        Self {
            ring_inset: 4.0,
            ring_alpha: 0.45,
            line_alpha: 0.45,
            line_thickness: 1.0,
            line_fade: 16.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_snappy_and_centralized() {
        let visuals = Visuals::default();
        assert_eq!(visuals.motion.row_cover_ms, 140.0);
        assert_eq!(visuals.motion.row_text_ms, 200.0);
        assert_eq!(visuals.motion.row_curve, Curve::ExpressiveFastSpatial);
        assert_eq!(visuals.shapes.extra_small, 4.0);
        assert_eq!(visuals.shapes.small, 8.0);
        assert_eq!(visuals.shapes.medium, 12.0);
        assert_eq!(visuals.shapes.large, 16.0);
        assert_eq!(visuals.shapes.extra_large, 28.0);
        assert_eq!(visuals.fonts.row_title(true), 15.0);
        assert_eq!(visuals.fonts.row_title(false), 17.0);
        assert_eq!(visuals.fonts.row_subtitle(true), 12.0);
        assert_eq!(visuals.fonts.section_label, 13.0);
        assert_eq!(visuals.fonts.section_count, 12.0);
        assert_eq!(visuals.fonts.settings_category, 12.0);
        assert_eq!(visuals.fonts.headline, 28.0);
        assert_eq!(visuals.fonts.title_large, 22.0);
        assert_eq!(visuals.fonts.body_medium, 14.0);
        assert_eq!(visuals.fonts.label_medium, 12.0);
        assert_eq!(visuals.fonts.label_small, 11.0);
        assert_eq!(visuals.motion.lyrics_scrim, 0.525);
        assert_eq!(visuals.motion.lyrics_line_ms, 400.0);
        assert_eq!(visuals.motion.lyrics_scroll_ms, 300.0);
        // Section fold choreography: folding/retraction is the standard beat,
        // the reveal is a touch longer with a 12 ms stagger capped by the
        // animation state, and the slide never exceeds 12 px.
        assert_eq!(visuals.motion.section_fold_ms, STANDARD_MS);
        assert_eq!(visuals.motion.section_fold_ms, 160.0);
        assert_eq!(visuals.motion.section_reveal_ms, 180.0);
        assert_eq!(visuals.motion.section_stagger_ms, 12.0);
        assert_eq!(visuals.motion.section_slide_px, 12.0);
        assert_eq!(visuals.focus.ring_inset, 4.0);
        assert_eq!(visuals.focus.ring_alpha, 0.45);
        assert_eq!(visuals.focus.line_alpha, 0.45);
        assert_eq!(visuals.focus.line_thickness, 1.0);
        assert_eq!(visuals.focus.line_fade, 16.0);
        assert!((Shapes::squircle_radius(100.0) - 3.0).abs() < 1e-6);
        assert_eq!(Shapes::squircle_radius(0.0), 0.0);
        assert_eq!(Shapes::squircle_radius(-10.0), 0.0);
        assert!((Shapes::cover_radius(40.0) - 1.2).abs() < 1e-6);
        assert!((Shapes::cover_radius(500.0) - Shapes::cover_radius(56.0)).abs() < 1e-6);
    }
}
