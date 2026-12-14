//! One-line looping marquee for now-playing names and page identities.
//!
//! Normal labels use `text_ellipsis`; these keep moving when they do not fit.
//! The shaped line is painted twice, one loop-block apart, and the shared
//! offset wraps from the end of the first copy to the start of the second, so
//! the scroll loops continuously instead of ping-ponging backwards.
//!
//! Callers must clip the element with an `overflow_hidden` parent: that mask
//! also clips the duplicate copy outside the viewport.

use std::time::Instant;

use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    Pixels, ShapedLine, SharedString, Style, TextRun, Window, point, px,
};

const INITIAL_PAUSE: f32 = 0.8;
const SPEED: f32 = 36.0;
/// Blank space between a repeated marquee line and its next copy. The same gap
/// is used by the top-bar identity row so both loop surfaces share the rhythm.
pub(crate) const MARQUEE_LOOP_GAP: f32 = 32.0;

/// Width of one repeated marquee block: the content plus the inter-repeat gap.
pub(crate) fn marquee_loop_width(content: f32) -> f32 {
    content.max(0.0) + MARQUEE_LOOP_GAP
}

/// Whether `content` needs the looping treatment in a `viewport`-wide box.
/// The half-pixel guard absorbs layout rounding.
pub(crate) fn marquee_overflows(content: f32, viewport: f32) -> bool {
    content.max(0.0) > viewport.max(0.0) + 0.5
}

/// Continuous forward scroll offset after `elapsed` seconds. The offset wraps
/// from the end of one repeated block straight back to its start, so the
/// marquee loops instead of bouncing backwards. `0` when the content fits.
///
/// Shared by the bottom-bar `MarqueeText` and the top-bar identity viewport so
/// both surfaces move identically.
pub(crate) fn marquee_offset(content: f32, viewport: f32, elapsed: f32) -> f32 {
    if !marquee_overflows(content, viewport) {
        return 0.0;
    }
    let span = marquee_loop_width(content);
    let travelled = (elapsed.max(0.0) - INITIAL_PAUSE).max(0.0) * SPEED;
    travelled % span
}

/// Seconds until the marquee offset next changes after `elapsed`, or `None`
/// while the line is travelling (which needs every frame).
///
/// A seamless loop only holds during the initial pause; once travelling it
/// requests a frame until the content changes or the window goes inactive.
pub(crate) fn marquee_next_change(content: f32, viewport: f32, elapsed: f32) -> Option<f32> {
    if !marquee_overflows(content, viewport) {
        return None;
    }
    if elapsed < INITIAL_PAUSE {
        Some(INITIAL_PAUSE - elapsed.max(0.0))
    } else {
        None
    }
}

#[derive(Clone, PartialEq)]
struct MarqueeKey {
    text: SharedString,
    size: u32,
    weight: u32,
    color: u32,
    width: u32,
}

impl MarqueeKey {
    fn new(text: &SharedString, size: f32, weight: f32, color: u32, width: Pixels) -> Self {
        Self {
            text: text.clone(),
            size: size.to_bits(),
            weight: weight.to_bits(),
            color,
            width: f32::from(width).to_bits(),
        }
    }
}

struct MarqueeCache {
    key: MarqueeKey,
    line: ShapedLine,
    content: f32,
    viewport: f32,
    span: f32,
    started: Instant,
    wake_due: Option<Instant>,
}

impl MarqueeCache {
    fn shape(key: MarqueeKey, window: &Window) -> Self {
        let weight = gpui::FontWeight(f32::from_bits(key.weight));
        let mut font = gpui::font("Overused Grotesk Roman");
        font.weight = weight;
        let color = gpui::rgb(key.color).into();
        let run = TextRun {
            len: key.text.len(),
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(
            key.text.clone(),
            px(f32::from_bits(key.size)),
            &[run],
            None,
        );
        let content = f32::from(line.width);
        let viewport = f32::from_bits(key.width);
        Self {
            key,
            line,
            content,
            viewport,
            span: marquee_loop_width(content),
            started: Instant::now(),
            wake_due: None,
        }
    }

    fn overflowing(&self) -> bool {
        marquee_overflows(self.content, self.viewport)
    }

    fn elapsed_at(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.started).as_secs_f32()
    }

    fn offset_at(&self, now: Instant) -> f32 {
        marquee_offset(self.content, self.viewport, self.elapsed_at(now))
    }
}

