// Musika — GPUI animation primitives (behaviour parity, legacy UI Anim/ColorAnim).
//!
//! The GPUI element tree is retained; these are our logical behaviour clocks,
//! keyed by stable ids so scrolled/recycled rows keep their state. Durations and
//! curves come from the legacy UI `Theme.js` tokens.

use std::collections::HashMap;
use std::time::Instant;

use crate::model::Section;
use crate::ui::sections::SectionIndex;
use crate::ui::visuals::Motion;

pub const REDUCE_MOTION: bool = false;

pub const QUICK_MS: f32 = 120.0;
pub const STANDARD_MS: f32 = 160.0;
pub const EMPHASIZED_MS: f32 = 240.0;
/// Alt quick-actions: 30% faster than the standard emphasized motion.
pub const ALT_MS: f32 = EMPHASIZED_MS * 0.7;

/// LYR-8: a manual lyric scroll pauses the centre-follow for this idle window
/// when the lyrics pane/overlay has focus, and for the shorter window when it
/// does not (legacy UI `Theme.lyricsResume` / `lyricsResumeUnfocused`).
pub const LYRICS_RESUME_MS: u64 = 5_000;
pub const LYRICS_RESUME_UNFOCUSED_MS: u64 = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Curve {
    Linear,
    Standard,
    Decelerate,
    Accelerate,
    /// Gentle overshoot (~3%): a small settle past the target, then back.
    Bounce,
    /// legacy UI `Easing.OutBack` with overshoot 1.7 (PopFx).
    OutBack,
    /// `Easing.OutCubic`: fast start, gentle settle (lyrics follow).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
    )]
    OutCubic,
    /// Material 3 Expressive fast spatial spring (damping 0.6, stiffness 800):
    /// lively bounce for buttons, chips, pills, and selection emphasis.
    ExpressiveFastSpatial,
    /// Material 3 Expressive default spatial spring (damping 0.8, stiffness 380):
    /// smooth spatial settle for drawers, sheets, dialogs, and folds.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "central M3 Expressive motion token")
    )]
    ExpressiveDefaultSpatial,
    /// Material 3 Expressive fast effects spring (critically damped, stiffness 3800):
    /// crisp zero-overshoot settle for hover/press/color state layers.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "central M3 Expressive motion token")
    )]
    ExpressiveFastEffects,
    /// Material 3 Expressive default effects spring (critically damped, stiffness 1600):
    /// smooth zero-overshoot settle for palette crossfades and opacity.
    ExpressiveDefaultEffects,
}

impl Curve {
    pub fn sample(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Curve::Linear => t,
            Curve::Standard => cubic(0.2, 0.0, 0.0, 1.0, t),
            Curve::Decelerate => cubic(0.05, 0.7, 0.1, 1.0, t),
            Curve::Accelerate => cubic(0.3, 0.0, 0.8, 0.15, t),
            Curve::Bounce => cubic(0.3, 1.3, 0.64, 1.0, t),
            Curve::OutBack => {
                let c1 = 1.7;
                let c3 = c1 + 1.0;
                let u = t - 1.0;
                1.0 + c3 * u * u * u + c1 * u * u
            }
            Curve::OutCubic => 1.0 - (1.0 - t).powi(3),
            Curve::ExpressiveFastSpatial => spring_sample(0.6, 800.0_f32.sqrt(), 0.28, t),
            Curve::ExpressiveDefaultSpatial => spring_sample(0.8, 380.0_f32.sqrt(), 0.36, t),
            Curve::ExpressiveFastEffects => spring_sample(1.0, 3800.0_f32.sqrt(), 0.14, t),
            Curve::ExpressiveDefaultEffects => spring_sample(1.0, 1600.0_f32.sqrt(), 0.22, t),
        }
    }
}

/// Closed-form unit step response of a damped harmonic oscillator, normalized
/// so `t = 0.0 -> 0.0` and `t = 1.0 -> 1.0` without an endpoint snap.
fn spring_sample(damping_ratio: f32, omega: f32, duration_s: f32, t: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let raw = |s: f32| -> f32 {
        if damping_ratio < 1.0 {
            let decay = (-damping_ratio * omega * s).exp();
            let wd = omega * (1.0 - damping_ratio * damping_ratio).sqrt();
            let k = damping_ratio / (1.0 - damping_ratio * damping_ratio).sqrt();
            1.0 - decay * ((wd * s).cos() + k * (wd * s).sin())
        } else {
            let decay = (-omega * s).exp();
            1.0 - decay * (1.0 + omega * s)
        }
    };
    let end = raw(duration_s);
    if end.abs() <= f32::EPSILON {
        t
    } else {
        raw(t * duration_s) / end
    }
}

pub struct Clock {
    start: Instant,
    pub now: f64,
    pub dt: f32,
}