pub(crate) struct MarqueeText {
    id_name: &'static str,
    index: usize,
    text: SharedString,
    size: f32,
    weight: f32,
    color: u32,
}

pub struct MarqueePaint {
    line: ShapedLine,
    offset: f32,
    span: f32,
    /// Whether a second copy has to enter from the right as the first leaves.
    repeat: bool,
}

/// Natural pixel width of `text` shaped at `size`/`weight`.
///
/// The marquee element itself stretches to its parent, so a caller that needs
/// to place something immediately after the text (the fullscreen artist line)
/// measures the shaped line here.
pub(crate) fn line_width(window: &Window, text: &str, size: f32, weight: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    const MAX_ENTRIES: usize = 64;
    let size_bits = size.to_bits();
    let weight_bits = weight.to_bits();
    thread_local! {
        static WIDTH_CACHE: std::cell::RefCell<Vec<(String, u32, u32, f32)>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }
    if let Some(cached) = WIDTH_CACHE.with(|cache| {
        cache
            .borrow()
            .iter()
            .find(|(k, s, w, _)| *s == size_bits && *w == weight_bits && k.as_str() == text)
            .map(|(_, _, _, width)| *width)
    }) {
        return cached;
    }
    let mut font = gpui::font("Overused Grotesk Roman");
    font.weight = gpui::FontWeight(weight);
    let color = gpui::rgb(0).into();
    let run = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped_text: gpui::SharedString = text.to_owned().into();
    let line = window
        .text_system()
        .shape_line(shaped_text, px(size), &[run], None);
    let width = f32::from(line.width);
    WIDTH_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= MAX_ENTRIES {
            cache.clear();
        }
        cache.push((text.to_owned(), size_bits, weight_bits, width));
    });
    width
}

impl MarqueeText {
    pub(crate) fn new(
        id_name: &'static str,
        index: usize,
        text: impl Into<SharedString>,
        size: f32,
        weight: f32,
        color: u32,
    ) -> Self {
        Self {
            id_name,
            index,
            text: text.into(),
            size,
            weight,
            color,
        }
    }
}