impl Clock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            now: 0.0,
            dt: 0.0,
        }
    }

    pub fn tick(&mut self) -> f32 {
        let now = self.start.elapsed().as_secs_f64();
        let dt = (now - self.now) as f32;
        self.now = now;
        self.dt = dt.clamp(0.0, 0.1);
        self.dt
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

/// legacy UI `Behavior on <prop> { Anim {} }`: first call snaps to target; a target
/// change restarts from the currently painted value.
pub struct Behavior {
    from: f32,
    to: f32,
    start: f64,
    duration: f32,
    curve: Curve,
    initialized: bool,
}

impl Behavior {
    pub fn new(initial: f32) -> Self {
        Self {
            from: initial,
            to: initial,
            start: 0.0,
            duration: 0.0,
            curve: Curve::Standard,
            initialized: true,
        }
    }

    pub fn target(&mut self, to: f32, duration: f32, curve: Curve, clock: &Clock) -> f32 {
        if !self.initialized {
            self.from = to;
            self.to = to;
            self.start = clock.now;
            // Durations are milliseconds at every call site; the behaviour
            // clock is in seconds (the retarget arm below converts too).
            self.duration = duration.max(0.0) / 1000.0;
            self.curve = curve;
            self.initialized = true;
            return to;
        }
        if (to - self.to).abs() > f32::EPSILON {
            self.from = self.value(clock);
            self.to = to;
            self.start = clock.now;
            self.duration = duration.max(0.0) / 1000.0;
            self.curve = curve;
        }
        self.value(clock)
    }

    pub fn value(&self, clock: &Clock) -> f32 {
        if REDUCE_MOTION || self.duration <= 0.0 {
            return self.to;
        }
        let t = ((clock.now - self.start) / self.duration as f64) as f32;
        if t >= 1.0 {
            return self.to;
        }
        let eased = self.curve.sample(t.clamp(0.0, 1.0));
        self.from + (self.to - self.from) * eased
    }

    pub fn settled(&self, clock: &Clock) -> bool {
        REDUCE_MOTION || clock.now - self.start >= self.duration as f64
    }

    /// Jump to `value` without animation. Unlike `target(value, 0.0)` this
    /// also stops an in-flight glide whose target already equals `value`.
    pub fn snap(&mut self, value: f32) {
        self.from = value;
        self.to = value;
        self.start = 0.0;
        self.duration = 0.0;
        self.initialized = true;
    }
}

/// How many leading rows of an unfolded section receive the staggered reveal.
/// Later rows share the last delay instead of waiting longer than the reveal
/// window, so scrolling deep into a large section after it opened never
/// replays the animation (the window has already auto-cleared).
pub const REVEAL_STAGGER_CAP: usize = 8;

/// A revealing (or retracting) row starts this fraction of a row height away
/// from its resting position, capped by [`Motion::section_slide_px`].
const SECTION_SLIDE_RATIO: f32 = 0.22;

/// Opacity a retracting row starts from; it fades in as it rises into place.
const SETTLE_OPACITY_FLOOR: f32 = 0.55;

/// One section's fold behaviour and unfold-reveal clock.
struct FoldEntry {
    /// `0.0` settled unfolded, `1.0` settled folded.
    fold: Behavior,
    /// Fold target last applied. One-shot effects (reveal/settle) are derived
    /// from a change of this bool, never from the sampled value, so a retarget
    /// mid-flight never restarts them.
    target_folded: bool,
    /// Clock time this section began unfolding while its reveal is running.
    reveal_started: Option<f64>,
}

impl FoldEntry {
    fn settled(folded: bool) -> Self {
        Self {
            fold: Behavior::new(if folded { 1.0 } else { 0.0 }),
            target_folded: folded,
            reveal_started: None,
        }
    }
}

/// Rows below a header that just folded glide up into the collapsed space.
struct FoldSettle {
    /// Section whose fold started this retraction.
    label: String,
    /// Display index of the folded header; only rows painted after it settle.
    after_display: usize,
    started: f64,
}

/// Label-keyed section fold animation for one surface.
///
/// Each tracked section owns a [`Behavior`] (`0.0` unfolded, `1.0` folded) and
/// the one-shots that accompany a live toggle: a staggered child reveal after
/// unfolding and an upward settle of the rows below a section that just
/// folded. Animations are keyed by section label, never by section index, so a
/// queue track advance (which inserts `Played` and shifts every later label)
/// or a sync that inserts sections earlier keeps an in-flight animation
/// attached to its section.
///
/// `K` is the surface identity (the library scope/order pair, the page
/// descriptor, or `()` for the queue drawer). [`Self::reconcile`] seeds when it
/// changes, so switching surfaces with coincident labels (`"A"`, `"2024"`)
/// never replays a phantom animation on the new surface.
///
/// Settled queries ([`Self::fold_progress`], [`Self::row_reveal_state`],
/// [`Self::settle_state`]) are allocation-free and total: a view can ask for
/// any label/row without `unwrap`. Unlike [`ScrollModal`](crate::ui::scroll_modal::ScrollModal)
/// they never move the viewport; they only describe this frame's paint.
///
/// [`Self::advance`] is the once-per-frame maintenance hook: it drops finished
/// one-shots and reports whether the surface still needs another frame.
///
/// *Unit-test note*: production code only needs the methods wired by the
/// surface segments; the rest exist so the animation can be pinned without a
/// window.
pub struct FoldMotionState<K> {
    motion: Motion,
    /// Force the snapping path instead of sampling [`Behavior`]s. Defaults to
    /// [`REDUCE_MOTION`]; tests override it via [`Self::with_reduce_motion`].
    reduce_motion: bool,
    surface: Option<K>,
    entries: HashMap<String, FoldEntry>,
    settle: Option<FoldSettle>,
}

impl<K: PartialEq> FoldMotionState<K> {
    /// Create a surface's fold animation state from the shared motion tokens.
    pub fn new(motion: Motion) -> Self {
        Self {
            motion,
            reduce_motion: REDUCE_MOTION,
            surface: None,
            entries: HashMap::new(),
            settle: None,
        }
    }

    /// Force the reduced-motion snapping path. Production reads
    /// [`REDUCE_MOTION`]; the unit tests use this hook to pin the snap
    /// behaviour without touching the global constant.
    #[cfg(test)]
    pub fn with_reduce_motion(mut self, reduce: bool) -> Self {
        self.reduce_motion = reduce;
        self
    }

    /// Drop every animation and forget the surface identity (account switch,
    /// session reset). The next [`Self::reconcile`] seeds fresh.
    pub fn clear(&mut self) {
        self.surface = None;
        self.entries.clear();
        self.settle = None;
    }

    /// Seed a new surface identity: every section starts settled at its
    /// current fold target with no animation.
    pub fn seed(&mut self, surface: K, sections: &SectionIndex) {
        self.surface = Some(surface);
        self.settle = None;
        self.entries.clear();
        for (section_idx, section) in sections.iter().enumerate() {
            let folded = is_folded_target(sections, section_idx);
            self.entries
                .insert(section.label.clone(), FoldEntry::settled(folded));
        }
    }

    /// Re-project the animation store after the section list changed.
    ///
    /// A different surface identity seeds (see [`Self::seed`]); the same
    /// identity keeps every surviving label's [`Behavior`] untouched, so a
    /// queue trim or live payload refresh cannot restart an in-flight fold.
    /// Removed labels are dropped (a label that reappears later starts
    /// settled) and new labels start settled at their current target. A
    /// surviving label whose fold target actually changed animates, which is
    /// what makes an `unfold_containing_data` reveal on the already-open page
    /// glide instead of snap.
    pub fn reconcile(&mut self, surface: K, sections: &SectionIndex, clock: &Clock) {
        if self.surface.as_ref() != Some(&surface) {
            self.seed(surface, sections);
            return;
        }
        let live: std::collections::HashSet<&str> = sections
            .iter()
            .map(|section| section.label.as_str())
            .collect();
        self.entries
            .retain(|label, _| live.contains(label.as_str()));
        // A retraction whose folded header no longer exists has nothing left
        // to settle.
        if self
            .settle
            .as_ref()
            .is_some_and(|settle| !live.contains(settle.label.as_str()))
        {
            self.settle = None;
        }
        for (section_idx, section) in sections.iter().enumerate() {
            let label = section.label.as_str();
            let folded = is_folded_target(sections, section_idx);
            if !self.entries.contains_key(label) {
                self.entries
                    .insert(section.label.clone(), FoldEntry::settled(folded));
                continue;
            }
            let current = self
                .entries
                .get(label)
                .is_some_and(|entry| entry.target_folded);
            if current == folded {
                continue;
            }
            if !sections.is_foldable(section_idx) {
                // The queue's active track is pinned unfolded and never
                // animates, even if a stale target says otherwise.
                if let Some(entry) = self.entries.get_mut(label) {
                    entry.fold.snap(0.0);
                    entry.target_folded = false;
                    entry.reveal_started = None;
                }
                continue;
            }
            let after_display = sections.header_display_for_label(label).unwrap_or(0);
            self.transition(label, folded, after_display, clock);
        }
    }

    /// Record the outcome of a live fold toggle for the section at
    /// `section_idx` (the projection must already be toggled, exactly like
    /// [`SectionIndex::toggle_fold`]). Returns true when a new animation
    /// started; reduced motion or a non-foldable section returns false.
    pub fn on_toggle(
        &mut self,
        section_idx: usize,
        sections: &SectionIndex,
        clock: &Clock,
    ) -> bool {
        let Some(section) = sections.section(section_idx) else {
            return false;
        };
        if !sections.is_foldable(section_idx) {
            return false;
        }
        let folded = sections.is_folded(section_idx);
        let label = section.label.as_str();
        if !self.entries.contains_key(label) {
            // Never seeded (a surface wired late): start from the opposite
            // target so the first toggle still animates instead of snapping.
            self.entries
                .insert(section.label.clone(), FoldEntry::settled(!folded));
        }
        let after_display = sections.header_display_for_label(label).unwrap_or(0);
        self.transition(label, folded, after_display, clock)
    }

    /// Current `fold_progress` for one header: `0.0` unfolded, `1.0` folded,
    /// eased in between. Unknown labels read unfolded.
    pub fn fold_progress(&self, label: &str, clock: &Clock) -> f32 {
        self.entries
            .get(label)
            .map_or(0.0, |entry| entry.fold.value(clock))
    }

    /// Staggered unfold reveal for one painted item: `(opacity, y_offset_px)`.
    /// Rows outside a running reveal (and every row under reduced motion) read
    /// `(1.0, 0.0)` — the view can multiply/add unconditionally.
    pub fn row_reveal_state(
        &self,
        section: &Section,
        local_idx: usize,
        row_h: f32,
        clock: &Clock,
    ) -> (f32, f32) {
        if self.reduce_motion {
            return (1.0, 0.0);
        }
        let started = self
            .entries
            .get(&section.label)
            .and_then(|entry| entry.reveal_started);
        reveal_state(started, local_idx, row_h, &self.motion, clock.now)
    }

    /// Post-fold settle for one painted display row: `(opacity, y_offset_px)`
    /// for rows strictly below the header that just folded, otherwise `None`.
    /// The row starts `slide_px` lower/faded and eases up into place over
    /// [`Motion::section_fold_ms`].
    pub fn settle_state(
        &self,
        display_idx: usize,
        row_h: f32,
        clock: &Clock,
    ) -> Option<(f32, f32)> {
        if self.reduce_motion {
            return None;
        }
        fold_settle_offset(
            self.settle.as_ref(),
            display_idx,
            row_h,
            &self.motion,
            clock.now,
        )
    }

    /// Whether any fold/reveal/settle animation is still in flight, i.e.
    /// whether the surface must request another frame.
    pub fn is_animating(&self, clock: &Clock) -> bool {
        if self.reduce_motion {
            return false;
        }
        self.entries.values().any(|entry| {
            !entry.fold.settled(clock)
                || reveal_running(entry.reveal_started, &self.motion, clock.now)
        }) || self
            .settle
            .as_ref()
            .is_some_and(|settle| settle_running(settle, &self.motion, clock.now))
    }

    /// Once-per-frame maintenance: drop finished one-shots (so a later scroll
    /// can never resurrect them) and report whether another frame is needed.
    /// Driving this is optional for correctness — every query already treats
    /// expired one-shots as settled — but it keeps the store small and makes
    /// auto-clear explicit.
    pub fn advance(&mut self, clock: &Clock) -> bool {
        if self.reduce_motion {
            for entry in self.entries.values_mut() {
                entry.reveal_started = None;
            }
            self.settle = None;
            return false;
        }
        for entry in self.entries.values_mut() {
            if !reveal_running(entry.reveal_started, &self.motion, clock.now) {
                entry.reveal_started = None;
            }
        }
        if self
            .settle
            .as_ref()
            .is_some_and(|settle| !settle_running(settle, &self.motion, clock.now))
        {
            self.settle = None;
        }
        self.is_animating(clock)
    }

    /// Apply a live target change. The caller guarantees the entry exists and
    /// the target actually changed.
    fn transition(
        &mut self,
        label: &str,
        folded: bool,
        after_display: usize,
        clock: &Clock,
    ) -> bool {
        let reduce_motion = self.reduce_motion;
        let fold_ms = self.motion.section_fold_ms;
        let Some(entry) = self.entries.get_mut(label) else {
            return false;
        };
        if entry.target_folded == folded {
            return false;
        }
        entry.target_folded = folded;
        let to = if folded { 1.0 } else { 0.0 };
        if reduce_motion {
            entry.fold.snap(to);
            entry.reveal_started = None;
            if self
                .settle
                .as_ref()
                .is_some_and(|settle| settle.label == label)
            {
                self.settle = None;
            }
            return false;
        }
        if folded {
            // Folding retracts the rows below this header; a reveal this
            // section was still running is cancelled with it.
            entry.reveal_started = None;
            entry.fold.target(to, fold_ms, Curve::Standard, clock);
            self.settle = Some(FoldSettle {
                label: label.to_string(),
                after_display,
                started: clock.now,
            });
        } else {
            // Unfolding staggers its children back in and cancels the
            // retraction this same section started when it folded.
            entry.reveal_started = Some(clock.now);
            entry.fold.target(to, fold_ms, Curve::Decelerate, clock);
            if self
                .settle
                .as_ref()
                .is_some_and(|settle| settle.label == label)
            {
                self.settle = None;
            }
        }
        true
    }
}

/// The fold target a projection paints for one section: non-foldable sections
/// (the queue's active track) always read unfolded.
fn is_folded_target(sections: &SectionIndex, section_idx: usize) -> bool {
    sections.is_foldable(section_idx) && sections.is_folded(section_idx)
}

/// `(opacity, y_offset_px)` for the `local_idx`-th row of a section that began
/// unfolding at `started`. Rows past `REVEAL_STAGGER_CAP` share the cap delay;
/// rows painted after the whole reveal window read settled so scrolling into a
/// large section later never animates.
fn reveal_state(
    started: Option<f64>,
    local_idx: usize,
    row_h: f32,
    motion: &Motion,
    now: f64,
) -> (f32, f32) {
    let Some(started) = started else {
        return (1.0, 0.0);
    };
    let elapsed_s = now - started;
    if elapsed_s >= reveal_window_s(motion) {
        return (1.0, 0.0);
    }
    let elapsed = elapsed_s.max(0.0) as f32;
    let stagger_s = motion.section_stagger_ms.max(0.0) / 1000.0;
    let reveal_s = motion.section_reveal_ms.max(0.0) / 1000.0;
    let delay_s = local_idx.min(REVEAL_STAGGER_CAP) as f32 * stagger_s;
    let t = if reveal_s <= 0.0 {
        1.0
    } else {
        ((elapsed - delay_s) / reveal_s).clamp(0.0, 1.0)
    };
    let eased = Curve::Decelerate.sample(t);
    let slide_px = (row_h * SECTION_SLIDE_RATIO).min(motion.section_slide_px);
    (eased, -(1.0 - eased) * slide_px)
}

/// `(opacity, y_offset_px)` for a row painted after the just-folded header, or
/// `None` while nothing is settling / the row is above or at the header.
fn fold_settle_offset(
    settle: Option<&FoldSettle>,
    display_idx: usize,
    row_h: f32,
    motion: &Motion,
    now: f64,
) -> Option<(f32, f32)> {
    let settle = settle?;
    if display_idx <= settle.after_display {
        return None;
    }
    let duration_s = motion.section_fold_ms.max(0.0) / 1000.0;
    if duration_s <= 0.0 {
        return None;
    }
    let elapsed = (now - settle.started).max(0.0) as f32;
    let t = (elapsed / duration_s).clamp(0.0, 1.0);
    if t >= 1.0 {
        return None;
    }
    let eased = Curve::Decelerate.sample(t);
    let slide_px = (row_h * SECTION_SLIDE_RATIO).min(motion.section_slide_px);
    let opacity = SETTLE_OPACITY_FLOOR + (1.0 - SETTLE_OPACITY_FLOOR) * eased;
    Some((opacity, (1.0 - eased) * slide_px))
}

/// Length of one full unfold reveal window: the longest stagger delay (capped)
/// plus one row's reveal. Rows scrolled in after it never animate.
fn reveal_window_s(motion: &Motion) -> f64 {
    (REVEAL_STAGGER_CAP as f64 * f64::from(motion.section_stagger_ms.max(0.0))
        + f64::from(motion.section_reveal_ms.max(0.0)))
        / 1000.0
}

/// Whether a reveal one-shot is still inside its stagger+reveal window.
fn reveal_running(started: Option<f64>, motion: &Motion, now: f64) -> bool {
    started.is_some_and(|started| now - started < reveal_window_s(motion))
}

/// Whether the post-fold retraction is still inside its settle window.
fn settle_running(settle: &FoldSettle, motion: &Motion, now: f64) -> bool {
    let duration_s = motion.section_fold_ms.max(0.0) / 1000.0;
    now - settle.started < duration_s as f64
}

fn cubic(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let sample = |u: f32, a: f32, b: f32| {
        let v = 1.0 - u;
        3.0 * v * v * u * a + 3.0 * v * u * u * b + u * u * u
    };
    let mut lo = 0.0;
    let mut hi = 1.0;
    for _ in 0..18 {
        let mid = (lo + hi) * 0.5;
        if sample(mid, x1, x2) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    sample((lo + hi) * 0.5, y1, y2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_are_pinned() {
        for curve in [
            Curve::Linear,
            Curve::Standard,
            Curve::Decelerate,
            Curve::Accelerate,
            Curve::Bounce,
            Curve::OutCubic,
        ] {
            assert!((curve.sample(0.0) - 0.0).abs() < 1e-5);
            assert!((curve.sample(1.0) - 1.0).abs() < 1e-5);
        }
        let out_back = Curve::OutBack.sample(0.6);
        assert!(out_back > 1.0, "OutBack overshoot at the crest: {out_back}");
        assert!((Curve::OutCubic.sample(0.5) - 0.875).abs() < 1e-5);

        // Bounce is a slight overshoot now: the press feedback settles instead
        // of snapping through a clamped 156% control point.
        let crest = (0..=100)
            .map(|step| Curve::Bounce.sample(step as f32 / 100.0))
            .fold(0.0_f32, f32::max);
        assert!(
            (1.0..1.05).contains(&crest),
            "Bounce should overshoot slightly, crest {crest}"
        );
        assert!(
            (Curve::Bounce.sample(1.0) - 1.0).abs() < 1e-5,
            "Bounce must settle on the target"
        );
    }

    #[test]
    fn denied_flash_rises_and_fades() {
        assert_eq!(denied_opacity(None, 10.0), 0.0);
        assert!((denied_opacity(Some(10.0), 10.015) - 0.5).abs() < 0.02);
        assert_eq!(denied_opacity(Some(10.0), 10.03), 1.0);
        assert_eq!(denied_opacity(Some(10.0), 10.20), 0.0);
    }

    #[test]
    fn behavior_retargets_from_current_value() {
        let mut clock = Clock::new();
        clock.now = 0.0;
        let mut behavior = Behavior::new(0.0);
        behavior.target(1.0, 1000.0, Curve::Linear, &clock);
        clock.now = 0.5;
        let mid = behavior.value(&clock);
        assert!((mid - 0.5).abs() < 1e-4);
        behavior.target(0.0, 1000.0, Curve::Linear, &clock);
        assert!((behavior.value(&clock) - mid).abs() < 1e-4);
    }

    #[test]
    fn uninitialized_behavior_target_snaps_and_stores_seconds() {
        // `Behavior` is always constructed initialized today, so this branch is
        // only reachable through the struct literal. It must convert the
        // caller's milliseconds like the retarget arm does: storing `160.0`
        // would read as 160 seconds and make the next retarget start already
        // settled at the target.
        let mut clock = Clock::new();
        clock.now = 0.0;
        let mut behavior = Behavior {
            from: 0.0,
            to: 0.0,
            start: 0.0,
            duration: 0.0,
            curve: Curve::Standard,
            initialized: false,
        };
        // First call snaps to the target, as documented.
        assert_eq!(
            behavior.target(1.0, STANDARD_MS, Curve::Linear, &clock),
            1.0
        );
        // ...and stores the duration in seconds, not milliseconds. With the
        // bug this read 160.0, so the snap never reported settled for 160 s.
        assert!(
            (behavior.duration - STANDARD_MS / 1000.0).abs() < f32::EPSILON,
            "duration is seconds: {}",
            behavior.duration
        );
        assert!(!behavior.settled(&clock));
        clock.now = (STANDARD_MS / 1000.0) as f64;
        assert!(behavior.settled(&clock));
        assert_eq!(behavior.value(&clock), 1.0);
    }

    #[test]
    fn snap_stops_an_in_flight_glide() {
        let mut clock = Clock::new();
        clock.now = 0.0;
        let mut behavior = Behavior::new(0.0);
        behavior.target(30.0, 300.0, Curve::Linear, &clock);
        clock.now = 0.1;
        assert!(behavior.value(&clock) > 0.0);
        behavior.snap(0.0);
        assert_eq!(behavior.value(&clock), 0.0);
        assert!(behavior.settled(&clock));
    }

    #[test]
    fn toast_entrance_fades_in_with_a_slight_overshoot() {
        let (opacity, rise) = toast_entrance(0.0);
        assert_eq!(opacity, 0.0);
        assert_eq!(rise, TOAST_RISE_PX);

        // The OutBack crest passes the resting position, then settles back.
        let (opacity, rise) = toast_entrance(TOAST_IN_MS / 1000.0 * 0.5);
        assert!(opacity > 0.0);
        assert!(rise < 0.0, "the pop overshoots upward: {rise}");

        assert_eq!(toast_entrance(TOAST_IN_MS / 1000.0), (1.0, 0.0));
        assert_eq!(toast_entrance(1.0), (1.0, 0.0), "settled afterwards");
    }
}

/// The red denied-flash envelope shared by the floating search, `/` and `:`.
/// It rises for 30 ms, then fades over 120 ms.
pub fn denied_opacity(started_at: Option<f64>, now: f64) -> f32 {
    let Some(started) = started_at else {
        return 0.0;
    };
    let elapsed = ((now - started) as f32).max(0.0);
    if elapsed < 0.03 {
        elapsed / 0.03
    } else {
        (1.0 - (elapsed - 0.03) / 0.12).clamp(0.0, 1.0)
    }
}

/// How long a new toast takes to pop in.
pub const TOAST_IN_MS: f32 = 220.0;

/// How long a toast stays on screen before its fade-out begins.
pub const TOAST_TTL_S: f64 = 6.320;

/// The plain fade-out at the very end of a toast's lifetime.
pub const TOAST_FADE_OUT_S: f64 = 0.320;

/// The toast starts this far below its resting position and rises into it.
pub const TOAST_RISE_PX: f32 = 6.0;

/// The toast entrance at `age` seconds since it was pushed: `(opacity,
/// rise_px)`. Both are eased with the slight-overshoot `OutBack` bezier, so the
/// bubble fades in while popping up, overshooting its resting position by a
/// pixel or so before settling.
pub fn toast_entrance(age: f32) -> (f32, f32) {
    let t = (age / (TOAST_IN_MS / 1000.0)).clamp(0.0, 1.0);
    let eased = Curve::OutBack.sample(t);
    (eased.clamp(0.0, 1.0), (1.0 - eased) * TOAST_RISE_PX)
}

/// legacy UI `ColorAnim` semantics: straight-alpha component-wise sRGB interpolation,
/// retargeting from the currently painted colour.
pub struct ColorBehavior {
    from: u32,
    to: u32,
    start: f64,
    duration: f32,
    curve: Curve,
}

impl ColorBehavior {
    pub fn new(color: u32) -> Self {
        Self {
            from: color,
            to: color,
            start: 0.0,
            duration: 0.0,
            curve: Curve::Standard,
        }
    }

    pub fn target(&mut self, to: u32, duration: f32, curve: Curve, clock: &Clock) -> u32 {
        if to != self.to {
            self.from = self.value(clock);
            self.to = to;
            self.start = clock.now;
            self.duration = duration.max(0.0) / 1000.0;
            self.curve = curve;
        }
        self.value(clock)
    }

    pub fn value(&self, clock: &Clock) -> u32 {
        if REDUCE_MOTION || self.duration <= 0.0 {
            return self.to;
        }
        let t = ((clock.now - self.start) / self.duration as f64) as f32;
        lerp_srgb(self.from, self.to, self.curve.sample(t.clamp(0.0, 1.0)))
    }

    pub fn settled(&self, clock: &Clock) -> bool {
        REDUCE_MOTION || clock.now - self.start >= self.duration as f64
    }
}

/// Straight-alpha component-wise sRGB (Qt colour animation look).
pub fn lerp_srgb(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |shift: u32| {
        let av = ((a >> shift) & 0xff) as f32;
        let bv = ((b >> shift) & 0xff) as f32;
        (av + (bv - av) * t).round() as u32
    };
    (channel(24) << 24) | (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

#[cfg(test)]
mod color_tests {
    use super::*;

    #[test]
    fn color_lerp_is_component_wise_srgb() {
        assert_eq!(lerp_srgb(0x00000000, 0xFFFFFFFF, 0.5), 0x80808080);
        assert_eq!(lerp_srgb(0xFF0000FF, 0x0000FFFF, 0.5), 0x800080FF);
    }

    #[test]
    fn color_behavior_retargets_from_current() {
        let mut clock = Clock::new();
        clock.now = 0.0;
        let mut color = ColorBehavior::new(0x00000000);
        color.target(0xFFFFFFFF, 1000.0, Curve::Linear, &clock);
        clock.now = 0.5;
        let mid = color.value(&clock);
        color.target(0x00000000, 1000.0, Curve::Linear, &clock);
        assert_eq!(color.value(&clock), mid);
    }
}

#[cfg(test)]
mod fold_motion_tests {
    use std::collections::HashSet;

    use super::*;
    use crate::model::SectionKind;
    use crate::ui::sections::{QUEUE_ACTIVE_LABEL, QUEUE_PLAYED_LABEL, QUEUE_UP_NEXT_LABEL};

    fn section(label: &str, start: usize, count: usize) -> Section {
        Section {
            label: label.to_string(),
            kind: SectionKind::Letter,
            data_start: start,
            count,
        }
    }

    fn clock_at(now: f64) -> Clock {
        let mut clock = Clock::new();
        clock.now = now;
        clock
    }

    fn state() -> FoldMotionState<()> {
        FoldMotionState::new(Motion::default())
    }

    fn fold_s() -> f64 {
        f64::from(Motion::default().section_fold_ms) / 1000.0
    }

    #[test]
    fn seeded_sections_are_settled_without_animating() {
        let mut sections = SectionIndex::new(4, vec![section("A", 0, 2), section("B", 2, 2)]);
        assert!(sections.set_folded(1, true));
        let clock = clock_at(0.0);
        let mut motion = state();
        motion.seed((), &sections);

        assert_eq!(motion.fold_progress("A", &clock), 0.0);
        assert_eq!(motion.fold_progress("B", &clock), 1.0);
        assert_eq!(motion.fold_progress("missing", &clock), 0.0);
        assert!(!motion.is_animating(&clock));
        assert!(!motion.advance(&clock));
        assert_eq!(
            motion.row_reveal_state(&section("A", 0, 2), 0, 60.0, &clock),
            (1.0, 0.0)
        );
        assert_eq!(motion.settle_state(3, 60.0, &clock), None);
    }

    #[test]
    fn toggling_animates_over_section_fold_ms_with_the_planned_curves() {
        let mut sections = SectionIndex::new(4, vec![section("A", 0, 2), section("B", 2, 2)]);
        let mut clock = clock_at(0.0);
        let mut motion = state();
        motion.seed((), &sections);

        sections.toggle_fold(0);
        assert!(motion.on_toggle(0, &sections, &clock));
        assert!(motion.fold_progress("A", &clock).abs() < 1e-5);
        assert!(motion.is_animating(&clock));
        // The rows below the folded header retract while the header folds.
        assert!(motion.settle_state(1, 60.0, &clock).is_some());

        // Mid-fold: Curve::Standard from 0 -> 1.
        clock.now = fold_s() * 0.5;
        let t = clock.now / (STANDARD_MS as f64 / 1000.0);
        let expected = Curve::Standard.sample(t as f32);
        let mid = motion.fold_progress("A", &clock);
        assert!(
            (mid - expected).abs() < 1e-4,
            "folding eases with Standard: {mid} vs {expected}"
        );

        // Exactly one duration later the header is settled at 1.0 and silent.
        clock.now = fold_s();
        assert!((motion.fold_progress("A", &clock) - 1.0).abs() < 1e-5);
        assert!(!motion.is_animating(&clock));
        assert_eq!(motion.settle_state(1, 60.0, &clock), None);

        // Unfold starts from the settled folded value and runs Decelerate.
        sections.toggle_fold(0);
        assert!(motion.on_toggle(0, &sections, &clock));
        assert!((motion.fold_progress("A", &clock) - 1.0).abs() < 1e-5);
        // Sample mid-flight (`t = 0.5`): every curve lands on its target at
        // `t = 1.0`, so a settled sample would not distinguish Decelerate from
        // Standard.
        clock.now = fold_s() * 1.5;
        let t = (clock.now - fold_s()) / (STANDARD_MS as f64 / 1000.0);
        assert!((t - 0.5).abs() < 1e-9, "mid-flight sample: {t}");
        let expected = 1.0 - Curve::Decelerate.sample(t as f32);
        let standard = 1.0 - Curve::Standard.sample(t as f32);
        assert!(
            (expected - standard).abs() > 0.01,
            "the unfold curve must be distinguishable mid-flight"
        );
        let mid = motion.fold_progress("A", &clock);
        assert!(
            (mid - expected).abs() < 1e-4,
            "unfolding eases with Decelerate: {mid} vs {expected}"
        );

        clock.now = fold_s() * 3.0;
        assert!(motion.fold_progress("A", &clock).abs() < 1e-5);
        assert!(!motion.is_animating(&clock));
    }

    #[test]
    fn rapid_toggle_retargets_continuously_and_cancels_the_opposite_one_shot() {
        let mut sections = SectionIndex::new(4, vec![section("A", 0, 2), section("B", 2, 2)]);
        let mut clock = clock_at(0.0);
        let mut motion = state();
        motion.seed((), &sections);

        sections.toggle_fold(0);
        assert!(motion.on_toggle(0, &sections, &clock));
        clock.now = fold_s() * 0.5;
        let before = motion.fold_progress("A", &clock);
        assert!(before > 0.0 && before < 1.0);
        assert!(motion.settle_state(1, 60.0, &clock).is_some());

        // Unfold mid-flight: the header keeps painting its current value and
        // the fold retraction is cancelled.
        sections.toggle_fold(0);
        assert!(motion.on_toggle(0, &sections, &clock));
        assert!(
            (motion.fold_progress("A", &clock) - before).abs() < 1e-5,
            "retarget must sample the painted value, not snap"
        );
        assert_eq!(
            motion.settle_state(1, 60.0, &clock),
            None,
            "unfold cancels the retraction"
        );

        // Fold again mid-reveal: the reveal is cancelled with it.
        clock.now = fold_s() * 0.75;
        sections.toggle_fold(0);
        assert!(motion.on_toggle(0, &sections, &clock));
        assert_eq!(
            motion.row_reveal_state(&section("A", 0, 2), 0, 60.0, &clock),
            (1.0, 0.0),
            "fold cancels the stagger reveal"
        );
        assert!(motion.settle_state(1, 60.0, &clock).is_some());
    }

    #[test]
    fn reveal_stagger_caps_and_auto_clears() {
        let rows = section("A", 0, 3);
        let mut sections = SectionIndex::new(3, vec![rows.clone()]);
        let mut clock = clock_at(0.0);
        let mut motion = state();
        motion.seed((), &sections);
        let settings = Motion::default();

        // Fold first, then unfold at t = 200 ms (the fold is long settled).
        sections.toggle_fold(0);
        assert!(motion.on_toggle(0, &sections, &clock));
        clock.now = 0.2;
        sections.toggle_fold(0);
        assert!(motion.on_toggle(0, &sections, &clock));

        let slide = (60.0_f32 * 0.22).min(settings.section_slide_px);
        let (opacity, y_offset) = motion.row_reveal_state(&rows, 0, 60.0, &clock);
        assert!(opacity < 1e-4, "reveal starts transparent: {opacity}");
        assert!((y_offset + slide).abs() < 1e-3, "reveal starts above");
        assert!(motion.is_animating(&clock));

        // 6 ms in: row 0 has started, rows past the cap still wait.
        clock.now = 0.2 + 0.006;
        let (first_opacity, _) = motion.row_reveal_state(&rows, 0, 60.0, &clock);
        assert!(first_opacity > 0.0);
        let capped = motion.row_reveal_state(&rows, REVEAL_STAGGER_CAP, 60.0, &clock);
        let far = motion.row_reveal_state(&rows, 500, 60.0, &clock);
        assert_eq!(capped, far, "every row past the cap shares the last delay");
        assert!(capped.0 < 1e-4, "capped rows are still inside their delay");

        // After max delay + reveal duration every row reads settled, whether or
        // not it was in the reveal window.
        let max_delay_s =
            REVEAL_STAGGER_CAP as f64 * f64::from(settings.section_stagger_ms) / 1000.0;
        let reveal_s = f64::from(settings.section_reveal_ms) / 1000.0;
        clock.now = 0.2 + max_delay_s + reveal_s;
        assert_eq!(motion.row_reveal_state(&rows, 0, 60.0, &clock), (1.0, 0.0));
        assert_eq!(
            motion.row_reveal_state(&rows, 500, 60.0, &clock),
            (1.0, 0.0)
        );
        assert!(!motion.is_animating(&clock));

        // advance drops the one-shot: rewinding the clock cannot replay it.
        assert!(!motion.advance(&clock));
        clock.now = 0.2;
        assert_eq!(
            motion.row_reveal_state(&rows, 0, 60.0, &clock),
            (1.0, 0.0),
            "a cleared reveal never animates a row scrolled in later"
        );
    }

    #[test]
    fn settle_offsets_ease_to_zero_and_clear() {
        let mut sections = SectionIndex::new(4, vec![section("A", 0, 2), section("B", 2, 2)]);
        let mut clock = clock_at(0.0);
        let mut motion = state();
        motion.seed((), &sections);
        sections.toggle_fold(0);
        assert!(motion.on_toggle(0, &sections, &clock));

        // The folded header itself does not settle; every row after it does.
        assert_eq!(motion.settle_state(0, 80.0, &clock), None);
        let slide = (80.0_f32 * 0.22).min(Motion::default().section_slide_px);
        let (opacity, y_offset) = motion
            .settle_state(1, 80.0, &clock)
            .expect("row below the folded header settles");
        assert!((opacity - 0.55).abs() < 1e-4);
        assert!((y_offset - slide).abs() < 1e-3);

        clock.now = fold_s() * 0.5;
        let (mid_opacity, mid_offset) = motion
            .settle_state(1, 80.0, &clock)
            .expect("still settling");
        assert!(mid_opacity > 0.55 && mid_opacity < 1.0);
        assert!(mid_offset > 0.0 && mid_offset < slide);

        clock.now = fold_s();
        assert_eq!(motion.settle_state(1, 80.0, &clock), None);
        assert!(!motion.is_animating(&clock));

        assert!(!motion.advance(&clock));
        clock.now = 0.0;
        assert_eq!(
            motion.settle_state(1, 80.0, &clock),
            None,
            "a cleared settle never replays"
        );
    }

    #[test]
    fn changed_surface_seeds_instead_of_replaying_coincident_labels() {
        let unfolded = SectionIndex::new(2, vec![section("A", 0, 2)]);
        let mut folded = unfolded.clone();
        assert!(folded.toggle_fold(0));
        let mut clock = clock_at(0.0);
        let mut motion = FoldMotionState::<u8>::new(Motion::default());
        motion.seed(1, &unfolded);
        assert!(motion.on_toggle(0, &folded, &clock));
        clock.now = fold_s() * 0.5;
        assert!(motion.is_animating(&clock));

        // Same label on a new surface identity must start settled at its
        // current target instead of replaying the old surface's glide.
        motion.reconcile(2, &folded, &clock);
        assert_eq!(motion.fold_progress("A", &clock), 1.0);
        assert!(!motion.is_animating(&clock));
    }

    #[test]
    fn reconcile_preserves_surviving_labels_and_drops_removed_ones() {
        let mut clock = clock_at(0.0);
        let mut motion = FoldMotionState::<u8>::new(Motion::default());
        let mut sections = SectionIndex::queue(5, 2);
        let played = sections
            .section_index_for_label(QUEUE_PLAYED_LABEL)
            .expect("mid-queue projection has Played");
        motion.seed(0, &sections);
        sections.toggle_fold(played);
        assert!(motion.on_toggle(played, &sections, &clock));
        clock.now = fold_s() * 0.5;
        let before = motion.fold_progress(QUEUE_PLAYED_LABEL, &clock);
        assert!(before > 0.0 && before < 1.0);

        // Track advance: Played disappears and the surviving labels shift
        // indices; their animations must keep their phase.
        let advanced = SectionIndex::queue(3, 0);
        motion.reconcile(0, &advanced, &clock);
        assert!(
            (motion.fold_progress(QUEUE_UP_NEXT_LABEL, &clock) - 0.0).abs() < 1e-6,
            "a shifted label keeps its settled value"
        );
        assert_eq!(
            motion.fold_progress(QUEUE_PLAYED_LABEL, &clock),
            0.0,
            "a removed label is dropped"
        );

        // Played returns through session fold memory: it starts settled, not
        // resuming the old mid-flight glide.
        let mut restored = SectionIndex::queue(5, 2);
        let mut folded = HashSet::new();
        folded.insert(QUEUE_PLAYED_LABEL.to_string());
        assert!(restored.apply_folded_labels(&folded));
        motion.reconcile(0, &restored, &clock);
        assert_eq!(motion.fold_progress(QUEUE_PLAYED_LABEL, &clock), 1.0);
        assert!(!motion.is_animating(&clock));
    }

    #[test]
    fn queue_label_keying_survives_a_track_advance() {
        let mut clock = clock_at(0.0);
        let mut motion = FoldMotionState::<(u8, u8)>::new(Motion::default());
        let surface = (0, 1);
        let mut sections = SectionIndex::queue(3, 0);
        let up_next = sections
            .section_index_for_label(QUEUE_UP_NEXT_LABEL)
            .expect("head-of-queue projection has Up Next");
        motion.seed(surface, &sections);
        sections.toggle_fold(up_next);
        assert!(motion.on_toggle(up_next, &sections, &clock));
        clock.now = fold_s() * 0.5;
        let before = motion.fold_progress(QUEUE_UP_NEXT_LABEL, &clock);
        assert!(before > 0.0 && before < 1.0);

        // Track advance inserts "Played" at index 0, shifting Up Next from
        // index 1 to 2 on the identical surface identity.
        let mut advanced = SectionIndex::queue(5, 1);
        let mut folded = HashSet::new();
        folded.insert(QUEUE_UP_NEXT_LABEL.to_string());
        assert!(advanced.apply_folded_labels(&folded));
        assert_ne!(
            advanced
                .section_index_for_label(QUEUE_UP_NEXT_LABEL)
                .expect("advanced projection has Up Next"),
            up_next
        );
        motion.reconcile(surface, &advanced, &clock);
        let after = motion.fold_progress(QUEUE_UP_NEXT_LABEL, &clock);
        assert!(
            (after - before).abs() < 1e-6,
            "the in-flight fold follows its label across the index shift: {after} vs {before}"
        );

        // The active track is non-foldable and stays pinned at 0.0.
        let active = advanced
            .section_index_for_label(QUEUE_ACTIVE_LABEL)
            .expect("advanced projection has Now Playing");
        assert!(!motion.on_toggle(active, &advanced, &clock));
        assert_eq!(motion.fold_progress(QUEUE_ACTIVE_LABEL, &clock), 0.0);
    }

    #[test]
    fn clear_drops_animations_and_forgets_the_surface() {
        let unfolded = SectionIndex::new(2, vec![section("A", 0, 2)]);
        let mut folded = unfolded.clone();
        assert!(folded.toggle_fold(0));
        let clock = clock_at(0.0);
        let mut motion = FoldMotionState::<u8>::new(Motion::default());
        motion.seed(1, &unfolded);
        assert!(motion.on_toggle(0, &folded, &clock));
        assert!(motion.is_animating(&clock));

        motion.clear();
        assert!(!motion.is_animating(&clock));
        assert_eq!(motion.fold_progress("A", &clock), 0.0);
        assert_eq!(motion.settle_state(1, 60.0, &clock), None);

        // The next reconcile seeds settled at the current target instead of
        // resuming whatever was in flight before the reset.
        motion.reconcile(1, &folded, &clock);
        assert_eq!(motion.fold_progress("A", &clock), 1.0);
        assert!(!motion.is_animating(&clock));
    }

    #[test]
    fn reduce_motion_snaps_every_channel() {
        let mut sections = SectionIndex::new(4, vec![section("A", 0, 2), section("B", 2, 2)]);
        let clock = clock_at(0.0);
        let mut motion = state().with_reduce_motion(true);
        motion.seed((), &sections);

        sections.toggle_fold(0);
        assert!(!motion.on_toggle(0, &sections, &clock));
        assert_eq!(motion.fold_progress("A", &clock), 1.0);
        assert!(!motion.is_animating(&clock));
        assert!(!motion.advance(&clock));
        assert_eq!(motion.settle_state(1, 60.0, &clock), None);
        assert_eq!(
            motion.row_reveal_state(&section("A", 0, 2), 0, 60.0, &clock),
            (1.0, 0.0)
        );

        sections.toggle_fold(0);
        assert!(!motion.on_toggle(0, &sections, &clock));
        assert_eq!(motion.fold_progress("A", &clock), 0.0);
        assert!(!motion.is_animating(&clock));
    }

    #[test]
    fn expressive_spatial_springs_overshoot_and_effects_do_not() {
        for curve in [
            Curve::ExpressiveFastSpatial,
            Curve::ExpressiveDefaultSpatial,
        ] {
            assert_eq!(curve.sample(0.0), 0.0);
            assert_eq!(curve.sample(1.0), 1.0);
            let peak = (1..100)
                .map(|i| curve.sample(i as f32 / 100.0))
                .fold(0.0_f32, f32::max);
            assert!(
                peak > 1.0,
                "spatial spring {curve:?} should overshoot slightly, got peak {peak}"
            );
        }
        for curve in [
            Curve::ExpressiveFastEffects,
            Curve::ExpressiveDefaultEffects,
        ] {
            assert_eq!(curve.sample(0.0), 0.0);
            assert_eq!(curve.sample(1.0), 1.0);
            let peak = (1..100)
                .map(|i| curve.sample(i as f32 / 100.0))
                .fold(0.0_f32, f32::max);
            assert!(
                peak <= 1.0 + 1e-5,
                "effects spring {curve:?} must not overshoot, got peak {peak}"
            );
        }
    }
}