impl IntoElement for MarqueeText {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for MarqueeText {
    type RequestLayoutState = ();
    type PrepaintState = MarqueePaint;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::named_usize(self.id_name, self.index))
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.height = px(self.size * 1.35).into();
        style.align_self = Some(gpui::AlignSelf::Stretch);
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let width = bounds.size.width.max(px(1.0));
        let key = MarqueeKey::new(&self.text, self.size, self.weight, self.color, width);
        let now = Instant::now();
        let Some(id) = id else {
            let cache = MarqueeCache::shape(key, window);
            let repeat = cache.overflowing();
            return MarqueePaint {
                line: cache.line,
                offset: 0.0,
                span: cache.span,
                repeat,
            };
        };
        window.with_element_state::<MarqueeCache, _>(id, |cache, window| {
            let mut cache = match cache {
                Some(cache) if cache.key == key => cache,
                _ => MarqueeCache::shape(key, window),
            };
            let elapsed = cache.elapsed_at(now);
            // An idle unfocused window has no visible motion to spend frames
            // on; a playing transport keeps animating even unfocused. On
            // reactivation AppRoot's activation observer also repaints and the
            // marquee resumes from its wall-clock phase.
            if cache.overflowing() && super::super::perf::frames_wanted(window.is_window_active()) {
                match marquee_next_change(cache.content, cache.viewport, elapsed) {
                    // Travelling: the offset changes on every frame.
                    None => {
                        cache.wake_due = None;
                        super::super::perf::request_frame(window, "marquee");
                    }
                    // Held at an end: wake once for the next leg instead of
                    // spinning on vsync through the pause.
                    Some(delay) => {
                        let delay = std::time::Duration::from_secs_f32(delay.max(0.001));
                        let due = now + delay;
                        let already_armed = cache.wake_due.is_some_and(|armed| {
                            armed > now && armed <= due + std::time::Duration::from_millis(20)
                        });
                        if !already_armed {
                            cache.wake_due = Some(due);
                            window
                                .spawn(cx, async move |async_cx| {
                                    async_cx.background_executor().timer(delay).await;
                                    // `request_animation_frame` unwraps the
                                    // currently rendering view and panics when the
                                    // stack is empty (async task): refresh the
                                    // window instead, which schedules the redraw
                                    // from outside the draw phase.
                                    _ = async_cx.update(|window, _| window.refresh());
                                })
                                .detach();
                        }
                    }
                }
            }
            (
                MarqueePaint {
                    line: cache.line.clone(),
                    offset: cache.offset_at(now),
                    span: cache.span,
                    repeat: cache.overflowing(),
                },
                cache,
            )
        })
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        paint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let line_height = px(self.size * 1.35);
        let origin = point(
            bounds.origin.x - px(paint.offset),
            bounds.origin.y + (bounds.size.height - line_height) * 0.5,
        );
        _ = paint.line.paint(origin, line_height, window, cx);
        // The second copy starts exactly one loop-block to the right. At the
        // wrap point it lands where the first copy started, so the jump back to
        // offset 0 repaints identical pixels and looks continuous.
        if paint.repeat {
            let copy = point(origin.x + px(paint.span), origin.y);
            _ = paint.line.paint(copy, line_height, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 0.02,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn marquee_offset_starts_paused_then_loops_forward() {
        assert_eq!(marquee_offset(0.0, 0.0, 0.0), 0.0);
        assert_eq!(marquee_offset(0.0, 10.0, 10.0), 0.0);
        // Initial pause keeps the line at rest.
        assert_eq!(marquee_offset(120.0, 50.0, 0.4), 0.0);
        // 36 px/s, strictly forward: 1 s after the pause is 36 px, not a hold.
        approx(marquee_offset(120.0, 50.0, INITIAL_PAUSE + 1.0), 36.0);
        approx(marquee_offset(120.0, 50.0, INITIAL_PAUSE + 2.0), 72.0);
        // Still moving forward at what used to be the return leg.
        approx(marquee_offset(120.0, 50.0, INITIAL_PAUSE + 3.0), 108.0);
    }

    #[test]
    fn marquee_offset_wraps_without_reversing() {
        let content = 120.0;
        let viewport = 50.0;
        let span = marquee_loop_width(content);
        let wrap = INITIAL_PAUSE + span / SPEED;

        // Just before the wrap the offset is at the end of the block; just
        // after it has moved one normal frame step past zero.
        let before = marquee_offset(content, viewport, wrap - 0.01);
        let after = marquee_offset(content, viewport, wrap + 0.01);
        assert!(before > span - 1.0, "before={before}");
        assert!(after < 1.0, "after={after}");
        approx(before + 0.01 * SPEED, span);
        approx(after, 0.01 * SPEED);
    }

    #[test]
    fn marquee_offset_stays_bounded_and_forward() {
        let span = marquee_loop_width(120.0);
        let mut previous = 0.0;
        for step in 0..500 {
            let elapsed = INITIAL_PAUSE + step as f32 * 0.01;
            let value = marquee_offset(120.0, 50.0, elapsed);
            assert!((0.0..span + f32::EPSILON).contains(&value), "{value}");
            // The only backward-looking transition is the intentional wrap.
            assert!(value >= previous || previous - value > span * 0.5);
            previous = value;
        }
    }

    #[test]
    fn marquee_next_change_only_covers_the_initial_pause() {
        // No overflow: nothing moves at all.
        assert_eq!(marquee_next_change(100.0, 100.0, 0.0), None);
        // Initial pause: schedule the first motion.
        approx(
            marquee_next_change(120.0, 50.0, 0.0).unwrap(),
            INITIAL_PAUSE,
        );
        approx(
            marquee_next_change(120.0, 50.0, 0.6).unwrap(),
            INITIAL_PAUSE - 0.6,
        );
        // Once travelling there is no hold and no return leg.
        for step in 0..200 {
            let elapsed = INITIAL_PAUSE + step as f32 * 0.05;
            assert_eq!(marquee_next_change(120.0, 50.0, elapsed), None);
        }
    }

    #[test]
    fn loop_width_includes_the_repeat_gap() {
        approx(marquee_loop_width(120.0), 120.0 + MARQUEE_LOOP_GAP);
    }

    #[test]
    fn overflow_threshold_absorbs_layout_rounding() {
        assert!(marquee_overflows(101.0, 100.0));
        assert!(!marquee_overflows(100.4, 100.0));
        assert!(!marquee_overflows(100.0, 100.0));
        assert!(!marquee_overflows(80.0, 120.0));
    }
}
